use crate::python::*;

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
