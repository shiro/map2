//! `map2.Reader`: reads events from every input device matching its filters, including devices
//! plugged in later.
//!
//! Threading model:
//! - one control thread per Reader handles hotplug, matching and the Python hotplug callbacks,
//!   in order, with no Rust lock held while Python runs or while it takes the GIL;
//! - Reader methods called from callbacks never wait for the control thread or a device task
//!   (see [`crate::user_code`]): `close()`, `grab()` and `ungrab()` queue their work and return;
//! - one tokio task per device reads events (see `device::reading`);
//! - the per-event path takes no mutex (`next` is an `ArcSwap`).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use pyo3::types::{PyWeakrefMethods, PyWeakrefReference};

use super::*;
use crate::conversions::{check_kwargs, extract_with_error, ms_kwarg};
use crate::device::backend::{self, DeviceInfo, HotplugEvent, InputBackend};
use crate::device::matcher::{self, DeviceFilter};
use crate::device::py::DevicePy;
use crate::device::reading::{self, DeviceShared, DeviceTask, DeviceTimeouts, EndReason, GrabMode};
use crate::event::InputEvent;
use crate::node_util::lock;
use crate::python::*;
use crate::xkb::XKBTransformer;
use crate::xkb_transformer_registry::{TransformerParams, XKB_TRANSFORMER_REGISTRY};
use crate::*;

static ID_COUNTER: AtomicU32 = AtomicU32::new(0);
static CONN_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Open Readers with filters are roots: kept alive (and grabbing) until `close()` or shutdown,
/// even if the script drops its reference.
static OPEN_READERS: Mutex<Vec<(Arc<ReaderInner>, Py<PyAny>)>> = Mutex::new(Vec::new());

/// Every Reader (also those without filters), so shutdown can close them all.
static ALL_READERS: Mutex<Vec<std::sync::Weak<ReaderInner>>> = Mutex::new(Vec::new());

type Next = HashMap<Uuid, Arc<dyn LinkDst>>;

struct DeviceEntry {
    conn: u64,
    shared: Arc<DeviceShared>,
    task: DeviceTask,
    py: Py<DevicePy>,
    /// the Reader's `on_connect` was called for it
    announced: Arc<AtomicBool>,
}

enum Ctl {
    Hotplug(HotplugEvent, crate::testing::Token),
    InitialScanDone(std_mpsc::Sender<ScanResult>, crate::testing::Token),
    Ended {
        sys_path: PathBuf,
        conn: u64,
        reason: EndReason,
        _token: crate::testing::Token,
    },
    /// With `unlink`, the reader's links are removed once the synthetic releases went out.
    Close {
        ack: std_mpsc::Sender<()>,
        unlink: bool,
        token: crate::testing::Token,
    },
}

/// Outcome of opening the devices present when the Reader was created.
#[derive(Default)]
struct ScanResult {
    opened: usize,
    errors: Vec<reading::DeviceOpenError>,
}

impl ScanResult {
    /// Logs what the constructor doesn't raise.
    fn report(self, name: &str) {
        if self.opened == 0 && self.errors.is_empty() {
            // the most common setup mistake (wrong path or name) would otherwise look like a script that
            // does nothing; still valid for devices that are plugged in later
            crate::logging::warn(format!(
                "Reader '{name}': no input device matches the filter yet; waiting for one to be plugged in (see \
                 map2.list_devices() for the devices and their names)"
            ));
        }
        for err in &self.errors {
            report_open_error(name, err);
        }
    }
}

fn report_open_error(name: &str, err: &reading::DeviceOpenError) {
    let retry = if err.is_gone() { "" } else { "; trying again until it works" };
    crate::logging::warn(format!("Reader '{name}': {err}{retry}"));
}

/// A device that matches but couldn't be opened or grabbed, e.g. while another program has grabbed it.
struct Retry {
    info: DeviceInfo,
    at: Instant,
    delay: Duration,
}

impl Retry {
    const FIRST_DELAY: Duration = Duration::from_millis(500);
    const MAX_DELAY: Duration = Duration::from_secs(8);

    fn new(info: DeviceInfo) -> Self {
        Retry { info, at: Instant::now() + Self::FIRST_DELAY, delay: Self::FIRST_DELAY }
    }

    fn again(self) -> Self {
        let delay = (self.delay * 2).min(Self::MAX_DELAY);
        Retry { info: self.info, at: Instant::now() + delay, delay }
    }
}

pub(crate) struct ReaderInner {
    /// Link id (`Reader.id`).
    id: Uuid,
    name: String,
    /// keyboard layout for `send()`, here and on the devices
    transformer: Arc<XKBTransformer>,
    /// Grab mode for devices opened from now on (`grab()`/`ungrab()` change it).
    mode: Mutex<GrabMode>,
    /// `grab_timeout=` / `on_connect_timeout=`, for every device the reader opens.
    timeouts: DeviceTimeouts,
    next: Arc<ArcSwap<Next>>,
    devices: Mutex<BTreeMap<PathBuf, DeviceEntry>>,
    on_connect: Mutex<Option<Arc<PyObject>>>,
    on_disconnect: Mutex<Option<Arc<PyObject>>>,
    /// Serialises "device added + handler read" against "handler set + devices snapshot", so
    /// replaying on_connect for present devices never calls it twice or misses one.
    connect_lock: Mutex<()>,
    ctl: Mutex<Option<std_mpsc::Sender<Ctl>>>,
    closed: AtomicBool,
    /// no control thread is running (any more): every device is closed
    finished: AtomicBool,
    py_weak: std::sync::OnceLock<Py<PyWeakrefReference>>,
}

/// Marks a Reader as finished when its control thread ends, also if that panics.
struct Finish(Arc<ReaderInner>);

impl Drop for Finish {
    fn drop(&mut self) {
        self.0.finished.store(true, Ordering::SeqCst);
    }
}

/// Calls a hotplug callback with a Device; returns whether it returned `False` (errors are reported). The return
/// value is dropped inside the user-code scope: its `__del__` is user code too.
fn call_handler(py: Python, handler: &Arc<PyObject>, device: &Py<DevicePy>, context: &str) -> bool {
    let _scope = crate::user_code::enter(|| context.to_string());
    match handler.call1(py, (device.clone_ref(py),)) {
        Ok(ret) => {
            let ret = ret.bind(py);
            ret.is_instance_of::<pyo3::types::PyBool>() && !ret.is_truthy().unwrap_or(true)
        }
        Err(err) => {
            crate::error::report_callback_error(py, err, context);
            false
        }
    }
}

impl ReaderInner {
    /// `Reader.send()`: the reader is the sender, as if it were one more device.
    fn send_all(&self, ev: InputEvent, hop: crate::hops::Hop) {
        self.next.load().send_all_from(ev, super::state::SourceId::UPSTREAM, Origin::Node(self.id), hop);
    }

    fn device_objects(&self, py: Python) -> Vec<Py<DevicePy>> {
        lock(&self.devices).values().map(|e| e.py.clone_ref(py)).collect()
    }

    fn device_shared(&self) -> Vec<Arc<DeviceShared>> {
        lock(&self.devices).values().map(|e| e.shared.clone()).collect()
    }

    /// Calls `f` for every open device, also after one failed; returns the first error.
    fn for_each_device(&self, f: impl Fn(&DeviceShared) -> PyResult<()>) -> PyResult<()> {
        let mut result = Ok(());
        for device in self.device_shared() {
            result = result.and(f(&device));
        }
        result
    }

    /// Stops all devices (synthetic releases, ungrab) and the control thread; with `unlink`, the
    /// control thread then removes the links. Returns a receiver that gets a message once that is done, or
    /// `None` if there is nothing to wait for. Waiting for it is up to the caller.
    fn close(self: &Arc<Self>, unlink: bool) -> Option<std_mpsc::Receiver<()>> {
        if self.closed.swap(true, Ordering::SeqCst) {
            return None;
        }
        let ctl = lock(&self.ctl).take()?;
        let (ack_tx, ack_rx) = std_mpsc::channel();
        ctl.send(Ctl::Close { ack: ack_tx, unlink, token: crate::testing::Token::new() }).ok()?;
        Some(ack_rx)
    }
}

/// Waits (bounded) until a stopped device task released its keys, ungrabbed and closed. Runs on the control
/// thread; the device task runs on the async runtime.
fn wait_ended(shared: &DeviceShared) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    crate::user_code::internal_wait_until(deadline, || !shared.connected.load(Ordering::SeqCst));
}

/// Opens (and grabs, see [`GrabMode`]) a device, adds it to the reader and calls `on_connect`.
fn open_and_connect(
    inner: &Arc<ReaderInner>,
    ctl_tx: &std_mpsc::Sender<Ctl>,
    backend: &dyn InputBackend,
    info: &DeviceInfo,
    wait_for_access: bool,
    rejected_conns: &mut std::collections::HashSet<u64>,
) -> Result<(), reading::DeviceOpenError> {
    let mode = *lock(&inner.mode);
    let (dev, grabbed) = reading::open_device(backend, info, mode, wait_for_access)?;
    let conn = CONN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let shared = DeviceShared::new(
        info.clone(),
        Some((inner.id, inner.next.clone())),
        Some(inner.name.clone()),
        Some(inner.transformer.clone()),
    );
    let ended_tx = ctl_tx.clone();
    let sys_path = info.sys_path.clone();
    let on_end = Box::new(move |reason| {
        let _ = ended_tx.send(Ctl::Ended { sys_path, conn, reason, _token: crate::testing::Token::new() });
    });
    // dropped at the end, when `on_connect` returned
    let (task, _hold) = reading::spawn_device_task(dev, shared.clone(), grabbed, mode, inner.timeouts, on_end);
    let py_device = match Python::with_gil(|py| DevicePy::new_py(py, shared.clone())) {
        Ok(d) => d,
        Err(err) => {
            Python::with_gil(|py| crate::error::report_callback_error(py, err, "Reader device"));
            return Ok(());
        }
    };

    // the GIL is never taken with a lock held: `on_connect()` takes `connect_lock` with the GIL
    let py_ref = Python::with_gil(|py| py_device.clone_ref(py));
    let announced = Arc::new(AtomicBool::new(false));
    let handler = {
        let _g = lock(&inner.connect_lock);
        lock(&inner.devices).insert(
            info.sys_path.clone(),
            DeviceEntry { conn, shared: shared.clone(), task, py: py_ref, announced: announced.clone() },
        );
        lock(&inner.on_connect).clone()
    };
    // `grab()`/`ungrab()` may have come while the device was opening. They set the mode first and then ask the devices
    // they find. The lock isn't held while asking (creating an error takes the GIL), so compare again afterwards: a
    // call in between must not be undone.
    let mut asked = mode;
    loop {
        let now = *lock(&inner.mode);
        if now == asked {
            break;
        }
        asked = now;
        // an error means that the device is gone again; a failed grab is reported in the background
        let _ = match now {
            GrabMode::ReadOnly => shared.ungrab(None, false),
            _ => shared.grab(None, now == GrabMode::Immediate),
        };
    }
    crate::testing::pause(crate::testing::Moment::Connecting); // [T] testing hook
    // returning False rejects
    let rejected = handler.is_some_and(|handler| {
        Python::with_gil(|py| {
            // asked with the GIL held: things may have changed while this thread waited for it
            if announced.load(Ordering::SeqCst) {
                // `on_connect()` set another callback, which replaced this one, and calls it for the device. That one
                // may still run, but `on_connect()` holds the events back itself.
                return false;
            }
            if inner.closed.load(Ordering::SeqCst) {
                // counts as rejected, so `on_disconnect` isn't called for it either
                return true;
            }
            announced.store(true, Ordering::SeqCst);
            call_handler(py, &handler, &py_device, &format!("Reader '{}' on_connect", inner.name))
        })
    });
    if rejected {
        let entry = lock(&inner.devices).remove(&info.sys_path);
        if let Some(entry) = entry {
            rejected_conns.insert(entry.conn);
            entry.task.stop();
            // finish while this message's in-flight token is held: the device is
            // ungrabbed and closed before anyone sees the hotplug as handled
            wait_ended(&entry.shared);
        }
    }
    Ok(())
}

fn control_loop(
    inner: Arc<ReaderInner>,
    rx: std_mpsc::Receiver<Ctl>,
    ctl_tx: std_mpsc::Sender<Ctl>,
    filter: DeviceFilter,
    backend: Arc<dyn InputBackend>,
    watch: backend::WatchHandle,
) {
    let mut watch = Some(watch);
    let mut close_ack: Option<(std_mpsc::Sender<()>, crate::testing::Token)> = None;
    let mut unlink_on_close = false;
    // devices present at construction: errors are raised from the constructor
    let mut scan: Option<ScanResult> = Some(ScanResult::default());
    let mut rejected_conns: std::collections::HashSet<u64> = Default::default();
    let mut retries: Vec<Retry> = vec![];

    loop {
        let msg = match retries.iter().map(|r| r.at).min() {
            Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => rx.recv().map_err(|_| std_mpsc::RecvTimeoutError::Disconnected),
        };
        let msg = match msg {
            Ok(msg) => msg,
            Err(std_mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std_mpsc::RecvTimeoutError::Timeout) => {
                if inner.closed.load(Ordering::SeqCst) {
                    retries.clear();
                    continue;
                }
                let (due, later) = retries.into_iter().partition(|r| r.at <= Instant::now());
                retries = later;
                for retry in due {
                    let _token = crate::testing::Token::new();
                    match open_and_connect(&inner, &ctl_tx, &*backend, &retry.info, false, &mut rejected_conns) {
                        Ok(()) => {
                            let path = retry.info.path.display();
                            crate::logging::info(format!("Reader '{}': opened '{path}' after all", inner.name));
                        }
                        Err(err) if err.is_gone() => {}
                        Err(_) => retries.push(retry.again()),
                    }
                }
                continue;
            }
        };
        'msg: {
            match msg {
                Ctl::Hotplug(HotplugEvent::Add(info), _token) => {
                    // closed: also for what is queued before the message to stop
                    if inner.closed.load(Ordering::SeqCst) || lock(&inner.devices).contains_key(&info.sys_path) {
                        break 'msg;
                    }
                    if !filter.is_match_for_reading(&info) {
                        break 'msg;
                    }
                    // udev can report a device twice (listed and as an event)
                    retries.retain(|r| r.info.sys_path != info.sys_path);
                    // The constructor waits for the initial scan. If the permissions didn't come for one device, they
                    // won't for the next: waiting for each would add up.
                    let wait_for_access = scan.as_ref().is_none_or(|s| !s.errors.iter().any(|e| e.is_access()));
                    match open_and_connect(&inner, &ctl_tx, &*backend, &info, wait_for_access, &mut rejected_conns) {
                        Ok(()) => {
                            if let Some(scan) = scan.as_mut() {
                                scan.opened += 1;
                            }
                        }
                        Err(err) => {
                            if !err.is_gone() {
                                retries.push(Retry::new(info));
                            }
                            match scan.as_mut() {
                                Some(scan) => scan.errors.push(err),
                                None => report_open_error(&inner.name, &err),
                            }
                        }
                    }
                }
                Ctl::Hotplug(HotplugEvent::Remove { sys_path }, _token) => {
                    retries.retain(|r| r.info.sys_path != sys_path);
                    let shared = lock(&inner.devices).get(&sys_path).map(|entry| {
                        entry.task.stop();
                        entry.shared.clone()
                    });
                    // the synthetic releases are sent while this message's token is held
                    if let Some(shared) = shared {
                        wait_ended(&shared);
                    }
                }
                Ctl::InitialScanDone(ack, _token) => {
                    // nobody waits for the result when the Reader was created in a callback, or any more when the
                    // constructor gave up waiting
                    if let Err(unsent) = ack.send(scan.take().unwrap_or_default())
                        && !inner.closed.load(Ordering::SeqCst)
                    {
                        unsent.0.report(&inner.name);
                    }
                }
                Ctl::Ended { sys_path, conn, reason, _token } => {
                    let removed = {
                        let mut devices = lock(&inner.devices);
                        match devices.get(&sys_path) {
                            Some(e) if e.conn == conn => devices.remove(&sys_path),
                            _ => None,
                        }
                    };
                    match &reason {
                        EndReason::Error(err) => crate::logging::warn(format!(
                            "Reader '{}': read error on '{}', device dropped: {err}",
                            inner.name,
                            sys_path.display()
                        )),
                        EndReason::GrabFailed(err) => report_open_error(&inner.name, err),
                        EndReason::Stopped | EndReason::Gone => {}
                    }
                    if rejected_conns.remove(&conn) {
                        break 'msg;
                    }
                    let Some(entry) = removed else { break 'msg };
                    if let EndReason::GrabFailed(err) = &reason
                        && !err.is_gone()
                    {
                        retries.push(Retry::new(entry.shared.info.clone()));
                    }
                    let handler = lock(&inner.on_disconnect).clone();
                    Python::with_gil(|py| {
                        crate::device::py::call_on_disconnect(py, &entry.py);
                        // closed before `on_connect()` came to it, which goes through the devices with the GIL held
                        let unknown = inner.closed.load(Ordering::SeqCst)
                            && !entry.announced.load(Ordering::SeqCst)
                            && lock(&inner.on_connect).is_some();
                        if let Some(handler) = handler.filter(|_| !unknown) {
                            call_handler(py, &handler, &entry.py, &format!("Reader '{}' on_disconnect", inner.name));
                        }
                    });
                    drop(entry);
                }
                Ctl::Close { ack, unlink, token } => {
                    crate::testing::pause(crate::testing::Moment::Closing); // [T] testing hook
                    unlink_on_close = unlink;
                    watch = None;
                    retries.clear();
                    for entry in lock(&inner.devices).values() {
                        entry.task.stop();
                    }
                    close_ack = Some((ack, token));
                }
            }
        }
        if close_ack.is_some() && lock(&inner.devices).is_empty() {
            break;
        }
    }
    drop(watch);
    if let Some((ack, _token)) = close_ack {
        if unlink_on_close {
            // the synthetic releases went out; links are no longer needed
            (Arc::new(ReaderLink { id: inner.id, inner: inner.clone() }) as Arc<dyn LinkSrc>).py_unlink_to_all();
        }
        let _ = ack.send(());
    }
}

/// Closes every open Reader (used by `map2` shutdown): their devices send synthetic releases
/// and are ungrabbed. Waits until `deadline`. Needs no GIL. Returns the Python objects of the
/// closed readers; drop them with the GIL held (or let pyo3 defer it).
pub fn close_all(deadline: std::time::Instant) -> Vec<Py<PyAny>> {
    // also Readers without filters: they have no devices, closing them makes `send()` raise
    let all: Vec<_> = {
        let mut all = lock(&ALL_READERS);
        all.retain(|w| w.strong_count() > 0);
        all.iter().filter_map(|w| w.upgrade()).collect()
    };
    for inner in &all {
        inner.close(false);
    }
    // shutdown machinery: runs on a shutdown thread, never on a reader's control thread. Also waits for Readers that
    // a callback closed before
    for inner in &all {
        crate::user_code::internal_wait_until(deadline, || inner.finished.load(Ordering::SeqCst));
    }
    // not one that was created in the meantime
    let mut open = lock(&OPEN_READERS);
    open.extract_if(.., |(inner, _)| inner.closed.load(Ordering::SeqCst)).map(|(_, obj)| obj).collect()
}

/// Emergency path: stop every reader without waiting.
pub fn emergency_close_all() {
    for (inner, _) in lock(&OPEN_READERS).iter() {
        inner.close(false);
    }
}

/// Reads input events from device nodes (`/dev/input/event*`)
#[pyclass(module = "map2", weakref)]
pub struct Reader {
    pub id: Uuid,
    pub link: Arc<ReaderLink>,
    inner: Arc<ReaderInner>,
}

const READER_KWARGS: &[&str] = &[
    "filter",
    "name",
    "grab",
    "grab_immediately",
    "grab_timeout",
    "on_connect_timeout",
    "model",
    "layout",
    "variant",
    "options",
];

#[pymethods]
impl Reader {
    #[new]
    #[pyo3(signature = (**kwargs))]
    pub fn new(py: Python, kwargs: Option<PyBound<PyDict>>) -> PyResult<Py<Self>> {
        let options: HashMap<String, Bound<PyAny>> = match kwargs {
            Some(py_dict) => py_dict.extract()?,
            None => HashMap::new(),
        };
        check_kwargs(&options, READER_KWARGS, "Reader")?;

        let filter = matcher::filter_from_kwargs(&options)?;
        let mode = GrabMode::from_kwargs(options.get("grab"), options.get("grab_immediately"), "Reader")?;
        let timeouts = DeviceTimeouts {
            grab: ms_kwarg(&options, "grab_timeout", "Reader", true, DeviceTimeouts::DEFAULT_GRAB)?,
            on_connect: ms_kwarg(&options, "on_connect_timeout", "Reader", true, DeviceTimeouts::DEFAULT_ON_CONNECT)?,
        };
        crate::shutdown::install_signal_handlers(py);

        let name = extract_with_error::<String>(&options, "name")?
            .unwrap_or_else(|| format!("Reader {}", node_util::next_id(&ID_COUNTER)));

        let kbd_model = extract_with_error::<String>(&options, "model")?;
        let kbd_layout = extract_with_error::<String>(&options, "layout")?;
        let kbd_variant = extract_with_error::<String>(&options, "variant")?;
        let kbd_options = extract_with_error::<String>(&options, "options")?;

        let transformer = XKB_TRANSFORMER_REGISTRY
            .get(&TransformerParams::new(kbd_model, kbd_layout, kbd_variant, kbd_options))
            .map_err(|err| PyValueError::new_err(format!("invalid keyboard layout: {err}")))?;

        let id = Uuid::new_v4();
        let inner = Arc::new(ReaderInner {
            id,
            name,
            transformer,
            mode: Mutex::new(mode),
            timeouts,
            next: Arc::new(ArcSwap::from_pointee(HashMap::new())),
            devices: Mutex::new(BTreeMap::new()),
            on_connect: Mutex::new(None),
            on_disconnect: Mutex::new(None),
            connect_lock: Mutex::new(()),
            ctl: Mutex::new(None),
            closed: AtomicBool::new(false),
            finished: AtomicBool::new(true),
            py_weak: std::sync::OnceLock::new(),
        });
        let link = Arc::new(ReaderLink { id, inner: inner.clone() });
        {
            let mut all = lock(&ALL_READERS);
            all.retain(|w| w.strong_count() > 0);
            all.push(Arc::downgrade(&inner));
        }

        let reader = Py::new(py, Self { id, link, inner: inner.clone() })?;
        let weak = PyWeakrefReference::new(reader.bind(py))?;
        let _ = inner.py_weak.set(weak.unbind());

        // [T] testing hook: no device access inside map2.testing.session() unless a fake input
        // backend is installed
        let skip_devices = crate::testing::memory_backend() && !backend::has_custom_input_backend();
        if let Some(filter) = filter.filter(|_| !skip_devices) {
            let backend = backend::input_backend();
            let (ctl_tx, ctl_rx) = std_mpsc::channel::<Ctl>();
            let sink_tx = Mutex::new(ctl_tx.clone());
            let sink: backend::HotplugSink = Arc::new(move |ev| {
                let _ = lock(&sink_tx).send(Ctl::Hotplug(ev, crate::testing::Token::new()));
            });
            let watch = {
                let backend = backend.clone();
                py.allow_threads(move || backend.watch(sink)).map_err(err_to_py)?
            };

            // devices present now are open (and grabbed, unless keys are held) when the
            // constructor returns; not in a callback, which never waits for map2 threads: there the
            // devices open in the background and errors are logged (the receiver is dropped)
            let (scan_tx, scan_rx) = std_mpsc::channel();
            let scan_rx = crate::user_code::may_wait().then_some(scan_rx);
            let _ = ctl_tx.send(Ctl::InitialScanDone(scan_tx, crate::testing::Token::new()));
            // in this order: whoever takes `ctl` to close the Reader has something to wait for
            inner.finished.store(false, Ordering::SeqCst);
            let finish = Finish(inner.clone());
            *lock(&inner.ctl) = Some(ctl_tx.clone());

            let thread_inner = inner.clone();
            crate::user_code::spawn_map2_thread("map2-reader", move || {
                let _finish = finish;
                control_loop(thread_inner, ctl_rx, ctl_tx, filter, backend, watch)
            })
            .map_err(|err| PyRuntimeError::new_err(format!("failed to start reader thread: {err}")))?;
            // a shutdown on another thread may have closed the Reader before there was something to close
            if inner.closed.load(Ordering::SeqCst)
                && let Some(ctl) = lock(&inner.ctl).take()
            {
                let _ = ctl.send(Ctl::Close {
                    ack: std_mpsc::channel().0,
                    unlink: false,
                    token: crate::testing::Token::new(),
                });
            }

            let scan = match scan_rx {
                Some(rx) => {
                    crate::user_code::wait_recv(py, rx, std::time::Duration::from_secs(10)).inspect_err(|_| {
                        // interrupted (Ctrl+C): don't leave the devices open
                        inner.close(false);
                    })?
                }
                None => None,
            };
            // without a result (in a callback, or not done in time) the control thread reports it once it's there
            if let Some(scan) = scan {
                if scan.opened == 0 && !scan.errors.is_empty() {
                    // nothing usable: raise the first error instead of silently waiting for hotplug
                    inner.close(false);
                    let mut err = scan.errors[0].to_py();
                    if scan.errors.len() > 1 {
                        let others: Vec<String> = scan.errors[1..].iter().map(|e| e.to_string()).collect();
                        err = crate::error::with_note(err, &format!("also failed: {}", others.join("; ")));
                    }
                    return Err(err);
                }
                // a shutdown on another thread closed it: nothing was opened
                if !inner.closed.load(Ordering::SeqCst) {
                    scan.report(&inner.name);
                }
            }
            // `close_all()` takes the closed ones out of the list again: it sees either this one or that it is closed
            let mut open = lock(&OPEN_READERS);
            if !inner.closed.load(Ordering::SeqCst) {
                open.push((inner, reader.clone_ref(py).into_any()));
            }
        }

        Ok(reader)
    }

    /// Sets the callback for devices that connect (and calls it right away for devices that are
    /// already connected). Device events are held back until it returns. Returning `False` rejects
    /// the device (already open or connecting later): it is closed and ungrabbed. `None` removes it.
    pub fn on_connect(&self, py: Python, handler: PyObject) -> PyResult<()> {
        if handler.bind(py).is_none() {
            let old = lock(&self.inner.on_connect).take();
            drop(old);
            return Ok(());
        }
        if !handler.bind(py).is_callable() {
            return Err(ApplicationError::NotCallable.into());
        }
        crate::node::callback::reject_async(handler.bind(py), "Reader.on_connect()")?;
        let handler = Arc::new(handler);
        let (present, old) = {
            let _g = lock(&self.inner.connect_lock);
            let old = lock(&self.inner.on_connect).replace(handler.clone());
            // from here on, each device's events wait for its call; for one that is connecting, a call of the old
            // callback may end in between
            let present: Vec<_> = lock(&self.inner.devices)
                .values()
                .map(|e| (e.py.clone_ref(py), e.announced.clone(), e.task.hold_events()))
                .collect();
            (present, old)
        };
        drop(old);
        for (device, announced, _hold) in present {
            // the callback for an earlier one may have closed the Reader
            if self.inner.closed.load(Ordering::SeqCst) {
                break;
            }
            announced.store(true, Ordering::SeqCst);
            let rejected = call_handler(py, &handler, &device, &format!("Reader '{}' on_connect", self.inner.name));
            if rejected {
                // same as for a device that connects later: stop reading, release held keys, ungrab, close
                let shared = device.borrow(py).shared().clone();
                let entry = {
                    let mut devices = lock(&self.inner.devices);
                    let key = devices.iter().find(|(_, e)| Arc::ptr_eq(&e.shared, &shared)).map(|(k, _)| k.clone());
                    key.and_then(|k| devices.remove(&k))
                };
                if let Some(entry) = entry {
                    entry.task.stop();
                    py.allow_threads(|| wait_ended(&entry.shared));
                }
            }
        }
        Ok(())
    }

    /// Sets the callback for devices that disconnect. Releases for keys held on the device have
    /// already been sent when it runs. `None` removes it.
    pub fn on_disconnect(&self, py: Python, handler: PyObject) -> PyResult<()> {
        let handler = if handler.bind(py).is_none() {
            None
        } else if handler.bind(py).is_callable() {
            crate::node::callback::reject_async(handler.bind(py), "Reader.on_disconnect()")?;
            Some(Arc::new(handler))
        } else {
            return Err(ApplicationError::NotCallable.into());
        };
        let old = std::mem::replace(&mut *lock(&self.inner.on_disconnect), handler);
        drop(old);
        Ok(())
    }

    /// Links the reader to `node`: events from all current and future devices go there.
    pub fn link_to(&self, target: &PyBound<PyAny>) -> PyResult<()> {
        (self.link.clone() as Arc<dyn LinkSrc>).py_link_to(target)
    }

    /// Removes the link to `node`; returns whether it existed.
    pub fn unlink_to(&self, target: &PyBound<PyAny>) -> PyResult<bool> {
        (self.link.clone() as Arc<dyn LinkSrc>).py_unlink_to(target)
    }

    /// Removes all links to downstream nodes.
    pub fn unlink_to_all(&self) {
        (self.link.clone() as Arc<dyn LinkSrc>).py_unlink_to_all();
    }

    /// Inserts `node` between this reader and its downstream nodes.
    pub fn insert_after(&self, target: &PyBound<PyAny>) -> PyResult<()> {
        (self.link.clone() as Arc<dyn LinkSrc>).py_insert_after(target)
    }

    /// Removes all links (same as `unlink_to_all()`).
    pub fn unlink_all(&self) {
        self.unlink_to_all();
    }

    /// The node name (`name=`).
    #[getter]
    pub fn name(&self) -> String {
        self.inner.name.clone()
    }

    /// The nodes this reader is linked to.
    #[getter]
    pub fn next(&self, py: Python) -> Vec<PyObject> {
        self.link.next().into_iter().map(|v| v.py_object().clone_ref(py).into_any()).collect()
    }

    /// Sends a key sequence as if a device produced it. Raises `map2.ParseError` for an invalid sequence
    /// and `map2.NodeClosed` after `close()`.
    pub fn send(&self, py: Python, val: String) -> PyResult<()> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(crate::error::node_closed(format!("Reader '{}'", self.inner.name)));
        }
        let actions = parse_key_sequence(val.as_str(), Some(&self.inner.transformer))
            .map_err(crate::node::callback::parse_anyhow_to_py)?
            .to_key_actions();

        if crate::trace::on(&self.inner.name) {
            let evs: Vec<EvdevInputEvent> = actions.iter().map(|a| a.to_input_ev()).collect();
            let input = crate::trace::render(&evs);
            crate::trace::emit(crate::trace::line("Reader", &self.inner.name, &input, None, &["send()".to_string()]));
        }
        let hop = crate::hops::start_hop(py);
        for action in actions {
            self.inner.send_all(InputEvent::Raw(action.to_input_ev()), hop);
        }
        Ok(())
    }

    /// The devices currently open by this reader (live `Device` objects).
    #[getter]
    pub fn devices(&self, py: Python) -> Vec<Py<DevicePy>> {
        self.inner.device_objects(py)
    }

    /// Keys currently held on any of the reader's devices (canonical names).
    #[getter]
    pub fn pressed_keys(&self, py: Python) -> PyResult<PyObject> {
        let mut keys: std::collections::BTreeSet<u16> = Default::default();
        for d in self.inner.device_shared() {
            keys.extend(d.pressed_keys());
        }
        crate::device::py::key_name_set(py, keys)
    }

    /// Whether `key` is held on any of the reader's devices. A modifier without a side (`"ctrl"`) matches either side.
    pub fn is_pressed(&self, key: &str) -> PyResult<bool> {
        let codes = crate::device::py::parse_key_codes(key)?;
        Ok(self.inner.device_shared().iter().any(|d| d.pressed_keys().iter().any(|k| codes.contains(k))))
    }

    /// Grabs every device (once no key is held on it, or right away with `immediately=True`);
    /// devices connecting later are grabbed the same way. In a callback it returns at once
    /// (errors are reported in the background).
    #[pyo3(signature = (*, immediately=false))]
    pub fn grab(&self, py: Python, immediately: bool) -> PyResult<()> {
        *lock(&self.inner.mode) = if immediately { GrabMode::Immediate } else { GrabMode::WhenIdle };
        self.inner.for_each_device(|d| d.grab(Some(py), immediately))
    }

    /// Ungrabs every device (with `release=True`, held keys are released first); devices
    /// connecting later are not grabbed. Events keep flowing (read-only). In a callback it
    /// returns at once.
    #[pyo3(signature = (release=true))]
    pub fn ungrab(&self, py: Python, release: bool) -> PyResult<()> {
        *lock(&self.inner.mode) = GrabMode::ReadOnly;
        self.inner.for_each_device(|d| d.ungrab(Some(py), release))
    }

    /// Whether `close()` was called (or map2 shut down).
    #[getter]
    pub fn closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }

    /// Stops reading: releases keys held on the devices, ungrabs and closes them, stops watching
    /// for new devices. Idempotent. In a callback it returns at once; the links are removed once
    /// the releases went out. Otherwise it waits at most `timeout` milliseconds for that; past it the
    /// reader finishes closing in the background.
    #[pyo3(signature = (timeout=1000.0))]
    pub fn close(&self, py: Python, timeout: f64) -> PyResult<()> {
        let wait = crate::conversions::duration_ms(timeout);
        let is_finished = || self.inner.finished.load(Ordering::SeqCst);
        let finished = match self.inner.close(true) {
            Some(ack) if crate::user_code::may_wait() => {
                crate::user_code::wait_recv(py, ack, wait).map(|r| r.is_some())
            }
            // closed before, e.g. in a callback: that may still be going on
            None if crate::user_code::may_wait() => {
                crate::user_code::wait_until(py, std::time::Instant::now() + wait, is_finished)
            }
            // in a callback or on a map2 thread: the control thread removes the links once the releases went out
            _ => Ok(is_finished()),
        };
        let removed = {
            let mut open = lock(&OPEN_READERS);
            open.iter().position(|(i, _)| Arc::ptr_eq(i, &self.inner)).map(|idx| open.remove(idx))
        };
        if matches!(finished, Ok(true)) {
            // the synthetic releases went out; links are no longer needed
            self.unlink_all();
        }
        drop(removed);
        // interrupted (Ctrl+C): the reader is closed all the same, the control thread finishes in the background
        finished.map(drop)
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // only reached for send-only readers or after close(): open readers are kept alive by
        // OPEN_READERS
        self.inner.close(false);
        for node in self.link.clear_next() {
            node.upstream_freed(&self.inner.id);
        }
    }
}

pub struct ReaderLink {
    id: Uuid,
    inner: Arc<ReaderInner>,
}

impl LinkSrc for ReaderLink {
    fn id(&self) -> &Uuid {
        &self.id
    }
    fn link_to(&self, node: Arc<dyn LinkDst>) -> Result<()> {
        self.inner.next.rcu(|next| {
            let mut next = HashMap::clone(next);
            next.insert(*node.id(), node.clone());
            next
        });
        Ok(())
    }
    fn unlink_to(&self, id: &Uuid) -> Result<bool> {
        let mut removed = false;
        self.inner.next.rcu(|next| {
            let mut next = HashMap::clone(next);
            removed = next.remove(id).is_some();
            next
        });
        Ok(removed)
    }
    fn py_object(&self) -> Arc<PyObject> {
        Python::with_gil(|py| {
            let obj = self
                .inner
                .py_weak
                .get()
                .and_then(|w| w.bind(py).upgrade())
                .map(|o| o.unbind())
                .unwrap_or_else(|| py.None());
            Arc::new(obj)
        })
    }
    fn clear_next(&self) -> Vec<Arc<dyn LinkDst>> {
        let old = self.inner.next.swap(Arc::new(HashMap::new()));
        old.values().cloned().collect()
    }
    fn next(&self) -> Vec<Arc<dyn LinkDst>> {
        self.inner.next.load().values().cloned().collect()
    }
}
