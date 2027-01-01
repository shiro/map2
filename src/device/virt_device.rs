use std::collections::BTreeMap;

use anyhow::Result;
use evdev_rs::Device;
use evdev_rs::enums::*;
use evdev_rs::*;

use crate::*;

/// Default axis range used for `abs: True` and `{"X": True}`.
pub const DEFAULT_ABS_INFO: AbsInfo = AbsInfo { value: 128, minimum: 0, maximum: 255, fuzz: 0, flat: 0, resolution: 0 };

/// `true` for the multitouch axes (`ABS_MT_*`). These need a real specification (the kernel
/// rejects e.g. `ABS_MT_SLOT` with `max > 99`), so `abs: True` leaves them out.
pub fn is_mt_axis(code: EV_ABS) -> bool {
    (code as u32) >= (EV_ABS::ABS_MT_SLOT as u32)
}

/// The capability set of a virtual output device.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct DeviceCapabilities {
    abs_bits: BTreeMap<u32, (EventCode, AbsInfo)>,
    bits: Vec<EventCode>,
}

impl DeviceCapabilities {
    pub(crate) fn new() -> Self {
        Default::default()
    }

    fn insert(&mut self, code: EventCode) {
        if !self.bits.contains(&code) {
            self.bits.push(code);
        }
    }

    pub fn enable_all_keyboard(&mut self) {
        for bit in ALL_KEYS {
            self.insert(EventCode::EV_KEY(*bit));
        }
        self.insert(EventCode::EV_MSC(EV_MSC::MSC_SCAN));
    }
    pub fn enable_all_buttons(&mut self) {
        for bit in ALL_BUTTONS {
            self.insert(EventCode::EV_KEY(*bit));
        }
    }
    pub fn enable_all_rel(&mut self) {
        for bit in ALL_REL {
            self.insert(EventCode::EV_REL(*bit));
        }
    }
    /// Enables every non-multitouch axis with the default range.
    pub fn enable_all_abs(&mut self) {
        for bit in ALL_ABS.iter().filter(|c| !is_mt_axis(**c)) {
            self.enable_abs(*bit, DEFAULT_ABS_INFO);
        }
    }
    pub fn enable_abs(&mut self, code: EV_ABS, info: AbsInfo) {
        self.abs_bits.insert(code as u32, (EventCode::EV_ABS(code), info));
    }

    pub fn abs_codes(&self) -> impl Iterator<Item = (&EventCode, &AbsInfo)> {
        self.abs_bits.values().map(|(c, i)| (c, i))
    }
    pub fn codes(&self) -> impl Iterator<Item = &EventCode> {
        self.bits.iter()
    }
}

/// The ids of a virtual output device; what isn't set stays 0 (or no `phys`). uinput can't set `uniq`.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct DeviceIds {
    pub phys: Option<String>,
    pub vendor: Option<u16>,
    pub product: Option<u16>,
    pub bustype: Option<u16>,
    pub version: Option<u16>,
}

pub(crate) fn set_device_ids(dev: &mut Device, ids: &DeviceIds) -> Result<()> {
    if let Some(phys) = &ids.phys {
        dev.set_phys(phys).map_err(|err| anyhow!("invalid phys: {err}"))?;
    }
    if let Some(vendor) = ids.vendor {
        dev.set_vendor_id(vendor);
    }
    if let Some(product) = ids.product {
        dev.set_product_id(product);
    }
    if let Some(bustype) = ids.bustype {
        dev.set_bustype(bustype);
    }
    if let Some(version) = ids.version {
        dev.set_version(version);
    }
    Ok(())
}

pub fn enable_device_capabilities(dev: &mut Device, capabilities: &DeviceCapabilities) -> Result<()> {
    for (code, abs_info) in capabilities.abs_codes() {
        dev.enable_event_code(code, CodeData::Abs(*abs_info))
            .map_err(|err| anyhow!("failed to enable code bit '{}': {}", code, err))?;
    }

    for code in capabilities.codes() {
        dev.enable_event_code(code, CodeData::None)
            .map_err(|err| anyhow!("failed to enable code bit '{}': {}", code, err))?;
    }

    Ok(())
}

fn clone_code_bits(src: &Device, dst: &mut Device, ev_code: &EventCode, max: &EventCode) -> Result<()> {
    for code in ev_code.iter() {
        if code == *max {
            break;
        }

        if !src.has(&code) {
            continue;
        }

        let data = match code {
            EventCode::EV_ABS(_) => match src.abs_info(&code) {
                Some(abs_info) => CodeData::Abs(abs_info),
                None => continue,
            },
            _ => CodeData::None,
        };
        dst.enable_event_code(&code, data).map_err(|err| anyhow!("failed to enable code bit '{}': {}", code, err))?;
    }
    Ok(())
}

fn clone_device_props(src: &Device, dst: &mut Device) -> Result<()> {
    if let Some(v) = src.name() {
        let v = v.to_string();
        dst.set_name(&v).map_err(|err| anyhow!("invalid device name: {err}"))?;
    }

    // phys/uniq/vendor/product/bustype/version are intentionally not copied, since some apps would treat both as a
    // single device. Scripts can set them, see `DeviceIds`.

    for prop in InputProp::INPUT_PROP_POINTER.iter() {
        if prop == InputProp::INPUT_PROP_MAX {
            break;
        }

        if src.has_property(&prop) {
            dst.enable_property(&prop).map_err(|err| anyhow!("failed to enable property '{prop}': {err}"))?;
        }
    }
    Ok(())
}

// EV_REP is not copied: with it the kernel would generate its own autorepeat on the virtual
// device in addition to the repeat events map2 forwards. EV_FF is not copied: map2 does not
// service force-feedback uploads, and apps would block waiting for them.
fn clone_device_bits(src: &Device, dst: &mut Device) -> Result<()> {
    clone_code_bits(src, dst, &EventCode::EV_SYN(EV_SYN::SYN_REPORT), &EventCode::EV_SYN(EV_SYN::SYN_MAX))?;
    clone_code_bits(src, dst, &EventCode::EV_KEY(EV_KEY::KEY_RESERVED), &EventCode::EV_KEY(EV_KEY::KEY_MAX))?;
    clone_code_bits(src, dst, &EventCode::EV_ABS(ABS_X), &EventCode::EV_ABS(ABS_MAX))?;
    clone_code_bits(src, dst, &EventCode::EV_REL(REL_X), &EventCode::EV_REL(REL_MAX))?;
    clone_code_bits(src, dst, &EventCode::EV_LED(EV_LED::LED_NUML), &EventCode::EV_LED(EV_LED::LED_MAX))?;
    clone_code_bits(src, dst, &EventCode::EV_MSC(EV_MSC::MSC_SERIAL), &EventCode::EV_MSC(EV_MSC::MSC_MAX))?;
    clone_code_bits(src, dst, &EventCode::EV_SW(EV_SW::SW_LID), &EventCode::EV_SW(EV_SW::SW_MAX))?;

    Ok(())
}

pub(crate) fn init_virtual_device(dev: &mut Device, name: &str, capabilities: &DeviceCapabilities) -> Result<()> {
    dev.set_name(name).map_err(|err| anyhow!("invalid device name: {err}"))?;
    enable_device_capabilities(dev, capabilities)?;

    Ok(())
}

pub(crate) fn clone_virtual_device(dev: &mut Device, fd_path: &str, name: Option<&str>) -> Result<()> {
    let fd_file = fs::OpenOptions::new()
        .read(true)
        .open(fd_path)
        .map_err(|err| anyhow::Error::new(err).context(format!("failed to open '{fd_path}'")))?;
    let device = Device::new_from_file(fd_file)
        .map_err(|err| anyhow::Error::new(err).context(format!("'{fd_path}' is not an evdev input device")))?;

    clone_device_props(&device, dev)?;
    clone_device_bits(&device, dev)?;

    if let Some(name) = name {
        dev.set_name(name).map_err(|err| anyhow!("invalid device name: {err}"))?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abs_true_excludes_multitouch_axes() {
        let mut caps = DeviceCapabilities::new();
        caps.enable_all_abs();
        let codes: Vec<_> = caps.abs_codes().map(|(c, _)| *c).collect();
        assert!(codes.contains(&EventCode::EV_ABS(EV_ABS::ABS_X)));
        assert!(codes.contains(&EventCode::EV_ABS(EV_ABS::ABS_MISC)));
        assert!(!codes.iter().any(|c| matches!(c, EventCode::EV_ABS(a) if is_mt_axis(*a))));
        assert!(!codes.contains(&EventCode::EV_ABS(EV_ABS::ABS_MT_SLOT)));
    }

    #[test]
    fn enable_abs_overrides_previous_spec() {
        let mut caps = DeviceCapabilities::new();
        caps.enable_all_abs();
        let info = AbsInfo { value: 0, minimum: -10, maximum: 10, fuzz: 0, flat: 0, resolution: 0 };
        caps.enable_abs(EV_ABS::ABS_X, info);
        let x = caps.abs_codes().find(|(c, _)| **c == EventCode::EV_ABS(EV_ABS::ABS_X)).unwrap();
        assert_eq!(*x.1, info);
        assert_eq!(caps.abs_codes().filter(|(c, _)| **c == EventCode::EV_ABS(EV_ABS::ABS_X)).count(), 1);
    }

    #[test]
    fn capabilities_apply_to_libevdev_device() {
        let mut dev = UninitDevice::new().unwrap().unstable_force_init();
        let mut caps = DeviceCapabilities::new();
        caps.enable_all_keyboard();
        caps.enable_all_rel();
        caps.enable_all_abs();
        init_virtual_device(&mut dev, "test", &caps).unwrap();
        assert!(dev.has(&EventCode::EV_KEY(EV_KEY::KEY_A)));
        assert!(dev.has(&EventCode::EV_REL(EV_REL::REL_X)));
        assert!(dev.has(&EventCode::EV_ABS(EV_ABS::ABS_Y)));
        assert!(!dev.has(&EventCode::EV_ABS(EV_ABS::ABS_MT_SLOT)));
        assert_eq!(dev.name(), Some("test"));
    }

    #[test]
    fn only_the_given_ids_are_set() {
        let mut dev = UninitDevice::new().unwrap().unstable_force_init();
        set_device_ids(&mut dev, &DeviceIds::default()).unwrap();
        assert_eq!((dev.bustype(), dev.vendor_id(), dev.product_id(), dev.version()), (0, 0, 0, 0));
        assert_eq!(dev.phys(), None);

        let ids =
            DeviceIds { phys: Some("a/input0".into()), vendor: Some(0xffff), bustype: Some(3), ..Default::default() };
        set_device_ids(&mut dev, &ids).unwrap();
        assert_eq!((dev.bustype(), dev.vendor_id(), dev.product_id(), dev.version()), (3, 0xffff, 0, 0));
        assert_eq!(dev.phys(), Some("a/input0"));

        let ids = DeviceIds { product: Some(0x19b6), version: Some(0x110), ..Default::default() };
        set_device_ids(&mut dev, &ids).unwrap();
        assert_eq!((dev.bustype(), dev.vendor_id(), dev.product_id(), dev.version()), (3, 0xffff, 0x19b6, 0x110));

        let ids = DeviceIds { phys: Some("a\0b".into()), ..Default::default() };
        assert!(set_device_ids(&mut dev, &ids).is_err());
    }

    #[test]
    fn invalid_device_name_is_an_error() {
        let mut dev = UninitDevice::new().unwrap().unstable_force_init();
        assert!(init_virtual_device(&mut dev, "a\0b", &DeviceCapabilities::new()).is_err());
    }

    #[test]
    fn clone_from_non_device_is_an_error() {
        let mut dev = UninitDevice::new().unwrap().unstable_force_init();
        assert!(clone_virtual_device(&mut dev, "/dev/null", None).is_err());
        assert!(clone_virtual_device(&mut dev, "/nonexistent/map2", None).is_err());
    }
}
