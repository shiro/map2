//! Diagnostics go through Python's `logging` module, logger `"map2"`, so applications can
//! configure or silence them. If Python can't be reached (interpreter finalising), stderr is used.
//! Logging handlers are user code: they run inside a [`crate::user_code`] scope.

use crate::python::*;
use crate::*;

pub fn print_debug(msg: impl AsRef<str>) {
    println!("[DEBUG] {}", msg.as_ref());
}

fn log(level: &str, msg: &str) {
    let logged = crate::user_code::run(
        || "a logging handler".into(),
        || {
            Python::with_gil(|py| -> PyResult<()> {
                let logger = py.import("logging")?.call_method1("getLogger", ("map2",))?;
                logger.call_method1(level, ("%s", msg))?;
                Ok(())
            })
        },
    );
    if logged.is_err() {
        eprintln!("map2: {level}: {msg}");
    }
}

/// Non-fatal problem the user should know about (device could not be grabbed, ...).
pub fn warn(msg: impl AsRef<str>) {
    log("warning", msg.as_ref());
}

/// Informational message.
pub fn info(msg: impl AsRef<str>) {
    log("info", msg.as_ref());
}

/// Logs `msg` with the exception's traceback (`logger.error(msg, exc_info=exc)`).
pub fn log_exception(py: Python, msg: &str, err: &PyErr) {
    let logged = crate::user_code::run(
        || "a logging handler".into(),
        || -> PyResult<()> {
            let logger = py.import("logging")?.call_method1("getLogger", ("map2",))?;
            let kwargs = PyDict::new(py);
            kwargs.set_item("exc_info", err.value(py))?;
            logger.call_method("error", ("%s", msg), Some(&kwargs))?;
            Ok(())
        },
    );
    if logged.is_err() {
        eprintln!("map2: {msg}:");
        err.print(py);
    }
}

pub fn print_input_event(ev: &EvdevInputEvent) -> String {
    match ev.event_code {
        EventCode::EV_SYN(_) => ev.event_type().map(|t| t.to_string()).unwrap_or_default(),
        _ => format!(
            "Event: type: {}, code: {}, value: {}",
            ev.event_type().map(|ev_type| format!("{}", ev_type)).unwrap_or("None".to_string()),
            ev.event_code,
            ev.value,
        ),
    }
}
