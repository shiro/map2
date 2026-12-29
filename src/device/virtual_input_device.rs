//! Real input backend: udev monitor for hotplug, evdev (libevdev) for reading and grabbing.

use std::collections::BTreeMap;
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use evdev_rs::enums::{EV_KEY, EventCode, EventType};
use evdev_rs::{Device, DeviceWrapper, GrabMode, ReadFlag, ReadStatus};
use futures::future::BoxFuture;
use tokio::io::unix::AsyncFd;

use crate::EvdevInputEvent;
use crate::device::backend::*;

/// udev properties of a device and all its parents; the closest device wins on conflicts.
fn get_udev_properties(device: &udev::Device) -> BTreeMap<String, String> {
    let mut properties = BTreeMap::new();
    let mut current_device = Some(device.clone());

    while let Some(device) = current_device {
        for prop in device.properties() {
            let name = prop.name().to_string_lossy().to_string();
            let value = prop.value().to_string_lossy().to_string();
            properties.entry(name).or_insert(value);
        }
        current_device = device.parent();
    }

    properties
}

fn is_event_node(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("event"))
}

fn read_caps(sys_path: &Path) -> DeviceCaps {
    let read = |kind: &str| {
        std::fs::read_to_string(sys_path.join("device/capabilities").join(kind))
            .map(|t| DeviceCaps::parse_bitmask(&t))
            .unwrap_or_default()
    };
    DeviceCaps { keys: read("key"), rel: read("rel"), abs: read("abs"), sw: read("sw") }
}

fn info_from_udev(device: &udev::Device) -> Option<DeviceInfo> {
    let devnode = device.devnode()?;
    if !is_event_node(devnode) {
        return None;
    }
    let mut info =
        DeviceInfo::from_properties(devnode.to_path_buf(), device.syspath().to_path_buf(), get_udev_properties(device));
    // group by the USB device the node belongs to, if any
    let mut parent = device.parent();
    while let Some(p) = parent {
        if p.subsystem().is_some_and(|s| s == "usb") && p.devtype().is_some_and(|t| t == "usb_device") {
            info.physical_id = p.syspath().to_string_lossy().to_string();
            break;
        }
        parent = p.parent();
    }
    info.capabilities = read_caps(device.syspath());
    Some(info)
}

struct WatchStop {
    stop: Arc<AtomicBool>,
    wake: Arc<crate::platform::EventFd>,
}

impl Drop for WatchStop {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.wake.signal();
    }
}

/// How long watching for input devices may take to list the devices present.
const UDEV_INIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

pub struct UdevBackend;

impl InputBackend for UdevBackend {
    fn watch(&self, sink: HotplugSink) -> anyhow::Result<WatchHandle> {
        let stop = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(crate::platform::EventFd::new()?);
        let (init_tx, init_rx) = std::sync::mpsc::channel::<anyhow::Result<()>>();

        let thread_stop = stop.clone();
        let thread_wake = wake.clone();
        crate::user_code::spawn_map2_thread("map2-udev", move || {
            // listen first, then enumerate, so nothing that appears in between is missed;
            // duplicates are removed by the consumer (keyed by sys_path)
            let setup = (|| -> anyhow::Result<(udev::MonitorSocket, Vec<DeviceInfo>)> {
                let monitor = udev::MonitorBuilder::new()?.match_subsystem("input")?.listen()?;
                let mut enumerator = udev::Enumerator::new()?;
                enumerator.match_subsystem("input")?;
                let present = enumerator.scan_devices()?.filter_map(|d| info_from_udev(&d)).collect();
                Ok((monitor, present))
            })();
            let (monitor, present) = match setup {
                Ok(v) => v,
                Err(err) => {
                    let _ = init_tx.send(Err(anyhow::anyhow!("failed to watch input devices via udev: {err}")));
                    return;
                }
            };
            for info in present {
                sink(HotplugEvent::Add(info));
            }
            let _ = init_tx.send(Ok(()));

            let mut fds = [
                libc::pollfd { fd: monitor.as_raw_fd(), events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: thread_wake.raw(), events: libc::POLLIN, revents: 0 },
            ];
            while !thread_stop.load(Ordering::SeqCst) {
                let res = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
                if res < 0 {
                    let err = io::Error::last_os_error();
                    if err.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    crate::logging::warn(format!("udev monitor stopped: {err}"));
                    return;
                }
                if thread_stop.load(Ordering::SeqCst) {
                    return;
                }
                for event in monitor.iter() {
                    match event.event_type() {
                        udev::EventType::Add => {
                            if let Some(info) = info_from_udev(&event.device()) {
                                sink(HotplugEvent::Add(info));
                            }
                        }
                        udev::EventType::Remove => {
                            let device = event.device();
                            // devnode may already be unset on remove; the sysname still says eventN
                            let is_event = device
                                .devnode()
                                .map(is_event_node)
                                .unwrap_or_else(|| device.sysname().to_str().is_some_and(|n| n.starts_with("event")));
                            if is_event {
                                sink(HotplugEvent::Remove { sys_path: device.syspath().to_path_buf() });
                            }
                        }
                        _ => {}
                    }
                }
            }
        })?;

        // bounded: callers release the GIL, but a stuck udev must not hang the Reader constructor
        crate::user_code::count_wait();
        match init_rx.recv_timeout(UDEV_INIT_TIMEOUT) {
            Ok(Ok(())) => Ok(WatchHandle::new(WatchStop { stop, wake })),
            Ok(Err(err)) => Err(err),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                // the thread stops once udev answers
                drop(WatchStop { stop, wake });
                Err(anyhow::anyhow!(
                    "udev didn't list the input devices within {}; is udev (systemd-udevd) running?",
                    crate::conversions::fmt_ms(UDEV_INIT_TIMEOUT)
                ))
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                Err(anyhow::anyhow!("udev watch thread exited during setup"))
            }
        }
    }

    fn open(&self, info: &DeviceInfo) -> io::Result<Box<dyn InputDevice>> {
        Ok(Box::new(EvdevInput::open(&info.path)?))
    }

    fn list(&self) -> anyhow::Result<Vec<DeviceInfo>> {
        let mut enumerator = udev::Enumerator::new()?;
        enumerator.match_subsystem("input")?;
        let mut out: Vec<DeviceInfo> = enumerator.scan_devices()?.filter_map(|d| info_from_udev(&d)).collect();
        out.sort_by_key(|i| {
            let n = i.path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("event"));
            n.and_then(|n| n.parse::<u32>().ok()).unwrap_or(u32::MAX)
        });
        Ok(out)
    }
}

/// One open evdev node. Field order matters: the `AsyncFd` must deregister before `Device`
/// closes the fd.
pub struct EvdevInput {
    async_fd: Option<AsyncFd<RawFd>>,
    pending_err: Option<io::Error>,
    device: Device,
}

impl EvdevInput {
    pub fn open(path: &Path) -> io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;

        let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
        let device = Device::new_from_file(file)?;
        Ok(EvdevInput { async_fd: None, pending_err: None, device })
    }

    fn raw_fd(&self) -> io::Result<RawFd> {
        self.device.file().as_ref().map(|f| f.as_raw_fd()).ok_or_else(|| io::Error::other("device has no file"))
    }

    /// Reads everything currently available without blocking.
    fn drain(device: &Device, out: &mut Vec<EvdevInputEvent>) -> io::Result<()> {
        loop {
            match device.next_event(ReadFlag::NORMAL) {
                Ok((ReadStatus::Success, ev)) => out.push(ev),
                Ok((ReadStatus::Sync, _syn_dropped)) => {
                    // forward the resync deltas: they carry releases that happened during the
                    // overflow, dropping them leaves keys stuck
                    loop {
                        match device.next_event(ReadFlag::SYNC) {
                            Ok((ReadStatus::Sync, ev)) => out.push(ev),
                            Ok((ReadStatus::Success, ev)) => {
                                out.push(ev);
                                break;
                            }
                            Err(e) if e.raw_os_error() == Some(libc::EAGAIN) => break,
                            Err(e) => return Err(e),
                        }
                    }
                }
                Err(e) if e.raw_os_error() == Some(libc::EAGAIN) => return Ok(()),
                Err(e) => return Err(e),
            }
        }
    }
}

impl InputDevice for EvdevInput {
    fn pressed_keys(&self) -> Vec<u16> {
        (0..EV_KEY::KEY_MAX as u32)
            .filter(|code| {
                let code = evdev_rs::util::int_to_event_code(EventType::EV_KEY as u32, *code);
                matches!(code, EventCode::EV_KEY(_)) && self.device.event_value(&code).unwrap_or(0) != 0
            })
            .map(|c| c as u16)
            .collect()
    }

    fn grab(&mut self) -> io::Result<()> {
        self.device.grab(GrabMode::Grab)
    }

    fn abs_values(&self) -> Vec<(u16, i32)> {
        (0..evdev_rs::enums::EV_ABS::ABS_MAX as u32)
            .filter_map(|code| {
                let ev_code = evdev_rs::util::int_to_event_code(EventType::EV_ABS as u32, code);
                if !matches!(ev_code, EventCode::EV_ABS(_)) || !self.device.has(&ev_code) {
                    return None;
                }
                self.device.event_value(&ev_code).map(|v| (code as u16, v))
            })
            .collect()
    }

    fn lock_light(&self, lock: crate::lock_keys::LockKey) -> Option<bool> {
        let light = EventCode::EV_LED(lock.light());
        if self.device.has(&light) { self.device.event_value(&light).map(|v| v != 0) } else { None }
    }

    fn ungrab(&mut self) -> io::Result<()> {
        self.device.grab(GrabMode::Ungrab)
    }

    fn read(&mut self) -> BoxFuture<'_, io::Result<Vec<EvdevInputEvent>>> {
        Box::pin(async move {
            if let Some(err) = self.pending_err.take() {
                return Err(err);
            }
            if self.async_fd.is_none() {
                // SAFETY: the fd belongs to `self.device`, which outlives `async_fd` (field order) and
                // never changes its fd
                let fd = self.raw_fd()?;
                self.async_fd = Some(unsafe { AsyncFd::register_with_interest(fd, tokio::io::Interest::READABLE)? });
            }
            loop {
                let mut out = vec![];
                let res = {
                    let async_fd = self.async_fd.as_ref().unwrap();
                    let mut guard = async_fd.readable().await?;
                    let res = Self::drain(&self.device, &mut out);
                    if res.is_ok() {
                        guard.clear_ready();
                    }
                    res
                };
                if let Err(err) = res {
                    if out.is_empty() {
                        return Err(err);
                    }
                    // deliver what was read first, report the error on the next call
                    self.pending_err = Some(err);
                }
                if !out.is_empty() {
                    return Ok(out);
                }
            }
        })
    }
}

/// Canonicalises a user-supplied device path (`/dev/input/by-id/...` → `/dev/input/eventN`).
/// Paths that don't exist (yet) are returned unchanged.
pub fn canonicalize_device_path(path: &str) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path))
}
