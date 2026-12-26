//! Python classes `map2.DeviceInfo` and `map2.Device`, and `map2.list_devices()`.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use evdev_rs::enums::{EV_KEY, EventCode, EventType};
use pyo3::types::{PyFrozenSet, PyList};

use crate::ParsedKeyActionVecExt;
use crate::device::backend::{self, DeviceInfo};
use crate::device::matcher::{self, DeviceFilter};
use crate::device::reading::{self, DeviceShared, DeviceTask, DeviceTimeouts, EndReason, GrabMode};
use crate::error::{Map2Exc, device_err};
use crate::node::routing::LinkSrcExt;
use crate::node::{LinkDst, LinkSrc};
use crate::python::*;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Lowercase code name without the type prefix: `REL_WHEEL` -> `wheel`.
fn code_name(ev_type: EventType, code: u16) -> String {
    let code = evdev_rs::util::int_to_event_code(ev_type as u32, code as u32);
    let name = code.to_string().to_lowercase();
    match name.split_once('_') {
        Some((_, rest)) if !rest.is_empty() => rest.to_string(),
        _ => name,
    }
}

/// Canonical map2 key name for an `EV_KEY` code (e.g. `"left_ctrl"`, `"a"`, `"btn_left"`).
pub fn key_name(code: u16) -> String {
    match evdev_rs::util::int_to_event_code(EventType::EV_KEY as u32, code as u32) {
        EventCode::EV_KEY(key) => crate::key_primitives::Key::from(key).canonical_name(),
        _ => format!("key_{code}"),
    }
}

/// A `frozenset[str]` of canonical key names for evdev key codes.
pub fn key_name_set(py: Python, codes: impl IntoIterator<Item = u16>) -> PyResult<PyObject> {
    let names: Vec<String> = codes.into_iter().map(key_name).collect();
    Ok(pyo3::types::PyFrozenSet::new(py, &names)?.into_any().unbind())
}

/// Parses a key name for `is_pressed()`: any of the returned keys counts. A modifier without a side (`"ctrl"`) is both.
pub fn parse_key_codes(name: &str) -> PyResult<Vec<u16>> {
    if let Some(kind) = crate::modifier::ModifierKind::from_name(name) {
        return Ok(kind.both().iter().filter_map(|m| m.ev_key()).map(|k| k as u16).collect());
    }
    let key = crate::key_defs::key_from_name(name).ok_or_else(|| {
        let suggestions = crate::key_defs::suggest_key_names(name, 1);
        let hint = suggestions.first().map(|s| format!("; did you mean '{s}'?")).unwrap_or_default();
        crate::error::parse_error(format!("unknown key '{name}'{hint}"), name, None, None)
    })?;
    match key.event_code {
        EventCode::EV_KEY(k) => Ok(vec![k as u16]),
        _ => Err(PyValueError::new_err(format!("'{name}' is not a key or button"))),
    }
}

fn kinds_set<'py>(py: Python<'py>, info: &DeviceInfo) -> PyResult<Bound<'py, PyFrozenSet>> {
    PyFrozenSet::new(py, info.kinds())
}

fn capabilities_dict<'py>(py: Python<'py>, info: &DeviceInfo) -> PyResult<Bound<'py, PyDict>> {
    let d = PyDict::new(py);
    let caps = &info.capabilities;
    d.set_item("keys", PyList::new(py, caps.keys.iter().map(|c| key_name(*c)))?)?;
    d.set_item("rel", PyList::new(py, caps.rel.iter().map(|c| code_name(EventType::EV_REL, *c)))?)?;
    d.set_item("abs", PyList::new(py, caps.abs.iter().map(|c| code_name(EventType::EV_ABS, *c)))?)?;
    d.set_item("sw", PyList::new(py, caps.sw.iter().map(|c| code_name(EventType::EV_SW, *c)))?)?;
    Ok(d)
}

fn properties_dict<'py>(py: Python<'py>, info: &DeviceInfo) -> PyResult<Bound<'py, PyDict>> {
    let d = PyDict::new(py);
    for (k, v) in &info.properties {
        d.set_item(k, v)?;
    }
    Ok(d)
}

/// One DeviceInfo/Device attribute as a Python object.
fn info_field(py: Python, info: &DeviceInfo, field: &str) -> PyResult<PyObject> {
    Ok(match field {
        "path" => info.path.to_string_lossy().into_pyobject(py)?.into_any().unbind(),
        "sys_path" => info.sys_path.to_string_lossy().into_pyobject(py)?.into_any().unbind(),
        "name" => info.name.clone().into_pyobject(py)?.into_any().unbind(),
        "phys" => info.phys.clone().into_pyobject(py)?.into_any().unbind(),
        "uniq" => info.uniq.clone().into_pyobject(py)?.into_any().unbind(),
        "vendor" => info.vendor.into_pyobject(py)?.into_any().unbind(),
        "product" => info.product.into_pyobject(py)?.into_any().unbind(),
        "bustype" => info.bustype.into_pyobject(py)?.into_any().unbind(),
        "version" => info.version.into_pyobject(py)?.into_any().unbind(),
        "kind" => kinds_set(py, info)?.into_any().unbind(),
        "physical_id" => info.physical_id.clone().into_pyobject(py)?.into_any().unbind(),
        "properties" => properties_dict(py, info)?.into_any().unbind(),
        "capabilities" => capabilities_dict(py, info)?.into_any().unbind(),
        _ => unreachable!("unknown DeviceInfo field '{field}'"),
    })
}

fn info_repr(info: &DeviceInfo) -> String {
    format!(
        "path='{}', name={:?}, vendor=0x{:04x}, product=0x{:04x}, kind={:?}",
        info.path.display(),
        info.name.as_deref().unwrap_or(""),
        info.vendor,
        info.product,
        info.kinds()
    )
}

/// Read-only description of an input device node (no need to open it)
#[pyclass(name = "DeviceInfo", module = "map2", frozen)]
pub struct DeviceInfoPy {
    pub info: DeviceInfo,
}

impl DeviceInfoPy {
    pub fn new_py(py: Python, info: DeviceInfo) -> PyResult<PyObject> {
        Ok(Py::new(py, DeviceInfoPy { info })?.into_any())
    }
}

#[pymethods]
impl DeviceInfoPy {
    /// Device node, e.g. "/dev/input/event3".
    #[getter]
    fn path(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, &self.info, "path")
    }
    /// sysfs path of the device node.
    #[getter]
    fn sys_path(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, &self.info, "sys_path")
    }
    /// Device name, e.g. "Keychron K2" (None if unknown).
    #[getter]
    fn name(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, &self.info, "name")
    }
    /// Physical location, e.g. "usb-0000:00:14.0-2/input0" (None if unknown).
    #[getter]
    fn phys(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, &self.info, "phys")
    }
    /// Unique id / serial number (None if the device has none).
    #[getter]
    fn uniq(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, &self.info, "uniq")
    }
    /// USB/Bluetooth vendor id.
    #[getter]
    fn vendor(&self) -> u16 {
        self.info.vendor
    }
    /// USB/Bluetooth product id.
    #[getter]
    fn product(&self) -> u16 {
        self.info.product
    }
    /// Bus type (e.g. 3 = USB, 5 = Bluetooth, 0x11 = built-in keyboard).
    #[getter]
    fn bustype(&self) -> u16 {
        self.info.bustype
    }
    /// Device version number.
    #[getter]
    fn version(&self) -> u16 {
        self.info.version
    }
    /// Device kinds, e.g. frozenset({"keyboard", "key"}).
    #[getter]
    fn kind<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyFrozenSet>> {
        kinds_set(py, &self.info)
    }
    /// Groups the nodes of one physical device.
    #[getter]
    fn physical_id(&self) -> String {
        self.info.physical_id.clone()
    }
    /// udev properties of the node and its parents.
    #[getter]
    fn properties<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        properties_dict(py, &self.info)
    }
    /// Supported event codes: {"keys": [...], "rel": [...], "abs": [...], "sw": [...]}.
    #[getter]
    fn capabilities<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        capabilities_dict(py, &self.info)
    }
    fn __repr__(&self) -> String {
        format!("DeviceInfo({})", info_repr(&self.info))
    }
    fn __eq__(&self, other: &Bound<PyAny>) -> bool {
        other.downcast::<DeviceInfoPy>().is_ok_and(|o| o.get().info == self.info)
    }
    fn __hash__(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.info.sys_path.hash(&mut h);
        self.info.path.hash(&mut h);
        h.finish()
    }
}

/// Link source of one device: its own links.
pub struct DeviceLink {
    pub shared: Arc<DeviceShared>,
    py_weak: std::sync::OnceLock<Py<pyo3::types::PyWeakrefReference>>,
}

impl LinkSrc for DeviceLink {
    fn id(&self) -> &uuid::Uuid {
        &self.shared.link_id
    }
    fn link_to(&self, node: Arc<dyn LinkDst>) -> anyhow::Result<()> {
        self.shared.next.rcu(|next| {
            let mut next = HashMap::clone(next);
            next.insert(*node.id(), node.clone());
            next
        });
        Ok(())
    }
    fn unlink_to(&self, id: &uuid::Uuid) -> anyhow::Result<bool> {
        let mut removed = false;
        self.shared.next.rcu(|next| {
            let mut next = HashMap::clone(next);
            removed = next.remove(id).is_some();
            next
        });
        Ok(removed)
    }
    fn py_object(&self) -> Arc<PyObject> {
        use pyo3::types::PyWeakrefMethods;
        Python::with_gil(|py| {
            let obj =
                self.py_weak.get().and_then(|w| w.bind(py).upgrade()).map(|o| o.unbind()).unwrap_or_else(|| py.None());
            Arc::new(obj)
        })
    }
    fn clear_next(&self) -> Vec<Arc<dyn LinkDst>> {
        let old = self.shared.next.swap(Arc::new(HashMap::new()));
        old.values().cloned().collect()
    }
    fn next(&self) -> Vec<Arc<dyn LinkDst>> {
        self.shared.next.load().values().cloned().collect()
    }
}

/// One open input device node, for one connection
#[pyclass(name = "Device", module = "map2", weakref)]
pub struct DevicePy {
    pub link: Arc<DeviceLink>,
}

impl DevicePy {
    pub fn new_py(py: Python, shared: Arc<DeviceShared>) -> PyResult<Py<DevicePy>> {
        let link = Arc::new(DeviceLink { shared, py_weak: std::sync::OnceLock::new() });
        let obj = Py::new(py, DevicePy { link: link.clone() })?;
        let weak = pyo3::types::PyWeakrefReference::new(obj.bind(py))?;
        let _ = link.py_weak.set(weak.unbind());
        Ok(obj)
    }

    pub fn shared(&self) -> &Arc<DeviceShared> {
        &self.link.shared
    }

    fn dinfo(&self) -> &DeviceInfo {
        &self.link.shared.info
    }
}

/// Standalone devices (`Device.open`) are roots until closed or disconnected.
type StandaloneDevice = (Arc<DeviceShared>, DeviceTask, Py<PyAny>);
static STANDALONE: Mutex<Vec<StandaloneDevice>> = Mutex::new(Vec::new());

/// Closes every standalone device (shutdown). Needs no GIL; waits until `deadline`.
pub fn close_all_standalone(deadline: std::time::Instant) {
    let devices: Vec<_> = std::mem::take(&mut *lock(&STANDALONE));
    for (_, task, _) in &devices {
        task.stop();
    }
    for (shared, _, _) in &devices {
        crate::user_code::internal_wait_until(deadline, || !shared.connected.load(Ordering::SeqCst));
    }
}

/// Calls a device's `on_disconnect` callback (no lock held).
pub fn call_on_disconnect(py: Python, device: &Py<DevicePy>) {
    let cb = lock(&device.borrow(py).link.shared.on_disconnect).clone();
    if let Some(cb) = cb {
        let _scope = crate::user_code::enter(|| "Device on_disconnect callback".into());
        if let Err(err) = cb.call1(py, (device.clone_ref(py),)).map(drop) {
            crate::error::report_callback_error(py, err, "Device on_disconnect");
        }
    }
}

fn devices_matching(py: Python, filter: Option<&DeviceFilter>) -> PyResult<Vec<DeviceInfo>> {
    if crate::testing::memory_backend() && !backend::has_custom_input_backend() {
        return Ok(vec![]);
    }
    let backend = backend::input_backend();
    let all = py
        .allow_threads(|| backend.list())
        .map_err(|err| crate::error::backend_unavailable(format!("cannot list input devices: {err:#}")))?;
    Ok(match filter {
        None => all,
        Some(f) => py.allow_threads(|| all.into_iter().filter(|i| f.is_match(i)).collect()),
    })
}

fn filter_arg(
    filter: Option<Bound<PyAny>>,
    kwargs: Option<Bound<PyDict>>,
    ctor: &str,
) -> PyResult<(Option<DeviceFilter>, GrabMode, DeviceTimeouts)> {
    let mut options: HashMap<String, Bound<PyAny>> = match kwargs {
        Some(d) => d.extract()?,
        None => HashMap::new(),
    };
    crate::conversions::check_kwargs(&options, &["grab", "grab_immediately", "grab_timeout"], ctor)?;
    if let Some(f) = filter {
        options.insert("filter".into(), f);
    }
    let parsed = matcher::filter_from_kwargs(&options)?;
    let mode = GrabMode::from_kwargs(options.get("grab"), options.get("grab_immediately"), ctor)?;
    let timeouts = DeviceTimeouts {
        grab: crate::conversions::ms_kwarg(&options, "grab_timeout", ctor, true, DeviceTimeouts::DEFAULT_GRAB)?,
        ..Default::default()
    };
    Ok((parsed, mode, timeouts))
}

/// Lists input devices (without opening them), optionally filtered like `Reader(filter=...)`.
#[pyfunction]
#[pyo3(signature = (filter=None))]
pub fn list_devices(py: Python, filter: Option<Bound<PyAny>>) -> PyResult<Vec<PyObject>> {
    let filter = filter.filter(|f| !f.is_none()).map(|f| matcher::parse_device_filter(&f)).transpose()?;
    devices_matching(py, filter.as_ref())?.into_iter().map(|info| DeviceInfoPy::new_py(py, info)).collect()
}

#[pymethods]
impl DevicePy {
    /// Device node, e.g. "/dev/input/event3".
    #[getter]
    fn path(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, self.dinfo(), "path")
    }
    /// sysfs path of the device node.
    #[getter]
    fn sys_path(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, self.dinfo(), "sys_path")
    }
    /// Device name, e.g. "Keychron K2" (None if unknown).
    #[getter]
    fn name(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, self.dinfo(), "name")
    }
    /// Physical location, e.g. "usb-0000:00:14.0-2/input0" (None if unknown).
    #[getter]
    fn phys(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, self.dinfo(), "phys")
    }
    /// Unique id / serial number (None if the device has none).
    #[getter]
    fn uniq(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, self.dinfo(), "uniq")
    }
    /// USB/Bluetooth vendor id.
    #[getter]
    fn vendor(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, self.dinfo(), "vendor")
    }
    /// USB/Bluetooth product id.
    #[getter]
    fn product(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, self.dinfo(), "product")
    }
    /// Bus type (e.g. 3 = USB, 5 = Bluetooth, 0x11 = built-in keyboard).
    #[getter]
    fn bustype(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, self.dinfo(), "bustype")
    }
    /// Device version number.
    #[getter]
    fn version(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, self.dinfo(), "version")
    }
    /// Device kinds, e.g. frozenset({"keyboard", "key"}).
    #[getter]
    fn kind(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, self.dinfo(), "kind")
    }
    /// Groups the nodes of one physical device.
    #[getter]
    fn physical_id(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, self.dinfo(), "physical_id")
    }
    /// udev properties of the node and its parents.
    #[getter]
    fn properties(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, self.dinfo(), "properties")
    }
    /// Supported event codes: {"keys": [...], "rel": [...], "abs": [...], "sw": [...]}.
    #[getter]
    fn capabilities(&self, py: Python) -> PyResult<PyObject> {
        info_field(py, self.dinfo(), "capabilities")
    }

    /// Opens exactly one device matching `filter` (same forms as `Reader(filter=...)`). Raises
    /// `DeviceNotFound` if none matches and `ValueError` if several do. Not hotplug-aware: the
    /// Device ends when the device is unplugged.
    #[staticmethod]
    #[pyo3(signature = (filter=None, **kwargs))]
    fn open(py: Python, filter: Option<Bound<PyAny>>, kwargs: Option<Bound<PyDict>>) -> PyResult<Py<DevicePy>> {
        let (filter, mode, timeouts) = filter_arg(filter, kwargs, "Device.open")?;
        let Some(filter) = filter else {
            return Err(PyTypeError::new_err("Device.open() needs a filter, e.g. Device.open(\"/dev/input/event3\")"));
        };
        let mut found = devices_matching(py, Some(&filter))?;
        let info = match found.len() {
            0 => {
                return Err(device_err(Map2Exc::DeviceNotFound, "no input device matches the filter", None, None));
            }
            1 => found.remove(0),
            n => {
                let list: Vec<String> = found.iter().map(|i| format!("  {}", info_repr(i))).collect();
                return Err(PyValueError::new_err(format!(
                    "{n} input devices match the filter, expected exactly one:\n{}",
                    list.join("\n")
                )));
            }
        };
        crate::shutdown::install_signal_handlers(py);
        let backend = backend::input_backend();
        let (dev, grabbed) =
            py.allow_threads(|| reading::open_device(&*backend, &info, mode, true)).map_err(|err| err.to_py())?;

        let shared = DeviceShared::new(info, None, None, None);
        let device = DevicePy::new_py(py, shared.clone())?;
        let ended_device = device.clone_ref(py);
        let ended_shared = shared.clone();
        let on_end = Box::new(move |reason: EndReason| {
            if let EndReason::Error(err) = &reason {
                crate::logging::warn(format!("read error on '{}': {err}", ended_shared.info.path.display()));
            }
            if let EndReason::GrabFailed(err) = &reason {
                crate::logging::warn(err.to_string());
            }
            // Python callbacks never run on a runtime worker
            let spawned = crate::user_code::spawn_map2_thread("map2-device", move || {
                let removed: Vec<_> = {
                    let mut list = lock(&STANDALONE);
                    let (gone, rest) =
                        std::mem::take(&mut *list).into_iter().partition(|(s, _, _)| Arc::ptr_eq(s, &ended_shared));
                    *list = rest;
                    gone
                };
                Python::with_gil(|py| {
                    call_on_disconnect(py, &ended_device);
                    drop(removed);
                });
            });
            if let Err(err) = spawned {
                crate::logging::warn(format!("failed to start a device thread: {err}"));
            }
        });
        let mut task = reading::spawn_device_task(dev, shared.clone(), grabbed, mode, timeouts, on_end);
        task.open_gate();
        lock(&STANDALONE).push((shared, task, device.clone_ref(py).into_any()));
        Ok(device)
    }

    /// The device's DeviceInfo.
    #[getter]
    fn info(&self, py: Python) -> PyResult<PyObject> {
        DeviceInfoPy::new_py(py, self.dinfo().clone())
    }

    /// False once the device was unplugged or closed (final).
    #[getter]
    fn connected(&self) -> bool {
        self.shared().connected.load(Ordering::SeqCst)
    }

    #[getter]
    /// Whether map2 currently grabs the device.
    fn grabbed(&self) -> bool {
        self.shared().grabbed.load(Ordering::SeqCst)
    }

    /// Id of this connection, as seen by mappers.
    #[getter]
    fn source_id(&self) -> u32 {
        self.shared().source.0
    }

    /// Keys currently held on the device (forwarded or not, canonical names), e.g. frozenset({"left_ctrl", "a"}).
    #[getter]
    fn pressed_keys(&self, py: Python) -> PyResult<PyObject> {
        key_name_set(py, self.shared().pressed_keys())
    }

    /// Whether `key` is held on the device. A modifier without a side (`"ctrl"`) matches either side.
    fn is_pressed(&self, key: &str) -> PyResult<bool> {
        let codes = parse_key_codes(key)?;
        Ok(self.shared().pressed_keys().iter().any(|k| codes.contains(k)))
    }

    /// Last value of an absolute axis (e.g. "X", "HAT0X"), or None if the device has no such axis.
    fn abs_value(&self, axis: &str) -> PyResult<Option<i32>> {
        let axis = crate::parse_abs_tag(axis).map_err(|err| PyValueError::new_err(err.to_string()))?;
        Ok(lock(&self.shared().abs).get(&(axis as u16)).copied())
    }

    /// Grabs the device (other programs stop receiving its events): once no key is held (at most
    /// `grab_timeout` later, 2000 ms by default; events keep being forwarded meanwhile), or right away with
    /// `immediately=True`.
    #[pyo3(signature = (*, immediately=false))]
    fn grab(&self, py: Python, immediately: bool) -> PyResult<()> {
        let shared = self.shared().clone();
        shared.grab(Some(py), immediately)
    }

    /// Ungrabs the device. With `release=True`, keys map2 forwarded as held are released first.
    /// Events keep being read and forwarded (like `grab=False`).
    #[pyo3(signature = (release=true))]
    fn ungrab(&self, py: Python, release: bool) -> PyResult<()> {
        let shared = self.shared().clone();
        shared.ungrab(Some(py), release)
    }

    /// Stops reading: releases held keys, ungrabs and closes the device. Idempotent. Waits (at
    /// most `timeout` milliseconds) until that is done, except in a callback, where it returns at once.
    #[pyo3(signature = (timeout=1000.0))]
    fn close(&self, py: Python, timeout: f64) -> PyResult<()> {
        let shared = self.shared().clone();
        let standalone: Vec<_> = {
            let mut list = lock(&STANDALONE);
            let (mine, rest): (Vec<_>, Vec<_>) =
                std::mem::take(&mut *list).into_iter().partition(|(s, _, _)| Arc::ptr_eq(s, &shared));
            *list = rest;
            mine
        };
        shared.stop();
        if crate::user_code::may_wait() {
            let deadline = std::time::Instant::now() + crate::conversions::duration_ms(timeout);
            crate::user_code::wait_until(py, deadline, || !shared.connected.load(Ordering::SeqCst))?;
        }
        drop(standalone);
        Ok(())
    }

    /// Calls `callback(device)` once the device disconnects (after its keys were released).
    fn on_disconnect(&self, py: Python, callback: PyObject) -> PyResult<()> {
        let callback = if callback.bind(py).is_none() {
            None
        } else if callback.bind(py).is_callable() {
            crate::node::callback::reject_async(callback.bind(py), "Device.on_disconnect()")?;
            Some(Arc::new(callback))
        } else {
            return Err(PyTypeError::new_err("on_disconnect expects a callable(device) or None"));
        };
        // the old callback is dropped without the lock held
        let old = std::mem::replace(&mut *lock(&self.shared().on_disconnect), callback);
        drop(old);
        Ok(())
    }

    /// Injects a key sequence as if this device sent it. Characters use the Reader's layout, or the `map2.default()`
    /// one for a device opened with `Device.open()`.
    fn send(&self, py: Python, val: String) -> PyResult<()> {
        let transformer = match &self.shared().transformer {
            Some(transformer) => transformer.clone(),
            None => crate::xkb_transformer_registry::XKB_TRANSFORMER_REGISTRY
                .get(&crate::xkb_transformer_registry::TransformerParams::new(None, None, None, None))
                .map_err(|err| PyValueError::new_err(format!("invalid keyboard layout: {err}")))?,
        };
        let actions = crate::parse_key_sequence(val.as_str(), Some(&transformer))
            .map_err(crate::node::callback::parse_anyhow_to_py)?
            .to_key_actions();
        let hop = crate::hops::start_hop(py);
        self.shared().inject(actions.into_iter().map(|a| a.to_input_ev()).collect(), hop)
    }

    /// Links this device to `node`: its events also go there.
    fn link_to(&self, target: &Bound<PyAny>) -> PyResult<()> {
        (self.link.clone() as Arc<dyn LinkSrc>).py_link_to(target)
    }

    /// Removes the link to `node`; returns whether it existed.
    fn unlink_to(&self, target: &Bound<PyAny>) -> PyResult<bool> {
        (self.link.clone() as Arc<dyn LinkSrc>).py_unlink_to(target)
    }

    /// Removes all of this device's own links.
    fn unlink_to_all(&self) {
        (self.link.clone() as Arc<dyn LinkSrc>).py_unlink_to_all();
    }

    /// The nodes this device is linked to.
    #[getter]
    fn next(&self, py: Python) -> Vec<PyObject> {
        self.link.next().into_iter().map(|v| v.py_object().clone_ref(py).into_any()).collect()
    }

    fn __repr__(&self) -> String {
        let state =
            if self.connected() { if self.grabbed() { "grabbed" } else { "connected" } } else { "disconnected" };
        format!("Device({}, {state})", info_repr(self.dinfo()))
    }
}

#[allow(dead_code)]
fn _assert_key_type(_: EV_KEY) {}

/// Adds the device classes and functions to the module.
pub fn register(m: &Bound<PyModule>) -> PyResult<()> {
    m.add_class::<DeviceInfoPy>()?;
    m.add_class::<DevicePy>()?;
    m.add_function(wrap_pyfunction!(list_devices, m)?)?;
    Ok(())
}
