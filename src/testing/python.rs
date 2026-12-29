//! The `map2.testing` Python submodule (Rust primitives; the thin Python layer is in `testing.py`).

use super::*;
use crate::event::InputEvent;
use crate::node::routing::{SubscriberVecExt, node_to_link_dst, node_to_link_src};
use evdev_rs::InputEvent as EvdevInputEvent;
use evdev_rs::enums::EventCode;
use pyo3::exceptions::{PyException, PyRuntimeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyString};
use std::ffi::CString;
use std::time::Duration;

pyo3::create_exception!(
    map2.testing,
    CallbackError,
    PyException,
    "A background error that isn't a Python exception (e.g. a callback returned an invalid value). Raised by \
     settle()/advance(); Python exceptions raised by callbacks are re-raised as themselves."
);

/// `map2.testing.SettleTimeout`, a subclass of `map2.Timeout` (so it can't come from `create_exception!`, which takes
/// one native base).
fn settle_timeout_type(py: Python<'_>) -> Bound<'_, pyo3::types::PyType> {
    static TYPE: pyo3::sync::GILOnceCell<Py<pyo3::types::PyType>> = pyo3::sync::GILOnceCell::new();
    TYPE.get_or_init(py, || {
        let base = crate::error::Map2Exc::Timeout.type_object(py);
        PyErr::new_type(
            py,
            c"map2.testing.SettleTimeout",
            Some(c"settle() did not reach quiescence before its timeout."),
            Some(&base),
            None,
        )
        .expect("SettleTimeout class")
    })
    .bind(py)
    .clone()
}

/// A single input event. Compares equal to another Event with the same type/code/value, or to a string in
/// the event notation describing exactly this event (e.g. ``"+a"``). Timestamps are ignored.
#[pyclass(module = "map2.testing", frozen)]
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Event {
    type_: u32,
    code: u32,
    value: i32,
}

impl Event {
    pub fn from_evdev(ev: &EvdevInputEvent) -> Self {
        let (t, c) = evdev_rs::util::event_code_to_int(&ev.event_code);
        Event { type_: t, code: c, value: ev.value }
    }
    pub fn to_evdev(&self) -> EvdevInputEvent {
        let code = evdev_rs::util::int_to_event_code(self.type_, self.code);
        EvdevInputEvent::new(&evdev_rs::TimeVal::new(0, 0), &code, self.value)
    }
}

#[pymethods]
impl Event {
    /// Parse a single event from the notation (``Event("+a")``), or build it from raw numbers
    /// (``Event(type=1, code=30, value=1)``).
    #[new]
    #[pyo3(signature = (spec=None, *, r#type=None, code=None, value=None))]
    fn py_new(spec: Option<&str>, r#type: Option<u32>, code: Option<u32>, value: Option<i32>) -> PyResult<Self> {
        match (spec, r#type, code, value) {
            (Some(spec), None, None, None) => {
                let evs = notation::parse(spec).map_err(PyValueError::new_err)?;
                if evs.len() != 1 {
                    return Err(PyValueError::new_err(format!(
                        "expected exactly one event, '{spec}' describes {}",
                        evs.len()
                    )));
                }
                Ok(Event::from_evdev(&evs[0]))
            }
            (None, Some(t), Some(c), Some(v)) => Ok(Event { type_: t, code: c, value: v }),
            _ => Err(PyTypeError::new_err("Event() takes either a notation string or type=, code= and value=")),
        }
    }

    /// The evdev event type number (e.g. 1 for EV_KEY).
    #[getter]
    fn r#type(&self) -> u32 {
        self.type_
    }
    /// The evdev event code number (e.g. 30 for KEY_A).
    #[getter]
    fn code(&self) -> u32 {
        self.code
    }
    /// The event value (keys: 0 up, 1 down, 2 repeat).
    #[getter]
    fn value(&self) -> i32 {
        self.value
    }
    /// The evdev code name, e.g. ``"KEY_A"``.
    #[getter]
    fn name(&self) -> String {
        self.to_evdev().event_code.to_string()
    }
    fn __str__(&self) -> String {
        notation::render_one(&self.to_evdev())
    }
    fn __repr__(&self) -> String {
        format!("Event('{}')", notation::render_one(&self.to_evdev()))
    }

    /// Equal to an Event with the same type/code/value, or to a notation string describing exactly
    /// this one event (``Event("+a") == "+a"``).
    fn __richcmp__(&self, other: &Bound<PyAny>, op: pyo3::basic::CompareOp) -> PyObject {
        let py = other.py();
        let eq = if let Ok(e) = other.extract::<Event>() {
            Some(e == *self)
        } else if let Ok(s) = other.downcast::<PyString>() {
            let parsed = s.to_str().ok().and_then(|s| notation::parse(s).ok());
            Some(matches!(parsed.as_deref(), Some([one]) if Event::from_evdev(one) == *self))
        } else {
            None
        };
        match (op, eq) {
            (pyo3::basic::CompareOp::Eq, Some(eq)) => eq.into_pyobject(py).map(|b| b.to_owned().into_any().unbind()),
            (pyo3::basic::CompareOp::Ne, Some(eq)) => (!eq).into_pyobject(py).map(|b| b.to_owned().into_any().unbind()),
            _ => Ok(py.NotImplemented()),
        }
        .unwrap_or_else(|e| match e {})
    }

    fn __hash__(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut h);
        h.finish()
    }
}

fn parse_events(events: &Bound<PyAny>) -> PyResult<Vec<EvdevInputEvent>> {
    if let Ok(s) = events.downcast::<PyString>() {
        return notation::parse(s.to_str()?).map_err(PyValueError::new_err);
    }
    let mut out = vec![];
    for item in events.try_iter()? {
        let item = item?;
        if let Ok(e) = item.extract::<Event>() {
            out.push(e.to_evdev());
        } else if let Ok(s) = item.downcast::<PyString>() {
            out.extend(notation::parse(s.to_str()?).map_err(PyValueError::new_err)?);
        } else {
            return Err(PyTypeError::new_err("expected a notation string or an iterable of Event/str"));
        }
    }
    Ok(out)
}

fn to_py_events(evs: &[EvdevInputEvent], frames: bool) -> Vec<Event> {
    evs.iter().filter(|e| frames || !matches!(e.event_code, EventCode::EV_SYN(_))).map(Event::from_evdev).collect()
}

/// Parse the event notation into a list of Event (the Python ``ev()`` wraps it into ``Events``).
#[pyfunction]
fn _parse(spec: &str) -> PyResult<Vec<Event>> {
    Ok(notation::parse(spec).map_err(PyValueError::new_err)?.iter().map(Event::from_evdev).collect())
}

/// Render events in the notation.
#[pyfunction]
fn _render(events: &Bound<PyAny>) -> PyResult<String> {
    Ok(notation::render(&parse_events(events)?))
}

/// Inject raw events into a node, bypassing keyboard layouts.
///
/// For a Reader the events are delivered to the nodes linked after it (as if a device produced them); for
/// mappers and writers they are enqueued as the node's input.
#[pyfunction]
fn push(py: Python, node: &Bound<PyAny>, events: &Bound<PyAny>) -> PyResult<()> {
    let evs = parse_events(events)?;
    if let Some(dst) = node_to_link_dst(node) {
        for ev in evs {
            let _ = dst.send(InputEvent::Raw(ev));
        }
        return Ok(());
    }
    if let Some(src) = node_to_link_src(node) {
        let next = src.next();
        let _ = py;
        // events pushed into a source node skip it: trace them as its output
        if crate::trace::enabled()
            && let Ok(name) = node.getattr("name").and_then(|n| n.extract::<String>())
            && crate::trace::selected(&name)
        {
            let kind = node.get_type().name().map(|n| n.to_string()).unwrap_or_default();
            let line =
                crate::trace::line(&kind, &name, &crate::trace::render(&evs), None, &["testing.push()".to_string()]);
            crate::trace::emit(line);
        }
        let origin = crate::node::Origin::Node(*src.id());
        for ev in evs {
            next.send_all_from(InputEvent::Raw(ev), crate::node::state::SourceId::UPSTREAM, origin, 0);
        }
        return Ok(());
    }
    Err(PyTypeError::new_err(format!("push(): expected a map2 node, got {}", node.get_type().name()?)))
}

fn writer_id(writer: &Bound<PyAny>) -> PyResult<uuid::Uuid> {
    let w = writer.extract::<PyRef<crate::Writer>>().map_err(|_| PyTypeError::new_err("expected a map2.Writer"))?;
    Ok(w.id)
}

/// Remove and return the events a memory-backed Writer has written. SYN events are omitted unless
/// ``frames=True``.
#[pyfunction]
#[pyo3(signature = (writer, *, frames=false))]
fn _drain(writer: &Bound<PyAny>, frames: bool) -> PyResult<Vec<Event>> {
    Ok(to_py_events(&memory::take(&writer_id(writer)?), frames))
}

/// Like drain() but doesn't consume the events.
#[pyfunction]
#[pyo3(signature = (writer, *, frames=false))]
fn _peek(writer: &Bound<PyAny>, frames: bool) -> PyResult<Vec<Event>> {
    Ok(to_py_events(&memory::peek(&writer_id(writer)?), frames))
}

fn add_note(py: Python, err: &PyErr, note: String) {
    let v = err.value(py);
    if v.hasattr("add_note").unwrap_or(false) {
        let _ = v.call_method1("add_note", (note,));
    } else {
        // Python 3.10: keep the notes where 3.11+ tracebacks would look for them
        let notes = match v.getattr("__notes__") {
            Ok(n) => n,
            Err(_) => {
                let l = pyo3::types::PyList::empty(py).into_any();
                let _ = v.setattr("__notes__", &l);
                l
            }
        };
        let _ = notes.call_method1("append", (note,));
    }
}

/// Re-raise errors collected from background work (callbacks, timers, device tasks): the first error is
/// raised as-is (original exception type and traceback; non-Python errors become CallbackError), with a note
/// saying where it happened. All collected errors (the raised one first) are in its `.errors` attribute, like
/// `map2.wait(raise_errors=True)`.
fn raise_collected(py: Python) -> PyResult<()> {
    let errs = errors::take();
    if errs.is_empty() {
        return Ok(());
    }
    let mut excs: Vec<PyErr> = errs
        .into_iter()
        .map(|e| {
            let pe = match e.err {
                Some(p) => p,
                None => CallbackError::new_err(format!("{}: {}", e.context, e.message)),
            };
            add_note(py, &pe, format!("map2: raised in the background ({})", e.context));
            pe
        })
        .collect();
    let all = pyo3::types::PyList::new(py, excs.iter().map(|e| e.value(py).clone()))?;
    let first = excs.remove(0);
    if !excs.is_empty() {
        add_note(py, &first, format!("map2: {} more background error(s); see the 'errors' attribute", excs.len()));
    }
    let _ = first.value(py).setattr("errors", all);
    Err(first)
}

fn settle_inner(py: Python, timeout: f64) -> PyResult<()> {
    if !crate::user_code::may_wait() {
        return Err(crate::user_code::cannot_wait("settle()/advance()/run_timers()"));
    }
    let timeout = crate::conversions::duration_ms(timeout);
    let deadline = std::time::Instant::now() + timeout;
    let ok = loop {
        let slice = deadline.saturating_duration_since(std::time::Instant::now()).min(Duration::from_millis(50));
        if py.allow_threads(|| inflight::wait_zero(slice)) {
            break true;
        }
        py.check_signals()?;
        if std::time::Instant::now() >= deadline {
            break false;
        }
    };
    if !ok {
        let busy: Vec<String> = stats::snapshot_all()
            .into_iter()
            .filter(|s| s.queued > 0)
            .map(|s| format!("{} (queued {})", s.name, s.queued))
            .collect();
        let pending = clock::pending();
        // surface callback errors first, they're usually the reason
        raise_collected(py)?;
        return Err(PyErr::from_type(
            settle_timeout_type(py),
            format!(
                "settle() timed out after {}: {} unit(s) of work still in flight; nodes with queued events: \
             [{}]; pending virtual timers: {}. A node blocked on a virtual-clock sleep blocks its queue: call \
             advance()/run_timers(), or a callback may be blocked.",
                crate::conversions::fmt_ms(timeout),
                inflight::count(),
                busy.join(", "),
                pending.len()
            ),
        ));
    }
    raise_collected(py)
}

/// Block until every event pushed or sent so far has been fully processed (including transitive effects and
/// Python callbacks), except work parked on the virtual clock. Re-raises the first background error (e.g. the
/// exception a callback raised; further ones in its ``.errors``) and raises SettleTimeout if quiescence isn't reached within ``timeout`` milliseconds.
#[pyfunction]
#[pyo3(signature = (timeout=5000.0))]
fn settle(py: Python, timeout: f64) -> PyResult<()> {
    settle_inner(py, timeout)
}

fn require_virtual() -> PyResult<()> {
    if !clock::is_virtual() {
        return Err(PyRuntimeError::new_err(
            "the virtual clock isn't active (use map2.testing.session(clock=\"virtual\"))",
        ));
    }
    Ok(())
}

/// Advance the virtual clock by ``ms`` milliseconds, firing due timers in time order and settling after each.
#[pyfunction]
#[pyo3(signature = (ms, *, timeout=5000.0))]
fn advance(py: Python, ms: f64, timeout: f64) -> PyResult<()> {
    require_virtual()?;
    if ms.is_nan() || ms < 0.0 {
        return Err(PyValueError::new_err("advance(): ms must be >= 0"));
    }
    settle_inner(py, timeout)?;
    let target = clock::now_ns().saturating_add((ms * 1e6).round() as u64);
    while clock::fire_next(target) {
        settle_inner(py, timeout)?;
    }
    clock::set_now_ns(target);
    Ok(())
}

/// Advance the virtual clock until no timers are pending.
#[pyfunction]
#[pyo3(signature = (*, timeout=5000.0))]
fn run_timers(py: Python, timeout: f64) -> PyResult<()> {
    require_virtual()?;
    settle_inner(py, timeout)?;
    for _ in 0..100_000 {
        if !clock::fire_next(u64::MAX) {
            return Ok(());
        }
        settle_inner(py, timeout)?;
    }
    Err(PyRuntimeError::new_err("run_timers(): timers keep rescheduling themselves"))
}

/// Fire every pending timer right away without settling first (escape hatch for work blocked behind a
/// sleeping handler). Returns the number fired.
#[pyfunction]
fn _fire_all_timers() -> usize {
    let mut n = 0;
    while n < 100_000 && clock::fire_next(u64::MAX) {
        n += 1;
    }
    n
}

/// Milliseconds of virtual time since the session started.
#[pyfunction]
fn now_ms() -> f64 {
    clock::now_ms()
}

/// Due times (virtual ms) of the pending timers, sorted.
#[pyfunction]
fn pending_timers() -> Vec<f64> {
    clock::pending().into_iter().map(|ns| ns as f64 / 1e6).collect()
}

/// Per-node counters: ``{name: {"received", "dropped", "queued", "panics"}}`` for live nodes.
#[pyfunction(name = "stats")]
fn py_stats<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    for s in stats::snapshot_all() {
        let d = PyDict::new(py);
        d.set_item("received", s.received)?;
        d.set_item("dropped", s.dropped)?;
        d.set_item("queued", s.queued)?;
        d.set_item("panics", s.panics)?;
        out.set_item(s.name, d)?;
    }
    Ok(out)
}

/// (dropped, panics) totals since the session started, including destroyed nodes.
#[pyfunction]
fn _totals() -> (u64, u64) {
    stats::totals()
}

/// Number of units of work currently in flight (diagnostics).
#[pyfunction]
fn _inflight() -> isize {
    inflight::count()
}

/// Exit codes passed to map2.exit() during the session.
#[pyfunction]
fn _exit_requests() -> Vec<i32> {
    memory::take_exit_requests()
}

#[pyfunction]
#[pyo3(signature = (*, clock="virtual", errors="collect"))]
fn _session_enter(py: Python, clock: &str, errors: &str) -> PyResult<()> {
    let virt = match clock {
        "virtual" => true,
        "real" => false,
        other => return Err(PyValueError::new_err(format!("clock must be 'virtual' or 'real', not {other:?}"))),
    };
    let policy = match errors {
        "collect" => errors::TestErrorPolicy::Collect,
        "default" => errors::TestErrorPolicy::Off,
        other => return Err(PyValueError::new_err(format!("errors must be 'collect' or 'default', not {other:?}"))),
    };
    if memory::memory_backend() {
        return Err(PyRuntimeError::new_err("a map2.testing session is already active"));
    }
    memory::clear();
    memory::take_exit_requests();
    errors::take();
    drop(crate::error::take_background_error(py));
    stats::reset_totals();
    clock::set_virtual(virt);
    inflight::new_epoch();
    errors::set_policy(policy);
    crate::node::async_loop::set_timeout(None);
    crate::user_code::set_slow_threshold(None);
    super::set_pause(super::Moment::Connecting, Duration::ZERO);
    super::set_pause(super::Moment::Closing, Duration::ZERO);
    crate::shutdown::set_default_timeout(None);
    *crate::global::DEFAULT_TRANSFORMER_PARAMS.write().unwrap() = Default::default();
    crate::hops::reset();
    crate::lock_keys::reset();
    devices::install();
    window::install();
    memory::set_active(true);
    Ok(())
}

#[pyfunction]
fn _session_exit(py: Python) {
    // coroutines still pending are cancelled; a blocked loop is abandoned
    if let Err(err) = crate::node::async_loop::stop(py, Duration::from_millis(500)) {
        err.restore(py);
    }
    crate::node::async_loop::resume(py);
    crate::node::async_loop::set_timeout(None);
    crate::user_code::set_slow_threshold(None);
    super::set_pause(super::Moment::Connecting, Duration::ZERO);
    super::set_pause(super::Moment::Closing, Duration::ZERO);
    crate::shutdown::set_default_timeout(None);
    crate::shutdown::drop_session_hooks(py);
    memory::set_active(false);
    crate::lock_keys::reset();
    devices::uninstall();
    window::uninstall();
    errors::set_policy(errors::TestErrorPolicy::Off);
    clock::set_virtual(false);
    inflight::new_epoch();
    errors::take();
    *crate::global::DEFAULT_TRANSFORMER_PARAMS.write().unwrap() = Default::default();
    crate::hops::reset();
}

/// How long a node waits for an ``async def`` callback before cancelling it (milliseconds; None: the default,
/// 5000). Reset at the start and end of every session. Same as ``map2.default(async_timeout=...)``.
#[pyfunction]
#[pyo3(signature = (ms))]
fn _set_async_timeout(ms: Option<f64>) {
    crate::node::async_loop::set_timeout(ms.map(crate::conversions::duration_ms));
}

/// How many waits for map2 the calling thread has started (settle() not included).
#[pyfunction]
fn _blocking_waits() -> u64 {
    crate::user_code::blocking_waits()
}

/// The callbacks (and other user code) running now that would be reported as slow.
#[pyfunction]
fn _watched() -> Vec<String> {
    crate::user_code::watched()
}

/// How long (milliseconds) a Reader, Device or Writer pauses before it closes, so that a call that doesn't wait for it
/// returns before that. Reset at the start and end of every session.
#[pyfunction]
fn _slow_closing(ms: f64) {
    super::set_pause(super::Moment::Closing, crate::conversions::duration_ms(ms));
}

/// How long (milliseconds) a Reader pauses between opening a device and calling `on_connect` for it. Reset like that.
#[pyfunction]
fn _slow_connecting(ms: f64) {
    super::set_pause(super::Moment::Connecting, crate::conversions::duration_ms(ms));
}

/// Whether a testing session is active.
#[pyfunction]
fn active() -> bool {
    memory::memory_backend()
}

// ---- fake input devices ----------------------------------------------------------------------------------

/// A fake input device plugged into the session's in-memory device hub (see ``add_device()``).
#[pyclass(module = "map2.testing", frozen)]
pub struct FakeDevice {
    dev: std::sync::Arc<devices::FakeDev>,
}

#[pymethods]
impl FakeDevice {
    /// Device node path (``/dev/input/event1000``, or the ``path`` given to ``add_device()``).
    #[getter]
    fn path(&self) -> String {
        self.dev.info.path.to_string_lossy().into()
    }
    /// sysfs path (identity of the device connection).
    #[getter]
    fn sys_path(&self) -> String {
        self.dev.info.sys_path.to_string_lossy().into()
    }
    /// The device name.
    #[getter]
    fn name(&self) -> Option<String> {
        self.dev.info.name.clone()
    }
    /// The ``map2.DeviceInfo`` readers see for this device.
    #[getter]
    fn info(&self, py: Python) -> PyResult<PyObject> {
        crate::device::py::DeviceInfoPy::new_py(py, self.dev.info.clone())
    }
    /// Keys the device reports as held (canonical names).
    #[getter]
    fn pressed_keys(&self, py: Python) -> PyResult<PyObject> {
        crate::device::py::key_name_set(py, self.dev.pressed())
    }
    /// Whether some reader holds an exclusive grab.
    #[getter]
    fn grabbed(&self) -> bool {
        self.dev.grabbed()
    }
    /// Number of open handles (readers/devices reading it).
    #[getter]
    fn open_handles(&self) -> usize {
        self.dev.open_handles()
    }
    /// False once unplugged.
    #[getter]
    fn connected(&self) -> bool {
        !self.dev.unplugged()
    }

    /// Emit events from the device, in the event notation (or a list of Event).
    ///
    /// With ``frame=True`` (default) and no explicit ``|`` in the input, every event becomes its own frame
    /// (event + SYN_REPORT), like a keyboard reporting one key at a time. Frames are delivered as separate
    /// read batches.
    ///
    /// Raises:
    ///     RuntimeError: the device was unplugged.
    ///     ValueError: invalid notation.
    #[pyo3(signature = (events, *, frame=true))]
    fn write(&self, events: &Bound<PyAny>, frame: bool) -> PyResult<()> {
        if self.dev.unplugged() {
            return Err(PyRuntimeError::new_err(format!("fake device '{}' was unplugged", self.path())));
        }
        let evs = parse_events(events)?;
        let is_syn = |e: &EvdevInputEvent| matches!(e.event_code, EventCode::EV_SYN(_));
        let has_syn = evs.iter().any(is_syn);
        let syn = || {
            EvdevInputEvent::new(
                &evdev_rs::TimeVal::new(0, 0),
                &EventCode::EV_SYN(evdev_rs::enums::EV_SYN::SYN_REPORT),
                0,
            )
        };
        let mut frames: Vec<Vec<EvdevInputEvent>> = vec![];
        if frame && !has_syn {
            for e in evs {
                frames.push(vec![e, syn()]);
            }
        } else {
            let mut cur = vec![];
            for e in evs {
                let end = is_syn(&e);
                cur.push(e);
                if end {
                    frames.push(std::mem::take(&mut cur));
                }
            }
            if !cur.is_empty() {
                frames.push(cur);
            }
        }
        for f in frames {
            self.dev.write(f);
        }
        Ok(())
    }

    /// Unplug the device: watchers get a removal, readers see ENODEV (and send synthetic releases for keys
    /// they forwarded). Idempotent.
    fn unplug(&self) {
        if let Some(hub) = devices::hub() {
            hub.remove(&self.dev);
        } else {
            self.dev.unplug_handles();
        }
    }

    fn __repr__(&self) -> String {
        format!("FakeDevice(path={:?}, name={:?})", self.path(), self.name().unwrap_or_default())
    }
}

/// Plug a fake input device into the session's device hub.
///
/// Readers/Watchers/``map2.Device`` created in the session see it like a real device (filters, grabs,
/// hotplug callbacks, synthetic releases on unplug). ``kind`` sets the ``ID_INPUT_*`` udev properties
/// (``"keyboard"``, ``"mouse"``, ...); ``properties`` adds/overrides udev properties. ``open_errno`` makes
/// opening the device fail with that OS error (e.g. ``errno.EACCES``) to test error handling.
///
/// Raises:
///     RuntimeError: no testing session is active.
#[pyfunction]
#[pyo3(signature = (name="map2 fake device", *, path=None, kind=None, vendor=0, product=0, bustype=3, phys=None, uniq=None, properties=None, open_errno=None))]
#[allow(clippy::too_many_arguments)]
fn add_device(
    name: &str,
    path: Option<String>,
    kind: Option<&Bound<PyAny>>,
    vendor: u16,
    product: u16,
    bustype: u16,
    phys: Option<String>,
    uniq: Option<String>,
    properties: Option<std::collections::BTreeMap<String, String>>,
    open_errno: Option<i32>,
) -> PyResult<FakeDevice> {
    let hub =
        devices::hub().ok_or_else(|| PyRuntimeError::new_err("add_device() needs an active map2.testing.session()"))?;
    let kinds: Vec<String> = match kind {
        None => vec!["keyboard".into(), "key".into()],
        Some(k) => match k.extract::<String>() {
            Ok(s) => vec![s],
            Err(_) => {
                k.extract::<Vec<String>>().map_err(|_| PyTypeError::new_err("kind must be a str or a list of str"))?
            }
        },
    };
    let mut info = devices::make_info(
        hub.next_index(),
        name,
        path,
        &kinds,
        vendor,
        product,
        bustype,
        phys,
        uniq,
        properties.unwrap_or_default(),
    );
    if kinds.iter().any(|k| k == "keyboard" || k == "key") {
        info.capabilities.keys.extend(1..=248u16);
    }
    if kinds.iter().any(|k| k == "mouse" || k == "touchpad") {
        info.capabilities.keys.extend(0x110..=0x117u16);
        info.capabilities.rel.extend([0u16, 1, 6, 8]);
    }
    let dev = hub.add_with(info, open_errno);
    Ok(FakeDevice { dev })
}

/// Fake devices currently plugged in.
#[pyfunction(name = "devices")]
fn py_devices() -> Vec<FakeDevice> {
    devices::hub().map(|h| h.devices().into_iter().map(|dev| FakeDevice { dev }).collect()).unwrap_or_default()
}

// ---- fake window backend ----------------------------------------------------------------------------------

/// Make a fake window the active one: every map2.Window created in the session gets its "focus" callbacks
/// called with ``{"class": cls, "title": title, "instance": instance}`` (and "blur" for the previous window
/// isn't sent: like the real backends, only "no window focused" produces a blur).
///
/// Raises:
///     RuntimeError: no testing session is active.
#[pyfunction]
#[pyo3(signature = (cls, title="", instance=""))]
fn focus(cls: &str, title: &str, instance: &str) -> PyResult<()> {
    let w = window::fake().ok_or_else(|| PyRuntimeError::new_err("focus() needs an active map2.testing.session()"))?;
    w.set_active(Some(crate::window::ActiveWindowInfo {
        class: cls.into(),
        title: title.into(),
        instance: instance.into(),
    }));
    Ok(())
}

/// No window is focused any more: "blur" callbacks get the previously focused window.
///
/// Raises:
///     RuntimeError: no testing session is active.
#[pyfunction]
fn blur() -> PyResult<()> {
    let w = window::fake().ok_or_else(|| PyRuntimeError::new_err("blur() needs an active map2.testing.session()"))?;
    w.set_active(None);
    Ok(())
}

const PY_LAYER: &str = include_str!("testing.py");

pub fn register(py: Python, parent: &Bound<PyModule>) -> PyResult<()> {
    let m = PyModule::new(py, "testing")?;
    m.add("CallbackError", py.get_type::<CallbackError>())?;
    m.add("SettleTimeout", settle_timeout_type(py))?;
    m.add_class::<Event>()?;
    m.add_class::<FakeDevice>()?;
    m.add_function(wrap_pyfunction!(add_device, &m)?)?;
    m.add_function(wrap_pyfunction!(focus, &m)?)?;
    m.add_function(wrap_pyfunction!(blur, &m)?)?;
    m.add_function(wrap_pyfunction!(py_devices, &m)?)?;
    m.add_function(wrap_pyfunction!(_parse, &m)?)?;
    m.add_function(wrap_pyfunction!(_render, &m)?)?;
    m.add_function(wrap_pyfunction!(push, &m)?)?;
    m.add_function(wrap_pyfunction!(_drain, &m)?)?;
    m.add_function(wrap_pyfunction!(_peek, &m)?)?;
    m.add_function(wrap_pyfunction!(settle, &m)?)?;
    m.add_function(wrap_pyfunction!(advance, &m)?)?;
    m.add_function(wrap_pyfunction!(run_timers, &m)?)?;
    m.add_function(wrap_pyfunction!(now_ms, &m)?)?;
    m.add_function(wrap_pyfunction!(_fire_all_timers, &m)?)?;
    m.add_function(wrap_pyfunction!(pending_timers, &m)?)?;
    m.add_function(wrap_pyfunction!(py_stats, &m)?)?;
    m.add_function(wrap_pyfunction!(_totals, &m)?)?;
    m.add_function(wrap_pyfunction!(_inflight, &m)?)?;
    m.add_function(wrap_pyfunction!(_exit_requests, &m)?)?;
    m.add_function(wrap_pyfunction!(_session_enter, &m)?)?;
    m.add_function(wrap_pyfunction!(_session_exit, &m)?)?;
    m.add_function(wrap_pyfunction!(active, &m)?)?;
    m.add_function(wrap_pyfunction!(_blocking_waits, &m)?)?;
    m.add_function(wrap_pyfunction!(_watched, &m)?)?;
    m.add_function(wrap_pyfunction!(_slow_closing, &m)?)?;
    m.add_function(wrap_pyfunction!(_slow_connecting, &m)?)?;
    m.add_function(wrap_pyfunction!(_set_async_timeout, &m)?)?;
    m.add_function(wrap_pyfunction!(crate::trace::_trace_state, &m)?)?;

    let code = CString::new(PY_LAYER).map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
    py.run(&code, Some(&m.dict()), None)?;

    parent.add_submodule(&m)?;
    m.setattr("__name__", "map2.testing")?;
    let modules = py.import("sys")?.getattr("modules")?;
    modules.set_item("map2.testing", &m)?;
    Ok(())
}
