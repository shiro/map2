//! Python callbacks mapped to keys.
//!
//! Signature (the same for Mapper, ModifierMapper, ChordMapper and TextMapper):
//! `callback(key: str, state: str)`, optionally with a keyword-only `ctx` parameter.
//! - `key`: the key name (`"a"`, `"A"`, `"tab"`), for ChordMapper the chord (`"j+k"`), for TextMapper the matched text.
//! - `state`: `"down"`, `"repeat"` or `"up"`. Key callbacks run on every state (decision 2).
//! - Callbacks that accept fewer positional parameters get fewer arguments (`lambda: ...` works).
//! - `ctx` (dict): `node` (node name), `key`, `state`, plus node-specific entries.
//!
//! Return value: `None` (nothing), a key sequence string (emitted on the node's output), or `True` (forward the
//! original event). Any other value, an unparsable string or a raised exception is reported through the background
//! error policy (`map2.on_error`, logging) and the event is dropped; the process keeps running.
//!
//! The callable is classified once, when it is mapped; async generator functions are rejected with `TypeError`.
//!
//! `async def` callbacks (anything that returns a coroutine) are called the same way; the coroutine runs on map2's
//! asyncio loop and the node awaits it, then uses its return value like a regular callback's (see
//! [`super::async_loop`]). The node handles its next event only after the coroutine finished.

use std::sync::Arc;

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple};

use crate::key_primitives::KeyActionWithMods;
use crate::parsing::{ParseFailure, ParsedKeyActionVecExt, parse_key_sequence};
use crate::xkb::XKBTransformer;

pub struct Callback {
    pub obj: PyObject,
    /// how many positional arguments to pass (0..=2)
    pub nargs: u8,
    /// pass `ctx=` as a keyword argument
    pub wants_ctx: bool,
}

/// Raises `TypeError` for `async def` and async generator functions, for callbacks that must be synchronous
/// (hotplug, window, filter, `on_shutdown` and `on_error` callbacks). `what` names the API, e.g. "on_shutdown()".
pub fn reject_async(obj: &Bound<PyAny>, what: &str) -> PyResult<()> {
    let inspect = obj.py().import("inspect")?;
    if inspect.call_method1("iscoroutinefunction", (obj,))?.is_truthy()?
        || inspect.call_method1("isasyncgenfunction", (obj,))?.is_truthy()?
    {
        return Err(pyo3::exceptions::PyTypeError::new_err(format!(
            "{what} doesn't accept async functions; use a regular function (only mapping callbacks may be async)"
        )));
    }
    Ok(())
}

impl std::fmt::Debug for Callback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Callback(nargs={}, ctx={})", self.nargs, self.wants_ctx)
    }
}

impl Callback {
    /// Validates and classifies a Python callable. Raises `TypeError` for non-callables and async generator
    /// functions (`async def` with `yield`).
    pub fn new(obj: &Bound<PyAny>) -> PyResult<Arc<Self>> {
        let py = obj.py();
        if !obj.is_callable() {
            return Err(pyo3::exceptions::PyTypeError::new_err(format!(
                "expected a callable or a key sequence string, got {}",
                obj.get_type().name().map(|n| n.to_string()).unwrap_or_else(|_| "?".to_string())
            )));
        }
        let inspect = py.import("inspect")?;
        if inspect.call_method1("isasyncgenfunction", (obj,))?.is_truthy()? {
            return Err(pyo3::exceptions::PyTypeError::new_err(
                "async generator functions (async def with yield) can't be callbacks; use async def without yield or \
                 a regular function",
            ));
        }

        let (mut nargs, mut wants_ctx) = (2u8, false);
        if let Ok(sig) = inspect.call_method1("signature", (obj,)) {
            let params = sig.getattr("parameters")?.call_method1("values", ())?;
            let parameter = inspect.getattr("Parameter")?;
            let positional_only = parameter.getattr("POSITIONAL_ONLY")?;
            let positional_or_kw = parameter.getattr("POSITIONAL_OR_KEYWORD")?;
            let var_positional = parameter.getattr("VAR_POSITIONAL")?;
            let keyword_only = parameter.getattr("KEYWORD_ONLY")?;
            let var_keyword = parameter.getattr("VAR_KEYWORD")?;
            let empty = parameter.getattr("empty")?;
            let mut count = 0u32;
            let mut required = 0u32;
            let mut varargs = false;
            // `map2.exit` or `map2.reset_all`: their optional arguments aren't meant for a key and a state
            let builtin = obj.is_instance_of::<pyo3::types::PyCFunction>();
            let mut required_kw: Vec<String> = Vec::new();
            for p in params.try_iter()? {
                let p = p?;
                let kind = p.getattr("kind")?;
                let name: String = p.getattr("name")?.extract()?;
                let has_default = !p.getattr("default")?.is(&empty);
                if kind.eq(&positional_only)? || kind.eq(&positional_or_kw)? {
                    if name == "ctx" {
                        wants_ctx = true;
                    } else {
                        count += 1;
                        if !has_default {
                            required += 1;
                        }
                    }
                } else if kind.eq(&var_positional)? {
                    varargs = true;
                } else if kind.eq(&keyword_only)? && name == "ctx" || kind.eq(&var_keyword)? {
                    wants_ctx = true;
                } else if kind.eq(&keyword_only)? && !has_default {
                    required_kw.push(name);
                }
            }
            if required > 2 {
                return Err(pyo3::exceptions::PyTypeError::new_err(format!(
                    "callback takes {required} required positional parameters, but map2 passes at most 2 \
                     (key, state); give the extra parameters defaults or remove them"
                )));
            }
            if !required_kw.is_empty() {
                return Err(pyo3::exceptions::PyTypeError::new_err(format!(
                    "callback has required keyword-only parameter(s) {}, but map2 only passes 'ctx' as a keyword; \
                     give them defaults or remove them",
                    required_kw.join(", ")
                )));
            }
            nargs = if varargs { 2 } else { if builtin { required } else { count }.min(2) as u8 };
        }
        // the function or object that a functools.partial calls
        let partial = py.import("functools")?.getattr("partial")?;
        let mut target = obj.clone();
        while target.is_instance(&partial)? {
            target = target.getattr("func")?;
        }
        let is_async = |f: &Bound<PyAny>| inspect.call_method1("iscoroutinefunction", (f,))?.is_truthy();
        // an object with `async def __call__`; looked up on the type and, like for a call, bound if it can be (it can
        // be a property), else used as it is (a functools.partial before Python 3.13, an AsyncMock)
        let has_async_call = |f: &Bound<PyAny>| {
            let ty = f.get_type();
            let call = ty.getattr("__call__")?;
            match call.get_type().getattr("__get__") {
                Ok(get) => is_async(&get.call1((&call, f, &ty))?),
                Err(_) => is_async(&call),
            }
        };
        if is_async(&target)? || has_async_call(&target).unwrap_or(false) {
            // now rather than at the first key: importing asyncio takes a while, and fails once the main thread ended
            super::async_loop::load(py)?;
        }
        Ok(Arc::new(Self { obj: obj.clone().unbind(), nargs, wants_ctx }))
    }
}

/// What the callback asked for.
#[derive(Debug, Clone, Default)]
pub enum CallbackReturn {
    #[default]
    Nothing,
    /// emit this sequence on the output side
    Seq(Vec<KeyActionWithMods>),
    /// forward the original event
    PassThrough,
}

/// Arguments and context of one callback invocation.
#[derive(Debug, Clone)]
pub struct CallInfo {
    pub node_name: String,
    pub key: String,
    pub state: &'static str,
    /// for relative/absolute handlers: the event value, passed instead of `state`
    pub value: Option<i32>,
    /// extra `ctx` entries (string values)
    pub extra: Vec<(&'static str, String)>,
    /// hop count of the event the callback runs for: events the callback injects start at `hop + 1` (see
    /// [`crate::hops`])
    pub hop: crate::hops::Hop,
}

impl CallInfo {
    pub fn describe(&self) -> String {
        match self.value {
            // axis handlers have a value instead of a key state
            Some(v) if self.state.is_empty() => format!("callback of '{}' for '{}' ({v})", self.node_name, self.key),
            _ => format!("callback of '{}' for '{}' ({})", self.node_name, self.key, self.state),
        }
    }

    fn ctx<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let d = PyDict::new(py);
        d.set_item("node", &self.node_name)?;
        d.set_item("key", &self.key)?;
        d.set_item("state", self.state)?;
        if let Some(v) = self.value {
            d.set_item("value", v)?;
        }
        for (k, v) in &self.extra {
            d.set_item(*k, v)?;
        }
        Ok(d)
    }
}

/// Converts a parse failure to `map2.ParseError`.
pub fn parse_failure_to_py(err: &ParseFailure) -> PyErr {
    crate::error::parse_error(err.message(), &err.input, Some(err.position()), err.hint())
}

/// Converts an `anyhow` error from the parsing API to a Python exception (`map2.ParseError` when possible).
pub fn parse_anyhow_to_py(err: anyhow::Error) -> PyErr {
    match err.downcast::<ParseFailure>() {
        Ok(f) => parse_failure_to_py(&f),
        Err(err) => match err.downcast::<PyErr>() {
            Ok(e) => e,
            Err(err) => crate::error::map2_err(crate::error::Map2Exc::ParseError, err.to_string()),
        },
    }
}

/// Parses a callback's return value.
pub(super) fn parse_return(py: Python, ret: PyObject, transformer: &XKBTransformer) -> PyResult<CallbackReturn> {
    let ret = ret.bind(py);
    if ret.is_none() {
        return Ok(CallbackReturn::Nothing);
    }
    if let Ok(b) = ret.downcast::<pyo3::types::PyBool>() {
        return Ok(if b.is_true() { CallbackReturn::PassThrough } else { CallbackReturn::Nothing });
    }
    if let Ok(s) = ret.extract::<String>() {
        let seq = parse_key_sequence(&s, Some(transformer)).map_err(parse_anyhow_to_py)?;
        return Ok(CallbackReturn::Seq(seq.to_key_actions_with_mods()));
    }
    if ret.hasattr("__await__").unwrap_or(false) {
        return Err(pyo3::exceptions::PyTypeError::new_err(format!(
            "callback returned an awaitable of type '{}' that isn't a coroutine; use an async def callback (map2 \
             awaits the coroutine it returns)",
            ret.get_type().name().map(|n| n.to_string()).unwrap_or_else(|_| "?".to_string())
        )));
    }
    Err(pyo3::exceptions::PyTypeError::new_err(format!(
        "callback returned a value of type '{}'; expected None, a key sequence string or True",
        ret.get_type().name().map(|n| n.to_string()).unwrap_or_else(|_| "?".to_string())
    )))
}

/// The outcome of [`call_blocking`].
pub enum Called {
    Ready(CallbackReturn),
    /// an `async def` callback: its coroutine is running on the asyncio loop
    Pending(super::async_loop::Pending),
}

/// Calls the callback synchronously (the caller must not hold locks). Errors are reported, never propagated.
/// Runs as user code: map2 calls made by the callback don't wait (see [`crate::user_code`]). A returned coroutine is
/// scheduled on the asyncio loop: await the receiver for its result.
pub fn call_blocking(cb: &Callback, info: &CallInfo, transformer: &Arc<XKBTransformer>) -> Called {
    let _scope = crate::user_code::enter_event(|| info.describe(), info.hop.saturating_add(1));
    Python::with_gil(|py| {
        let result = (|| -> PyResult<Called> {
            let all: [PyObject; 2] = [
                info.key.as_str().into_pyobject(py)?.into_any().unbind(),
                match info.value {
                    Some(v) => v.into_pyobject(py)?.into_any().unbind(),
                    None => info.state.into_pyobject(py)?.into_any().unbind(),
                },
            ];
            let args = PyTuple::new(py, &all[..cb.nargs as usize])?;
            let kwargs = if cb.wants_ctx {
                let kw = PyDict::new(py);
                kw.set_item("ctx", info.ctx(py)?)?;
                Some(kw)
            } else {
                None
            };
            let ret = cb.obj.call(py, args, kwargs.as_ref())?;
            if super::async_loop::is_coroutine(ret.bind(py))? {
                return Ok(Called::Pending(super::async_loop::schedule(py, ret.bind(py), info, transformer)?));
            }
            parse_return(py, ret, transformer).map(Called::Ready)
        })();
        match result {
            Ok(r) => r,
            Err(err) => {
                report_error(py, err, info);
                Called::Ready(CallbackReturn::Nothing)
            }
        }
    })
}

/// Reports a background error raised by a callback (testing capture, `map2.on_error`, logging).
pub fn report_error(py: Python, err: PyErr, info: &CallInfo) {
    let ctx = info.ctx(py).ok().map(|d| d.into_any().unbind());
    crate::error::report_callback_error_ctx(py, err, &info.describe(), ctx);
}

/// Runs the callback and waits for it without blocking the async runtime; for an `async def` callback, also awaits
/// its coroutine (without occupying a thread or holding the GIL).
///
/// On the multi-threaded runtime (always the case for node tasks) the callback runs right here with
/// `block_in_place`: tokio hands this worker's other tasks to another thread first, so a callback that waits for the
/// GIL or blocks doesn't stall them, and the node task continues on this thread afterwards. That saves two thread
/// hand-offs per call compared to `spawn_blocking`, which dominated the latency of a trivial callback. Runtime
/// workers are map2 threads, so the no-wait rule applies to the callback as before. Elsewhere (a current-thread
/// runtime, e.g. in unit tests) it falls back to `spawn_blocking`.
pub async fn call(cb: Arc<Callback>, info: CallInfo, transformer: Arc<XKBTransformer>) -> CallbackReturn {
    let multi_thread = tokio::runtime::Handle::try_current()
        .map(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread)
        .unwrap_or(false);
    // the description is only needed if the call panics
    let res = if multi_thread {
        tokio::task::block_in_place(|| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call_blocking(&cb, &info, &transformer)))
        })
        .map_err(|panic| {
            let msg = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            (info.describe(), format!("panicked with message {msg:?}"))
        })
    } else {
        let describe = info.describe();
        tokio::task::spawn_blocking(move || call_blocking(&cb, &info, &transformer))
            .await
            .map_err(|e| (describe, e.to_string()))
    };
    match res {
        Ok(Called::Ready(r)) => r,
        Ok(Called::Pending(pending)) => super::async_loop::await_result(pending).await,
        Err((describe, err)) => {
            crate::testing::stats::record_panic_global();
            crate::logging::warn(format!("{describe} panicked: {err}"));
            CallbackReturn::Nothing
        }
    }
}
