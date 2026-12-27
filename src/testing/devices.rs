//! Fake input devices for `map2.testing` (`add_device()`), installed as the input backend of a session.
//!
//! Devices go through the same Reader/Watcher/Device code as real ones (filters, grab modes, key tracking,
//! synthetic releases on unplug). Semantics follow evdev:
//! - every open handle receives the device's events, unless one handle grabbed the device: then only that
//!   handle does; a second grab fails with `EBUSY`;
//! - the device tracks its held keys (`pressed_keys()`, used by the default wait-until-idle grab) and abs values;
//! - unplugging sends a udev `Remove` and makes every open handle's `read()` fail with `ENODEV`.
//!
//! In-flight tokens: each delivered batch carries a token that the handle keeps until its next `read()` (the
//! device task only reads again after the previous batch was fully forwarded). Hotplug notifications are
//! tokened by the Reader/Watcher sink.

use crate::EvdevInputEvent;
use crate::device::backend::{DeviceInfo, HotplugEvent, HotplugSink, InputBackend, InputDevice, WatchHandle};
use crate::lock_keys::LockKey;
use crate::node_util::lock;
use crate::testing::Token;
use evdev_rs::enums::EventCode;
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

enum Msg {
    Batch(Vec<EvdevInputEvent>, Token),
    /// The token is kept by the handle until it's dropped (the device task's teardown: synthetic releases).
    Gone(Token),
}

struct HandleSlot {
    id: u64,
    tx: tokio::sync::mpsc::UnboundedSender<Msg>,
}

#[derive(Default)]
struct DevState {
    handles: Vec<HandleSlot>,
    grabbed_by: Option<u64>,
    pressed: Vec<u16>,
    abs: BTreeMap<u16, i32>,
    /// Caps Lock and Num Lock, set by the first event of the light: until then the device has no such light
    lock_lights: [Option<bool>; 2],
    unplugged: bool,
}

pub struct FakeDev {
    pub info: DeviceInfo,
    /// `open()` fails with this OS error.
    pub open_errno: Option<i32>,
    state: Mutex<DevState>,
}

impl FakeDev {
    /// Feed events from the "hardware". Returns the number of handles that received them.
    pub fn write(&self, evs: Vec<EvdevInputEvent>) -> usize {
        let mut st = lock(&self.state);
        if st.unplugged {
            return 0;
        }
        for ev in &evs {
            match ev.event_code {
                EventCode::EV_KEY(_) => {
                    let (_, code) = evdev_rs::util::event_code_to_int(&ev.event_code);
                    let code = code as u16;
                    match ev.value {
                        0 => st.pressed.retain(|c| *c != code),
                        1 if !st.pressed.contains(&code) => st.pressed.push(code),
                        _ => {}
                    }
                }
                EventCode::EV_ABS(_) => {
                    let (_, code) = evdev_rs::util::event_code_to_int(&ev.event_code);
                    st.abs.insert(code as u16, ev.value);
                }
                EventCode::EV_LED(led) => {
                    if let Some(lock) = LockKey::from_light(led) {
                        st.lock_lights[lock as usize] = Some(ev.value != 0);
                    }
                }
                _ => {}
            }
        }
        st.handles.retain(|h| !h.tx.is_closed());
        let grabbed = st.grabbed_by;
        let mut n = 0;
        for h in st.handles.iter().filter(|h| grabbed.is_none() || grabbed == Some(h.id)) {
            if h.tx.send(Msg::Batch(evs.clone(), Token::new())).is_ok() {
                n += 1;
            }
        }
        n
    }

    pub fn unplug_handles(&self) {
        let mut st = lock(&self.state);
        st.unplugged = true;
        st.grabbed_by = None;
        for h in st.handles.drain(..) {
            let _ = h.tx.send(Msg::Gone(Token::new()));
        }
    }

    pub fn pressed(&self) -> Vec<u16> {
        lock(&self.state).pressed.clone()
    }

    pub fn grabbed(&self) -> bool {
        lock(&self.state).grabbed_by.is_some()
    }

    pub fn open_handles(&self) -> usize {
        let mut st = lock(&self.state);
        st.handles.retain(|h| !h.tx.is_closed());
        st.handles.len()
    }

    pub fn unplugged(&self) -> bool {
        lock(&self.state).unplugged
    }
}

struct FakeHandle {
    id: u64,
    dev: Arc<FakeDev>,
    rx: tokio::sync::mpsc::UnboundedReceiver<Msg>,
    last: Option<Token>,
}

impl InputDevice for FakeHandle {
    fn pressed_keys(&self) -> Vec<u16> {
        self.dev.pressed()
    }
    fn grab(&mut self) -> io::Result<()> {
        let mut st = lock(&self.dev.state);
        if st.unplugged {
            return Err(io::Error::from_raw_os_error(libc::ENODEV));
        }
        match st.grabbed_by {
            Some(id) if id != self.id => Err(io::Error::from_raw_os_error(libc::EBUSY)),
            _ => {
                st.grabbed_by = Some(self.id);
                Ok(())
            }
        }
    }
    fn ungrab(&mut self) -> io::Result<()> {
        let mut st = lock(&self.dev.state);
        if st.grabbed_by == Some(self.id) {
            st.grabbed_by = None;
        }
        Ok(())
    }
    fn read(&mut self) -> futures::future::BoxFuture<'_, io::Result<Vec<EvdevInputEvent>>> {
        Box::pin(async move {
            // the previous batch has been forwarded: release its token
            self.last = None;
            match self.rx.recv().await {
                Some(Msg::Batch(evs, token)) => {
                    self.last = Some(token);
                    Ok(evs)
                }
                Some(Msg::Gone(token)) => {
                    self.last = Some(token);
                    Err(io::Error::from_raw_os_error(libc::ENODEV))
                }
                None => Err(io::Error::from_raw_os_error(libc::ENODEV)),
            }
        })
    }
    fn lock_light(&self, lock_key: LockKey) -> Option<bool> {
        lock(&self.dev.state).lock_lights[lock_key as usize]
    }
    fn abs_values(&self) -> Vec<(u16, i32)> {
        lock(&self.dev.state).abs.iter().map(|(k, v)| (*k, *v)).collect()
    }
}

impl Drop for FakeHandle {
    fn drop(&mut self) {
        let mut st = lock(&self.dev.state);
        if st.grabbed_by == Some(self.id) {
            st.grabbed_by = None;
        }
        st.handles.retain(|h| h.id != self.id);
    }
}

struct SinkSlot {
    id: u64,
    sink: HotplugSink,
}

#[derive(Default)]
pub struct FakeHub {
    devices: Mutex<Vec<Arc<FakeDev>>>,
    sinks: Arc<Mutex<Vec<SinkSlot>>>,
    next_id: AtomicU64,
}

struct WatchGuard {
    id: u64,
    sinks: Weak<Mutex<Vec<SinkSlot>>>,
}

impl Drop for WatchGuard {
    fn drop(&mut self) {
        if let Some(sinks) = self.sinks.upgrade() {
            lock(&sinks).retain(|s| s.id != self.id);
        }
    }
}

impl FakeHub {
    fn sinks(&self) -> Vec<HotplugSink> {
        lock(&self.sinks).iter().map(|s| s.sink.clone()).collect()
    }

    /// Plug in a device: every active watch gets an `Add`.
    pub fn add(&self, info: DeviceInfo) -> Arc<FakeDev> {
        self.add_with(info, None)
    }

    /// Like [`FakeHub::add`]; `open_errno` makes opening the device fail with that OS error.
    pub fn add_with(&self, info: DeviceInfo, open_errno: Option<i32>) -> Arc<FakeDev> {
        let dev = Arc::new(FakeDev { info: info.clone(), open_errno, state: Mutex::new(DevState::default()) });
        lock(&self.devices).push(dev.clone());
        for sink in self.sinks() {
            sink(HotplugEvent::Add(info.clone()));
        }
        dev
    }

    /// Unplug: `Remove` to every watch, `ENODEV` to every open handle.
    pub fn remove(&self, dev: &Arc<FakeDev>) {
        let present = {
            let mut devs = lock(&self.devices);
            let before = devs.len();
            devs.retain(|d| !Arc::ptr_eq(d, dev));
            devs.len() != before
        };
        dev.unplug_handles();
        if present {
            for sink in self.sinks() {
                sink(HotplugEvent::Remove { sys_path: dev.info.sys_path.clone() });
            }
        }
    }

    pub fn devices(&self) -> Vec<Arc<FakeDev>> {
        lock(&self.devices).clone()
    }

    pub fn next_index(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }
}

impl InputBackend for FakeHub {
    fn watch(&self, sink: HotplugSink) -> anyhow::Result<WatchHandle> {
        let id = self.next_index();
        lock(&self.sinks).push(SinkSlot { id, sink: sink.clone() });
        for dev in self.devices() {
            sink(HotplugEvent::Add(dev.info.clone()));
        }
        Ok(WatchHandle::new(WatchGuard { id, sinks: Arc::downgrade(&self.sinks) }))
    }

    fn open(&self, info: &DeviceInfo) -> io::Result<Box<dyn InputDevice>> {
        let dev = self
            .devices()
            .into_iter()
            .find(|d| d.info.sys_path == info.sys_path)
            .ok_or_else(|| io::Error::from_raw_os_error(libc::ENODEV))?;
        if let Some(errno) = dev.open_errno {
            return Err(io::Error::from_raw_os_error(errno));
        }
        let id = self.next_index();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        lock(&dev.state).handles.push(HandleSlot { id, tx });
        Ok(Box::new(FakeHandle { id, dev, rx, last: None }))
    }

    fn list(&self) -> anyhow::Result<Vec<DeviceInfo>> {
        Ok(self.devices().into_iter().map(|d| d.info.clone()).collect())
    }
}

static HUB: Mutex<Option<Arc<FakeHub>>> = Mutex::new(None);

/// Install a fresh hub as the input backend (session start).
pub(crate) fn install() {
    let hub = Arc::new(FakeHub::default());
    *lock(&HUB) = Some(hub.clone());
    crate::device::backend::set_input_backend(Some(hub));
}

/// Remove the hub (session end). Devices still plugged in stay readable by nodes that opened them.
pub(crate) fn uninstall() {
    *lock(&HUB) = None;
    crate::device::backend::set_input_backend(None);
}

pub fn hub() -> Option<Arc<FakeHub>> {
    lock(&HUB).clone()
}

/// Builds a fake device's info. `index` makes paths unique: `/dev/input/event{1000+index}` by default.
#[allow(clippy::too_many_arguments)]
pub fn make_info(
    index: u64,
    name: &str,
    path: Option<String>,
    kinds: &[String],
    vendor: u16,
    product: u16,
    bustype: u16,
    phys: Option<String>,
    uniq: Option<String>,
    mut properties: BTreeMap<String, String>,
) -> DeviceInfo {
    let n = 1000 + index;
    let path = PathBuf::from(path.unwrap_or_else(|| format!("/dev/input/event{n}")));
    let sys_path = PathBuf::from(format!("/sys/devices/virtual/input/input{n}/event{n}"));
    properties.entry("NAME".into()).or_insert_with(|| format!("\"{name}\""));
    properties.entry("PRODUCT".into()).or_insert_with(|| format!("{bustype:x}/{vendor:x}/{product:x}/1"));
    if let Some(p) = &phys {
        properties.entry("PHYS".into()).or_insert_with(|| format!("\"{p}\""));
    }
    if let Some(u) = &uniq {
        properties.entry("UNIQ".into()).or_insert_with(|| format!("\"{u}\""));
    }
    properties.entry("DEVNAME".into()).or_insert_with(|| path.to_string_lossy().into());
    properties.entry("ID_INPUT".into()).or_insert_with(|| "1".into());
    for kind in kinds {
        let prop = crate::device::backend::DEVICE_KINDS
            .iter()
            .find(|(_, k)| k == kind)
            .map(|(p, _)| p.to_string())
            .unwrap_or_else(|| format!("ID_INPUT_{}", kind.to_ascii_uppercase()));
        properties.insert(prop, "1".into());
    }
    let mut info = DeviceInfo::from_properties(path, sys_path, properties);
    if phys.is_none() {
        // one physical device per fake unless phys says otherwise
        info.physical_id = format!("fake-{n}");
    }
    info
}
