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
fn edit_distance(a: &str, b: &str) -> usize {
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

/// A Python `timeout` (seconds, float) as a `Duration`, never panicking: negative and NaN mean 0, and
/// anything above a year (including `float("inf")`) is a year, i.e. "forever" while still safe to add to an
/// `Instant`.
pub fn timeout_secs(timeout: f64) -> std::time::Duration {
    const MAX_SECS: f64 = 365.0 * 24.0 * 3600.0;
    let t = if timeout.is_nan() { 0.0 } else { timeout.clamp(0.0, MAX_SECS) };
    std::time::Duration::from_secs_f64(t)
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
        assert_eq!(timeout_secs(1.5), Duration::from_millis(1500));
        assert_eq!(timeout_secs(-1.0), Duration::ZERO);
        assert_eq!(timeout_secs(f64::NAN), Duration::ZERO);
        for t in [f64::INFINITY, 1e20, f64::MAX] {
            let d = timeout_secs(t);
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
