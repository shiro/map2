use crate::device::backend::DeviceInfo;
use crate::python::*;
use pyo3::types::PyList;

/// The dict passed to hotplug callbacks and returned by `Reader.devices` / `Watcher.devices`.
///
/// Keys: `path`, `sys_path`, `properties` (as in 2.x), plus `name`, `phys`, `uniq` (str or None),
/// `vendor`, `product`, `bustype`, `version` (int) and `kinds` (list of str, e.g. `["keyboard"]`).
pub fn device_info_to_py(py: Python, info: &DeviceInfo) -> PyObject {
    let build = || -> PyResult<Bound<PyDict>> {
        let d = PyDict::new(py);
        d.set_item("path", info.path.to_string_lossy().to_string())?;
        d.set_item("sys_path", info.sys_path.to_string_lossy().to_string())?;
        let properties = PyDict::new(py);
        for (key, value) in &info.properties {
            properties.set_item(key, value)?;
        }
        d.set_item("properties", properties)?;
        d.set_item("name", info.name.clone())?;
        d.set_item("phys", info.phys.clone())?;
        d.set_item("uniq", info.uniq.clone())?;
        d.set_item("vendor", info.vendor)?;
        d.set_item("product", info.product)?;
        d.set_item("bustype", info.bustype)?;
        d.set_item("version", info.version)?;
        d.set_item("kinds", PyList::new(py, info.kinds())?)?;
        Ok(d)
    };
    match build() {
        Ok(d) => d.into_any().unbind(),
        Err(_) => py.None(),
    }
}

pub struct PyRegex {
    inner: PyObject,
}

impl PyRegex {
    pub fn is_match(&self, py: Python, needle: &str) -> bool {
        match self.inner.call_method(py, "search", (needle,), None) {
            Ok(v) => !v.is_none(py),
            Err(_) => false,
        }
    }
}

impl<'source> FromPyObject<'source> for PyRegex {
    fn extract_bound(ob: &Bound<'source, PyAny>) -> PyResult<Self> {
        let py = ob.py();
        let pattern_type = py.import("re")?.getattr("Pattern")?;
        if ob.is_instance(&pattern_type)? {
            Ok(PyRegex { inner: ob.clone().unbind() })
        } else {
            Err(PyTypeError::new_err("Expected a Python 're.Pattern' object"))
        }
    }
}
