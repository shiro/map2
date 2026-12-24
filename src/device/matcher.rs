//! Device filters: which devices a Reader opens or a Watcher reports.
//!
//! ```python
//! filter="/dev/input/event3"                          # exact path (symlinks are resolved)
//! filter=re.compile("Keychron")                         # device name (search)
//! filter={"name": re.compile("Keychron"), "kind": "keyboard"}
//! filter=lambda info: "Gaming" in info.name             # callable(DeviceInfo) -> bool
//! filter=[..., ...]                                     # any of them
//! ```
//! A list matches if any filter matches. Within a dict matcher all keys must match. Unknown
//! keys and empty matchers raise `TypeError` (an empty matcher would match every device).

use std::path::PathBuf;

use pyo3::types::PyList;

use crate::conversions::{get_py_type, suggest};
use crate::device::backend::{DEVICE_KINDS, DeviceInfo};
use crate::device::virtual_input_device::canonicalize_device_path;
use crate::python::*;
use crate::python_util::PyRegex;

pub const MATCHER_KEYS: &[&str] =
    &["path", "name", "phys", "uniq", "vendor", "product", "bustype", "kind", "properties"];

pub enum MatcherValue {
    Str(String),
    Regex(PyRegex),
}

impl MatcherValue {
    pub fn is_match(&self, input: &str) -> bool {
        match self {
            MatcherValue::Str(s) => s == input,
            MatcherValue::Regex(r) => Python::with_gil(|py| r.is_match(py, input)),
        }
    }

    fn extract(key: &str, ob: &Bound<PyAny>) -> PyResult<Self> {
        if let Ok(regex) = ob.extract::<PyRegex>() {
            return Ok(MatcherValue::Regex(regex));
        }
        if let Ok(string) = ob.extract::<String>() {
            return Ok(MatcherValue::Str(string));
        }
        Err(PyTypeError::new_err(format!(
            "device filter key '{key}' expects a str or re.Pattern, not {}",
            get_py_type(ob)
        )))
    }
}

#[derive(Default)]
pub struct DeviceMatcher {
    pub path: Option<MatcherValue>,
    pub name: Option<MatcherValue>,
    pub phys: Option<MatcherValue>,
    pub uniq: Option<MatcherValue>,
    pub vendor: Option<u16>,
    pub product: Option<u16>,
    pub bustype: Option<u16>,
    pub kind: Option<String>,
    pub properties: Option<Vec<(String, MatcherValue)>>,
}

fn opt_match(m: &Option<MatcherValue>, value: Option<&str>) -> bool {
    match m {
        None => true,
        Some(m) => value.is_some_and(|v| m.is_match(v)),
    }
}

impl DeviceMatcher {
    pub fn is_match(&self, info: &DeviceInfo) -> bool {
        self.vendor.is_none_or(|v| v == info.vendor)
            && self.product.is_none_or(|v| v == info.product)
            && self.bustype.is_none_or(|v| v == info.bustype)
            && self.kind.as_ref().is_none_or(|k| info.kinds().contains(&k.as_str()))
            && opt_match(&self.path, info.path.to_str())
            && opt_match(&self.name, info.name.as_deref())
            && opt_match(&self.phys, info.phys.as_deref())
            && opt_match(&self.uniq, info.uniq.as_deref())
            && self.properties.as_ref().is_none_or(|props| {
                props.iter().all(|(key, pattern)| info.properties.get(key).is_some_and(|v| pattern.is_match(v)))
            })
    }

    fn is_empty(&self) -> bool {
        self.path.is_none()
            && self.name.is_none()
            && self.phys.is_none()
            && self.uniq.is_none()
            && self.vendor.is_none()
            && self.product.is_none()
            && self.bustype.is_none()
            && self.kind.is_none()
            && self.properties.is_none()
    }

    /// Sets one key; `key` must be one of [`MATCHER_KEYS`].
    pub fn set(&mut self, key: &str, value: &Bound<PyAny>) -> PyResult<()> {
        let int = |value: &Bound<PyAny>| -> PyResult<u16> {
            value.extract::<u16>().map_err(|_| {
                PyTypeError::new_err(format!(
                    "device filter key '{key}' expects an int in 0..=0xffff, not {}",
                    get_py_type(value)
                ))
            })
        };
        match key {
            "path" => {
                self.path = Some(match MatcherValue::extract(key, value)? {
                    MatcherValue::Str(s) => MatcherValue::Str(canonicalize_device_path(&s).to_string_lossy().into()),
                    v => v,
                })
            }
            "name" => self.name = Some(MatcherValue::extract(key, value)?),
            "phys" => self.phys = Some(MatcherValue::extract(key, value)?),
            "uniq" => self.uniq = Some(MatcherValue::extract(key, value)?),
            "vendor" => self.vendor = Some(int(value)?),
            "product" => self.product = Some(int(value)?),
            "bustype" => self.bustype = Some(int(value)?),
            "kind" => {
                let kind = value.extract::<String>().map_err(|_| {
                    PyTypeError::new_err(format!("device filter key 'kind' expects a str, not {}", get_py_type(value)))
                })?;
                let kinds: Vec<&str> = DEVICE_KINDS.iter().map(|(_, k)| *k).collect();
                if !kinds.contains(&kind.as_str()) {
                    return Err(PyValueError::new_err(format!(
                        "unknown device kind '{kind}', expected one of: {}",
                        kinds.join(", ")
                    )));
                }
                self.kind = Some(kind);
            }
            "properties" => {
                let dict = value.downcast::<PyDict>().map_err(|_| {
                    PyTypeError::new_err(format!(
                        "device filter key 'properties' expects a dict, not {}",
                        get_py_type(value)
                    ))
                })?;
                if dict.is_empty() {
                    return Err(PyTypeError::new_err(
                        "device filter key 'properties' must not be empty (it would match every device)",
                    ));
                }
                let mut props = vec![];
                for (k, v) in dict.iter() {
                    let k: String = k
                        .extract()
                        .map_err(|_| PyTypeError::new_err("device filter 'properties' keys must be strings"))?;
                    props.push((k.clone(), MatcherValue::extract(&k, &v)?));
                }
                self.properties = Some(props);
            }
            _ => return Err(unknown_key_error(key)),
        }
        Ok(())
    }

    fn from_dict(dict: &Bound<PyDict>) -> PyResult<Self> {
        let mut matcher = DeviceMatcher::default();
        for (key, value) in dict.iter() {
            let key: String = key.extract().map_err(|_| PyTypeError::new_err("device filter keys must be strings"))?;
            matcher.set(&key, &value)?;
        }
        if matcher.is_empty() {
            return Err(PyTypeError::new_err(
                "empty device filter: it would match every input device; use e.g. {\"name\": ...} or \
                 {\"kind\": \"keyboard\"}",
            ));
        }
        Ok(matcher)
    }
}

fn unknown_key_error(key: &str) -> PyErr {
    let hint = suggest(key, MATCHER_KEYS).map(|s| format!(" (did you mean '{s}'?)")).unwrap_or_default();
    PyTypeError::new_err(format!("unknown device filter key '{key}'{hint}; valid keys: {}", MATCHER_KEYS.join(", ")))
}

pub enum DeviceFilter {
    Matcher(DeviceMatcher),
    /// `callable(DeviceInfo) -> bool`
    Callable(Py<PyAny>),
    /// Matches if any matches (a list in `filter=`).
    Any(Vec<DeviceFilter>),
    /// Matches if all match.
    All(Vec<DeviceFilter>),
}

impl DeviceFilter {
    /// Must be called without any lock held: matchers with regexes or callables take the GIL.
    pub fn is_match(&self, info: &DeviceInfo) -> bool {
        match self {
            DeviceFilter::Matcher(m) => m.is_match(info),
            DeviceFilter::Callable(cb) => Python::with_gil(|py| {
                let _scope = crate::testing::errors::callback_scope();
                let res =
                    crate::device::py::DeviceInfoPy::new_py(py, info.clone()).and_then(|arg| cb.call1(py, (arg,)));
                match res.and_then(|ret| ret.bind(py).is_truthy()) {
                    Ok(v) => v,
                    Err(err) => {
                        // a filter that raises counts as "no match"
                        crate::error::report_callback_error(py, err, "device filter");
                        false
                    }
                }
            }),
            DeviceFilter::Any(filters) => filters.iter().any(|f| f.is_match(info)),
            DeviceFilter::All(filters) => filters.iter().all(|f| f.is_match(info)),
        }
    }
}

fn parse_one(item: &Bound<PyAny>) -> PyResult<DeviceFilter> {
    if let Ok(path) = item.extract::<String>() {
        let path: PathBuf = canonicalize_device_path(&path);
        return Ok(DeviceFilter::Matcher(DeviceMatcher {
            path: Some(MatcherValue::Str(path.to_string_lossy().into())),
            ..Default::default()
        }));
    }
    if let Ok(dict) = item.downcast::<PyDict>() {
        return Ok(DeviceFilter::Matcher(DeviceMatcher::from_dict(dict)?));
    }
    if let Ok(regex) = item.extract::<PyRegex>() {
        // a bare pattern matches the device name
        return Ok(DeviceFilter::Matcher(DeviceMatcher {
            name: Some(MatcherValue::Regex(regex)),
            ..Default::default()
        }));
    }
    if item.is_callable() {
        return Ok(DeviceFilter::Callable(item.clone().unbind()));
    }
    Err(PyTypeError::new_err(format!(
        "invalid device filter of type {}: expected a path str, a re.Pattern (matched against the device name), a \
         dict or a callable(DeviceInfo) -> bool",
        get_py_type(item)
    )))
}

/// Parses the `filter=` argument: a single filter or a list/tuple of filters (any of them).
pub fn parse_device_filter(filter: &Bound<PyAny>) -> PyResult<DeviceFilter> {
    if filter.downcast::<PyList>().is_ok() || filter.downcast::<pyo3::types::PyTuple>().is_ok() {
        let items: Vec<Bound<PyAny>> = filter.try_iter()?.collect::<PyResult<_>>()?;
        if items.is_empty() {
            return Err(PyTypeError::new_err("'filter' must not be an empty list"));
        }
        let mut filters: Vec<DeviceFilter> = items.iter().map(parse_one).collect::<PyResult<_>>()?;
        Ok(if filters.len() == 1 { filters.remove(0) } else { DeviceFilter::Any(filters) })
    } else {
        parse_one(filter)
    }
}

/// Device-matching kwargs that are not accepted (devices are only chosen with `filter=`).
const REMOVED_SHORTCUTS: &[&str] = &["name", "kind", "vendor", "product", "path"];

/// Rejects the removed filter shortcut kwargs (`kind=`, `vendor=`, ...) and `node_name=` with a
/// `TypeError` that shows the `filter=` equivalent. With `name_is_node_name`, `name=` is the node's
/// own name and only rejected when it isn't a `str` (e.g. a `re.Pattern` meant as a device filter).
pub fn reject_removed_kwargs(
    options: &std::collections::HashMap<String, Bound<PyAny>>,
    ctor: &str,
    name_is_node_name: bool,
) -> PyResult<()> {
    if options.contains_key("node_name") {
        return Err(PyTypeError::new_err(format!(
            "{ctor}() got an unexpected keyword argument 'node_name': the node's own name is name= in map2 3.0"
        )));
    }
    for key in REMOVED_SHORTCUTS {
        let Some(value) = options.get(*key) else { continue };
        if *key == "name" && name_is_node_name {
            if value.downcast::<pyo3::types::PyString>().is_ok() || value.is_none() {
                continue;
            }
            return Err(PyTypeError::new_err(format!(
                "{ctor}(name=...) is the node's own name and expects a str, not {}; to match devices by name \
                 use filter=re.compile(...) or filter={{\"name\": ...}}",
                crate::conversions::get_py_type(value)
            )));
        }
        return Err(PyTypeError::new_err(format!(
            "{ctor}() got an unexpected keyword argument '{key}': devices are chosen with filter= only; \
             use filter={{\"{key}\": ...}} instead"
        )));
    }
    Ok(())
}

/// The device filter of a constructor: `filter=` (or the deprecated `filters=`). `None` if not given.
pub fn filter_from_kwargs(
    py: Python,
    options: &std::collections::HashMap<String, Bound<PyAny>>,
    ctor: &str,
) -> PyResult<Option<DeviceFilter>> {
    let explicit = match (options.get("filter"), options.get("filters")) {
        (Some(_), Some(_)) => {
            return Err(PyTypeError::new_err(format!(
                "{ctor}() got both 'filter' and 'filters'; use 'filter' ('filters' is deprecated)"
            )));
        }
        (Some(f), None) => Some(f),
        (None, Some(f)) => {
            let category = py.get_type::<pyo3::exceptions::PyDeprecationWarning>();
            let msg = std::ffi::CString::new(format!("{ctor}(filters=...) is deprecated, use {ctor}(filter=...)"))
                .unwrap_or_default();
            PyErr::warn(py, &category, &msg, 1)?;
            Some(f)
        }
        (None, None) => None,
    };
    explicit.filter(|f| !f.is_none()).map(parse_device_filter).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn info() -> DeviceInfo {
        let mut props = BTreeMap::new();
        props.insert("NAME".into(), "\"Keychron K2\"".into());
        props.insert("PRODUCT".into(), "3/5ac/24f/111".into());
        props.insert("ID_INPUT_KEYBOARD".into(), "1".into());
        DeviceInfo::from_properties("/dev/input/event3".into(), "/sys/x/event3".into(), props)
    }

    #[test]
    fn matcher_fields() {
        let i = info();
        let m = DeviceMatcher { vendor: Some(0x5ac), kind: Some("keyboard".into()), ..Default::default() };
        assert!(m.is_match(&i));
        let m = DeviceMatcher { kind: Some("mouse".into()), ..Default::default() };
        assert!(!m.is_match(&i));
        let m = DeviceMatcher { name: Some(MatcherValue::Str("Keychron K2".into())), ..Default::default() };
        assert!(m.is_match(&i));
        let m = DeviceMatcher { phys: Some(MatcherValue::Str("x".into())), ..Default::default() };
        assert!(!m.is_match(&i), "missing field never matches");
        let m = DeviceMatcher {
            path: Some(MatcherValue::Str("/dev/input/event3".into())),
            properties: Some(vec![("ID_INPUT_KEYBOARD".into(), MatcherValue::Str("1".into()))]),
            ..Default::default()
        };
        assert!(m.is_match(&i));
        assert!(DeviceMatcher::default().is_empty());
    }
}
