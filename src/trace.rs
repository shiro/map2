//! Debug trace of the events flowing through the node graph (`map2.trace()`, `MAP2_TRACE`).
//!
//! Cost when off: every node/device/writer task does one relaxed atomic load ([`enabled`]) per handled message
//! (per read batch for devices, per queue batch for writers); nothing is formatted or allocated.
//!
//! When on, each task builds one line per handled message (event, control message, device frame, writer batch)
//! and hands it to [`emit`]. Lines go through one FIFO channel to a dedicated thread that logs them on the Python
//! logger `"map2.trace"` at DEBUG level, so node loops never take the GIL for tracing. Lines of one node are in
//! order (a node handles its messages sequentially); across nodes they are in the order they were produced, which
//! usually, but not always (callbacks flush output early), follows the flow of events.
//!
//! Every queued line holds an in-flight token until it is logged, so `map2.testing.settle()` returns only after the
//! trace of everything it waited for has reached `logging`.
//!
//! Line format: `[Kind 'name'] input => output  (notes)`, events in the `map2.testing` notation
//! ([`crate::testing::notation`]); SYN and MSC events are left out (they are noise for remapping).

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

use evdev_rs::enums::EventCode;

use crate::EvdevInputEvent;
use crate::python::*;

/// Name of the Python logger trace lines are logged on.
pub const LOGGER: &str = "map2.trace";

static ENABLED: AtomicBool = AtomicBool::new(false);
/// `None`: every node; otherwise the node names to trace.
static FILTER: RwLock<Option<HashSet<String>>> = RwLock::new(None);

/// Whether tracing is on (one relaxed load; the hot-path check).
#[inline]
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Whether lines of the node called `name` are wanted (call only after [`enabled`] returned true).
pub fn selected(name: &str) -> bool {
    match &*FILTER.read().unwrap_or_else(|e| e.into_inner()) {
        None => true,
        Some(names) => names.contains(name),
    }
}

/// Whether any of `names` is selected (a device line matches its Reader's name or the device name).
pub fn selected_any<'a>(names: impl IntoIterator<Item = &'a str>) -> bool {
    match &*FILTER.read().unwrap_or_else(|e| e.into_inner()) {
        None => true,
        Some(set) => names.into_iter().any(|n| set.contains(n)),
    }
}

/// [`enabled`] and [`selected`].
#[inline]
pub fn on(name: &str) -> bool {
    enabled() && selected(name)
}

pub fn set(enabled: bool, nodes: Option<HashSet<String>>) {
    *FILTER.write().unwrap_or_else(|e| e.into_inner()) = nodes;
    ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn state() -> (bool, Option<Vec<String>>) {
    let nodes = FILTER.read().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| {
        let mut v: Vec<String> = s.iter().cloned().collect();
        v.sort();
        v
    });
    (enabled(), nodes)
}

// ---------------------------------------------------------------------------------------------------------------
// formatting

/// Events that are left out of trace lines: SYN (framing) and MSC (scan codes) say nothing about remapping.
pub fn is_noise(ev: &EvdevInputEvent) -> bool {
    matches!(ev.event_code, EventCode::EV_SYN(_) | EventCode::EV_MSC(_))
}

/// Renders events in the `map2.testing` notation, without SYN/MSC events.
pub fn render<'a>(evs: impl IntoIterator<Item = &'a EvdevInputEvent>) -> String {
    let parts: Vec<String> =
        evs.into_iter().filter(|e| !is_noise(e)).map(crate::testing::notation::render_one).collect();
    parts.join(" ")
}

/// What a node did while handling one message: everything it emitted (also output flushed before a callback ran)
/// and notes on how it decided. Lives in the node's [`crate::node::state::Emitter`] while tracing.
#[derive(Default, Debug)]
pub struct NodeTrace {
    pub out: Vec<EvdevInputEvent>,
    pub notes: Vec<String>,
}

/// `[Kind 'name'] input => output  (note; note)`. `output: None` leaves out the `=> ...` part (sources).
pub fn line(kind: &str, name: &str, input: &str, output: Option<&str>, notes: &[String]) -> String {
    line_with_header(&format!("{kind} '{name}'"), input, output, notes)
}

/// [`line`] with a custom header (`Reader 'kbd' <- My Keyboard (/dev/input/event3)`).
pub fn line_with_header(header: &str, input: &str, output: Option<&str>, notes: &[String]) -> String {
    let mut s = format!("[{header}] {input}");
    if let Some(out) = output {
        s.push_str(" => ");
        s.push_str(if out.is_empty() { "nothing" } else { out });
    }
    if !notes.is_empty() {
        s.push_str("  (");
        s.push_str(&notes.join("; "));
        s.push(')');
    }
    s
}

/// The line of a node that handled `input` (already rendered), producing `t`.
pub fn node_line(kind: &str, name: &str, input: &str, t: &NodeTrace) -> String {
    line(kind, name, input, Some(&render(&t.out)), &t.notes)
}

// ---------------------------------------------------------------------------------------------------------------
// output

type Line = (String, crate::testing::Token);

#[cfg_attr(test, allow(dead_code))]
static SINK: OnceLock<std::sync::mpsc::Sender<Line>> = OnceLock::new();

#[cfg(test)]
pub static CAPTURED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Queues a trace line for logging.
pub fn emit(line: String) {
    #[cfg(test)]
    {
        CAPTURED.lock().unwrap_or_else(|e| e.into_inner()).push(line);
    }
    #[cfg(not(test))]
    {
        let token = crate::testing::Token::new();
        let sink = SINK.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel::<Line>();
            let _ = crate::user_code::spawn_map2_thread("map2-trace", move || log_thread(rx));
            tx
        });
        if let Err(std::sync::mpsc::SendError((line, _token))) = sink.send((line, token)) {
            eprintln!("map2.trace: {line}");
        }
    }
}

/// Logs queued lines on the `map2-trace` thread; takes the GIL once per batch. Tokens are dropped after the lines were logged.
#[cfg_attr(test, allow(dead_code))]
fn log_thread(rx: std::sync::mpsc::Receiver<Line>) {
    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        while let Ok(more) = rx.try_recv() {
            batch.push(more);
        }
        // logging handlers are user code: map2 calls in them are queued like in callbacks
        let logged = crate::user_code::run(
            || "a logging handler".into(),
            || {
                Python::with_gil(|py| -> PyResult<()> {
                    let logger = py.import("logging")?.call_method1("getLogger", (LOGGER,))?;
                    for (line, _) in &batch {
                        logger.call_method1("debug", ("%s", line))?;
                    }
                    Ok(())
                })
            },
        );
        if logged.is_err() {
            for (line, _) in &batch {
                eprintln!("map2.trace: {line}");
            }
        }
        drop(batch);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Python API

/// Makes DEBUG records of the trace logger visible: level DEBUG on `"map2.trace"`, and a stderr handler (plain
/// message format) unless the logger or an ancestor already has a handler (`logging.basicConfig()`, pytest's
/// caplog, ...), in which case the lines go there.
fn configure_logger(py: Python) -> PyResult<()> {
    let logging = py.import("logging")?;
    let logger = logging.call_method1("getLogger", (LOGGER,))?;
    let debug = logging.getattr("DEBUG")?;
    if logger.call_method1("getEffectiveLevel", ())?.gt(&debug)? {
        logger.call_method1("setLevel", (&debug,))?;
    }
    if !logger.call_method1("hasHandlers", ())?.is_truthy()? {
        let stderr = py.import("sys")?.getattr("stderr")?;
        let handler = logging.call_method1("StreamHandler", (stderr,))?;
        handler.call_method1("setFormatter", (logging.call_method1("Formatter", ("%(message)s",))?,))?;
        logger.call_method1("addHandler", (handler,))?;
    }
    Ok(())
}

fn node_names(nodes: &Bound<PyAny>) -> PyResult<HashSet<String>> {
    let name_of = |item: &Bound<PyAny>| -> PyResult<String> {
        if let Ok(s) = item.extract::<String>() {
            return Ok(s);
        }
        item.getattr("name").and_then(|n| n.extract::<String>()).map_err(|_| {
            PyTypeError::new_err(format!(
                "trace(nodes=...) expects node names (str) or nodes, not {}",
                crate::conversions::get_py_type(item)
            ))
        })
    };
    if nodes.is_instance_of::<PyString>() {
        return Ok(HashSet::from([name_of(nodes)?]));
    }
    let iter = nodes.try_iter().map_err(|_| {
        PyTypeError::new_err(format!(
            "trace(nodes=...) expects an iterable of node names or nodes, not {}",
            crate::conversions::get_py_type(nodes)
        ))
    })?;
    iter.map(|item| name_of(&item?)).collect()
}

/// Turn the debug trace on or off: while on, every node logs one line per event it handles.
///
/// Lines go to the ``logging`` logger ``"map2.trace"`` at DEBUG level, e.g.
/// ``[Mapper 'nav'] +a => +b  (mapping "a": hold b)``: the node, the event it got (map2.testing notation), what
/// it emitted and how it decided. SYN and MSC events are left out. Turning the trace on sets the logger's level
/// to DEBUG and, if no logging handler is configured, adds one that prints to stderr. ``MAP2_TRACE=1`` (or
/// comma-separated node names) turns it on at import.
///
/// ``nodes``: only trace these nodes (nodes or node names; a Reader's device lines also match the device
/// name). ``None`` traces every node. Raises TypeError for anything else.
#[pyfunction]
#[pyo3(signature = (enabled = true, *, nodes = None))]
pub fn trace(py: Python, enabled: bool, nodes: Option<&Bound<PyAny>>) -> PyResult<()> {
    let names = nodes.map(node_names).transpose()?;
    if enabled {
        configure_logger(py)?;
    }
    set(enabled, names);
    Ok(())
}

/// `(enabled, nodes)` for `map2.testing.capture_trace()` (restores the previous state).
#[pyfunction]
pub fn _trace_state() -> (bool, Option<Vec<String>>) {
    state()
}

/// Parses `MAP2_TRACE`: unset/empty/`0`/`false`/`no`/`off` → off; `1`/`true`/`yes`/`on`/`all` → every node;
/// anything else → comma-separated node names.
pub fn parse_env(value: &str) -> Option<Option<HashSet<String>>> {
    let v = value.trim();
    match v.to_ascii_lowercase().as_str() {
        "" | "0" | "false" | "no" | "off" => None,
        "1" | "true" | "yes" | "on" | "all" => Some(None),
        _ => Some(Some(v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())),
    }
}

pub fn register(py: Python, m: &Bound<PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(trace, m)?)?;
    if let Ok(value) = std::env::var("MAP2_TRACE")
        && let Some(nodes) = parse_env(&value)
    {
        configure_logger(py)?;
        set(true, nodes);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::notation::parse;

    #[test]
    fn render_skips_syn_and_msc() {
        let evs = parse("msc:scan:30 +a | rel:x:5 -a |").unwrap();
        assert_eq!(render(&evs), "+a rel:x:5 -a");
    }

    #[test]
    fn line_format() {
        let t = NodeTrace { out: parse("+b").unwrap(), notes: vec!["mapping \"a\": hold b".into()] };
        assert_eq!(node_line("Mapper", "nav", "+a", &t), "[Mapper 'nav'] +a => +b  (mapping \"a\": hold b)");
        let empty = NodeTrace::default();
        assert_eq!(node_line("Mapper", "nav", "-a", &empty), "[Mapper 'nav'] -a => nothing");
        assert_eq!(line("Reader", "kbd", "+a", None, &[]), "[Reader 'kbd'] +a");
    }

    #[test]
    fn env_values() {
        assert_eq!(parse_env(""), None);
        assert_eq!(parse_env("0"), None);
        assert_eq!(parse_env("Off"), None);
        assert_eq!(parse_env("1"), Some(None));
        assert_eq!(parse_env("all"), Some(None));
        assert_eq!(parse_env("nav, out"), Some(Some(HashSet::from(["nav".to_string(), "out".to_string()]))));
    }
}
