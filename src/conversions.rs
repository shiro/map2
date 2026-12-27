use crate::python::*;
use crate::*;

/// A trait to provide type name strings for error messages
pub trait TypeName {
    fn type_name() -> &'static str;
}

impl TypeName for String {
    fn type_name() -> &'static str {
        "str"
    }
}

impl TypeName for i32 {
    fn type_name() -> &'static str {
        "int"
    }
}

impl TypeName for i64 {
    fn type_name() -> &'static str {
        "int"
    }
}

impl TypeName for f32 {
    fn type_name() -> &'static str {
        "float"
    }
}

impl TypeName for f64 {
    fn type_name() -> &'static str {
        "float"
    }
}

impl TypeName for bool {
    fn type_name() -> &'static str {
        "bool"
    }
}

impl<T> TypeName for Vec<T> {
    fn type_name() -> &'static str {
        "list"
    }
}

impl<K, V> TypeName for std::collections::HashMap<K, V> {
    fn type_name() -> &'static str {
        "dict"
    }
}

pub fn get_py_type(value: &Bound<PyAny>) -> String {
    value.get_type().name().map_or("unknown".to_string(), |s| s.to_string())
}

/// Generic function to extract a value from a HashMap with improved error messages
pub fn extract_with_error<T>(options: &HashMap<String, Bound<PyAny>>, key: &str) -> PyResult<Option<T>>
where
    T: for<'py> FromPyObject<'py> + TypeName,
{
    match options.get(key) {
        Some(value) => {
            let extracted = value.extract::<T>().map_err(|_err| ApplicationError::InvalidNamedInputType {
                name: key.to_string(),
                actual_type: get_py_type(value),
                expected_type: T::type_name().to_string(),
            })?;
            Ok(Some(extracted))
        }
        None => Ok(None),
    }
}

/// Levenshtein distance, for "did you mean" hints.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// A Python duration in milliseconds (`timeout=500`, `float` allowed) as a `Duration`, never panicking: negative
/// and NaN mean 0, and anything above a year (including `float("inf")`) is a year, i.e. "forever" while still safe
/// to add to an `Instant`.
pub fn duration_ms(ms: f64) -> std::time::Duration {
    const MAX_MS: f64 = 365.0 * 24.0 * 3600.0 * 1000.0;
    let ms = if ms.is_nan() { 0.0 } else { ms.clamp(0.0, MAX_MS) };
    std::time::Duration::from_secs_f64(ms / 1000.0)
}

/// A duration for messages, in milliseconds: `"1000 ms"`, `"0.5 ms"`.
pub fn fmt_ms(d: std::time::Duration) -> String {
    let ms = d.as_secs_f64() * 1000.0;
    if (ms - ms.round()).abs() < 1e-6 { format!("{} ms", ms.round() as u64) } else { format!("{ms:.1} ms") }
}

/// A duration given as a number of milliseconds (an int or float, not a bool), e.g. `grab_timeout=2000`.
/// `TypeError` for other types, `ValueError` for negative, NaN or infinite values (and for 0 unless `allow_zero`).
pub fn ms_number(value: &Bound<PyAny>, key: &str, ctor: &str, allow_zero: bool) -> PyResult<std::time::Duration> {
    let ms = if value.downcast::<pyo3::types::PyBool>().is_ok() { None } else { value.extract::<f64>().ok() };
    let Some(ms) = ms else {
        return Err(PyTypeError::new_err(format!(
            "{ctor}(): '{key}' expects a number of milliseconds, not {}",
            get_py_type(value)
        )));
    };
    let valid = ms.is_finite() && if allow_zero { ms >= 0.0 } else { ms > 0.0 };
    if !valid {
        let bound = if allow_zero { ">= 0" } else { "> 0" };
        return Err(PyValueError::new_err(format!(
            "{ctor}(): '{key}' must be a finite number of milliseconds {bound}, got {ms}"
        )));
    }
    Ok(duration_ms(ms))
}

/// [`ms_number`] for an optional keyword argument: missing or `None` gives `default`.
pub fn ms_kwarg(
    options: &HashMap<String, Bound<PyAny>>,
    key: &str,
    ctor: &str,
    allow_zero: bool,
    default: std::time::Duration,
) -> PyResult<std::time::Duration> {
    match options.get(key).filter(|v| !v.is_none()) {
        Some(v) => ms_number(v, key, ctor, allow_zero),
        None => Ok(default),
    }
}

/// A duration given as a whole number of milliseconds (`tap_duration=50`), at least `min`.
pub fn ms_value(ms: i64, key: &str, ctor: &str, min: i64) -> PyResult<std::time::Duration> {
    if ms < min {
        return Err(PyValueError::new_err(format!("{ctor}(): '{key}' must be >= {min} (milliseconds), got {ms}")));
    }
    Ok(std::time::Duration::from_millis(ms as u64))
}

/// The closest candidate to `word`, if it is close enough to be a likely typo.
pub fn suggest<'a>(word: &str, candidates: &[&'a str]) -> Option<&'a str> {
    candidates
        .iter()
        .map(|c| (edit_distance(word, c), *c))
        .filter(|(d, c)| *d <= 2.max(c.len() / 3))
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

/// Raises `TypeError` for any kwarg not in `allowed`, with a "did you mean" hint.
pub fn check_kwargs(options: &HashMap<String, Bound<PyAny>>, allowed: &[&str], ctor: &str) -> PyResult<()> {
    let mut unknown: Vec<&String> = options.keys().filter(|k| !allowed.contains(&k.as_str())).collect();
    unknown.sort();
    if let Some(key) = unknown.first() {
        let hint = suggest(key, allowed).map(|s| format!(" (did you mean '{s}'?)")).unwrap_or_default();
        if allowed.is_empty() {
            return Err(PyTypeError::new_err(format!("{ctor}() takes no keyword arguments (got '{key}')")));
        }
        return Err(PyTypeError::new_err(format!(
            "{ctor}() got an unexpected keyword argument '{key}'{hint}; valid arguments: {}",
            allowed.join(", ")
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeouts_never_panic() {
        use std::time::{Duration, Instant};
        assert_eq!(duration_ms(1500.0), Duration::from_millis(1500));
        assert_eq!(duration_ms(0.5), Duration::from_micros(500));
        assert_eq!(fmt_ms(Duration::from_millis(1000)), "1000 ms");
        assert_eq!(fmt_ms(Duration::from_micros(500)), "0.5 ms");
        assert_eq!(duration_ms(-1.0), Duration::ZERO);
        assert_eq!(duration_ms(f64::NAN), Duration::ZERO);
        for t in [f64::INFINITY, 1e20, f64::MAX] {
            let d = duration_ms(t);
            assert_eq!(d, Duration::from_secs(365 * 24 * 3600));
            let _ = Instant::now() + d;
        }
    }

    #[test]
    fn suggestions() {
        assert_eq!(suggest("filter", &["filters", "name"]), Some("filters"));
        assert_eq!(suggest("nmae", &["filters", "name"]), Some("name"));
        assert_eq!(suggest("zzzzzzzz", &["filters", "name"]), None);
    }
}
