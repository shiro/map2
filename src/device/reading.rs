//! Reading one input device: grab modes, key tracking, synthetic releases on disconnect.
//!
//! Backend-independent: works on any [`InputDevice`], so the in-memory test devices go through
//! exactly the same logic as real evdev nodes.

use std::collections::BTreeSet;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arc_swap::ArcSwap;

use evdev_rs::TimeVal;
use evdev_rs::enums::{EV_KEY, EV_SYN, EventCode};

use crate::EvdevInputEvent;
use crate::device::backend::{DeviceInfo, InputBackend, InputDevice};
use crate::lock_keys::LockKey;
use crate::node::state::SourceId;
use crate::node_util::lock;
use crate::python::*;

/// Timeouts of one device connection (`Reader(grab_timeout=..., on_connect_timeout=...)`,
/// `Device.open(grab_timeout=...)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceTimeouts {
    /// How long a grab without `grab_immediately` waits for held keys to be released before grabbing anyway.
    pub grab: Duration,
    /// How long events are held back while `on_connect` runs.
    pub on_connect: Duration,
}

impl DeviceTimeouts {
    pub const DEFAULT_GRAB: Duration = Duration::from_secs(2);
    pub const DEFAULT_ON_CONNECT: Duration = Duration::from_secs(2);
}

impl Default for DeviceTimeouts {
    fn default() -> Self {
        Self { grab: Self::DEFAULT_GRAB, on_connect: Self::DEFAULT_ON_CONNECT }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrabMode {
    /// Grab once no key on the device is held (default).
    WhenIdle,
    /// Grab right away.
    Immediate,
    /// Never grab: read-only, events also reach the desktop.
    ReadOnly,
}

/// Extracts a strict `bool` keyword argument (`None`/missing gives `default`).
pub fn bool_kwarg(value: Option<&Bound<PyAny>>, key: &str, ctor: &str, default: bool) -> PyResult<bool> {
    let Some(value) = value.filter(|v| !v.is_none()) else { return Ok(default) };
    if let Ok(b) = value.downcast::<pyo3::types::PyBool>() {
        return Ok(b.is_true());
    }
    if key == "grab" && value.downcast::<pyo3::types::PyString>().is_ok() {
        return Err(PyTypeError::new_err(format!(
            "{ctor}(grab=...) expects a bool, not a string (the grab modes were replaced in map2 3.0): \
             use grab=True (default: grab once no key is held), grab=True, grab_immediately=True \
             (grab right away) or grab=False (read-only)"
        )));
    }
    Err(PyTypeError::new_err(format!(
        "{ctor}(): '{key}' expects a bool, not {}",
        crate::conversions::get_py_type(value)
    )))
}

impl GrabMode {
    /// Parses the `grab=` / `grab_immediately=` kwargs (both strict bools; defaults `True` / `False`).
    pub fn from_kwargs(
        grab: Option<&Bound<PyAny>>,
        grab_immediately: Option<&Bound<PyAny>>,
        ctor: &str,
    ) -> PyResult<Self> {
        let grab = bool_kwarg(grab, "grab", ctor, true)?;
        let immediately = bool_kwarg(grab_immediately, "grab_immediately", ctor, false)?;
        match (grab, immediately) {
            (true, false) => Ok(GrabMode::WhenIdle),
            (true, true) => Ok(GrabMode::Immediate),
            (false, false) => Ok(GrabMode::ReadOnly),
            (false, true) => Err(pyo3::exceptions::PyValueError::new_err(format!(
                "{ctor}(grab=False, grab_immediately=True) is contradictory: grab_immediately only applies \
                 when grabbing (grab=True)"
            ))),
        }
    }
}

/// Why a device stopped delivering events.
#[derive(Debug)]
pub enum EndReason {
    /// Closed by map2 (reader closed, udev remove, shutdown).
    Stopped,
    /// The device node went away (`ENODEV`).
    Gone,
    /// A read error other than `ENODEV`.
    Error(io::Error),
    /// Grabbing failed (a grab without `grab_immediately` happens after the device was connected).
    GrabFailed(DeviceOpenError),
}

/// A failure to open or grab a device; keeps the original OS error (for errno and chaining).
#[derive(Debug)]
pub struct DeviceOpenError {
    /// "failed to open" / "failed to grab"
    pub what: &'static str,
    pub path: std::path::PathBuf,
    pub source: io::Error,
}

impl std::fmt::Display for DeviceOpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} '{}': {}{}",
            self.what,
            self.path.display(),
            self.source,
            crate::error::device_errno_hint(self.source.raw_os_error())
        )
    }
}

impl DeviceOpenError {
    /// No permission for the device node.
    pub fn is_access(&self) -> bool {
        is_access_error(&self.source)
    }

    /// The device isn't there any more.
    pub fn is_gone(&self) -> bool {
        matches!(self.source.raw_os_error(), Some(libc::ENODEV) | Some(libc::ENOENT) | Some(libc::ENXIO))
    }

    pub fn to_py(&self) -> PyErr {
        crate::error::device_err_from_io(self.what, &self.path, &self.source)
    }
}

fn is_access_error(err: &io::Error) -> bool {
    matches!(err.raw_os_error(), Some(libc::EACCES) | Some(libc::EPERM))
}

fn grab_error(info: &DeviceInfo, err: io::Error) -> DeviceOpenError {
    DeviceOpenError { what: "failed to grab", path: info.path.clone(), source: err }
}

/// Opens (and for `Immediate`, or `WhenIdle` with no key held, grabs) a device. With `wait_for_access`, retries a few
/// times on `EACCES` (1.55 s in all): udev/logind may apply permissions a moment after the device appears.
/// Returns the device and whether it is grabbed.
pub fn open_device(
    backend: &dyn InputBackend,
    info: &DeviceInfo,
    mode: GrabMode,
    wait_for_access: bool,
) -> Result<(Box<dyn InputDevice>, bool), DeviceOpenError> {
    let mut delay = Duration::from_millis(50);
    let mut dev = loop {
        match backend.open(info) {
            Ok(dev) => break dev,
            Err(err) if wait_for_access && is_access_error(&err) && delay <= Duration::from_millis(800) => {
                std::thread::sleep(delay);
                delay *= 2;
            }
            Err(err) => {
                return Err(DeviceOpenError { what: "failed to open", path: info.path.clone(), source: err });
            }
        }
    };
    let grab_now = match mode {
        GrabMode::Immediate => true,
        GrabMode::WhenIdle => dev.pressed_keys().is_empty(),
        GrabMode::ReadOnly => false,
    };
    if grab_now {
        dev.grab().map_err(|err| grab_error(info, err))?;
    }
    Ok((dev, grab_now))
}

fn now_timeval() -> TimeVal {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    TimeVal::new(now.as_secs() as _, now.subsec_micros() as _)
}

/// Tracks which keys this device forwarded as pressed, and drops repeats/releases of keys it
/// never forwarded (held before the grab, or while waiting for idle).
#[derive(Default)]
pub struct KeyTracker {
    down: BTreeSet<u16>,
}

impl KeyTracker {
    /// Returns `false` if the event must not be forwarded.
    pub fn filter(&mut self, ev: &EvdevInputEvent) -> bool {
        if let EventCode::EV_KEY(key) = ev.event_code {
            let code = key as u16;
            return match ev.value {
                1 => {
                    self.down.insert(code);
                    true
                }
                0 => self.down.remove(&code),
                _ => self.down.contains(&code),
            };
        }
        true
    }

    /// Key-ups for everything still down, followed by one `SYN_REPORT` (empty if nothing is down).
    pub fn release_all(&mut self) -> Vec<EvdevInputEvent> {
        let time = now_timeval();
        let mut out: Vec<EvdevInputEvent> = std::mem::take(&mut self.down)
            .into_iter()
            .map(|code| {
                let code = evdev_rs::util::int_to_event_code(evdev_rs::enums::EventType::EV_KEY as u32, code as u32);
                EvdevInputEvent::new(&time, &code, 0)
            })
            .collect();
        if !out.is_empty() {
            out.push(EvdevInputEvent::new(&time, &EventCode::EV_SYN(EV_SYN::SYN_REPORT), 0));
        }
        out
    }
}

type Next = std::collections::HashMap<uuid::Uuid, Arc<dyn crate::node::LinkDst>>;

/// Sends an event downstream on behalf of `source`, over the links of `link`.
fn send_from(
    dst: &Arc<dyn crate::node::LinkDst>,
    ev: crate::event::InputEvent,
    source: SourceId,
    link: uuid::Uuid,
    hop: crate::hops::Hop,
) {
    let _ = dst.send_from(ev, source, crate::node::Origin::Device { link, source }, hop);
}

/// Tells a downstream node that `source` is gone (after its releases were sent).
fn source_gone(dst: &Arc<dyn crate::node::LinkDst>, source: SourceId) {
    dst.source_gone(source, 0);
}

/// Where the result of a grab/ungrab goes: back to a waiting caller, or (requested from user code, which doesn't
/// wait) to the background error policy if it failed.
enum Reply {
    Wait(std::sync::mpsc::Sender<io::Result<()>>),
    /// The token keeps `map2.testing.settle()` waiting until the request was handled.
    Report(&'static str, crate::testing::Token),
}

impl Reply {
    fn send(self, info: &DeviceInfo, res: io::Result<()>) {
        match self {
            Reply::Wait(tx) => {
                let _ = tx.send(res);
            }
            Reply::Report(what, _token) => {
                if let Err(err) = res {
                    report_in_background(what, info.path.clone(), err);
                }
            }
        }
    }
}

/// Reports a failed grab/ungrab nobody waited for, from a blocking-pool thread (no Python on runtime workers).
/// Holds an in-flight token until reported, so `map2.testing.settle()` raises it.
fn report_in_background(what: &'static str, path: std::path::PathBuf, err: io::Error) {
    let token = crate::testing::Token::new();
    crate::python::get_runtime().spawn_blocking(move || {
        let py_err = crate::error::device_err_from_io(what, &path, &err);
        Python::with_gil(|py| crate::error::report_callback_error(py, py_err, &format!("Device '{}'", path.display())));
        drop(token);
    });
}

enum DevCtl {
    Grab {
        immediately: bool,
        reply: Reply,
    },
    Ungrab {
        release: bool,
        reply: Reply,
    },
    /// Events with the hop count they start at. The token keeps `map2.testing.settle()` waiting until they are forwarded.
    Inject(Vec<EvdevInputEvent>, crate::hops::Hop, crate::testing::Token),
}

/// State of one device connection, shared by its read task and its Python `Device` object.
pub struct DeviceShared {
    pub info: DeviceInfo,
    pub source: SourceId,
    /// Name of the Reader that opened the device (None for `map2.Device`), for trace lines.
    pub owner: Option<String>,
    /// The keyboard layout of that Reader, for `Device.send()` (None for `map2.Device`).
    pub transformer: Option<Arc<crate::xkb::XKBTransformer>>,
    /// `"My Keyboard (/dev/input/event3)"`, for trace lines.
    pub label: String,
    pub connected: AtomicBool,
    pub grabbed: AtomicBool,
    /// Keys the device reports as held (all of them, forwarded or not).
    pub pressed: Mutex<BTreeSet<u16>>,
    /// Last value of each absolute axis.
    pub abs: Mutex<std::collections::BTreeMap<u16, i32>>,
    /// Link id of the device's own links (the `Device` object's link source id).
    pub link_id: uuid::Uuid,
    /// The device's own links.
    pub next: Arc<ArcSwap<Next>>,
    /// The owning Reader's link id and links (events go to both, without duplicates).
    pub group_next: Option<(uuid::Uuid, Arc<ArcSwap<Next>>)>,
    pub on_disconnect: Mutex<Option<Arc<PyObject>>>,
    ctl: Mutex<Option<tokio::sync::mpsc::UnboundedSender<DevCtl>>>,
    stopper: Mutex<Option<StopSender>>,
}

impl DeviceShared {
    /// `owner`, `transformer`: the name (shown in trace lines) and layout of the Reader that opened the device.
    pub fn new(
        info: DeviceInfo,
        group_next: Option<(uuid::Uuid, Arc<ArcSwap<Next>>)>,
        owner: Option<String>,
        transformer: Option<Arc<crate::xkb::XKBTransformer>>,
    ) -> Arc<Self> {
        let label = format!("{} ({})", info.name.as_deref().unwrap_or("unnamed device"), info.path.display());
        let source = crate::device::sources::allocate(&info.physical_id, label.clone());
        Arc::new(DeviceShared {
            info,
            source,
            owner,
            transformer,
            label,
            connected: AtomicBool::new(true),
            grabbed: AtomicBool::new(false),
            pressed: Mutex::new(BTreeSet::new()),
            abs: Mutex::new(Default::default()),
            link_id: uuid::Uuid::new_v4(),
            next: Arc::new(ArcSwap::from_pointee(Default::default())),
            group_next,
            on_disconnect: Mutex::new(None),
            ctl: Mutex::new(None),
            stopper: Mutex::new(None),
        })
    }

    /// Calls `f` with every destination and the id of the link it is reached over (own links win).
    fn for_each_dst(&self, mut f: impl FnMut(&Arc<dyn crate::node::LinkDst>, uuid::Uuid)) {
        let own = self.next.load();
        for dst in own.values() {
            f(dst, self.link_id);
        }
        if let Some((group_id, group)) = &self.group_next {
            for (id, dst) in group.load().iter() {
                if !own.contains_key(id) {
                    f(dst, *group_id);
                }
            }
        }
    }

    /// Sends an event to the device's links and the group's links.
    pub fn emit(&self, ev: EvdevInputEvent) {
        self.emit_hop(ev, 0);
    }

    /// [`Self::emit`] with a hop count (`Device.send()` from a callback, see [`crate::hops`]).
    fn emit_hop(&self, ev: EvdevInputEvent, hop: crate::hops::Hop) {
        let source = self.source;
        self.for_each_dst(|dst, link| send_from(dst, crate::event::InputEvent::Raw(ev.clone()), source, link, hop));
    }

    fn emit_source_closing(&self) {
        let source = self.source;
        self.for_each_dst(|dst, _| dst.source_closing(source, 0));
    }

    /// Whether this device's events are traced: the filter of `map2.trace(nodes=...)` matches the Reader's name or
    /// the device name.
    fn traced(&self) -> bool {
        crate::trace::enabled()
            && crate::trace::selected_any(self.owner.as_deref().into_iter().chain(self.info.name.as_deref()))
    }

    /// `[Reader 'kbd' <- My Keyboard (/dev/input/event3)] +a  (notes)`; `[Device 'My Keyboard' (/dev/...)]` for a
    /// `map2.Device`.
    fn trace(&self, events: &[EvdevInputEvent], notes: &[String]) {
        let header = match &self.owner {
            Some(reader) => format!("Reader '{reader}' <- {}", self.label),
            None => format!(
                "Device '{}' ({})",
                self.info.name.as_deref().unwrap_or("unnamed device"),
                self.info.path.display()
            ),
        };
        let input = crate::trace::render(events);
        let input = if input.is_empty() { "nothing forwarded".to_string() } else { input };
        crate::trace::emit(crate::trace::line_with_header(&header, &input, None, notes));
    }

    /// Sends a batch downstream; while tracing, as one line with `note`.
    fn emit_batch(&self, events: Vec<EvdevInputEvent>, note: &str) {
        if !events.is_empty() && self.traced() {
            self.trace(&events, &[note.to_string()]);
        }
        for ev in events {
            self.emit(ev);
        }
    }

    /// Forwards events read from (or injected into) the device, dropping key events the tracker rejects
    /// (releases/repeats of keys pressed before map2 forwarded them).
    fn forward(
        &self,
        tracker: &mut KeyTracker,
        events: Vec<EvdevInputEvent>,
        note: Option<&str>,
        hop: crate::hops::Hop,
    ) {
        if !self.traced() {
            for ev in events {
                if tracker.filter(&ev) {
                    self.emit_hop(ev, hop);
                }
            }
            return;
        }
        let (mut fwd, mut dropped) = (vec![], vec![]);
        for ev in events {
            if tracker.filter(&ev) { fwd.push(ev) } else { dropped.push(ev) }
        }
        let mut notes: Vec<String> = note.map(|n| vec![n.to_string()]).unwrap_or_default();
        if !dropped.is_empty() {
            notes.push(format!(
                "dropped {}: the key was already held when map2 started forwarding",
                crate::trace::render(&dropped)
            ));
        }
        if !notes.is_empty() || !fwd.iter().all(crate::trace::is_noise) {
            self.trace(&fwd, &notes);
        }
        for ev in fwd {
            self.emit_hop(ev, hop);
        }
    }

    fn emit_source_gone(&self) {
        let source = self.source;
        self.for_each_dst(|dst, _| source_gone(dst, source));
    }

    fn not_connected(&self) -> PyErr {
        crate::error::device_err(
            crate::error::Map2Exc::DeviceDisconnected,
            format!("device '{}' is not connected", self.info.path.display()),
            Some(libc::ENODEV),
            Some(&self.info.path),
        )
    }

    /// Sends a grab/ungrab request to the device task and waits for the result. From user code (callbacks) and map2
    /// threads it returns once the request is queued; a failure is then reported in the background (see
    /// [`crate::user_code`]). The device task handles requests before delivering events, also those queued while
    /// `on_connect` holds the events back. With `py`, the wait releases the GIL and runs signal handlers.
    fn request(&self, py: Option<Python>, make: impl FnOnce(Reply) -> DevCtl, what: &'static str) -> PyResult<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        let wait = crate::user_code::may_wait();
        let reply = if wait { Reply::Wait(tx) } else { Reply::Report(what, crate::testing::Token::new()) };
        let sent = lock(&self.ctl).as_ref().map(|c| c.send(make(reply)).is_ok()).unwrap_or(false);
        if !sent {
            return Err(self.not_connected());
        }
        if !wait {
            return Ok(());
        }
        let timeout = Duration::from_secs(2);
        let res = match py {
            Some(py) => crate::user_code::wait_recv(py, rx, timeout)?,
            None => crate::user_code::internal_recv(&rx, std::time::Instant::now() + timeout),
        };
        match res {
            Some(Ok(())) => Ok(()),
            Some(Err(err)) => Err(crate::error::device_err_from_io(what, &self.info.path, &err)),
            None => Err(self.not_connected()),
        }
    }

    /// Grabs the device: right away with `immediately`, else once no key is held (at most
    /// the connection's grab timeout later; events keep being forwarded meanwhile). See [`Self::request`] for `py`.
    pub fn grab(&self, py: Option<Python>, immediately: bool) -> PyResult<()> {
        self.request(py, |reply| DevCtl::Grab { immediately, reply }, "failed to grab")
    }

    /// Ungrabs the device; with `release`, keys it forwarded as held are released first.
    pub fn ungrab(&self, py: Option<Python>, release: bool) -> PyResult<()> {
        self.request(py, |reply| DevCtl::Ungrab { release, reply }, "failed to ungrab")
    }

    /// Injects events as if the device sent them.
    pub fn inject(&self, events: Vec<EvdevInputEvent>, hop: crate::hops::Hop) -> PyResult<()> {
        let msg = DevCtl::Inject(events, hop, crate::testing::Token::new());
        let sent = lock(&self.ctl).as_ref().map(|c| c.send(msg).is_ok()).unwrap_or(false);
        if sent { Ok(()) } else { Err(self.not_connected()) }
    }

    /// Stops the device's task (synthetic releases, ungrab, close). Returns immediately.
    pub fn stop(&self) {
        if let Some(stop) = lock(&self.stopper).as_ref() {
            send_stop(stop);
        }
    }

    pub fn pressed_keys(&self) -> Vec<u16> {
        lock(&self.pressed).iter().copied().collect()
    }

    /// Tells [`crate::lock_keys`] what the desktop saw: presses on an ungrabbed keyboard, or better, the light it sets.
    fn follow_lock_keys(&self, events: &[EvdevInputEvent], grabbed: bool, has_light: impl Fn(LockKey) -> bool) {
        let lock_key = |key: &EV_KEY| match &self.transformer {
            Some(t) => t.lock_key(key),
            None => match key {
                EV_KEY::KEY_CAPSLOCK => Some(LockKey::Caps),
                EV_KEY::KEY_NUMLOCK => Some(LockKey::Num),
                _ => None,
            },
        };
        for ev in events {
            match ev.event_code {
                EventCode::EV_LED(light) => {
                    if let Some(lock_key) = LockKey::from_light(light) {
                        crate::lock_keys::light_changed(lock_key, ev.value != 0);
                    }
                }
                EventCode::EV_KEY(key) if !grabbed => {
                    if let Some(lock_key) = lock_key(&key).filter(|l| !has_light(*l)) {
                        crate::lock_keys::key(lock_key, ev.value);
                    }
                }
                _ => {}
            }
        }
    }

    fn track(&self, events: &[EvdevInputEvent]) {
        let mut pressed = lock(&self.pressed);
        let mut abs = lock(&self.abs);
        for ev in events {
            match ev.event_code {
                EventCode::EV_KEY(key) => {
                    if ev.value == 0 {
                        pressed.remove(&(key as u16));
                    } else {
                        pressed.insert(key as u16);
                    }
                }
                EventCode::EV_ABS(axis) => {
                    abs.insert(axis as u16, ev.value);
                }
                _ => {}
            }
        }
    }
}

/// Tells a device task to stop. The token is held until the device is closed, so `map2.testing.settle()` waits for
/// the releases of a device that is closed in a callback.
type StopSender = tokio::sync::watch::Sender<Option<crate::testing::Token>>;
type StopReceiver = tokio::sync::watch::Receiver<Option<crate::testing::Token>>;

fn send_stop(stop: &StopSender) {
    // Stored in any case: `send()` asks first whether there is a receiver, and the task could end in between. This way
    // it either ended before the question below, or gives the token back when it ends.
    stop.send_replace(Some(crate::testing::Token::new()));
    if stop.receiver_count() == 0 {
        stop.send_replace(None);
    }
}

/// The task has ended: gives back the token. The receiver goes first, see [`send_stop`]. The tests stop the device
/// `between` the steps.
fn end_stop(stop: &StopSender, stopped: StopReceiver, between: impl FnOnce()) {
    drop(stopped);
    between();
    stop.send_replace(None);
}

#[derive(Clone, Copy)]
struct Holds {
    /// how many [`EventHold`]s there are
    now: usize,
    /// counts all that there were: each gets the full `on_connect_timeout`
    started: u64,
}

/// Holds the events of a device back until it is dropped (or `on_connect_timeout` passes). There can be several, for
/// `on_connect` callbacks that run at the same time.
pub struct EventHold(Arc<tokio::sync::watch::Sender<Holds>>);

impl EventHold {
    fn new(holds: &Arc<tokio::sync::watch::Sender<Holds>>) -> Self {
        holds.send_modify(|h| *h = Holds { now: h.now + 1, started: h.started + 1 });
        Self(holds.clone())
    }
}

impl Drop for EventHold {
    fn drop(&mut self) {
        self.0.send_modify(|h| h.now -= 1);
    }
}

/// Handle to a running device task. Dropping it stops the device (with synthetic releases).
pub struct DeviceTask {
    stop: StopSender,
    holds: Arc<tokio::sync::watch::Sender<Holds>>,
}

impl DeviceTask {
    /// Holds back the events that come from now on.
    pub fn hold_events(&self) -> EventHold {
        EventHold::new(&self.holds)
    }

    /// Stops reading: held keys are released downstream, the device is ungrabbed and closed.
    pub fn stop(&self) {
        send_stop(&self.stop);
    }
}

impl Drop for DeviceTask {
    fn drop(&mut self) {
        self.stop();
    }
}

enum Step {
    Stop,
    HoldsChanged,
    HoldTimeout,
    IdleDeadline,
    Ctl(Option<DevCtl>),
    Read(io::Result<Vec<EvdevInputEvent>>),
}

/// Spawns the read task for an opened device; its events are held back until the [`EventHold`] is
/// dropped. `on_end` runs after the synthetic releases have been sent, downstream nodes were told
/// the source is gone, and the device was ungrabbed and closed.
pub fn spawn_device_task(
    mut dev: Box<dyn InputDevice>,
    shared: Arc<DeviceShared>,
    mut grabbed: bool,
    mode: GrabMode,
    timeouts: DeviceTimeouts,
    on_end: Box<dyn FnOnce(EndReason) + Send>,
) -> (DeviceTask, EventHold) {
    let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(None);
    let (holds_tx, mut holds_rx) = tokio::sync::watch::channel(Holds { now: 1, started: 1 });
    let holds_tx = Arc::new(holds_tx);
    let (ctl_tx, mut ctl_rx) = tokio::sync::mpsc::unbounded_channel::<DevCtl>();
    *lock(&shared.ctl) = Some(ctl_tx);
    *lock(&shared.stopper) = Some(stop_tx.clone());
    shared.grabbed.store(grabbed, Ordering::SeqCst);
    *lock(&shared.pressed) = dev.pressed_keys().into_iter().collect();
    *lock(&shared.abs) = dev.abs_values().into_iter().collect();
    for lock_key in LockKey::ALL {
        if let Some(on) = dev.lock_light(lock_key) {
            crate::lock_keys::light_at_open(lock_key, on);
        }
    }

    crate::python::get_runtime().spawn(async move {
        let info = shared.info.clone();
        let mut tracker = KeyTracker::default();

        // events are held back (the kernel buffers them) while on_connect runs; control requests
        // (grab, ungrab, inject) are served meanwhile, so on_connect can call them
        let mut held = true;
        let mut holds_started = 1;
        let hold_timeout = tokio::time::sleep(timeouts.on_connect);
        tokio::pin!(hold_timeout);
        // what was read just before the task noticed that it has to hold events back
        let mut read_early: Option<io::Result<Vec<EvdevInputEvent>>> = None;
        let mut queued_inject: Vec<(Vec<EvdevInputEvent>, crate::hops::Hop, crate::testing::Token)> = Vec::new();

        let mut waiting_idle = mode == GrabMode::WhenIdle && !grabbed;
        let mut idle_deadline = tokio::time::Instant::now() + timeouts.grab;
        // a grab requested at runtime (from read-only) keeps forwarding until it grabs, so releases of
        // keys already forwarded still reach the graph; the initial wait doesn't forward (the desktop
        // owns keys held when the device was opened)
        let mut forward_while_waiting = false;

        let reason = {
            loop {
                let step = tokio::select! {
                    biased;
                    _ = stop_rx.wait_for(|s| s.is_some()) => Step::Stop,
                    Ok(()) = holds_rx.changed() => Step::HoldsChanged,
                    _ = &mut hold_timeout, if held => Step::HoldTimeout,
                    msg = ctl_rx.recv() => Step::Ctl(msg),
                    _ = tokio::time::sleep_until(idle_deadline), if waiting_idle && !held => Step::IdleDeadline,
                    res = async {
                        match read_early.take() {
                            Some(res) => res,
                            None => dev.read().await,
                        }
                    }, if !held => Step::Read(res),
                };
                if matches!(step, Step::Stop) {
                    break EndReason::Stopped;
                }
                // for every step: a hold can start after the select looked for one
                let holds = *holds_rx.borrow_and_update();
                let mut timed_out = matches!(step, Step::HoldTimeout);
                if holds.started != holds_started {
                    holds_started = holds.started;
                    held = true;
                    timed_out = false;
                    hold_timeout.as_mut().reset(tokio::time::Instant::now() + timeouts.on_connect);
                }
                if held && (holds.now == 0 || timed_out) {
                    if holds.now > 0 {
                        crate::logging::warn(format!(
                            "on_connect for '{}' is taking longer than {} (on_connect_timeout), delivering \
                             events anyway",
                            info.path.display(),
                            crate::conversions::fmt_ms(timeouts.on_connect)
                        ));
                    }
                    held = false;
                    idle_deadline = tokio::time::Instant::now() + timeouts.grab;
                    for (events, hop, _token) in std::mem::take(&mut queued_inject) {
                        shared.forward(&mut tracker, events, Some("Device.send()"), hop);
                    }
                }
                match step {
                    Step::HoldsChanged | Step::HoldTimeout => {}
                    Step::Ctl(Some(DevCtl::Inject(events, hop, token))) if held => {
                        queued_inject.push((events, hop, token))
                    }
                    Step::Read(res) if held => read_early = Some(res),
                    Step::IdleDeadline if held => {}
                    Step::Stop => unreachable!("handled above"),
                    Step::Ctl(None) => break EndReason::Stopped,
                    Step::Ctl(Some(DevCtl::Grab { immediately, reply })) => {
                        if grabbed {
                            reply.send(&info, Ok(()));
                            continue;
                        }
                        if !immediately && !dev.pressed_keys().is_empty() {
                            if !waiting_idle {
                                waiting_idle = true;
                                forward_while_waiting = true;
                                idle_deadline = tokio::time::Instant::now() + timeouts.grab;
                            }
                            reply.send(&info, Ok(()));
                            continue;
                        }
                        let res = dev.grab();
                        if res.is_ok() {
                            grabbed = true;
                            waiting_idle = false;
                            shared.grabbed.store(true, Ordering::SeqCst);
                        }
                        reply.send(&info, res);
                    }
                    Step::Ctl(Some(DevCtl::Ungrab { release, reply })) => {
                        if release {
                            shared.emit_batch(tracker.release_all(), "ungrab(release=True): releasing held keys");
                        }
                        let res = if grabbed { dev.ungrab() } else { Ok(()) };
                        if res.is_ok() {
                            grabbed = false;
                            waiting_idle = false;
                            shared.grabbed.store(false, Ordering::SeqCst);
                        }
                        reply.send(&info, res);
                    }
                    Step::Ctl(Some(DevCtl::Inject(events, hop, _token))) => {
                        shared.forward(&mut tracker, events, Some("Device.send()"), hop)
                    }
                    Step::IdleDeadline => {
                        let held: Vec<_> = dev.pressed_keys().into_iter().map(crate::device::py::key_name).collect();
                        crate::logging::warn(format!(
                            "keys {held:?} still held on '{}' after {} (grab_timeout), grabbing anyway",
                            info.path.display(),
                            crate::conversions::fmt_ms(timeouts.grab)
                        ));
                        if let Err(err) = dev.grab() {
                            break EndReason::GrabFailed(grab_error(&info, err));
                        }
                        grabbed = true;
                        waiting_idle = false;
                        shared.grabbed.store(true, Ordering::SeqCst);
                    }
                    Step::Read(Ok(events)) => {
                        shared.track(&events);
                        shared.follow_lock_keys(&events, grabbed, |lock_key| dev.lock_light(lock_key).is_some());
                        if waiting_idle {
                            if forward_while_waiting {
                                shared.forward(&mut tracker, events, Some("grab requested, waiting for held keys to be released"), 0);
                            } else if shared.traced() && !events.iter().all(crate::trace::is_noise) {
                                shared.trace(
                                    &events,
                                    &["not forwarded: waiting for the keys held when the device was opened to be released before grabbing".to_string()],
                                );
                            }
                            // not grabbed yet: the desktop gets these events too
                            if dev.pressed_keys().is_empty() {
                                if let Err(err) = dev.grab() {
                                    break EndReason::GrabFailed(grab_error(&info, err));
                                }
                                grabbed = true;
                                waiting_idle = false;
                                shared.grabbed.store(true, Ordering::SeqCst);
                            }
                            continue;
                        }
                        shared.forward(&mut tracker, events, None, 0);
                    }
                    Step::Read(Err(err)) if err.raw_os_error() == Some(libc::ENODEV) => break EndReason::Gone,
                    Step::Read(Err(err)) => break EndReason::Error(err),
                }
            }
        };

        crate::testing::pause(crate::testing::Moment::Closing); // [T] testing hook
        shared.emit_source_closing();
        *lock(&shared.ctl) = None;
        // the kernel's own releases are unreadable after ENODEV: release what we forwarded
        shared.emit_batch(tracker.release_all(), "device closed: releasing held keys");
        shared.emit_source_gone();
        if grabbed {
            let _ = dev.ungrab();
        }
        drop(dev);
        shared.grabbed.store(false, Ordering::SeqCst);
        shared.connected.store(false, Ordering::SeqCst);
        lock(&shared.pressed).clear();
        crate::device::sources::release(shared.source);
        on_end(reason);
        if let Some(stop) = lock(&shared.stopper).as_ref() {
            end_stop(stop, stop_rx, || ());
        }
    });

    (DeviceTask { stop: stop_tx, holds: holds_tx.clone() }, EventHold(holds_tx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use evdev_rs::enums::EV_KEY;

    fn key(k: EV_KEY, value: i32) -> EvdevInputEvent {
        EvdevInputEvent::new(&TimeVal::new(0, 0), &EventCode::EV_KEY(k), value)
    }

    /// A device can be unplugged at the moment its Reader closes it.
    #[test]
    fn a_stop_while_the_task_ends_leaves_no_token() {
        let channel = || -> (StopSender, StopReceiver) { tokio::sync::watch::channel(None) };
        let (stop, stopped) = channel();
        send_stop(&stop);
        assert!(stop.borrow().is_some(), "settle() waits until the task has ended");
        end_stop(&stop, stopped, || ());
        assert!(stop.borrow().is_none(), "stopped before the end");

        let (stop, stopped) = channel();
        end_stop(&stop, stopped, || send_stop(&stop));
        assert!(stop.borrow().is_none(), "stopped in the middle of it");

        send_stop(&stop);
        assert!(stop.borrow().is_none(), "stopped after the end");
    }

    #[test]
    fn tracker_drops_unmatched_releases_and_repeats() {
        let mut t = KeyTracker::default();
        assert!(!t.filter(&key(EV_KEY::KEY_ENTER, 2)), "repeat of a key held before the grab");
        assert!(!t.filter(&key(EV_KEY::KEY_ENTER, 0)), "release of a key held before the grab");
        assert!(t.filter(&key(EV_KEY::KEY_A, 1)));
        assert!(t.filter(&key(EV_KEY::KEY_A, 2)));
        assert!(t.filter(&key(EV_KEY::KEY_A, 0)));
        assert!(!t.filter(&key(EV_KEY::KEY_A, 0)), "double release");
    }

    #[test]
    fn tracker_release_all() {
        let mut t = KeyTracker::default();
        assert!(t.release_all().is_empty(), "nothing held: no events, not even SYN");
        t.filter(&key(EV_KEY::KEY_LEFTCTRL, 1));
        t.filter(&key(EV_KEY::KEY_A, 1));
        t.filter(&key(EV_KEY::KEY_B, 1));
        t.filter(&key(EV_KEY::KEY_B, 0));
        let out = t.release_all();
        let codes: Vec<_> = out.iter().map(|e| (e.event_code, e.value)).collect();
        assert_eq!(
            codes,
            vec![
                (EventCode::EV_KEY(EV_KEY::KEY_LEFTCTRL), 0),
                (EventCode::EV_KEY(EV_KEY::KEY_A), 0),
                (EventCode::EV_SYN(EV_SYN::SYN_REPORT), 0),
            ]
        );
        assert!(t.release_all().is_empty());
    }

    // ---- device task with a fake backend ----
    use crate::device::backend::{HotplugSink, WatchHandle};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Clone, Default)]
    struct FakeState {
        pressed: Arc<Mutex<Vec<u16>>>,
        grabbed: Arc<AtomicBool>,
        ungrabbed: Arc<AtomicBool>,
        /// called by the next read() that finds events, before it returns them
        on_read: Arc<Mutex<Option<OnRead>>>,
    }

    type OnRead = Box<dyn FnOnce() + Send>;

    struct FakeDevice {
        state: FakeState,
        rx: tokio::sync::mpsc::UnboundedReceiver<Vec<EvdevInputEvent>>,
    }

    impl InputDevice for FakeDevice {
        fn pressed_keys(&self) -> Vec<u16> {
            self.state.pressed.lock().unwrap().clone()
        }
        fn grab(&mut self) -> io::Result<()> {
            self.state.grabbed.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn ungrab(&mut self) -> io::Result<()> {
            self.state.ungrabbed.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn read(&mut self) -> futures::future::BoxFuture<'_, io::Result<Vec<EvdevInputEvent>>> {
            Box::pin(async move {
                let events = self.rx.recv().await;
                if let Some(f) = self.state.on_read.lock().unwrap().take() {
                    f();
                }
                match events {
                    Some(evs) => Ok(evs),
                    None => Err(io::Error::from_raw_os_error(libc::ENODEV)),
                }
            })
        }
    }

    struct FakeBackend {
        dev: Mutex<Option<FakeDevice>>,
    }

    impl InputBackend for FakeBackend {
        fn watch(&self, _sink: HotplugSink) -> anyhow::Result<WatchHandle> {
            Ok(WatchHandle::new(()))
        }
        fn list(&self) -> anyhow::Result<Vec<DeviceInfo>> {
            Ok(vec![info()])
        }
        fn open(&self, _info: &DeviceInfo) -> io::Result<Box<dyn InputDevice>> {
            self.dev
                .lock()
                .unwrap()
                .take()
                .map(|d| Box::new(d) as Box<dyn InputDevice>)
                .ok_or_else(|| io::Error::from_raw_os_error(libc::EBUSY))
        }
    }

    fn info() -> DeviceInfo {
        DeviceInfo::from_properties("/dev/input/event9".into(), "/sys/fake/event9".into(), Default::default())
    }

    struct Recorder {
        id: uuid::Uuid,
        out: Arc<Mutex<Vec<(EventCode, i32)>>>,
    }

    impl crate::node::LinkDst for Recorder {
        fn id(&self) -> &uuid::Uuid {
            &self.id
        }
        fn link_from(&self, _node: Arc<dyn crate::node::LinkSrc>) -> anyhow::Result<()> {
            Ok(())
        }
        fn unlink_from(&self, _id: &uuid::Uuid) -> anyhow::Result<bool> {
            Ok(false)
        }
        fn send(&self, ev: crate::event::InputEvent) -> anyhow::Result<()> {
            let crate::event::InputEvent::Raw(ev) = ev;
            self.out.lock().unwrap().push((ev.event_code, ev.value));
            Ok(())
        }
        fn py_object(&self) -> Arc<PyObject> {
            unreachable!("not used in tests")
        }
        fn clear_prev(&self) -> Vec<Arc<dyn crate::node::LinkSrc>> {
            vec![]
        }
        fn prev(&self) -> Vec<Arc<dyn crate::node::LinkSrc>> {
            vec![]
        }
    }

    struct Harness {
        state: FakeState,
        tx: Option<tokio::sync::mpsc::UnboundedSender<Vec<EvdevInputEvent>>>,
        out: Arc<Mutex<Vec<(EventCode, i32)>>>,
        end_rx: std::sync::mpsc::Receiver<String>,
        task: Option<DeviceTask>,
        shared: Arc<DeviceShared>,
    }

    fn start(mode: GrabMode, pressed: Vec<u16>) -> Harness {
        let state = FakeState::default();
        *state.pressed.lock().unwrap() = pressed;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let backend = FakeBackend { dev: Mutex::new(Some(FakeDevice { state: state.clone(), rx })) };
        let (dev, grabbed) = open_device(&backend, &info(), mode, true).unwrap();
        let out = Arc::new(Mutex::new(vec![]));
        let group: Arc<ArcSwap<Next>> = Arc::new(ArcSwap::from_pointee(Default::default()));
        let rec: Arc<dyn crate::node::LinkDst> = Arc::new(Recorder { id: uuid::Uuid::new_v4(), out: out.clone() });
        group.rcu(|m| {
            let mut m = (**m).clone();
            m.insert(*rec.id(), rec.clone());
            m
        });
        // linking the same node to the device too must not duplicate events
        shared_link(&group, &rec);
        let shared = DeviceShared::new(info(), Some((uuid::Uuid::new_v4(), group.clone())), None, None);
        shared.next.rcu(|m| {
            let mut m = (**m).clone();
            m.insert(*rec.id(), rec.clone());
            m
        });
        let (end_tx, end_rx) = std::sync::mpsc::channel();
        let (task, hold) = spawn_device_task(
            dev,
            shared.clone(),
            grabbed,
            mode,
            DeviceTimeouts::default(),
            Box::new(move |r| {
                let _ = end_tx.send(format!("{r:?}"));
            }),
        );
        drop(hold);
        Harness { state, tx: Some(tx), out, end_rx, task: Some(task), shared }
    }

    fn shared_link(_group: &Arc<ArcSwap<Next>>, _rec: &Arc<dyn crate::node::LinkDst>) {}

    /// Only a test that hangs waits this long.
    const LIMIT: Duration = Duration::from_secs(60);

    fn wait_for(cond: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + LIMIT;
        while !cond() {
            assert!(std::time::Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    const SYN: EventCode = EventCode::EV_SYN(EV_SYN::SYN_REPORT);
    const A: EventCode = EventCode::EV_KEY(EV_KEY::KEY_A);
    const ENTER: EventCode = EventCode::EV_KEY(EV_KEY::KEY_ENTER);

    #[test]
    fn unplug_releases_forwarded_keys() {
        let mut h = start(GrabMode::Immediate, vec![]);
        assert!(h.state.grabbed.load(Ordering::SeqCst));
        h.tx.as_ref()
            .unwrap()
            .send(vec![key(EV_KEY::KEY_A, 1), EvdevInputEvent::new(&TimeVal::new(0, 0), &SYN, 0)])
            .unwrap();
        wait_for(|| h.out.lock().unwrap().len() == 2);
        h.tx = None; // device gone: read() returns ENODEV
        let reason = h.end_rx.recv_timeout(LIMIT).unwrap();
        assert_eq!(reason, "Gone");
        assert_eq!(*h.out.lock().unwrap(), vec![(A, 1), (SYN, 0), (A, 0), (SYN, 0)]);
        assert!(h.state.ungrabbed.load(Ordering::SeqCst));
    }

    #[test]
    fn stop_releases_forwarded_keys() {
        let mut h = start(GrabMode::ReadOnly, vec![]);
        assert!(!h.state.grabbed.load(Ordering::SeqCst), "read-only never grabs");
        h.tx.as_ref().unwrap().send(vec![key(EV_KEY::KEY_A, 1)]).unwrap();
        wait_for(|| h.out.lock().unwrap().len() == 1);
        drop(h.task.take());
        assert_eq!(h.end_rx.recv_timeout(LIMIT).unwrap(), "Stopped");
        assert_eq!(*h.out.lock().unwrap(), vec![(A, 1), (A, 0), (SYN, 0)]);
        assert!(!h.state.ungrabbed.load(Ordering::SeqCst), "nothing to ungrab");
        assert!(!h.shared.connected.load(Ordering::SeqCst));
    }

    #[test]
    fn a_hold_that_starts_while_the_device_is_read_counts() {
        let h = start(GrabMode::Immediate, vec![]);
        let (hold_tx, hold_rx) = std::sync::mpsc::channel();
        let holds = h.task.as_ref().unwrap().holds.clone();
        // runs in the task, after it looked for holds
        *h.state.on_read.lock().unwrap() = Some(Box::new(move || hold_tx.send(EventHold::new(&holds)).unwrap()));
        h.tx.as_ref().unwrap().send(vec![key(EV_KEY::KEY_A, 1)]).unwrap();
        let hold = hold_rx.recv_timeout(LIMIT).unwrap();
        // the task serves this after the event that it has read
        h.shared.ungrab(None, false).unwrap();
        assert_eq!(*h.out.lock().unwrap(), vec![]);
        drop(hold);
        wait_for(|| h.out.lock().unwrap().len() == 1);
        assert_eq!(*h.out.lock().unwrap(), vec![(A, 1)]);
    }

    #[test]
    fn ungrab_with_release_and_pressed_state() {
        let h = start(GrabMode::Immediate, vec![]);
        h.tx.as_ref().unwrap().send(vec![key(EV_KEY::KEY_A, 1)]).unwrap();
        wait_for(|| h.out.lock().unwrap().len() == 1);
        assert_eq!(h.shared.pressed_keys(), vec![EV_KEY::KEY_A as u16]);
        assert!(h.shared.grabbed.load(Ordering::SeqCst));
        h.shared.ungrab(None, true).unwrap();
        assert!(!h.shared.grabbed.load(Ordering::SeqCst));
        assert_eq!(*h.out.lock().unwrap(), vec![(A, 1), (A, 0), (SYN, 0)]);
        // still forwarding after ungrab (read-only)
        h.tx.as_ref().unwrap().send(vec![key(EV_KEY::KEY_A, 1)]).unwrap();
        wait_for(|| h.out.lock().unwrap().len() == 4);
        h.shared.grab(None, true).unwrap();
        assert!(h.state.grabbed.load(Ordering::SeqCst));
    }

    #[test]
    fn runtime_grab_waits_for_idle_and_keeps_forwarding() {
        let h = start(GrabMode::ReadOnly, vec![]);
        *h.state.pressed.lock().unwrap() = vec![EV_KEY::KEY_A as u16];
        h.tx.as_ref().unwrap().send(vec![key(EV_KEY::KEY_A, 1)]).unwrap();
        wait_for(|| h.out.lock().unwrap().len() == 1);
        h.shared.grab(None, false).unwrap();
        assert!(!h.state.grabbed.load(Ordering::SeqCst), "a is held: not grabbed yet");
        // the release is still forwarded, then the device is grabbed
        h.state.pressed.lock().unwrap().clear();
        h.tx.as_ref().unwrap().send(vec![key(EV_KEY::KEY_A, 0)]).unwrap();
        wait_for(|| h.state.grabbed.load(Ordering::SeqCst));
        assert_eq!(*h.out.lock().unwrap(), vec![(A, 1), (A, 0)]);
        assert!(h.shared.grabbed.load(Ordering::SeqCst));
    }

    #[test]
    fn when_idle_waits_for_release_before_grabbing() {
        let h = start(GrabMode::WhenIdle, vec![EV_KEY::KEY_ENTER as u16]);
        assert!(!h.state.grabbed.load(Ordering::SeqCst), "enter is held: not grabbed yet");
        // enter released: the desktop sees it (not grabbed), map2 does not forward it
        h.state.pressed.lock().unwrap().clear();
        h.tx.as_ref().unwrap().send(vec![key(EV_KEY::KEY_ENTER, 0)]).unwrap();
        wait_for(|| h.state.grabbed.load(Ordering::SeqCst));
        h.tx.as_ref().unwrap().send(vec![key(EV_KEY::KEY_A, 1)]).unwrap();
        wait_for(|| !h.out.lock().unwrap().is_empty());
        assert_eq!(*h.out.lock().unwrap(), vec![(A, 1)]);
        assert!(!h.out.lock().unwrap().iter().any(|(c, _)| *c == ENTER));
    }

    #[test]
    fn when_idle_grabs_immediately_if_nothing_held() {
        let h = start(GrabMode::WhenIdle, vec![]);
        assert!(h.state.grabbed.load(Ordering::SeqCst));
    }

    #[test]
    fn open_error_keeps_errno() {
        let backend = FakeBackend { dev: Mutex::new(None) };
        let err = open_device(&backend, &info(), GrabMode::Immediate, true).err().unwrap();
        assert_eq!(err.source.raw_os_error(), Some(libc::EBUSY));
        assert!(err.to_string().contains("/dev/input/event9"), "{err}");
        assert!(err.to_string().contains("grabbed"), "{err}");
    }
}
