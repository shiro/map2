use crate::routing::*;
use crate::virtual_writer::VirtualWriter;
use crate::window::Window;
use crate::*;
pub use pyo3::Bound as PyBound;
pub use pyo3::PyClass;
pub use pyo3::exceptions::PyRuntimeError;
pub use pyo3::exceptions::PyTypeError;
pub use pyo3::exceptions::PyValueError;
pub use pyo3::prelude::*;
pub use pyo3::types::PyDict;
pub use pyo3::types::PyString;
use tokio::runtime::Runtime;

#[pyclass]
struct PyKey {
    #[pyo3(get, set)]
    code: u32,
    #[pyo3(get, set)]
    value: i32,
}

/// Sets global defaults for nodes created afterwards: the XKB keyboard `model`, `layout`,
/// `variant` and `options` (all `str`; `variant`/`options` may be `None` to clear them).
/// The combination is validated right away (`ValueError` for an unknown layout).
///
/// `max_hops` (int >= 1, default 64; `None` restores the default) is the loop limit, applied right away to every
/// node: an event that passed through this many nodes (counting events sent by callbacks as continuing the event
/// that triggered them) is dropped and reported as `map2.LoopError` (see [`crate::hops`]).
///
/// `max_loop_events` (int >= 1, default 1000; `None` turns the check off) is the breadth guard: how many events
/// that went around a loop one node accepts per burst before it drops the rest of the burst.
///
/// The timing defaults (milliseconds > 0; `None` restores the default), applied right away:
/// `async_timeout` (5000) is how long a node waits for an `async def` callback before cancelling it,
/// `slow_callback` (2000) how long any callback may run before it is reported as slow, and `shutdown_timeout` (1000)
/// the timeout of shutdowns that don't pass one (interpreter exit, `map2.exit()`, `map2.shutdown()`).
#[pyfunction]
#[pyo3(signature = (**options))]
fn default(options: Option<PyBound<PyDict>>) -> PyResult<()> {
    let options: HashMap<String, PyBound<PyAny>> = match options {
        Some(py_dict) => py_dict.extract()?,
        None => HashMap::new(),
    };
    crate::conversions::check_kwargs(
        &options,
        &[
            "model",
            "layout",
            "variant",
            "options",
            "max_hops",
            "max_loop_events",
            "async_timeout",
            "slow_callback",
            "shutdown_timeout",
        ],
        "default",
    )?;
    // a number of milliseconds > 0, or None for the default
    let duration = |key: &str| -> PyResult<Option<Option<std::time::Duration>>> {
        match options.get(key) {
            None => Ok(None),
            Some(v) if v.is_none() => Ok(Some(None)),
            Some(v) => crate::conversions::ms_number(v, key, "default", false).map(|d| Some(Some(d))),
        }
    };
    let (async_timeout, slow_callback, shutdown_timeout) =
        (duration("async_timeout")?, duration("slow_callback")?, duration("shutdown_timeout")?);
    // validated first, applied once everything else succeeded
    let max_hops: Option<Option<u32>> = match options.get("max_hops") {
        None => None,
        Some(v) => Some(if v.is_none() {
            None
        } else {
            let int = if v.downcast::<pyo3::types::PyBool>().is_ok() { None } else { v.extract::<i64>().ok() };
            match int {
                Some(n) if (1..=i64::from(u32::MAX)).contains(&n) => Some(n as u32),
                Some(_) => {
                    return Err(PyValueError::new_err("max_hops must be an int >= 1 (or None for the default, 64)"));
                }
                None => {
                    return Err(PyTypeError::new_err(format!(
                        "max_hops must be an int, not {}",
                        crate::conversions::get_py_type(v)
                    )));
                }
            }
        }),
    };
    let max_loop_events: Option<Option<u32>> = match options.get("max_loop_events") {
        None => None,
        Some(v) if v.is_none() => Some(None),
        Some(v) => {
            let int = if v.downcast::<pyo3::types::PyBool>().is_ok() { None } else { v.extract::<i64>().ok() };
            match int {
                Some(n) if (1..=i64::from(u32::MAX)).contains(&n) => Some(Some(n as u32)),
                Some(_) => {
                    return Err(PyValueError::new_err(
                        "max_loop_events must be an int >= 1 (or None to turn the check off)",
                    ));
                }
                None => {
                    return Err(PyTypeError::new_err(format!(
                        "max_loop_events must be an int, not {}",
                        crate::conversions::get_py_type(v)
                    )));
                }
            }
        }
    };
    // everything but the keyboard layout applies right away to every node
    let apply_runtime_options = || {
        if let Some(max) = max_hops {
            crate::hops::set_max_hops(max);
        }
        if let Some(n) = max_loop_events {
            crate::hops::set_max_loop_events(n);
        }
        if let Some(t) = async_timeout {
            crate::node::async_loop::set_timeout(t);
        }
        if let Some(t) = slow_callback {
            crate::user_code::set_slow_threshold(t);
        }
        if let Some(t) = shutdown_timeout {
            crate::shutdown::set_default_timeout(t);
        }
    };
    const LAYOUT_KEYS: [&str; 4] = ["model", "layout", "variant", "options"];
    if !options.keys().any(|k| LAYOUT_KEYS.contains(&k.as_str())) {
        apply_runtime_options();
        return Ok(());
    }

    let string =
        |key: &str| -> PyResult<Option<String>> { crate::conversions::extract_with_error::<String>(&options, key) };
    let optional = |key: &str| -> PyResult<Option<Option<String>>> {
        match options.get(key) {
            Some(v) if v.is_none() => Ok(Some(None)),
            Some(_) => Ok(Some(string(key)?)),
            None => Ok(None),
        }
    };
    let (model, layout, variant, opts) =
        (string("model")?, string("layout")?, optional("variant")?, optional("options")?);

    let mut params = global::DEFAULT_TRANSFORMER_PARAMS.read().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(model) = model {
        params.model = model;
    }
    if let Some(layout) = layout {
        params.layout = layout;
    }
    if let Some(variant) = variant {
        params.variant = variant;
    }
    if let Some(opts) = opts {
        params.options = opts;
    }
    // fail here rather than in every node created later
    crate::xkb_transformer_registry::XKB_TRANSFORMER_REGISTRY
        .get(&params)
        .map_err(|err| PyValueError::new_err(format!("invalid keyboard layout: {err}")))?;
    *global::DEFAULT_TRANSFORMER_PARAMS.write().unwrap_or_else(|e| e.into_inner()) = params;
    apply_runtime_options();
    Ok(())
}

/// Links nodes in order: `link([a, b, c])` is `a.link_to(b)`, then `b.link_to(c)`.
#[pyfunction]
fn link(py: Python, mut chain: Vec<PyObject>) -> PyResult<()> {
    if chain.len() < 2 {
        return Ok(());
    }

    let chain_len = chain.len();
    let type_err = |idx: usize, what: &str, node: &PyObject| {
        PyTypeError::new_err(format!(
            "expected node at index {idx} to be a {what} node, not {}",
            crate::conversions::get_py_type(node.bind(py))
        ))
    };

    let last_obj = chain.remove(chain_len - 1);
    let last = node_to_link_dst(last_obj.bind(py)).ok_or_else(|| type_err(chain_len - 1, "destination", &last_obj))?;

    let first_obj = chain.remove(0);
    let mut prev = node_to_link_src(first_obj.bind(py)).ok_or_else(|| type_err(0, "source", &first_obj))?;

    let chain = chain
        .into_iter()
        .enumerate()
        .map(|(idx, node)| {
            Ok((
                node_to_link_src(node.bind(py)).ok_or_else(|| type_err(idx + 1, "source/destination", &node))?,
                node_to_link_dst(node.bind(py)).ok_or_else(|| type_err(idx + 1, "source/destination", &node))?,
            ))
        })
        .collect::<Result<Vec<_>, PyErr>>()?;

    for (src, dst) in chain {
        crate::node::routing::connect(&prev, &dst)?;
        prev = src;
    }
    crate::node::routing::connect(&prev, &last)?;

    Ok(())
}

/// Removes the links `link(chain)` created: `unlink([a, b, c])` unlinks a -> b and b -> c.
#[pyfunction]
fn unlink(py: Python, chain: Vec<PyObject>) -> PyResult<()> {
    use itertools::Itertools;

    // the same position checks as link(): every node but the last must be a source, every node but the first a
    // destination (a Writer has no unlink_to, which would otherwise surface as an AttributeError)
    let last = chain.len().saturating_sub(1);
    for (idx, node) in chain.iter().enumerate() {
        let bound = node.bind(py);
        let (is_src, is_dst) = (node_to_link_src(bound).is_some(), node_to_link_dst(bound).is_some());
        let what = match (idx, idx == last) {
            (0, _) if !is_src => Some("source"),
            (_, true) if idx > 0 && !is_dst => Some("destination"),
            (i, false) if i > 0 && !(is_src && is_dst) => Some("source/destination"),
            _ => None,
        };
        if let Some(what) = what {
            return Err(PyTypeError::new_err(format!(
                "expected node at index {idx} to be a {what} node, not {}",
                crate::conversions::get_py_type(bound)
            )));
        }
    }
    for (from, to) in chain.iter().tuple_windows() {
        from.call_method1(py, "unlink_to", (to,))?;
    }

    Ok(())
}

pub fn err_to_py(err: anyhow::Error) -> PyErr {
    PyRuntimeError::new_err(err.to_string())
}

/// map2's async runtime (shared with `pyo3_async_runtimes`). Its threads are map2 threads: they never wait for
/// map2 (see [`crate::user_code`]).
pub fn get_runtime() -> &'static Runtime {
    static RUNTIME: std::sync::OnceLock<Runtime> = std::sync::OnceLock::new();
    if let Some(rt) = RUNTIME.get() {
        return rt;
    }
    let rt = RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("map2-runtime")
            .on_thread_start(crate::user_code::mark_map2_thread)
            .build()
            .expect("failed to start the map2 async runtime")
    });
    // pyo3_async_runtimes shares it (only this function sets its runtime, so a second call is a no-op)
    let _ = pyo3_async_runtimes::tokio::init_with_runtime(rt);
    rt
}

#[pymodule]
fn map2(_py: Python, m: PyBound<PyModule>) -> PyResult<()> {
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add_function(wrap_pyfunction!(default, &m)?)?;
    m.add_function(wrap_pyfunction!(link, &m)?)?;
    m.add_function(wrap_pyfunction!(unlink, &m)?)?;

    crate::error::register(_py, &m)?;
    crate::shutdown::register(_py, &m)?;
    crate::device::py::register(&m)?;
    crate::node::register(&m)?;
    crate::trace::register(_py, &m)?;
    m.add_class::<crate::node::state_py::NodeState>()?;

    m.add_class::<Reader>()?;
    m.add_class::<Watcher>()?;

    m.add_class::<Mapper>()?;
    m.add_class::<TextMapper>()?;
    m.add_class::<ChordMapper>()?;
    m.add_class::<ModifierMapper>()?;

    m.add_class::<Writer>()?;
    m.add_class::<VirtualWriter>()?;

    m.add_class::<Window>()?;

    // [T] map2.testing submodule
    crate::testing::python::register(_py, &m)?;

    // finalizers run by the cyclic GC never wait (see user_code::_gc_phase)
    let gc_phase = wrap_pyfunction!(crate::user_code::_gc_phase, &m)?;
    _py.import("gc")?.getattr("callbacks")?.call_method1("append", (gc_phase,))?;

    // debug aid for hangs, inert unless MAP2_DEBUG_STACKS is set
    crate::debug_stacks::install();
    m.add_function(wrap_pyfunction!(crate::debug_stacks::_debug_dump_stacks, &m)?)?;

    Ok(())
}
