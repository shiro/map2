//! `map2.Watcher`: reports input devices matching its filters as they connect and disconnect,
//! without opening or grabbing them.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;

use crate::conversions::{check_kwargs, extract_with_error};
use crate::device::backend::{self, DeviceInfo, HotplugEvent};
use crate::device::matcher::{self, DeviceFilter};
use crate::device::py::DeviceInfoPy;
use crate::node_util::lock;
use crate::python::*;
use crate::*;

static ID_COUNTER: AtomicU32 = AtomicU32::new(0);

static ALL_WATCHERS: Mutex<Vec<std::sync::Weak<WatcherInner>>> = Mutex::new(Vec::new());

#[allow(clippy::large_enum_variant)] // rare messages; boxing buys nothing
enum Ctl {
    Hotplug(HotplugEvent, crate::testing::Token),
    InitialScanDone(std_mpsc::Sender<()>),
    Close,
}

struct WatcherInner {
    name: String,
    devices: Mutex<BTreeMap<PathBuf, DeviceInfo>>,
    on_connect: Mutex<Option<Arc<PyObject>>>,
    on_disconnect: Mutex<Option<Arc<PyObject>>>,
    connect_lock: Mutex<()>,
    ctl: Mutex<Option<std_mpsc::Sender<Ctl>>>,
    closed: AtomicBool,
}

impl WatcherInner {
    fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(ctl) = lock(&self.ctl).take() {
            let _ = ctl.send(Ctl::Close);
        }
    }
}

/// Closes every Watcher (used by `map2` shutdown).
pub fn close_all() {
    // the lock is released first: dropping the last reference to a handler can run Python code that uses a Watcher
    let watchers = std::mem::take(&mut *lock(&ALL_WATCHERS));
    for watcher in watchers {
        if let Some(inner) = watcher.upgrade() {
            inner.close();
        }
    }
}

/// Calls a hotplug callback (`what`), unless the Watcher is closed.
fn call_handler(inner: &WatcherInner, handler: &Arc<PyObject>, info: &DeviceInfo, what: &str) {
    let context = &format!("Watcher '{}' {what}", inner.name);
    Python::with_gil(|py| {
        // asked with the GIL held: `close()` may have returned while this thread waited for it
        if inner.closed.load(Ordering::SeqCst) {
            return;
        }
        let _scope = crate::user_code::enter(|| context.to_string());
        let res = DeviceInfoPy::new_py(py, info.clone()).and_then(|arg| handler.call1(py, (arg,))).map(drop);
        if let Err(err) = res {
            crate::error::report_callback_error(py, err, context);
        }
    });
}

fn control_loop(
    inner: Arc<WatcherInner>,
    rx: std_mpsc::Receiver<Ctl>,
    filter: Option<DeviceFilter>,
    watch: backend::WatchHandle,
) {
    while let Ok(msg) = rx.recv() {
        match msg {
            // closed: no more callbacks, also not for what is queued before the message to stop
            Ctl::Hotplug(..) if inner.closed.load(Ordering::SeqCst) => {}
            Ctl::Hotplug(HotplugEvent::Add(info), _token) => {
                if lock(&inner.devices).contains_key(&info.sys_path) {
                    continue;
                }
                // no filters: every device
                if filter.as_ref().is_some_and(|f| !f.is_match(&info)) {
                    continue;
                }
                let handler = {
                    let _g = lock(&inner.connect_lock);
                    lock(&inner.devices).insert(info.sys_path.clone(), info.clone());
                    lock(&inner.on_connect).clone()
                };
                if let Some(handler) = handler {
                    call_handler(&inner, &handler, &info, "on_connect");
                }
            }
            Ctl::Hotplug(HotplugEvent::Remove { sys_path }, _token) => {
                let removed = lock(&inner.devices).remove(&sys_path);
                if let Some(info) = removed {
                    let handler = lock(&inner.on_disconnect).clone();
                    if let Some(handler) = handler {
                        call_handler(&inner, &handler, &info, "on_disconnect");
                    }
                }
            }
            Ctl::InitialScanDone(ack) => {
                let _ = ack.send(());
            }
            Ctl::Close => break,
        }
    }
    drop(watch);
}

/// Reports input devices as they connect and disconnect, without grabbing them
#[pyclass(module = "map2")]
pub struct Watcher {
    pub id: Uuid,
    inner: Arc<WatcherInner>,
}

const WATCHER_KWARGS: &[&str] = &["filter", "name"];

#[pymethods]
impl Watcher {
    #[new]
    #[pyo3(signature = (**kwargs))]
    pub fn new(py: Python, kwargs: Option<PyBound<PyDict>>) -> PyResult<Self> {
        let options: HashMap<String, Bound<PyAny>> = match kwargs {
            Some(py_dict) => py_dict.extract()?,
            None => HashMap::new(),
        };
        check_kwargs(&options, WATCHER_KWARGS, "Watcher")?;
        let filter = matcher::filter_from_kwargs(&options)?;

        let name = extract_with_error::<String>(&options, "name")?
            .unwrap_or_else(|| format!("Watcher {}", node_util::next_id(&ID_COUNTER)));

        let inner = Arc::new(WatcherInner {
            name,
            devices: Mutex::new(BTreeMap::new()),
            on_connect: Mutex::new(None),
            on_disconnect: Mutex::new(None),
            connect_lock: Mutex::new(()),
            ctl: Mutex::new(None),
            closed: AtomicBool::new(false),
        });
        {
            let mut all = lock(&ALL_WATCHERS);
            all.retain(|w| w.strong_count() > 0);
            all.push(Arc::downgrade(&inner));
        }

        // [T] testing hook: no device access inside map2.testing.session() unless a fake input
        // backend is installed
        let skip_devices = crate::testing::memory_backend() && !backend::has_custom_input_backend();
        if !skip_devices {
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
            let (scan_tx, scan_rx) = std_mpsc::channel();
            let _ = ctl_tx.send(Ctl::InitialScanDone(scan_tx));
            *lock(&inner.ctl) = Some(ctl_tx);

            let thread_inner = inner.clone();
            crate::user_code::spawn_map2_thread("map2-watcher", move || {
                control_loop(thread_inner, ctl_rx, filter, watch)
            })
            .map_err(|err| PyRuntimeError::new_err(format!("failed to start watcher thread: {err}")))?;
            // a shutdown on another thread may have closed the Watcher before there was something to stop
            if inner.closed.load(Ordering::SeqCst)
                && let Some(ctl) = lock(&inner.ctl).take()
            {
                let _ = ctl.send(Ctl::Close);
            }
            // devices present now are known when the constructor returns; not in a callback, which
            // never waits for map2 threads (see `crate::user_code`)
            if crate::user_code::may_wait() {
                crate::user_code::wait_recv(py, scan_rx, std::time::Duration::from_secs(10))?;
            }
        }

        Ok(Self { id: Uuid::new_v4(), inner })
    }

    /// Sets the callback for devices that connect (and calls it right away for devices already
    /// present). `None` removes it.
    pub fn on_connect(&self, py: Python, handler: PyObject) -> PyResult<()> {
        if handler.bind(py).is_none() {
            let old = lock(&self.inner.on_connect).take();
            drop(old);
            return Ok(());
        }
        if !handler.bind(py).is_callable() {
            return Err(ApplicationError::NotCallable.into());
        }
        crate::node::callback::reject_async(handler.bind(py), "Watcher.on_connect()")?;
        let handler = Arc::new(handler);
        let (present, old): (Vec<DeviceInfo>, _) = {
            let _g = lock(&self.inner.connect_lock);
            let old = lock(&self.inner.on_connect).replace(handler.clone());
            (lock(&self.inner.devices).values().cloned().collect(), old)
        };
        drop(old);
        for info in present {
            call_handler(&self.inner, &handler, &info, "on_connect");
        }
        Ok(())
    }

    /// Sets the callback for devices that go away (`callback(info)`); `None` removes it.
    pub fn on_disconnect(&self, py: Python, handler: PyObject) -> PyResult<()> {
        let handler = if handler.bind(py).is_none() {
            None
        } else if handler.bind(py).is_callable() {
            crate::node::callback::reject_async(handler.bind(py), "Watcher.on_disconnect()")?;
            Some(Arc::new(handler))
        } else {
            return Err(ApplicationError::NotCallable.into());
        };
        let old = std::mem::replace(&mut *lock(&self.inner.on_disconnect), handler);
        drop(old);
        Ok(())
    }

    /// The node name (`name=`).
    #[getter]
    pub fn name(&self) -> String {
        self.inner.name.clone()
    }

    /// Whether `close()` was called (or map2 shut down).
    #[getter]
    pub fn closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }

    /// The matching devices currently present (`DeviceInfo` objects).
    #[getter]
    pub fn devices(&self, py: Python) -> PyResult<Vec<PyObject>> {
        let infos: Vec<DeviceInfo> = lock(&self.inner.devices).values().cloned().collect();
        infos.into_iter().map(|info| DeviceInfoPy::new_py(py, info)).collect()
    }

    /// Stops watching. Idempotent.
    pub fn close(&self) {
        self.inner.close();
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.close();
    }
}
