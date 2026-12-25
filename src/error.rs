//! map2's Python exception hierarchy and the error helpers used across the crate.
//!
//! ```text
//! map2.Error(Exception)
//! ├── map2.ParseError(Error, ValueError)              .input .position .hint
//! ├── map2.DeviceError(Error, OSError)                .errno .strerror .filename .path
//! │   ├── map2.DeviceNotFound
//! │   ├── map2.DevicePermissionError(DeviceError, PermissionError)
//! │   ├── map2.DeviceBusy
//! │   └── map2.DeviceDisconnected
//! ├── map2.BackendUnavailable(Error, RuntimeError)
//! ├── map2.NodeClosed(Error, RuntimeError)
//! ├── map2.Timeout(Error, TimeoutError)
//! └── map2.LoopError(Error)
//! ```
//!
//! pyo3's `create_exception!` supports a single base only, so the classes are defined in Python
//! (see `EXCEPTIONS_PY`) once per interpreter and looked up by [`Map2Exc`]. All constructors here
//! are usable without holding the GIL (they acquire it).

use std::io;
use std::path::Path;

use pyo3::sync::GILOnceCell;
use pyo3::types::PyType;
use thiserror::Error;

use crate::python::*;

const EXCEPTIONS_PY: &str = r#"
class Error(Exception):
    """Base class of all map2 errors."""


class ParseError(Error, ValueError):
    """A key, key sequence or other string argument could not be parsed.

    Attributes: ``input`` (the full string), ``position`` (0-based character offset of the problem,
    or None) and ``hint`` (a suggestion such as "did you mean 'leftmeta'?", or None).
    """

    def __init__(self, message, input=None, position=None, hint=None):
        super().__init__(message)
        self.input = input
        self.position = position
        self.hint = hint


class DeviceError(Error, OSError):
    """A device could not be opened, grabbed, created or used.

    Besides the OSError attributes (``errno``, ``strerror``, ``filename``) it has ``path``, the
    device path involved (or None).
    """

    def __init__(self, message, errno=None, path=None):
        if errno is not None:
            OSError.__init__(self, errno, message, path)
        else:
            OSError.__init__(self, message)
        self.message = message
        self.path = path

    def __str__(self):
        return self.message


class DeviceNotFound(DeviceError):
    """No such device (or it is not an input device)."""


class DevicePermissionError(DeviceError, PermissionError):
    """Permission denied: add your user to the 'input' group or see the secure-setup docs."""


class DeviceBusy(DeviceError):
    """Another program (or another Reader) has grabbed the device."""


class DeviceDisconnected(DeviceError):
    """The device went away."""


class BackendUnavailable(Error, RuntimeError):
    """No supported backend: e.g. no window backend for this desktop, or no virtual-keyboard protocol."""


class NodeClosed(Error, RuntimeError):
    """The node was used after close() or map2 shutdown."""


class Timeout(Error, TimeoutError):
    """A call that waits for map2 (``reset()``, ``sync()``, ``flush()``, ...) didn't finish within its timeout."""


class LoopError(Error):
    """An event went around a loop (linked nodes, or a callback sending into its own node) until it reached the hop
    limit (``map2.default(max_hops=...)``) and was dropped. Reported through ``map2.on_error`` / logging, never raised
    by a call."""


for _cls in (Error, ParseError, DeviceError, DeviceNotFound, DevicePermissionError, DeviceBusy,
             DeviceDisconnected, BackendUnavailable, NodeClosed, Timeout, LoopError):
    _cls.__module__ = "map2"
del _cls
"#;

/// The map2 exception classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Map2Exc {
    Error,
    ParseError,
    DeviceError,
    DeviceNotFound,
    DevicePermissionError,
    DeviceBusy,
    DeviceDisconnected,
    BackendUnavailable,
    NodeClosed,
    Timeout,
    LoopError,
}

impl Map2Exc {
    pub const ALL: [Map2Exc; 11] = [
        Map2Exc::Error,
        Map2Exc::ParseError,
        Map2Exc::DeviceError,
        Map2Exc::DeviceNotFound,
        Map2Exc::DevicePermissionError,
        Map2Exc::DeviceBusy,
        Map2Exc::DeviceDisconnected,
        Map2Exc::BackendUnavailable,
        Map2Exc::NodeClosed,
        Map2Exc::Timeout,
        Map2Exc::LoopError,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Map2Exc::Error => "Error",
            Map2Exc::ParseError => "ParseError",
            Map2Exc::DeviceError => "DeviceError",
            Map2Exc::DeviceNotFound => "DeviceNotFound",
            Map2Exc::DevicePermissionError => "DevicePermissionError",
            Map2Exc::DeviceBusy => "DeviceBusy",
            Map2Exc::DeviceDisconnected => "DeviceDisconnected",
            Map2Exc::BackendUnavailable => "BackendUnavailable",
            Map2Exc::NodeClosed => "NodeClosed",
            Map2Exc::Timeout => "Timeout",
            Map2Exc::LoopError => "LoopError",
        }
    }

    /// The Python class object.
    pub fn type_object(self, py: Python<'_>) -> Bound<'_, PyType> {
        static MODULE: GILOnceCell<Py<PyModule>> = GILOnceCell::new();
        let module = MODULE
            .get_or_try_init(py, || -> PyResult<Py<PyModule>> {
                let code = std::ffi::CString::new(EXCEPTIONS_PY).expect("no NUL in source");
                Ok(PyModule::from_code(py, &code, c"map2/_exceptions.py", c"map2._exceptions")?.unbind())
            })
            .expect("map2 exception classes failed to initialise");
        module
            .bind(py)
            .getattr(self.name())
            .and_then(|t| Ok(t.downcast_into::<PyType>()?))
            .expect("map2 exception class missing")
    }
}

/// Adds the exception classes to the `map2` module.
pub fn register(py: Python, m: &Bound<PyModule>) -> PyResult<()> {
    for exc in Map2Exc::ALL {
        m.add(exc.name(), exc.type_object(py))?;
    }
    m.add_function(pyo3::wrap_pyfunction!(on_error, m)?)?;
    Ok(())
}

fn build(exc: Map2Exc, args: impl FnOnce(Python) -> PyResult<Bound<'_, pyo3::types::PyTuple>>) -> PyErr {
    Python::with_gil(|py| {
        let res = args(py).and_then(|args| exc.type_object(py).call1(args));
        match res {
            Ok(instance) => PyErr::from_value(instance),
            Err(err) => err,
        }
    })
}

/// `map2.<exc>(message)`, for classes without extra attributes (`Error`, `BackendUnavailable`,
/// `NodeClosed`, or a device error without errno/path).
pub fn map2_err(exc: Map2Exc, message: impl Into<String>) -> PyErr {
    let message = message.into();
    build(exc, move |py| pyo3::types::PyTuple::new(py, [message]))
}

/// `map2.ParseError(message, input, position, hint)`. `message` should already contain the
/// caret display; see [`caret_message`].
pub fn parse_error(message: impl Into<String>, input: &str, position: Option<usize>, hint: Option<String>) -> PyErr {
    let message = message.into();
    let input = input.to_string();
    Python::with_gil(|py| {
        let res = Map2Exc::ParseError.type_object(py).call1((message, input, position, hint));
        match res {
            Ok(instance) => PyErr::from_value(instance),
            Err(err) => err,
        }
    })
}

/// Formats "message\n  input\n     ^ hint" for parse errors (`position` in characters).
pub fn caret_message(message: &str, input: &str, position: Option<usize>, hint: Option<&str>) -> String {
    let mut out = message.to_string();
    out.push_str(&format!("\n    {input}"));
    if let Some(pos) = position {
        out.push_str(&format!("\n    {}^", " ".repeat(pos.min(input.chars().count()))));
    }
    if let Some(hint) = hint {
        out.push_str(&format!("\n{hint}"));
    }
    out
}

/// A device error with errno and path: `map2.DeviceError(message, errno, path)` or the matching
/// subclass.
pub fn device_err(exc: Map2Exc, message: impl Into<String>, errno: Option<i32>, path: Option<&Path>) -> PyErr {
    let message = message.into();
    let path = path.map(|p| p.to_string_lossy().to_string());
    Python::with_gil(|py| {
        let res = exc.type_object(py).call1((message, errno, path));
        match res {
            Ok(instance) => PyErr::from_value(instance),
            Err(err) => err,
        }
    })
}

/// The device exception class for an OS error.
pub fn device_exc_for_errno(errno: Option<i32>) -> Map2Exc {
    match errno {
        Some(libc::ENOENT) | Some(libc::ENXIO) | Some(libc::ENOTTY) => Map2Exc::DeviceNotFound,
        Some(libc::EACCES) | Some(libc::EPERM) => Map2Exc::DevicePermissionError,
        Some(libc::EBUSY) => Map2Exc::DeviceBusy,
        Some(libc::ENODEV) => Map2Exc::DeviceDisconnected,
        _ => Map2Exc::DeviceError,
    }
}

/// A hint for common device errnos, appended to messages.
pub fn device_errno_hint(errno: Option<i32>) -> &'static str {
    match errno {
        Some(libc::EACCES) | Some(libc::EPERM) => {
            "; add your user to the 'input' group or set up a udev rule (see https://shiro.github.io/map2/guides/secure-setup/)"
        }
        Some(libc::EBUSY) => "; another program (or another map2 Reader) has grabbed it",
        Some(libc::ENOENT) => "; no such device",
        Some(libc::ENOTTY) => "; not an evdev input device",
        Some(libc::ENODEV) => "; the device was disconnected",
        _ => "",
    }
}

/// Converts an `io::Error` into the matching `map2.DeviceError` subclass, `raise ... from` the
/// original `OSError`. `what` describes the operation, e.g. "failed to open".
pub fn device_err_from_io(what: &str, path: &Path, err: &io::Error) -> PyErr {
    let errno = err.raw_os_error();
    let exc = device_exc_for_errno(errno);
    let message = format!("{what} '{}': {err}{}", path.display(), device_errno_hint(errno));
    let py_err = device_err(exc, message, errno, Some(path));
    let cause = match errno {
        Some(code) => PyErr::from(io::Error::from_raw_os_error(code)),
        None => PyErr::from(io::Error::new(err.kind(), err.to_string())),
    };
    with_cause(py_err, cause)
}

/// Like [`device_err_from_io`] for an `anyhow::Error` whose root cause may be an `io::Error`;
/// falls back to a plain `map2.DeviceError`.
pub fn device_err_from_anyhow(path: &Path, err: &anyhow::Error) -> PyErr {
    match err.root_cause().downcast_ref::<io::Error>() {
        Some(io_err) => {
            let errno = io_err.raw_os_error();
            let message = format!("{err:#}{}", device_errno_hint(errno));
            let py_err = device_err(device_exc_for_errno(errno), message, errno, Some(path));
            match errno {
                Some(code) => with_cause(py_err, PyErr::from(io::Error::from_raw_os_error(code))),
                None => py_err,
            }
        }
        None => device_err(Map2Exc::DeviceError, format!("{err:#}"), None, Some(path)),
    }
}

/// `map2.NodeClosed`: "<what> is closed".
pub fn node_closed(what: impl std::fmt::Display) -> PyErr {
    map2_err(Map2Exc::NodeClosed, format!("{what} is closed"))
}

/// `map2.Timeout(message)`.
pub fn timeout_err(message: impl Into<String>) -> PyErr {
    map2_err(Map2Exc::Timeout, message)
}

/// `map2.BackendUnavailable(message)`.
pub fn backend_unavailable(message: impl Into<String>) -> PyErr {
    map2_err(Map2Exc::BackendUnavailable, message)
}

/// Adds a note to the exception (`add_note`, Python 3.11+; ignored on 3.10).
pub fn with_note(err: PyErr, note: &str) -> PyErr {
    Python::with_gil(|py| {
        let _ = err.value(py).call_method1("add_note", (note,));
        err
    })
}

/// Sets `err.__cause__ = cause` (Python's `raise err from cause`).
pub fn with_cause(err: PyErr, cause: PyErr) -> PyErr {
    Python::with_gil(|py| {
        err.set_cause(py, Some(cause));
        err
    })
}

#[derive(Error, Debug)]
pub enum ApplicationError {
    #[error("unsupported platform, supported platforms are: Hyprland, X11")]
    UnsupportedPlatform,
    #[error("invalid key:\n{0}")]
    KeyParse(String),
    #[error("invalid key sequence:\n{0}")]
    KeySequenceParse(String),
    #[error("invalid link target")]
    InvalidLinkTarget,
    #[error("expected a callable object (i.e. a function)")]
    NotCallable,
    #[error("expected input '{name}' to be of type {expected_type}, not {actual_type}")]
    InvalidInputType { name: String, expected_type: String, actual_type: String },
    #[error("expected named input '{name}' to be of type {expected_type}, not {actual_type}")]
    InvalidNamedInputType { name: String, expected_type: String, actual_type: String },
    #[error("expected only button inputs")]
    NonButton,
    #[error("can't keep up with event processing, dropping events!")]
    TooManyEvents,
}

impl From<ApplicationError> for PyErr {
    fn from(value: ApplicationError) -> Self {
        match value {
            ApplicationError::InvalidInputType { .. }
            | ApplicationError::InvalidNamedInputType { .. }
            | ApplicationError::NotCallable
            | ApplicationError::InvalidLinkTarget => PyTypeError::new_err(value.to_string()),
            ApplicationError::KeyParse(_) | ApplicationError::KeySequenceParse(_) | ApplicationError::NonButton => {
                map2_err(Map2Exc::ParseError, value.to_string())
            }
            ApplicationError::UnsupportedPlatform => backend_unavailable(value.to_string()),
            ApplicationError::TooManyEvents => map2_err(Map2Exc::Error, value.to_string()),
        }
    }
}

impl ApplicationError {
    pub fn into_py(self) -> PyErr {
        self.into()
    }
}

/// User hook installed by `map2.on_error(handler)` (E6). `None` = log the traceback.
pub static ERROR_HANDLER: std::sync::Mutex<Option<Py<PyAny>>> = std::sync::Mutex::new(None);

/// Background errors that weren't handled by an `on_error` handler, for `map2.wait(raise_errors=True)`
/// (see [`take_background_error`]). Bounded; the oldest are kept.
static BACKGROUND_ERRORS: std::sync::Mutex<Vec<PyErr>> = std::sync::Mutex::new(Vec::new());
const MAX_BACKGROUND_ERRORS: usize = 100;

/// The single entry point for errors raised in background threads by user callbacks (hotplug
/// callbacks, device filters, window callbacks, mapping callbacks). Never exits the process: the
/// error is reported and processing continues.
///
/// Must be called with the GIL held and no map2 lock held. The handler runs as user code (see
/// [`crate::user_code`]). Policy (X1):
/// 1. inside `map2.testing.session()`: captured and re-raised from `settle()`;
/// 2. if `map2.on_error(handler)` is installed: `handler(exc, ctx)` (`ctx` is a dict with at least `context`);
///    if the handler returns normally the error is handled;
/// 3. otherwise (no handler, or the handler raised) the traceback is logged through the `logging` logger
///    "map2" and the error is stored for `map2.wait(raise_errors=True)`.
pub fn report_callback_error(py: Python, err: PyErr, context: &str) {
    report_callback_error_ctx(py, err, context, None)
}

/// Like [`report_callback_error`] with an explicit context dict for the handler (a `context` entry is added).
pub fn report_callback_error_ctx(py: Python, err: PyErr, context: &str, ctx: Option<PyObject>) {
    if crate::testing::errors::policy() == crate::testing::errors::TestErrorPolicy::Collect {
        crate::testing::errors::report_py_error(context, err);
        return;
    }
    let ctx = match ctx {
        Some(c) => c,
        None => pyo3::types::PyDict::new(py).into_any().unbind(),
    };
    if let Ok(d) = ctx.bind(py).downcast::<pyo3::types::PyDict>() {
        let _ = d.set_item("context", context);
    }
    let handler = ERROR_HANDLER.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|h| h.clone_ref(py));
    let err = match handler {
        // the handler's return value is dropped inside the scope: its __del__ is user code too
        Some(handler) => match crate::user_code::run(
            || "the on_error handler".into(),
            || handler.call1(py, (err.value(py), ctx.bind(py))).map(drop),
        ) {
            Ok(_) => return,
            Err(handler_err) => {
                crate::logging::log_exception(
                    py,
                    &format!("the on_error handler raised while handling an error in {context}"),
                    &handler_err,
                );
                handler_err
            }
        },
        None => {
            crate::logging::log_exception(py, &format!("error in {context}"), &err);
            err
        }
    };
    let mut store = BACKGROUND_ERRORS.lock().unwrap_or_else(|e| e.into_inner());
    if store.len() < MAX_BACKGROUND_ERRORS {
        store.push(err);
    }
}

/// Number of stored (unhandled) background errors.
pub fn background_error_count() -> usize {
    BACKGROUND_ERRORS.lock().unwrap_or_else(|e| e.into_inner()).len()
}

/// Takes the stored background errors and returns the first one, for re-raising from `map2.wait(raise_errors=True)`.
/// All of them are attached as an `errors` list attribute; on Python 3.11+ a note mentions the others.
pub fn take_background_error(py: Python) -> Option<PyErr> {
    let errors = std::mem::take(&mut *BACKGROUND_ERRORS.lock().unwrap_or_else(|e| e.into_inner()));
    let mut it = errors.into_iter();
    let first = it.next()?;
    let rest: Vec<PyErr> = it.collect();
    let value = first.value(py);
    let all = pyo3::types::PyList::empty(py);
    let _ = all.append(value);
    for e in &rest {
        let _ = all.append(e.value(py));
    }
    let _ = value.setattr("errors", all);
    if !rest.is_empty() && value.hasattr("add_note").unwrap_or(false) {
        let _ = value.call_method1(
            "add_note",
            (format!("{} more background error(s) occurred; see the 'errors' attribute", rest.len()),),
        );
    }
    Some(first)
}

/// `map2.on_error(handler)`: install a handler for errors raised in background callbacks (mapping callbacks,
/// hotplug and window callbacks, filters). It is called as `handler(exc, ctx)`, where `ctx` is a dict with
/// `context` (a description) and, depending on the source, `node`, `key`, `state`. If the handler returns normally
/// the error is considered handled; if it raises, that exception is logged and kept for
/// `map2.wait(raise_errors=True)`. `None` restores the default (log the traceback through the `logging` logger
/// "map2"). Returns the previous handler.
#[pyfunction]
#[pyo3(signature = (handler))]
pub fn on_error(py: Python, handler: Option<PyObject>) -> PyResult<Option<PyObject>> {
    if let Some(h) = &handler
        && !h.bind(py).is_callable()
    {
        return Err(pyo3::exceptions::PyTypeError::new_err("on_error expects a callable handler(exc, ctx) or None"));
    }
    if let Some(h) = &handler {
        crate::node::callback::reject_async(h.bind(py), "on_error()")?;
    }
    let previous = std::mem::replace(&mut *ERROR_HANDLER.lock().unwrap_or_else(|e| e.into_inner()), handler);
    Ok(previous)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret() {
        assert_eq!(
            caret_message("unknown key", "{left_meta}", Some(1), Some("did you mean 'leftmeta'?")),
            "unknown key\n    {left_meta}\n     ^\ndid you mean 'leftmeta'?"
        );
    }

    #[test]
    fn errno_classes() {
        assert_eq!(device_exc_for_errno(Some(libc::EACCES)), Map2Exc::DevicePermissionError);
        assert_eq!(device_exc_for_errno(Some(libc::EBUSY)), Map2Exc::DeviceBusy);
        assert_eq!(device_exc_for_errno(Some(libc::ENODEV)), Map2Exc::DeviceDisconnected);
        assert_eq!(device_exc_for_errno(Some(libc::ENOENT)), Map2Exc::DeviceNotFound);
        assert_eq!(device_exc_for_errno(Some(libc::EIO)), Map2Exc::DeviceError);
    }
}
