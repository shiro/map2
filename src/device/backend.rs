//! Seams between the nodes (Reader, Watcher, Writer) and the OS.
//!
//! The real backends (udev + evdev for input, uinput for output) are used unless a different
//! backend was installed at runtime with [`set_input_backend`] / [`set_output_backend`] (the
//! in-memory backends of `map2.testing`). Everything above this layer (filter matching, grab
//! modes, key tracking, synthetic releases, callbacks) is shared by all backends.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, RwLock};

use futures::future::BoxFuture;

use crate::EvdevInputEvent;
use crate::device::virtual_output_device::DeviceInitPolicy;

/// Event codes a device supports, by type (from sysfs, so no need to open the device).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceCaps {
    pub keys: Vec<u16>,
    pub rel: Vec<u16>,
    pub abs: Vec<u16>,
    pub sw: Vec<u16>,
}

impl DeviceCaps {
    /// Parses a sysfs capability bitmask: space-separated hex words, most significant first, each
    /// `usize::BITS` wide (e.g. `"10000 0 0 3"`).
    pub fn parse_bitmask(text: &str) -> Vec<u16> {
        let words: Vec<u64> = text.split_whitespace().map(|w| u64::from_str_radix(w, 16).unwrap_or(0)).collect();
        let bits = usize::BITS as usize;
        let mut out = vec![];
        for (i, word) in words.iter().rev().enumerate() {
            for bit in 0..bits.min(64) {
                if word & (1u64 << bit) != 0 {
                    out.push((i * bits + bit) as u16);
                }
            }
        }
        out
    }
}

/// Static description of one evdev device node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Canonical device node, e.g. `/dev/input/event3` (never a `by-id` symlink).
    pub path: PathBuf,
    /// sysfs path of the event node; the identity key of a device connection.
    pub sys_path: PathBuf,
    /// udev properties of the node and all its parents (the closest value wins).
    pub properties: BTreeMap<String, String>,
    pub name: Option<String>,
    pub phys: Option<String>,
    pub uniq: Option<String>,
    pub bustype: u16,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
    /// Groups the nodes of one physical device (e.g. a keyboard's "Keyboard" and "Consumer
    /// Control" nodes): the USB device's sys path, else `phys` without the `/inputN` suffix, else
    /// the input device's sys path.
    pub physical_id: String,
    pub capabilities: DeviceCaps,
}

/// `ID_INPUT_*` udev property → device kind name.
pub const DEVICE_KINDS: &[(&str, &str)] = &[
    ("ID_INPUT_KEYBOARD", "keyboard"),
    ("ID_INPUT_KEY", "key"),
    ("ID_INPUT_MOUSE", "mouse"),
    ("ID_INPUT_TOUCHPAD", "touchpad"),
    ("ID_INPUT_TOUCHSCREEN", "touchscreen"),
    ("ID_INPUT_TABLET", "tablet"),
    ("ID_INPUT_TABLET_PAD", "tablet_pad"),
    ("ID_INPUT_JOYSTICK", "joystick"),
    ("ID_INPUT_POINTINGSTICK", "pointingstick"),
    ("ID_INPUT_TRACKBALL", "trackball"),
    ("ID_INPUT_SWITCH", "switch"),
    ("ID_INPUT_ACCELEROMETER", "accelerometer"),
];

fn unquote(s: &str) -> String {
    let s = s.trim();
    s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(s).to_string()
}

impl DeviceInfo {
    /// Builds the info from udev-style properties. `NAME`, `PHYS`, `UNIQ` (quoted, as the kernel
    /// sets them on the `inputN` parent) and `PRODUCT` (`bus/vendor/product/version` in hex) are
    /// parsed if present.
    pub fn from_properties(path: PathBuf, sys_path: PathBuf, properties: BTreeMap<String, String>) -> Self {
        let get = |k: &str| properties.get(k).map(|v| unquote(v)).filter(|v| !v.is_empty());
        let mut ids = [0u16; 4];
        if let Some(product) = properties.get("PRODUCT") {
            for (i, part) in product.split('/').take(4).enumerate() {
                ids[i] = u16::from_str_radix(part.trim(), 16).unwrap_or(0);
            }
        }
        let phys = get("PHYS");
        let physical_id = match &phys {
            Some(p) => p.rsplit_once("/input").map(|(head, _)| head.to_string()).unwrap_or_else(|| p.clone()),
            None => sys_path.parent().unwrap_or(&sys_path).to_string_lossy().to_string(),
        };
        DeviceInfo {
            name: get("NAME"),
            phys,
            uniq: get("UNIQ"),
            bustype: ids[0],
            vendor: ids[1],
            product: ids[2],
            version: ids[3],
            physical_id,
            capabilities: DeviceCaps::default(),
            path,
            sys_path,
            properties,
        }
    }

    /// Device kinds from the `ID_INPUT_*` properties, e.g. `["keyboard", "key"]`.
    pub fn kinds(&self) -> Vec<&'static str> {
        DEVICE_KINDS
            .iter()
            .filter(|(prop, _)| self.properties.get(*prop).is_some_and(|v| v == "1"))
            .map(|(_, kind)| *kind)
            .collect()
    }
}

#[allow(clippy::large_enum_variant)] // rare messages; boxing buys nothing
pub enum HotplugEvent {
    Add(DeviceInfo),
    Remove { sys_path: PathBuf },
}

pub type HotplugSink = Arc<dyn Fn(HotplugEvent) + Send + Sync>;

/// Stops the watch it was returned from when dropped.
pub struct WatchHandle {
    _guard: Box<dyn Send + Sync>,
}

impl WatchHandle {
    pub fn new(guard: impl Send + Sync + 'static) -> Self {
        WatchHandle { _guard: Box::new(guard) }
    }
}

pub trait InputBackend: Send + Sync {
    /// Starts watching for input devices. `Add` is sent for every device already present, then
    /// `Add`/`Remove` as devices come and go. Stops when the handle is dropped.
    fn watch(&self, sink: HotplugSink) -> anyhow::Result<WatchHandle>;
    /// Opens a device for reading, without grabbing it.
    fn open(&self, info: &DeviceInfo) -> io::Result<Box<dyn InputDevice>>;
    /// The devices present right now.
    fn list(&self) -> anyhow::Result<Vec<DeviceInfo>>;
}

pub trait InputDevice: Send {
    /// Keys (`EV_KEY` codes) the device currently reports as held.
    fn pressed_keys(&self) -> Vec<u16>;
    fn grab(&mut self) -> io::Result<()>;
    fn ungrab(&mut self) -> io::Result<()>;
    /// Waits for and returns the next batch of events. After a `SYN_DROPPED`, the resync deltas
    /// are returned inline (the `SYN_DROPPED` itself is not). `Err(ENODEV)` means the device is
    /// gone; any error ends the device.
    fn read(&mut self) -> BoxFuture<'_, io::Result<Vec<EvdevInputEvent>>>;
    /// Whether the light of a lock key is on; `None` if the device has none.
    fn lock_light(&self, _lock: crate::lock_keys::LockKey) -> Option<bool> {
        None
    }
    /// Current values of the absolute axes (`EV_ABS` code, value).
    fn abs_values(&self) -> Vec<(u16, i32)> {
        vec![]
    }
}

pub trait OutputBackend: Send + Sync {
    fn create(&self, policy: &DeviceInitPolicy) -> anyhow::Result<Box<dyn OutputDevice>>;
}

pub trait OutputDevice: Send {
    fn write(&mut self, ev: &EvdevInputEvent) -> io::Result<()>;
}

static INPUT_BACKEND: LazyLock<RwLock<Option<Arc<dyn InputBackend>>>> = LazyLock::new(|| RwLock::new(None));
static OUTPUT_BACKEND: LazyLock<RwLock<Option<Arc<dyn OutputBackend>>>> = LazyLock::new(|| RwLock::new(None));

/// The input backend new Readers/Watchers use.
pub fn input_backend() -> Arc<dyn InputBackend> {
    match &*INPUT_BACKEND.read().unwrap_or_else(|e| e.into_inner()) {
        Some(b) => b.clone(),
        None => Arc::new(crate::device::virtual_input_device::UdevBackend),
    }
}

/// Whether a non-default input backend is installed.
pub fn has_custom_input_backend() -> bool {
    INPUT_BACKEND.read().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Installs a different input backend for nodes created from now on (`None` = real devices).
pub fn set_input_backend(backend: Option<Arc<dyn InputBackend>>) {
    *INPUT_BACKEND.write().unwrap_or_else(|e| e.into_inner()) = backend;
}

/// The output backend new Writers use.
pub fn output_backend() -> Arc<dyn OutputBackend> {
    match &*OUTPUT_BACKEND.read().unwrap_or_else(|e| e.into_inner()) {
        Some(b) => b.clone(),
        None => Arc::new(crate::device::virtual_output_device::UinputBackend),
    }
}

/// Whether a non-default output backend is installed.
pub fn has_custom_output_backend() -> bool {
    OUTPUT_BACKEND.read().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Installs a different output backend for Writers created from now on (`None` = uinput).
pub fn set_output_backend(backend: Option<Arc<dyn OutputBackend>>) {
    *OUTPUT_BACKEND.write().unwrap_or_else(|e| e.into_inner()) = backend;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_from_udev_properties() {
        let mut props = BTreeMap::new();
        props.insert("NAME".into(), "\"Keychron K2\"".into());
        props.insert("PRODUCT".into(), "3/5ac/24f/111".into());
        props.insert("PHYS".into(), "\"usb-0000:00:14.0-2/input0\"".into());
        props.insert("UNIQ".into(), "\"\"".into());
        props.insert("ID_INPUT_KEYBOARD".into(), "1".into());
        props.insert("ID_INPUT_KEY".into(), "1".into());
        props.insert("ID_INPUT_MOUSE".into(), "0".into());
        let info = DeviceInfo::from_properties("/dev/input/event3".into(), "/sys/x/event3".into(), props);
        assert_eq!(info.name.as_deref(), Some("Keychron K2"));
        assert_eq!(info.phys.as_deref(), Some("usb-0000:00:14.0-2/input0"));
        assert_eq!(info.uniq, None);
        assert_eq!((info.bustype, info.vendor, info.product, info.version), (3, 0x5ac, 0x24f, 0x111));
        assert_eq!(info.kinds(), vec!["keyboard", "key"]);
        assert_eq!(info.physical_id, "usb-0000:00:14.0-2");
    }

    #[test]
    fn sysfs_bitmask() {
        // KEY_ESC(1), KEY_A(30) in the lowest word, bit 0 of the next word = code 64 (on 64-bit)
        let word = (1u64 << 1) | (1u64 << 30);
        let text = format!("1 {word:x}");
        let codes = DeviceCaps::parse_bitmask(&text);
        assert_eq!(codes, vec![1, 30, usize::BITS as u16]);
        assert!(DeviceCaps::parse_bitmask("0").is_empty());
    }
}
