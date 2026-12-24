//! `map2.Reader`: reads events from every input device matching its filters, including devices
//! plugged in later.
//!
//! Threading model:
//! - one control thread per Reader handles hotplug, matching and the Python hotplug callbacks,
//!   in order, with no Rust lock held while Python runs;
//! - one tokio task per device reads events (see `device::reading`);
//! - the per-event path takes no mutex (`next` is an `ArcSwap`).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc as std_mpsc;
use std::thread::ThreadId;

use arc_swap::ArcSwap;
use pyo3::types::{PyWeakrefMethods, PyWeakrefReference};

use super::*;
use crate::conversions::{check_kwargs, extract_with_error};
use crate::device::backend::{self, HotplugEvent, InputBackend};
use crate::device::matcher::{self, DeviceFilter};
use crate::device::py::DevicePy;
use crate::device::reading::{self, DeviceShared, DeviceTask, EndReason, GrabMode};
use crate::event::InputEvent;
use crate::python::*;
use crate::xkb::XKBTransformer;
use crate::xkb_transformer_registry::{TransformerParams, XKB_TRANSFORMER_REGISTRY};
use crate::*;

static ID_COUNTER: AtomicU32 = AtomicU32::new(0);
static CONN_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Open Readers with filters are roots: kept alive (and grabbing) until `close()` or shutdown,
/// even if the script drops its reference.
static OPEN_READERS: Mutex<Vec<(Arc<ReaderInner>, Py<PyAny>)>> = Mutex::new(Vec::new());

type Next = HashMap<Uuid, Arc<dyn LinkDst>>;

struct DeviceEntry {
    conn: u64,
    shared: Arc<DeviceShared>,
    task: DeviceTask,
    py: Py<DevicePy>,
}

enum Ctl {
    Hotplug(HotplugEvent, crate::testing::Token),
    InitialScanDone(std_mpsc::Sender<ScanResult>),
    Ended { sys_path: PathBuf, conn: u64, reason: EndReason, _token: crate::testing::Token },
    Close(std_mpsc::Sender<()>),
}

/// Outcome of opening the devices present when the Reader was created.
#[derive(Default)]
struct ScanResult {
    opened: usize,
    errors: Vec<reading::DeviceOpenError>,
}

pub(crate) struct ReaderInner {
    name: String,
    /// Grab mode for devices opened from now on (`grab()`/`ungrab()` change it).
    mode: Mutex<GrabMode>,
    next: Arc<ArcSwap<Next>>,
    devices: Mutex<BTreeMap<PathBuf, DeviceEntry>>,
    on_connect: Mutex<Option<Arc<PyObject>>>,
    on_disconnect: Mutex<Option<Arc<PyObject>>>,
    /// Serialises "device added + handler read" against "handler set + devices snapshot", so
    /// replaying on_connect for present devices never calls it twice or misses one.
    connect_lock: Mutex<()>,
    ctl: Mutex<Option<std_mpsc::Sender<Ctl>>>,
    ctl_thread: Mutex<Option<ThreadId>>,
    closed: AtomicBool,
    py_weak: std::sync::OnceLock<Py<PyWeakrefReference>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Calls a hotplug callback with a Device; returns its result (None on error, reported).
fn call_handler(py: Python, handler: &Arc<PyObject>, device: &Py<DevicePy>, context: &str) -> Option<PyObject> {
    let _scope = crate::testing::errors::callback_scope();
    match handler.call1(py, (device.clone_ref(py),)) {
        Ok(ret) => Some(ret),
        Err(err) => {
            crate::error::report_callback_error(py, err, context);
            None
        }
    }
}

impl ReaderInner {
    fn send_all(&self, ev: InputEvent) {
        self.next.load().send_all(ev);
    }

    fn device_objects(&self, py: Python) -> Vec<Py<DevicePy>> {
        lock(&self.devices).values().map(|e| e.py.clone_ref(py)).collect()
    }

    fn device_shared(&self) -> Vec<Arc<DeviceShared>> {
        lock(&self.devices).values().map(|e| e.shared.clone()).collect()
    }

    /// Stops all devices (synthetic releases, ungrab) and the control thread. Waits up to
    /// `timeout` for the releases to be sent, unless called from the control thread itself.
    /// Returns whether everything finished in time.
    fn close(self: &Arc<Self>, wait: Option<std::time::Duration>) -> bool {
        if self.closed.swap(true, Ordering::SeqCst) {
            return true;
        }
        let ctl = lock(&self.ctl).take();
        let Some(ctl) = ctl else { return true };
        let (ack_tx, ack_rx) = std_mpsc::channel();
        if ctl.send(Ctl::Close(ack_tx)).is_err() {
            return true;
        }
        let on_ctl_thread = *lock(&self.ctl_thread) == Some(std::thread::current().id());
        match wait {
            Some(timeout) if !on_ctl_thread => ack_rx.recv_timeout(timeout).is_ok(),
            _ => false,
        }
    }
}

/// Waits (bounded) until a stopped device task released its keys, ungrabbed and closed.
fn wait_ended(shared: &DeviceShared) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while shared.connected.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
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
    let mut close_ack: Option<std_mpsc::Sender<()>> = None;
    // devices present at construction: errors are raised from the constructor
    let mut scan: Option<ScanResult> = Some(ScanResult::default());
    let mut rejected_conns: std::collections::HashSet<u64> = Default::default();

    while let Ok(msg) = rx.recv() {
        'msg: {
            match msg {
                Ctl::Hotplug(HotplugEvent::Add(info), _token) => {
                    if close_ack.is_some() || lock(&inner.devices).contains_key(&info.sys_path) {
                        break 'msg;
                    }
                    if !filter.is_match(&info) {
                        break 'msg;
                    }
                    let mode = *lock(&inner.mode);
                    let (dev, grabbed) = match reading::open_device(&*backend, &info, mode) {
                        Ok(v) => v,
                        Err(err) => {
                            match scan.as_mut() {
                                Some(scan) => scan.errors.push(err),
                                None => crate::logging::warn(format!("Reader '{}': {err}", inner.name)),
                            }
                            break 'msg;
                        }
                    };

                    if let Some(scan) = scan.as_mut() {
                        scan.opened += 1;
                    }
                    let conn = CONN_COUNTER.fetch_add(1, Ordering::Relaxed);
                    let shared = DeviceShared::new(info.clone(), Some(inner.next.clone()));
                    let ended_tx = ctl_tx.clone();
                    let sys_path = info.sys_path.clone();
                    let on_end = Box::new(move |reason| {
                        let _ =
                            ended_tx.send(Ctl::Ended { sys_path, conn, reason, _token: crate::testing::Token::new() });
                    });
                    let task = reading::spawn_device_task(dev, shared.clone(), grabbed, mode, on_end);
                    let py_device = match Python::with_gil(|py| DevicePy::new_py(py, shared.clone())) {
                        Ok(d) => d,
                        Err(err) => {
                            Python::with_gil(|py| crate::error::report_callback_error(py, err, "Reader device"));
                            break 'msg;
                        }
                    };

                    let handler = {
                        let _g = lock(&inner.connect_lock);
                        let py_ref = Python::with_gil(|py| py_device.clone_ref(py));
                        lock(&inner.devices)
                            .insert(info.sys_path.clone(), DeviceEntry { conn, shared, task, py: py_ref });
                        lock(&inner.on_connect).clone()
                    };
                    // events stay held back until on_connect returned; returning False rejects
                    let rejected = handler.is_some_and(|handler| {
                        Python::with_gil(|py| {
                            let ret =
                                call_handler(py, &handler, &py_device, &format!("Reader '{}' on_connect", inner.name));
                            ret.is_some_and(|r| {
                                r.bind(py).is_instance_of::<pyo3::types::PyBool>()
                                    && !r.bind(py).is_truthy().unwrap_or(true)
                            })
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
                    } else if let Some(entry) = lock(&inner.devices).get_mut(&info.sys_path) {
                        entry.task.open_gate();
                    }
                }
                Ctl::Hotplug(HotplugEvent::Remove { sys_path }, _token) => {
                    let shared = lock(&inner.devices).get(&sys_path).map(|entry| {
                        entry.task.stop();
                        entry.shared.clone()
                    });
                    // the synthetic releases are sent while this message's token is held
                    if let Some(shared) = shared {
                        wait_ended(&shared);
                    }
                }
                Ctl::InitialScanDone(ack) => {
                    let _ = ack.send(scan.take().unwrap_or_default());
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
                        EndReason::GrabFailed(err) => crate::logging::warn(format!("Reader '{}': {err}", inner.name)),
                        EndReason::Stopped | EndReason::Gone => {}
                    }
                    if rejected_conns.remove(&conn) {
                        break 'msg;
                    }
                    let Some(entry) = removed else { break 'msg };
                    let handler = lock(&inner.on_disconnect).clone();
                    Python::with_gil(|py| {
                        crate::device::py::call_on_disconnect(py, &entry.py);
                        if let Some(handler) = handler {
                            call_handler(py, &handler, &entry.py, &format!("Reader '{}' on_disconnect", inner.name));
                        }
                    });
                    drop(entry);
                }
                Ctl::Close(ack) => {
                    watch = None;
                    for entry in lock(&inner.devices).values() {
                        entry.task.stop();
                    }
                    close_ack = Some(ack);
                }
            }
        }
        if close_ack.is_some() && lock(&inner.devices).is_empty() {
            break;
        }
    }
    drop(watch);
    if let Some(ack) = close_ack {
        let _ = ack.send(());
    }
}

/// Closes every open Reader (used by `map2` shutdown): their devices send synthetic releases
/// and are ungrabbed. Waits until `deadline`. Needs no GIL. Returns the Python objects of the
/// closed readers; drop them with the GIL held (or let pyo3 defer it).
pub fn close_all(deadline: std::time::Instant) -> Vec<Py<PyAny>> {
    let readers: Vec<_> = std::mem::take(&mut *lock(&OPEN_READERS));
    for (inner, _) in &readers {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        inner.close(Some(left));
    }
    readers.into_iter().map(|(_, obj)| obj).collect()
}

/// Emergency path: stop every reader without waiting.
pub fn emergency_close_all() {
    for (inner, _) in lock(&OPEN_READERS).iter() {
        inner.close(None);
    }
}

/// Reads input events from device nodes (`/dev/input/event*`)
#[pyclass(module = "map2", weakref)]
pub struct Reader {
    pub id: Uuid,
    pub link: Arc<ReaderLink>,
    inner: Arc<ReaderInner>,
    transformer: Arc<XKBTransformer>,
}

const READER_KWARGS: &[&str] = &[
    "filter",
    "name",
    "kind",
    "vendor",
    "product",
    "path",
    "grab",
    "node_name",
    "model",
    "layout",
    "variant",
    "options",
    "filters",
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
        check_kwargs(&options, READER_KWARGS, &[("patterns", "filter"), ("device_name", "name")], "Reader")?;

        let filter = matcher::filter_from_kwargs(py, &options, "Reader")?;
        let mode = GrabMode::from_py(options.get("grab"))?;
        crate::shutdown::install_signal_handlers(py);

        // `name=` is the device-name filter shortcut, so the node's own name is `node_name=`
        let name = extract_with_error::<String>(&options, "node_name")?
            .unwrap_or_else(|| format!("Reader {}", node_util::get_id_and_incremen(&ID_COUNTER)));

        let kbd_model = extract_with_error::<String>(&options, "model")?;
        let kbd_layout = extract_with_error::<String>(&options, "layout")?;
        let kbd_variant = extract_with_error::<String>(&options, "variant")?;
        let kbd_options = extract_with_error::<String>(&options, "options")?;

        let transformer = XKB_TRANSFORMER_REGISTRY
            .get(&TransformerParams::new(kbd_model, kbd_layout, kbd_variant, kbd_options))
            .map_err(|err| PyValueError::new_err(format!("invalid keyboard layout: {err}")))?;

        let id = Uuid::new_v4();
        let inner = Arc::new(ReaderInner {
            name,
            mode: Mutex::new(mode),
            next: Arc::new(ArcSwap::from_pointee(HashMap::new())),
            devices: Mutex::new(BTreeMap::new()),
            on_connect: Mutex::new(None),
            on_disconnect: Mutex::new(None),
            connect_lock: Mutex::new(()),
            ctl: Mutex::new(None),
            ctl_thread: Mutex::new(None),
            closed: AtomicBool::new(false),
            py_weak: std::sync::OnceLock::new(),
        });
        let link = Arc::new(ReaderLink { id, inner: inner.clone() });

        let reader = Py::new(py, Self { id, link, inner: inner.clone(), transformer })?;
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
            let watch = backend.watch(sink).map_err(err_to_py)?;

            let (scan_tx, scan_rx) = std_mpsc::channel();
            let _ = ctl_tx.send(Ctl::InitialScanDone(scan_tx));
            *lock(&inner.ctl) = Some(ctl_tx.clone());

            let thread_inner = inner.clone();
            let handle = std::thread::Builder::new()
                .name("map2-reader".into())
                .spawn(move || control_loop(thread_inner, ctl_rx, ctl_tx, filter, backend, watch))
                .map_err(|err| PyRuntimeError::new_err(format!("failed to start reader thread: {err}")))?;
            *lock(&inner.ctl_thread) = Some(handle.thread().id());

            // devices present now are open (and grabbed, unless keys are held) when the
            // constructor returns
            let scan = py.allow_threads(move || scan_rx.recv_timeout(std::time::Duration::from_secs(10)).ok());
            let scan = scan.unwrap_or_default();
            if scan.opened == 0 && !scan.errors.is_empty() {
                // nothing usable: raise the first error instead of silently waiting for hotplug
                inner.close(None);
                let mut err = scan.errors[0].to_py();
                if scan.errors.len() > 1 {
                    let others: Vec<String> = scan.errors[1..].iter().map(|e| e.to_string()).collect();
                    err = crate::error::with_note(err, &format!("also failed: {}", others.join("; ")));
                }
                return Err(err);
            }
            for err in scan.errors {
                crate::logging::warn(format!("Reader '{}': {err}", inner.name));
            }
            lock(&OPEN_READERS).push((inner, reader.clone_ref(py).into_any()));
        }

        Ok(reader)
    }

    /// Sets the callback for devices that connect (and calls it right away for devices that are
    /// already connected). Device events are held back until it returns. `None` removes it.
    pub fn on_connect(&self, py: Python, handler: PyObject) -> PyResult<()> {
        if handler.bind(py).is_none() {
            *lock(&self.inner.on_connect) = None;
            return Ok(());
        }
        if !handler.bind(py).is_callable() {
            return Err(ApplicationError::NotCallable.into());
        }
        let handler = Arc::new(handler);
        let present = {
            let _g = lock(&self.inner.connect_lock);
            *lock(&self.inner.on_connect) = Some(handler.clone());
            self.inner.device_objects(py)
        };
        for device in present {
            call_handler(py, &handler, &device, &format!("Reader '{}' on_connect", self.inner.name));
        }
        Ok(())
    }

    /// Sets the callback for devices that disconnect. Releases for keys held on the device have
    /// already been sent when it runs. `None` removes it.
    pub fn on_disconnect(&self, py: Python, handler: PyObject) -> PyResult<()> {
        if handler.bind(py).is_none() {
            *lock(&self.inner.on_disconnect) = None;
            return Ok(());
        }
        if !handler.bind(py).is_callable() {
            return Err(ApplicationError::NotCallable.into());
        }
        *lock(&self.inner.on_disconnect) = Some(Arc::new(handler));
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

    /// The node name (`node_name=`).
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
    pub fn send(&self, val: String) -> PyResult<()> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(crate::error::node_closed(format!("Reader '{}'", self.inner.name)));
        }
        let actions = parse_key_sequence(val.as_str(), Some(&self.transformer))
            .map_err(crate::node::callback::parse_anyhow_to_py)?
            .to_key_actions();

        for action in actions {
            self.inner.send_all(InputEvent::Raw(action.to_input_ev()));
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

    /// Whether `key` is held on any of the reader's devices.
    pub fn is_pressed(&self, key: &str) -> PyResult<bool> {
        let code = crate::device::py::parse_key_code(key)?;
        Ok(self.inner.device_shared().iter().any(|d| d.pressed_keys().contains(&code)))
    }

    /// Grabs every device now; devices connecting later are grabbed too (`"when_idle"`).
    pub fn grab(&self, py: Python) -> PyResult<()> {
        {
            let mut mode = lock(&self.inner.mode);
            if *mode == GrabMode::ReadOnly {
                *mode = GrabMode::WhenIdle;
            }
        }
        let devices = self.inner.device_shared();
        py.allow_threads(move || devices.iter().try_for_each(|d| d.grab()))
    }

    /// Ungrabs every device (with `release=True`, held keys are released first); devices
    /// connecting later are not grabbed. Events keep flowing (read-only).
    #[pyo3(signature = (release=true))]
    pub fn ungrab(&self, py: Python, release: bool) -> PyResult<()> {
        *lock(&self.inner.mode) = GrabMode::ReadOnly;
        let devices = self.inner.device_shared();
        py.allow_threads(move || devices.iter().try_for_each(|d| d.ungrab(release)))
    }

    /// Whether `close()` was called (or map2 shut down).
    #[getter]
    pub fn closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }

    /// Stops reading: releases keys held on the devices, ungrabs and closes them, stops watching
    /// for new devices. Idempotent.
    pub fn close(&self, py: Python) {
        let finished = {
            let inner = self.inner.clone();
            py.allow_threads(move || inner.close(Some(std::time::Duration::from_secs(1))))
        };
        let removed = {
            let mut open = lock(&OPEN_READERS);
            open.iter().position(|(i, _)| Arc::ptr_eq(i, &self.inner)).map(|idx| open.remove(idx))
        };
        if finished {
            // the synthetic releases went out; links are no longer needed
            self.unlink_all();
        }
        drop(removed);
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // only reached for send-only readers or after close(): open readers are kept alive by
        // OPEN_READERS
        self.inner.close(None);
        self.unlink_all();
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
