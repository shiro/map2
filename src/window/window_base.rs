//! `map2.Window`: focus/blur callbacks for the active window.
//!
//! A backend (Hyprland IPC, X11, wlr foreign-toplevel) runs on its own thread and reports "the
//! active window is now X" (or "no window"). One dispatcher thread per Window calls the Python
//! callbacks in order, with no lock held, outside the tokio runtime, so callbacks may call any map2
//! method.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::time::Duration;

use crate::node_util::lock;
use crate::platform::{Platform, get_platform};
use crate::python::*;
use crate::window::hyprland_window::HyprlandBackend;
use crate::window::wlr_window::WlrBackend;
use crate::window::x11_window::X11Backend;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ActiveWindowInfo {
    pub class: String,
    pub instance: String,
    pub title: String,
}

impl ActiveWindowInfo {
    fn to_py(&self, py: Python) -> PyResult<PyObject> {
        let d = PyDict::new(py);
        d.set_item("class", &self.class)?;
        d.set_item("instance", &self.instance)?;
        d.set_item("title", &self.title)?;
        Ok(d.into_any().unbind())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowEventType {
    Focus,
    Blur,
}

/// Called by a backend whenever the active window changes (`None`: no window is focused).
pub type WindowEventSink = Arc<dyn Fn(Option<ActiveWindowInfo>) + Send + Sync>;

/// Stops the backend when dropped.
pub struct WindowBackendHandle {
    _guard: Box<dyn Send + Sync>,
}

impl WindowBackendHandle {
    pub fn new(guard: impl Send + Sync + 'static) -> Self {
        WindowBackendHandle { _guard: Box::new(guard) }
    }
}

/// Tells a backend thread to end when dropped.
pub struct Stop {
    stopped: std::sync::atomic::AtomicBool,
    pub wake: crate::platform::EventFd,
}

impl Stop {
    pub fn new() -> PyResult<Arc<Self>> {
        let wake =
            crate::platform::EventFd::new().map_err(|err| PyRuntimeError::new_err(format!("eventfd failed: {err}")))?;
        Ok(Arc::new(Stop { stopped: Default::default(), wake }))
    }
    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }
}

/// The [`WindowBackendHandle`] guard of a [`Stop`].
pub struct StopOnDrop(pub Arc<Stop>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stopped.store(true, Ordering::SeqCst);
        self.0.wake.signal();
    }
}

/// Reports windows over `connection` with `run` until stopped. When the connection is lost (the display server went
/// away), no window is active; tries to connect again until that works.
pub fn run_connected<C>(
    what: &str,
    stop: &Stop,
    sink: &WindowEventSink,
    mut connection: C,
    connect: impl Fn() -> anyhow::Result<C>,
    run: impl Fn(C) -> anyhow::Result<()>,
) {
    const MAX_DELAY: Duration = Duration::from_secs(5);
    loop {
        let res = run(connection);
        if stop.stopped() {
            return;
        }
        let why = res.err().map(|err| format!(": {err}")).unwrap_or_default();
        crate::logging::warn(format!("map2.Window lost the {what} connection, trying to reconnect{why}"));
        sink(None);
        let mut delay = Duration::from_millis(100);
        connection = loop {
            stop.wake.wait(delay);
            if stop.stopped() {
                return;
            }
            match connect() {
                Ok(c) => break c,
                Err(_) => delay = (delay * 2).min(MAX_DELAY),
            }
        };
    }
}

pub trait WindowBackend: Send + Sync {
    /// Starts watching the active window. Must report the current window right away (if any)
    /// and raise (e.g. `map2.BackendUnavailable`) if the backend can't start.
    fn start(&self, sink: WindowEventSink) -> PyResult<WindowBackendHandle>;
}

static WINDOW_BACKEND: LazyLock<RwLock<Option<Arc<dyn WindowBackend>>>> = LazyLock::new(|| RwLock::new(None));

/// Installs a window backend for Windows created from now on (`None` = detect the platform).
/// Used by `map2.testing`.
pub fn set_window_backend(backend: Option<Arc<dyn WindowBackend>>) {
    *WINDOW_BACKEND.write().unwrap_or_else(|e| e.into_inner()) = backend;
}

/// A backend that never reports anything (inside a testing session without a fake backend).
struct NullBackend;

impl WindowBackend for NullBackend {
    fn start(&self, _sink: WindowEventSink) -> PyResult<WindowBackendHandle> {
        Ok(WindowBackendHandle::new(()))
    }
}

fn detect_backend() -> PyResult<Arc<dyn WindowBackend>> {
    if let Some(b) = WINDOW_BACKEND.read().unwrap_or_else(|e| e.into_inner()).clone() {
        return Ok(b);
    }
    if crate::testing::memory_backend() {
        return Ok(Arc::new(NullBackend));
    }
    match get_platform() {
        Platform::Hyprland => Ok(Arc::new(HyprlandBackend)),
        Platform::X11 => Ok(Arc::new(X11Backend)),
        Platform::Wayland => Ok(Arc::new(WlrBackend)),
        Platform::Unknown => Err(crate::error::backend_unavailable(format!(
            "map2.Window has no backend for this session ({}); supported: Hyprland (HYPRLAND_INSTANCE_SIGNATURE), \
             X11 (DISPLAY) and Wayland compositors with the wlr-foreign-toplevel-management protocol such as Sway, \
             river, Wayfire, labwc or niri (WAYLAND_DISPLAY)",
            crate::platform::describe_session()
        ))),
    }
}

enum DispatchMsg {
    Active(Option<ActiveWindowInfo>, crate::testing::Token),
    Subscribe(u32, Subscription, crate::testing::Token),
    Unsubscribe(u32),
    Exit,
}

/// One `on()` registration.
struct Subscription {
    callback: Py<PyAny>,
    kind: WindowEventType,
    /// false once `off()` was called, which can overtake events that are queued
    active: Arc<AtomicBool>,
}

fn call(py: Python, sub: &Subscription, info: &ActiveWindowInfo, what: &str) {
    let _scope = crate::user_code::enter(|| format!("Window {what} callback"));
    let res = info.to_py(py).and_then(|arg| sub.callback.call1(py, (arg,))).map(drop);
    if let Err(err) = res {
        crate::error::report_callback_error(py, err, &format!("Window {what} callback"));
    }
}

fn dispatcher(rx: std_mpsc::Receiver<DispatchMsg>, closed: &AtomicBool) {
    let call = |py: Python, sub: &Subscription, info: &ActiveWindowInfo, what: &str| {
        if sub.active.load(Ordering::SeqCst) && !closed.load(Ordering::SeqCst) {
            call(py, sub, info, what);
        }
    };
    let mut subscriptions: BTreeMap<u32, Subscription> = BTreeMap::new();
    let mut current: Option<ActiveWindowInfo> = None;

    while let Ok(msg) = rx.recv() {
        match msg {
            DispatchMsg::Exit => break,
            DispatchMsg::Subscribe(id, sub, _token) => {
                // a new focus callback learns the current window right away
                if sub.kind == WindowEventType::Focus
                    && let Some(info) = &current
                {
                    Python::with_gil(|py| call(py, &sub, info, "focus"));
                }
                subscriptions.insert(id, sub);
            }
            DispatchMsg::Unsubscribe(id) => {
                subscriptions.remove(&id);
            }
            DispatchMsg::Active(info, _token) => {
                if info == current {
                    continue;
                }
                let previous = std::mem::replace(&mut current, info.clone());
                let (kind, arg) = match (&info, previous) {
                    (Some(new), _) => (WindowEventType::Focus, new.clone()),
                    // focus moved to "no window": blur with the window that lost focus
                    (None, Some(old)) => (WindowEventType::Blur, old),
                    (None, None) => continue,
                };
                let callbacks: Vec<Subscription> = Python::with_gil(|py| {
                    subscriptions
                        .values()
                        .filter(|s| s.kind == kind)
                        .map(|s| Subscription {
                            callback: s.callback.clone_ref(py),
                            kind: s.kind,
                            active: s.active.clone(),
                        })
                        .collect()
                });
                if callbacks.is_empty() {
                    continue;
                }
                let what = if kind == WindowEventType::Focus { "focus" } else { "blur" };
                Python::with_gil(|py| {
                    for cb in &callbacks {
                        call(py, cb, &arg, what);
                    }
                });
            }
        }
    }
}

struct WindowInner {
    tx: Mutex<std_mpsc::Sender<DispatchMsg>>,
    backend: Mutex<Option<WindowBackendHandle>>,
    closed: Arc<AtomicBool>,
}

impl WindowInner {
    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        drop(lock(&self.backend).take());
        let _ = lock(&self.tx).send(DispatchMsg::Exit);
    }
}

static ALL_WINDOWS: Mutex<Vec<std::sync::Weak<WindowInner>>> = Mutex::new(Vec::new());

/// Closes every Window (used by `map2` shutdown).
pub fn close_all() {
    // closed after the lock is released, which `Window()` takes with the GIL
    let windows = std::mem::take(&mut *lock(&ALL_WINDOWS));
    for window in windows {
        if let Some(inner) = window.upgrade() {
            inner.close();
        }
    }
}

/// Calls functions when the active window changes
#[pyclass(module = "map2")]
pub struct Window {
    inner: Arc<WindowInner>,
    next_id: Mutex<u32>,
}

#[pymethods]
impl Window {
    #[new]
    #[pyo3(signature = (**kwargs))]
    pub fn new(kwargs: Option<PyBound<PyDict>>) -> PyResult<Self> {
        let options: std::collections::HashMap<String, Bound<PyAny>> = match kwargs {
            Some(py_dict) => py_dict.extract()?,
            None => Default::default(),
        };
        crate::conversions::check_kwargs(&options, &[], "Window")?;

        let backend = detect_backend()?;
        let (tx, rx) = std_mpsc::channel::<DispatchMsg>();
        let closed = Arc::new(AtomicBool::new(false));
        let thread_closed = closed.clone();
        crate::user_code::spawn_map2_thread("map2-window", move || dispatcher(rx, &thread_closed))
            .map_err(|err| PyRuntimeError::new_err(format!("failed to start window thread: {err}")))?;

        let sink_tx = Mutex::new(tx.clone());
        let sink: WindowEventSink = Arc::new(move |info| {
            let _ = lock(&sink_tx).send(DispatchMsg::Active(info, crate::testing::Token::new()));
        });
        let handle = match backend.start(sink) {
            Ok(h) => h,
            Err(err) => {
                let _ = tx.send(DispatchMsg::Exit);
                return Err(err);
            }
        };

        let inner = Arc::new(WindowInner { tx: Mutex::new(tx), backend: Mutex::new(Some(handle)), closed });
        {
            let mut all = lock(&ALL_WINDOWS);
            all.retain(|w| w.strong_count() > 0);
            all.push(Arc::downgrade(&inner));
        }
        Ok(Window { inner, next_id: Mutex::new(0) })
    }

    /// Calls `callback(window)` on `"focus"` (a window got focus; also called right away with the
    /// current window) or `"blur"` (focus moved to no window). `window` is a dict with `class`,
    /// `instance` and `title`. Returns a subscription for `off()`.
    fn on(&self, py: Python, event: &str, callback: PyObject) -> PyResult<WindowSubscription> {
        self.subscribe(py, event, callback)
    }

    /// Removes a subscription returned by `on()`. Does nothing with a subscription of another Window.
    fn off(&self, subscription: &WindowSubscription) -> PyResult<()> {
        self.check_open()?;
        if !Arc::ptr_eq(&subscription.window, &self.inner.closed) {
            return Ok(());
        }
        subscription.active.store(false, Ordering::SeqCst);
        lock(&self.inner.tx)
            .send(DispatchMsg::Unsubscribe(subscription.id))
            .map_err(|_| crate::error::node_closed("Window"))
    }

    /// Stops watching the active window. Idempotent.
    fn close(&self) {
        self.inner.close();
    }
}

impl Window {
    /// `on()`/`off()` after `close()` raise `NodeClosed` (the dispatcher thread may still be draining, so the
    /// channel alone can't tell).
    fn check_open(&self) -> PyResult<()> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(crate::error::node_closed("Window"));
        }
        Ok(())
    }

    fn subscribe(&self, py: Python, event: &str, callback: PyObject) -> PyResult<WindowSubscription> {
        self.check_open()?;
        let kind = match event {
            "focus" => WindowEventType::Focus,
            "blur" => WindowEventType::Blur,
            _ => {
                return Err(PyValueError::new_err(format!(
                    "invalid window event '{event}', expected 'focus' or 'blur'"
                )));
            }
        };
        if !callback.bind(py).is_callable() {
            return Err(PyTypeError::new_err(format!(
                "Window.on() expects a callable, not {}",
                crate::conversions::get_py_type(callback.bind(py))
            )));
        }
        crate::node::callback::reject_async(callback.bind(py), "Window.on()")?;
        let id = {
            let mut next = lock(&self.next_id);
            *next += 1;
            *next
        };
        let active = Arc::new(AtomicBool::new(true));
        let subscription = Subscription { callback, kind, active: active.clone() };
        lock(&self.inner.tx)
            .send(DispatchMsg::Subscribe(id, subscription, crate::testing::Token::new()))
            .map_err(|_| crate::error::node_closed("Window"))?;
        Ok(WindowSubscription { id, active, window: self.inner.closed.clone() })
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.close();
    }
}

#[pyclass(module = "map2")]
pub struct WindowSubscription {
    id: u32,
    active: Arc<AtomicBool>,
    /// `closed` of the Window it belongs to, to tell Windows apart
    window: Arc<AtomicBool>,
}
