//! `map2.Window`: focus/blur callbacks for the active window.
//!
//! A backend (Hyprland IPC, X11) runs on its own thread and reports "the active window is now X"
//! (or "no window"). One dispatcher thread per Window calls the Python callbacks in order, with
//! no lock held, outside the tokio runtime, so callbacks may call any map2 method.

use std::collections::BTreeMap;
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, LazyLock, Mutex, RwLock};

use crate::platform::{Platform, get_platform};
use crate::python::*;
use crate::window::hyprland_window::HyprlandBackend;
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
        Platform::Unknown => Err(crate::error::backend_unavailable(format!(
            "map2.Window has no backend for this session ({}); supported: Hyprland (HYPRLAND_INSTANCE_SIGNATURE) and \
             X11 (DISPLAY)",
            crate::platform::describe_session()
        ))),
    }
}

enum DispatchMsg {
    Active(Option<ActiveWindowInfo>, crate::testing::Token),
    Subscribe(u32, Py<PyAny>, WindowEventType, crate::testing::Token),
    Unsubscribe(u32),
    Exit,
}

fn call(py: Python, callback: &Py<PyAny>, info: &ActiveWindowInfo, what: &str) {
    let _scope = crate::testing::errors::callback_scope();
    let res = info.to_py(py).and_then(|arg| callback.call1(py, (arg,)));
    if let Err(err) = res {
        crate::error::report_callback_error(py, err, &format!("Window {what} callback"));
    }
}

fn dispatcher(rx: std_mpsc::Receiver<DispatchMsg>) {
    let mut subscriptions: BTreeMap<u32, (Py<PyAny>, WindowEventType)> = BTreeMap::new();
    let mut current: Option<ActiveWindowInfo> = None;

    while let Ok(msg) = rx.recv() {
        match msg {
            DispatchMsg::Exit => break,
            DispatchMsg::Subscribe(id, cb, kind, _token) => {
                // a new focus callback learns the current window right away
                if kind == WindowEventType::Focus
                    && let Some(info) = &current
                {
                    Python::with_gil(|py| call(py, &cb, info, "focus"));
                }
                subscriptions.insert(id, (cb, kind));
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
                let callbacks: Vec<_> = Python::with_gil(|py| {
                    subscriptions.values().filter(|(_, k)| *k == kind).map(|(cb, _)| cb.clone_ref(py)).collect()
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

/// Calls functions when the active window changes
#[pyclass(module = "map2")]
pub struct Window {
    tx: Mutex<std_mpsc::Sender<DispatchMsg>>,
    next_id: Mutex<u32>,
    backend: Mutex<Option<WindowBackendHandle>>,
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
        crate::conversions::check_kwargs(&options, &[], &[], "Window")?;

        let backend = detect_backend()?;
        let (tx, rx) = std_mpsc::channel::<DispatchMsg>();
        std::thread::Builder::new()
            .name("map2-window".into())
            .spawn(move || dispatcher(rx))
            .map_err(|err| PyRuntimeError::new_err(format!("failed to start window thread: {err}")))?;

        let sink_tx = Mutex::new(tx.clone());
        let sink: WindowEventSink = Arc::new(move |info| {
            let _ = sink_tx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .send(DispatchMsg::Active(info, crate::testing::Token::new()));
        });
        let handle = match backend.start(sink) {
            Ok(h) => h,
            Err(err) => {
                let _ = tx.send(DispatchMsg::Exit);
                return Err(err);
            }
        };

        Ok(Window { tx: Mutex::new(tx), next_id: Mutex::new(0), backend: Mutex::new(Some(handle)) })
    }

    /// Calls `callback(window)` on `"focus"` (a window got focus; also called right away with the
    /// current window) or `"blur"` (focus moved to no window). `window` is a dict with `class`,
    /// `instance` and `title`. Returns a subscription for `off()`.
    fn on(&self, py: Python, event: &str, callback: PyObject) -> PyResult<WindowSubscription> {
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
        let id = {
            let mut next = self.next_id.lock().unwrap_or_else(|e| e.into_inner());
            *next += 1;
            *next
        };
        self.tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(DispatchMsg::Subscribe(id, callback, kind, crate::testing::Token::new()))
            .map_err(|_| crate::error::node_closed("Window"))?;
        Ok(WindowSubscription { id })
    }

    /// Removes a subscription returned by `on()`.
    fn off(&self, subscription: &WindowSubscription) -> PyResult<()> {
        self.tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(DispatchMsg::Unsubscribe(subscription.id))
            .map_err(|_| crate::error::node_closed("Window"))
    }

    /// Deprecated: use `on("focus", callback)`.
    fn on_window_change(&self, py: Python, callback: PyObject) -> PyResult<WindowSubscription> {
        deprecated(py, "Window.on_window_change(cb) is deprecated, use Window.on('focus', cb)")?;
        self.on(py, "focus", callback)
    }

    /// Deprecated: use `off(subscription)`.
    fn remove_on_window_change(&self, py: Python, subscription: &WindowSubscription) -> PyResult<()> {
        deprecated(py, "Window.remove_on_window_change(s) is deprecated, use Window.off(s)")?;
        self.off(subscription)
    }

    /// Stops watching the active window. Idempotent.
    fn close(&self) {
        drop(self.backend.lock().unwrap_or_else(|e| e.into_inner()).take());
        let _ = self.tx.lock().unwrap_or_else(|e| e.into_inner()).send(DispatchMsg::Exit);
    }
}

fn deprecated(py: Python, msg: &str) -> PyResult<()> {
    let category = py.get_type::<pyo3::exceptions::PyDeprecationWarning>();
    let msg = std::ffi::CString::new(msg).unwrap_or_default();
    PyErr::warn(py, &category, &msg, 1)
}

impl Drop for Window {
    fn drop(&mut self) {
        self.close();
    }
}

#[pyclass(module = "map2")]
pub struct WindowSubscription {
    id: u32,
}
