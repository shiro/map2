//! `map2.Writer`: writes events into a virtual (uinput) device.
//!
//! Framing: `SYN_REPORT`s coming from upstream are passed through unchanged, so device frames
//! (mouse `REL_X`+`REL_Y`, multitouch, gamepad axes) stay intact. Events that arrive without a
//! trailing SYN (synthesised by mappers or `send()`) get one when the queue runs empty, and a
//! frame is also ended before a second event for the same key, so a tap is never a press and a
//! release in one frame. There is no pacing sleep.
//!
//! Key holds are counted per [`Origin`] (upstream node, device connection, or the writer's own `send()`), the
//! way a desktop counts key presses across the keyboards of a seat: a key goes down with its first holder and
//! up with its last, so two devices (or a device and `send()`) holding the same key don't release it for each
//! other. Each origin's own events are balanced by construction; unmatched ones are dropped.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use evdev_rs::enums::{EV_SYN, EventCode, EventType};
use pythonize::depythonize;
use tokio::time::Instant;

use super::state::SourceId;
use super::*;
use crate::conversions::{check_kwargs, extract_with_error};
use crate::device::backend::{self, OutputDevice};
use crate::device::virt_device::{DEFAULT_ABS_INFO, DeviceCapabilities, DeviceIds, is_mt_axis};
use crate::device::virtual_output_device::DeviceInitPolicy;
use crate::node_util::lock;
use crate::python::*;
use crate::xkb::XKBTransformer;
use crate::xkb_transformer_registry::{TransformerParams, XKB_TRANSFORMER_REGISTRY};
use crate::*;

static ID_COUNTER: AtomicU32 = AtomicU32::new(0);

/// Every Writer, weakly: shutdown releases and destroys the ones still alive.
static WRITERS: Mutex<Vec<std::sync::Weak<Shared>>> = Mutex::new(Vec::new());

fn live_writers() -> Vec<Arc<Shared>> {
    let mut writers = lock(&WRITERS);
    writers.retain(|w| w.strong_count() > 0);
    writers.iter().filter_map(|w| w.upgrade()).collect()
}

/// Flushes, releases every held key and destroys every open Writer; waits until `deadline`.
/// Needs no GIL.
pub fn close_all(deadline: std::time::Instant) {
    let writers = live_writers();
    for w in &writers {
        // [T] quiet: it may be closed already
        let _ = w.tx.send_quiet(WriterMsg::Close);
    }
    // shutdown machinery: runs on a shutdown thread, never on a writer task. Also waits for Writers that were freed or
    // closed in a callback before: their devices may still be in use for `close_delay`.
    for w in &writers {
        crate::user_code::internal_wait_until(deadline, || w.finished.load(Ordering::SeqCst));
    }
}

/// Emergency path (second Ctrl+C during shutdown): queue a release and close on every Writer
/// without waiting.
pub fn emergency_release_all() {
    for w in live_writers() {
        let _ = w.tx.send(WriterMsg::ReleaseAll);
        let _ = w.tx.send(WriterMsg::Close);
    }
}

/// `close_delay=` default: on close, destroy the device only this long after the last event, so programs that read the
/// uinput node see it (what they haven't read by then is lost).
const DEFAULT_CLOSE_DELAY: Duration = Duration::from_millis(20);

pub(crate) enum WriterMsg {
    Event(InputEvent, Origin),
    /// A device connection ended upstream (its releases were sent before this): drop its holds.
    SourceGone(SourceId),
    /// The upstream link `id` was removed: release what only it held.
    Unlinked(Uuid),
    /// Key-up for every key this writer holds, then SYN.
    ReleaseAll,
    /// Acknowledged once everything queued before it has been written.
    Flush(std_mpsc::Sender<()>),
    /// Release everything, destroy the device, stop: see [`Shared::finished`].
    Close,
}

struct Shared {
    name: String,
    tx: crate::testing::channel::Sender<WriterMsg>, // [T] testing hook: tracked queue
    /// Upstream nodes, weakly: links keep their targets alive, not the other way round.
    prev: Mutex<HashMap<Uuid, std::sync::Weak<dyn LinkSrc>>>,
    /// `EV_KEY` codes currently pressed on the output device.
    pressed: Mutex<BTreeSet<u16>>,
    closed: AtomicBool,
    /// the device is destroyed
    finished: AtomicBool,
}

/// Marks a Writer as finished when dropped, also if its task panics.
struct Finish(Arc<Shared>);

impl Drop for Finish {
    fn drop(&mut self) {
        self.0.finished.store(true, Ordering::SeqCst);
    }
}

fn syn_report() -> EvdevInputEvent {
    EvdevInputEvent::new(&evdev_rs::TimeVal::new(0, 0), &EventCode::EV_SYN(EV_SYN::SYN_REPORT), 0)
}

/// Writes events with correct framing and tracks pressed keys. Pure logic over an
/// [`OutputDevice`], unit-tested below.
struct FrameWriter {
    out: Box<dyn OutputDevice>,
    transformer: Arc<XKBTransformer>,
    shared: Arc<Shared>,
    /// Something was written since the last SYN_REPORT.
    dirty: bool,
    /// Keys written in the current frame.
    frame_keys: BTreeSet<u16>,
    /// A key event was dropped (not the first down / last up) since the last SYN_REPORT.
    swallowed: bool,
    /// Who holds each `EV_KEY` code that is down on the output device (never empty).
    holders: BTreeMap<u16, Vec<Origin>>,
    write_error_logged: bool,
    /// events written while tracing a batch (`map2.trace()`)
    trace: Option<Vec<EvdevInputEvent>>,
}

impl FrameWriter {
    fn raw_write(&mut self, ev: &EvdevInputEvent) {
        if let Some(t) = self.trace.as_mut()
            && !crate::trace::is_noise(ev)
        {
            t.push(ev.clone());
        }
        if let EventCode::EV_KEY(key) = ev.event_code
            && let Some(lock_key) = self.transformer.lock_key(&key)
        {
            crate::lock_keys::key(lock_key, ev.value);
        }
        if let Err(err) = self.out.write(ev)
            && !self.write_error_logged
        {
            crate::logging::warn(format!("Writer '{}': failed to write event: {err}", self.shared.name));
            self.write_error_logged = true;
        }
    }

    fn syn(&mut self) {
        self.raw_write(&syn_report());
        self.dirty = false;
        self.swallowed = false;
        self.frame_keys.clear();
    }

    /// Ends the current frame if anything was written since the last SYN.
    fn end_frame(&mut self) {
        if self.dirty {
            self.syn();
        }
        self.swallowed = false;
    }

    fn write(&mut self, ev: &EvdevInputEvent, origin: Origin) {
        match ev.event_code {
            // a frame that is empty because its key events were dropped isn't written
            EventCode::EV_SYN(EV_SYN::SYN_REPORT) if !self.dirty && self.swallowed => self.swallowed = false,
            EventCode::EV_SYN(EV_SYN::SYN_REPORT) => {
                self.raw_write(ev);
                self.dirty = false;
                self.swallowed = false;
                self.frame_keys.clear();
            }
            // pass multitouch protocol A separators through; SYN_DROPPED/SYN_CONFIG mean nothing
            // on an output device
            EventCode::EV_SYN(EV_SYN::SYN_MT_REPORT) => {
                self.raw_write(ev);
                self.dirty = true;
            }
            EventCode::EV_SYN(_) => {}
            // virtual keys and modifiers (`%launch`, `&nav`) only exist between nodes; they never reach the device
            code if crate::modifier::is_virtual_event(&code) => {}
            EventCode::EV_KEY(key) => {
                let code = key as u16;
                if self.hold(code, ev.value, origin) {
                    self.write_key(ev, code);
                } else {
                    self.swallowed = true;
                }
            }
            _ => {
                self.raw_write(ev);
                self.dirty = true;
            }
        }
    }

    /// Updates the holders of `code` for a key event from `origin`; returns whether it changes the output
    /// device and must be written: the first down, the last up, a repeat from a holder.
    fn hold(&mut self, code: u16, value: i32, origin: Origin) -> bool {
        // a device linked on its own while one of its keys is down pressed the key over its Reader's link
        let same = |o: &Origin| match (o, &origin) {
            (Origin::Device { source: a, .. }, Origin::Device { source: b, .. }) => a == b,
            (o, origin) => o == origin,
        };
        match value {
            1 => {
                let holders = self.holders.entry(code).or_default();
                if holders.iter().any(same) {
                    return false;
                }
                holders.push(origin);
                holders.len() == 1
            }
            0 => {
                let Some(holders) = self.holders.get_mut(&code) else { return false };
                let Some(i) = holders.iter().position(same) else { return false };
                holders.remove(i);
                if holders.is_empty() {
                    self.holders.remove(&code);
                    true
                } else {
                    false
                }
            }
            _ => self.holders.get(&code).is_some_and(|h| h.iter().any(same)),
        }
    }

    fn write_key(&mut self, ev: &EvdevInputEvent, code: u16) {
        if self.frame_keys.contains(&code) {
            self.syn();
        }
        self.raw_write(ev);
        self.dirty = true;
        self.frame_keys.insert(code);
        let mut pressed = lock(&self.shared.pressed);
        match ev.value {
            1 => {
                pressed.insert(code);
            }
            0 => {
                pressed.remove(&code);
            }
            _ => {}
        }
    }

    /// Drops every hold of the origins matching `pred` and writes key-ups (then SYN) for the keys nobody
    /// holds any more. Returns whether anything was released.
    fn release_where(&mut self, pred: impl Fn(&Origin) -> bool) -> bool {
        let mut released = vec![];
        self.holders.retain(|code, holders| {
            holders.retain(|o| !pred(o));
            if holders.is_empty() {
                released.push(*code);
            }
            !holders.is_empty()
        });
        if released.is_empty() {
            return false;
        }
        self.end_frame();
        let mut pressed = lock(&self.shared.pressed);
        for &code in &released {
            pressed.remove(&code);
        }
        drop(pressed);
        for code in released {
            let code = evdev_rs::util::int_to_event_code(EventType::EV_KEY as u32, code as u32);
            self.raw_write(&EvdevInputEvent::new(&evdev_rs::TimeVal::new(0, 0), &code, 0));
            self.dirty = true;
        }
        self.syn();
        true
    }

    /// Releases every held key and forgets all holders. Returns whether anything was released.
    fn release_all(&mut self) -> bool {
        self.release_where(|_| true)
    }
}

async fn writer_task(fw: FrameWriter, mut rx: crate::testing::channel::Receiver<WriterMsg>, close_delay: Duration) {
    let finish = Finish(fw.shared.clone());
    let mut fw = fw; // declared after `finish`, so that a panic drops the device first
    let mut closing = false;
    let mut last_events: Option<Instant> = None;
    // the tokens of the batch that closes the writer, until the held keys are released
    let mut closing_tokens = vec![];
    while !closing {
        // all senders gone (unreachable writer): close
        let Some(first) = rx.recv().await else { break };
        // [T] testing hook: tokens are kept until the batch is written
        let mut batch = vec![first];
        while let Some(m) = rx.try_recv() {
            batch.push(m);
        }
        let mut tokens = Vec::with_capacity(batch.len());
        let mut wrote = false;
        // one relaxed load per batch when tracing is off
        let traced = crate::trace::on(&fw.shared.name);
        let mut notes: Vec<String> = vec![];
        if traced {
            fw.trace = Some(vec![]);
        }
        for (msg, token) in batch {
            tokens.push(token);
            if closing {
                continue;
            }
            match msg {
                WriterMsg::Event(InputEvent::Raw(ev), origin) => {
                    fw.write(&ev, origin);
                    wrote = true;
                }
                #[allow(unreachable_patterns)]
                WriterMsg::Event(..) => {}
                WriterMsg::SourceGone(gone) => {
                    wrote |= fw.release_where(|o| matches!(o, Origin::Device { source, .. } if *source == gone));
                }
                WriterMsg::Unlinked(id) => {
                    wrote |= fw.release_where(|o| o.link() == Some(&id));
                }
                WriterMsg::ReleaseAll => {
                    let released = fw.release_all();
                    wrote |= released;
                    if released && traced {
                        notes.push("release_all()".to_string());
                    }
                }
                WriterMsg::Flush(ack) => {
                    fw.end_frame();
                    let _ = ack.send(());
                }
                WriterMsg::Close => closing = true,
            }
        }
        fw.end_frame();
        if wrote {
            last_events = Some(Instant::now());
        }
        if let Some(written) = fw.trace.take()
            && !written.is_empty()
        {
            let header = format!("Writer '{}'", fw.shared.name);
            crate::trace::emit(crate::trace::line_with_header(&header, &crate::trace::render(&written), None, &notes));
        }
        if closing {
            closing_tokens = tokens;
        }
    }

    crate::testing::pause(crate::testing::Moment::Closing); // [T] testing hook
    fw.shared.closed.store(true, Ordering::SeqCst);
    fw.end_frame();
    let traced = crate::trace::on(&fw.shared.name);
    if traced {
        fw.trace = Some(vec![]);
    }
    let released = fw.release_all();
    if let Some(written) = fw.trace.take()
        && !written.is_empty()
    {
        let header = format!("Writer '{}'", fw.shared.name);
        let notes = ["closed: releasing held keys".to_string()];
        crate::trace::emit(crate::trace::line_with_header(&header, &crate::trace::render(&written), None, &notes));
    }
    drop(closing_tokens);
    if released {
        last_events = Some(Instant::now());
    }
    if let Some(last) = last_events
        && !crate::testing::memory_backend()
    {
        tokio::time::sleep(close_delay.saturating_sub(last.elapsed())).await;
    }
    drop(fw); // destroys the uinput device
    drop(finish);
}

/// [T] testing hook: inside a `map2.testing.session()` without a custom output backend, record
/// into the testing memory instead of creating a uinput device.
struct TestingMemoryOutput {
    id: Uuid,
}

impl OutputDevice for TestingMemoryOutput {
    fn write(&mut self, ev: &EvdevInputEvent) -> std::io::Result<()> {
        crate::testing::memory::record(&self.id, ev.clone());
        Ok(())
    }
}

const CAPABILITY_KEYS: &[&str] = &["keys", "buttons", "rel", "abs"];
const ABS_SPEC_KEYS: &[&str] = &["value", "min", "max", "fuzz", "flat", "resolution"];

fn unknown_key(what: &str, key: &str, valid: &[&str]) -> PyErr {
    let hint = crate::conversions::suggest(key, valid).map(|s| format!(" (did you mean '{s}'?)")).unwrap_or_default();
    PyTypeError::new_err(format!("unknown {what} key '{key}'{hint}; valid keys: {}", valid.join(", ")))
}

/// Rejects unknown keys in the capabilities dict and in absolute axis specs.
fn check_capability_keys(value: &Bound<PyAny>) -> PyResult<()> {
    let Ok(dict) = value.downcast::<PyDict>() else { return Ok(()) };
    for (k, v) in dict.iter() {
        let Ok(k) = k.extract::<String>() else { continue };
        if !CAPABILITY_KEYS.contains(&k.as_str()) {
            return Err(unknown_key("capabilities", &k, CAPABILITY_KEYS));
        }
        if k == "abs"
            && let Ok(axes) = v.downcast::<PyDict>()
        {
            for (_, spec) in axes.iter() {
                if let Ok(spec) = spec.downcast::<PyDict>() {
                    for sk in spec.keys() {
                        let sk: String = sk.extract().unwrap_or_default();
                        if !ABS_SPEC_KEYS.contains(&sk.as_str()) {
                            return Err(unknown_key("absolute axis spec", &sk, ABS_SPEC_KEYS));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn parse_capabilities(value: &Bound<PyAny>) -> PyResult<DeviceCapabilities> {
    check_capability_keys(value)?;
    let spec: capabilities::Capabilities = depythonize(value).map_err(|err| {
        PyTypeError::new_err(format!(
            "invalid 'capabilities': {err}; expected a dict like {{\"keys\": True, \"buttons\": True, \"rel\": True, \
             \"abs\": True | {{\"X\": {{\"min\": 0, \"max\": 255}}}}}}"
        ))
    })?;
    let mut caps = DeviceCapabilities::new();
    if spec.keys {
        caps.enable_all_keyboard();
    }
    if spec.buttons {
        caps.enable_all_buttons();
    }
    if spec.rel {
        caps.enable_all_rel();
    }
    match spec.abs {
        capabilities::Abs::Bool(true) => caps.enable_all_abs(),
        capabilities::Abs::Bool(false) => {}
        capabilities::Abs::Specification(axes) => {
            for (key, value) in axes.iter() {
                let tag = parse_abs_tag(key)
                    .map_err(|_| PyValueError::new_err(format!("invalid absolute axis '{key}' in 'capabilities'")))?;
                let info = match value {
                    capabilities::AbsSpec::Bool(true) => {
                        if is_mt_axis(tag) {
                            return Err(PyValueError::new_err(format!(
                                "multitouch axis '{key}' needs an explicit range, e.g. {{\"min\": 0, \"max\": 9}}"
                            )));
                        }
                        DEFAULT_ABS_INFO
                    }
                    capabilities::AbsSpec::Bool(false) => continue,
                    capabilities::AbsSpec::AbsInfo(x) => x.clone().into_evdev(),
                };
                if info.minimum > info.maximum {
                    return Err(PyValueError::new_err(format!("axis '{key}': min must not be greater than max")));
                }
                if tag == evdev_rs::enums::EV_ABS::ABS_MT_SLOT && info.maximum > 99 {
                    return Err(PyValueError::new_err(format!("axis '{key}': max must be at most 99 (kernel limit)")));
                }
                caps.enable_abs(tag, info);
            }
        }
    }
    Ok(caps)
}

/// `clone_from=` accepts a path, a `Device`, or a `Reader` (its first device).
fn clone_source_path(value: &Bound<PyAny>) -> PyResult<String> {
    if let Ok(path) = value.extract::<String>() {
        return Ok(path);
    }
    if let Ok(device) = value.downcast::<crate::device::py::DevicePy>() {
        return Ok(device.borrow().shared().info.path.to_string_lossy().to_string());
    }
    if value.downcast::<Reader>().is_ok() {
        let devices = value.getattr("devices")?;
        let first = devices.try_iter()?.next().transpose()?.ok_or_else(|| {
            crate::error::device_err(
                crate::error::Map2Exc::DeviceNotFound,
                "clone_from: the Reader has no open device to clone",
                None,
                None,
            )
        })?;
        return first.getattr("path")?.extract();
    }
    Err(PyTypeError::new_err(format!(
        "'clone_from' expects a device path, a Device or a Reader, not {}",
        crate::conversions::get_py_type(value)
    )))
}

const WRITER_KWARGS: &[&str] = &[
    "name",
    "device_name",
    "phys",
    "vendor",
    "product",
    "bustype",
    "version",
    "capabilities",
    "clone_from",
    "close_delay",
    "model",
    "layout",
    "variant",
    "options",
];

/// An optional 16-bit device id (`vendor=0x46d`).
fn id_kwarg(options: &HashMap<String, Bound<PyAny>>, key: &str) -> PyResult<Option<u16>> {
    let Some(v) = options.get(key).filter(|v| !v.is_none()) else { return Ok(None) };
    if v.downcast::<pyo3::types::PyInt>().is_err() || v.downcast::<pyo3::types::PyBool>().is_ok() {
        return Err(PyTypeError::new_err(format!(
            "Writer(): '{key}' expects an int, not {}",
            crate::conversions::get_py_type(v)
        )));
    }
    v.extract::<u16>()
        .map(Some)
        .map_err(|_| PyValueError::new_err(format!("Writer(): '{key}' must be in 0..=0xffff, got {v}")))
}

/// Writes events into a virtual output device
#[pyclass(module = "map2", weakref)]
pub struct Writer {
    pub id: Uuid,
    transformer: Arc<XKBTransformer>,
    shared: Arc<Shared>,
}

impl Writer {
    fn enqueue(&self, msg: WriterMsg) -> PyResult<()> {
        if self.shared.closed.load(Ordering::SeqCst) {
            return Err(crate::error::node_closed(format!("Writer '{}'", self.shared.name)));
        }
        self.shared.tx.send(msg).map_err(|_| crate::error::node_closed(format!("Writer '{}'", self.shared.name)))
    }

    /// Enqueues `msg` (which carries the ack sender) and waits for the ack, raising `map2.Timeout` if it doesn't
    /// come in time. From user code (callbacks) it doesn't wait and returns (see [`crate::user_code`]).
    fn request(
        &self,
        py: Python,
        timeout: f64,
        call: &str,
        make: impl FnOnce(std_mpsc::Sender<()>) -> WriterMsg,
    ) -> PyResult<()> {
        let (ack_tx, ack_rx) = std_mpsc::channel();
        self.enqueue(make(ack_tx))?;
        if !crate::user_code::may_wait() {
            return Ok(());
        }
        let wait = crate::conversions::duration_ms(timeout);
        match crate::user_code::wait_recv(py, ack_rx, wait)? {
            Some(()) => Ok(()),
            None => Err(crate::user_code::timed_out(&format!("Writer '{}'", self.shared.name), call, wait)),
        }
    }
}

#[pymethods]
impl Writer {
    #[new]
    #[pyo3(signature = (**kwargs))]
    pub fn new(py: Python, kwargs: Option<PyBound<PyDict>>) -> PyResult<Py<Self>> {
        let options: HashMap<String, Bound<PyAny>> = match kwargs {
            Some(py_dict) => py_dict.extract()?,
            None => HashMap::new(),
        };
        check_kwargs(&options, WRITER_KWARGS, "Writer")?;
        crate::shutdown::install_signal_handlers(py);

        let name = extract_with_error::<String>(&options, "name")?
            .unwrap_or_else(|| format!("Writer {}", node_util::next_id(&ID_COUNTER)));
        let device_name = extract_with_error::<String>(&options, "device_name")?;
        let ids = DeviceIds {
            phys: extract_with_error::<String>(&options, "phys")?,
            vendor: id_kwarg(&options, "vendor")?,
            product: id_kwarg(&options, "product")?,
            bustype: id_kwarg(&options, "bustype")?,
            version: id_kwarg(&options, "version")?,
        };
        let close_delay = match options.get("close_delay").filter(|v| !v.is_none()) {
            None => DEFAULT_CLOSE_DELAY,
            Some(v) => {
                let ms = if v.downcast::<pyo3::types::PyBool>().is_ok() { None } else { v.extract::<i64>().ok() };
                let ms = ms.ok_or_else(|| {
                    PyTypeError::new_err(format!(
                        "Writer(): 'close_delay' expects an int (milliseconds), not {}",
                        crate::conversions::get_py_type(v)
                    ))
                })?;
                crate::conversions::ms_value(ms, "close_delay", "Writer", 0)?
            }
        };

        let kbd_model = extract_with_error::<String>(&options, "model")?;
        let kbd_layout = extract_with_error::<String>(&options, "layout")?;
        let kbd_variant = extract_with_error::<String>(&options, "variant")?;
        let kbd_options = extract_with_error::<String>(&options, "options")?;

        let device_init_policy = match options.get("clone_from") {
            Some(existing) => {
                if options.contains_key("capabilities") {
                    return Err(PyTypeError::new_err("expected only one of: 'clone_from', 'capabilities'"));
                }
                let fd_path = clone_source_path(existing)?;
                DeviceInitPolicy::CloneExistingDevice { name: device_name, fd_path, ids }
            }
            None => {
                let caps = match options.get("capabilities") {
                    Some(spec) => parse_capabilities(spec)?,
                    None => {
                        let mut caps = DeviceCapabilities::new();
                        caps.enable_all_keyboard();
                        caps.enable_all_buttons();
                        caps.enable_all_rel();
                        caps
                    }
                };
                DeviceInitPolicy::NewDevice(device_name.unwrap_or("Virtual map2 output".to_string()), caps, ids)
            }
        };

        let transformer = XKB_TRANSFORMER_REGISTRY
            .get(&TransformerParams::new(kbd_model, kbd_layout, kbd_variant, kbd_options))
            .map_err(|err| PyValueError::new_err(format!("invalid keyboard layout: {err}")))?;

        let id = Uuid::new_v4();

        // [T] testing hook: memory output inside map2.testing.session()
        let out: Box<dyn OutputDevice> = if crate::testing::memory_backend() && !backend::has_custom_output_backend() {
            Box::new(TestingMemoryOutput { id })
        } else {
            {
                let target = match &device_init_policy {
                    DeviceInitPolicy::CloneExistingDevice { fd_path, .. } => std::path::PathBuf::from(fd_path),
                    DeviceInitPolicy::NewDevice(..) => std::path::PathBuf::from("/dev/uinput"),
                };
                backend::output_backend()
                    .create(&device_init_policy)
                    .map_err(|err| crate::error::device_err_from_anyhow(&target, &err))?
            }
        };

        // [T] testing hook: tracked input queue (in-flight tokens + stats)
        let stats = crate::testing::stats::register(name.clone());
        let (tx, rx) = crate::testing::channel::unbounded::<WriterMsg>(stats);
        let shared = Arc::new(Shared {
            name,
            tx,
            prev: Mutex::new(HashMap::new()),
            pressed: Mutex::new(BTreeSet::new()),
            closed: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        });
        {
            let mut writers = lock(&WRITERS);
            writers.retain(|w| w.strong_count() > 0);
            writers.push(Arc::downgrade(&shared));
        }
        let fw = FrameWriter {
            out,
            transformer: transformer.clone(),
            shared: shared.clone(),
            dirty: false,
            frame_keys: BTreeSet::new(),
            swallowed: false,
            holders: BTreeMap::new(),
            write_error_logged: false,
            trace: None,
        };
        get_runtime().spawn(writer_task(fw, rx, close_delay));

        Py::new(py, Self { id, shared, transformer })
    }

    /// Links `node` to this writer (same as `node.link_to(writer)`).
    pub fn link_from(this: Bound<'_, Self>, target: &PyBound<PyAny>) -> PyResult<()> {
        Writer::get_link(this).py_link_from(target)
    }

    /// Removes the link from `node`; returns whether it existed. Keys only `node` held are released.
    pub fn unlink_from(this: Bound<'_, Self>, target: &PyBound<PyAny>) -> PyResult<bool> {
        Writer::get_link(this).py_unlink_from(target)
    }

    /// Removes all links from upstream nodes.
    pub fn unlink_from_all(this: Bound<'_, Self>) {
        Writer::get_link(this).py_unlink_from_all();
    }

    /// Removes all links (same as `unlink_from_all()`).
    pub fn unlink_all(this: Bound<'_, Self>) {
        Writer::unlink_from_all(this);
    }

    /// The node name.
    #[getter]
    pub fn name(&self) -> String {
        self.shared.name.clone()
    }

    /// The nodes linked to this writer.
    #[getter]
    pub fn prev(&self, py: Python) -> Vec<PyObject> {
        // collected first: no lock held while the handles are looked up (Python code)
        let prev: Vec<Arc<dyn LinkSrc>> = lock(&self.shared.prev).values().filter_map(|v| v.upgrade()).collect();
        prev.into_iter().map(|v| v.py_object().clone_ref(py).into_any()).collect()
    }

    /// Writes a key sequence. `send()` holds keys on its own, next to the linked sources. Raises
    /// `map2.ParseError` for an invalid sequence and `map2.NodeClosed` after `close()`.
    pub fn send(&self, val: String) -> PyResult<()> {
        let actions = parse_key_sequence(val.as_str(), Some(&self.transformer))
            .map_err(crate::node::callback::parse_anyhow_to_py)?
            .to_key_actions();

        for action in actions {
            self.enqueue(WriterMsg::Event(InputEvent::Raw(action.to_input_ev()), Origin::Local))?;
        }
        Ok(())
    }

    /// Keys currently held on the output device (canonical names), e.g. `frozenset({"left_ctrl", "a"})`.
    #[getter]
    pub fn pressed_keys(&self, py: Python) -> PyResult<PyObject> {
        let keys: Vec<u16> = lock(&self.shared.pressed).iter().copied().collect();
        crate::device::py::key_name_set(py, keys)
    }

    /// Whether the writer was closed.
    #[getter]
    pub fn closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
    }

    /// Releases every key this writer holds, whoever holds it (after the events already queued), and
    /// forgets the holds. Returns once the releases are written; raises `map2.Timeout` after `timeout`
    /// milliseconds. In a callback it queues the releases and returns at once.
    #[pyo3(signature = (timeout=1000.0))]
    pub fn release_all(&self, py: Python, timeout: f64) -> PyResult<()> {
        self.enqueue(WriterMsg::ReleaseAll)?;
        self.request(py, timeout, "release_all()", WriterMsg::Flush)
    }

    /// Waits until every event queued so far is written. Raises `map2.Timeout` on timeout and
    /// `RuntimeError` in a callback (it only waits).
    #[pyo3(signature = (timeout=1000.0))]
    pub fn flush(&self, py: Python, timeout: f64) -> PyResult<()> {
        if !crate::user_code::may_wait() {
            return Err(crate::user_code::cannot_wait_here("flush()"));
        }
        self.request(py, timeout, "flush()", WriterMsg::Flush)
    }

    /// Writes what is queued, releases every held key and destroys the virtual device.
    /// Idempotent; afterwards `send()` raises. In a callback it returns at once.
    #[pyo3(signature = (timeout=1000.0))]
    pub fn close(&self, py: Python, timeout: f64) -> PyResult<()> {
        let deadline = std::time::Instant::now() + crate::conversions::duration_ms(timeout);
        // an error means that it is closed already, e.g. in a callback; it may still be writing
        let _ = self.enqueue(WriterMsg::Close);
        let waited = if crate::user_code::may_wait() {
            crate::user_code::wait_until(py, deadline, || self.shared.finished.load(Ordering::SeqCst)).map(drop)
        } else {
            Ok(())
        };
        self.shared.closed.store(true, Ordering::SeqCst);
        // interrupted (Ctrl+C): the writer is closed all the same, its task finishes in the background
        waited
    }
}

impl Writer {
    pub fn get_link(this: Bound<'_, Self>) -> Arc<dyn LinkDst> {
        let obj = Arc::new(this.clone().unbind().into_any());
        let this = this.borrow();
        Arc::new(WriterLink { id: this.id, shared: this.shared.clone(), py_object: obj })
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // non-blocking: the task releases held keys and destroys the device ([T] quiet: the writer may
        // already be closed, e.g. by map2.shutdown(); that's not a dropped event)
        let _ = self.shared.tx.send_quiet(WriterMsg::Close);
    }
}

#[derive(Clone)]
pub struct WriterLink {
    id: Uuid,
    shared: Arc<Shared>,
    py_object: Arc<PyObject>,
}

impl WriterLink {
    /// Queues the release of what only upstream `id` held (in order with the events it already sent).
    fn unlinked(&self, id: Uuid) {
        // [T] quiet: a closed writer has nothing left to release
        let _ = self.shared.tx.send_quiet(WriterMsg::Unlinked(id));
    }
}

impl LinkDst for WriterLink {
    fn id(&self) -> &Uuid {
        &self.id
    }
    fn link_from(&self, node: Arc<dyn LinkSrc>) -> Result<()> {
        lock(&self.shared.prev).insert(*node.id(), Arc::downgrade(&node));
        Ok(())
    }
    fn unlink_from(&self, id: &Uuid) -> Result<bool> {
        let removed = lock(&self.shared.prev).remove(id).is_some();
        if removed {
            self.unlinked(*id);
        }
        Ok(removed)
    }
    fn send(&self, ev: InputEvent) -> Result<()> {
        self.send_from(ev, SourceId::UPSTREAM, Origin::Local, 0)
    }
    fn send_from(&self, ev: InputEvent, _source: SourceId, origin: Origin, _hop: crate::hops::Hop) -> Result<()> {
        let InputEvent::Raw(raw) = &ev;
        // held until the event is queued, so that an unlink can't queue its releases in between
        let _linked;
        if let Some(link) = origin.link()
            && raw.value == 1
            && matches!(raw.event_code, EventCode::EV_KEY(_))
        {
            let prev = lock(&self.shared.prev);
            if !prev.contains_key(link) {
                return Ok(()); // sent while the link was being removed: nothing would release it
            }
            _linked = prev;
        }
        self.shared
            .tx
            .send(WriterMsg::Event(ev, origin))
            .map_err(|_| anyhow!("Writer '{}' is closed", self.shared.name))
    }
    fn source_gone(&self, source: SourceId, _hop: crate::hops::Hop) {
        // [T] quiet: a closed writer has nothing left to release
        let _ = self.shared.tx.send_quiet(WriterMsg::SourceGone(source));
    }
    fn py_object(&self) -> Arc<PyObject> {
        self.py_object.clone()
    }
    fn clear_prev(&self) -> Vec<Arc<dyn LinkSrc>> {
        let prev: Vec<_> = lock(&self.shared.prev).drain().collect();
        prev.into_iter()
            .filter_map(|(id, v)| {
                self.unlinked(id);
                v.upgrade()
            })
            .collect()
    }
    fn prev(&self) -> Vec<Arc<dyn LinkSrc>> {
        lock(&self.shared.prev).values().filter_map(|v| v.upgrade()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evdev_rs::enums::{EV_KEY, EV_REL};

    struct Rec(Arc<Mutex<Vec<(EventCode, i32)>>>);
    impl OutputDevice for Rec {
        fn write(&mut self, ev: &EvdevInputEvent) -> std::io::Result<()> {
            self.0.lock().unwrap().push((ev.event_code, ev.value));
            Ok(())
        }
    }

    type Recorded = Arc<Mutex<Vec<(EventCode, i32)>>>;

    fn fw() -> (FrameWriter, Recorded) {
        let rec = Arc::new(Mutex::new(vec![]));
        let (tx, _rx) = queue();
        (fw_for(tx, Box::new(Rec(rec.clone()))), rec)
    }

    fn queue() -> (crate::testing::channel::Sender<WriterMsg>, crate::testing::channel::Receiver<WriterMsg>) {
        crate::testing::channel::unbounded(crate::testing::stats::register("test writer"))
    }

    fn fw_for(tx: crate::testing::channel::Sender<WriterMsg>, out: Box<dyn OutputDevice>) -> FrameWriter {
        let shared = Arc::new(Shared {
            name: "w".into(),
            tx,
            prev: Mutex::new(HashMap::new()),
            pressed: Mutex::new(BTreeSet::new()),
            closed: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        });
        FrameWriter {
            out,
            transformer: Arc::new(XKBTransformer::default()),
            shared,
            dirty: false,
            frame_keys: BTreeSet::new(),
            swallowed: false,
            holders: BTreeMap::new(),
            write_error_logged: false,
            trace: None,
        }
    }

    fn ev(code: EventCode, value: i32) -> EvdevInputEvent {
        EvdevInputEvent::new(&evdev_rs::TimeVal::new(0, 0), &code, value)
    }
    const SYN: EventCode = EventCode::EV_SYN(EV_SYN::SYN_REPORT);
    const A: EventCode = EventCode::EV_KEY(EV_KEY::KEY_A);

    #[test]
    fn device_frames_pass_through_unchanged() {
        let (mut w, rec) = fw();
        let x = EventCode::EV_REL(EV_REL::REL_X);
        let y = EventCode::EV_REL(EV_REL::REL_Y);
        for e in [ev(x, 1), ev(y, 2), ev(SYN, 0)] {
            w.write(&e, Origin::Local);
        }
        w.end_frame();
        assert_eq!(*rec.lock().unwrap(), vec![(x, 1), (y, 2), (SYN, 0)], "no extra SYN, no split frame");
    }

    #[test]
    fn synthetic_events_get_a_syn_and_taps_are_split() {
        let (mut w, rec) = fw();
        w.write(&ev(A, 1), Origin::Local);
        w.write(&ev(A, 0), Origin::Local);
        w.end_frame();
        w.end_frame();
        assert_eq!(*rec.lock().unwrap(), vec![(A, 1), (SYN, 0), (A, 0), (SYN, 0)]);
    }

    #[test]
    fn release_all_releases_held_keys() {
        let (mut w, rec) = fw();
        let ctrl = EventCode::EV_KEY(EV_KEY::KEY_LEFTCTRL);
        for e in [ev(ctrl, 1), ev(A, 1), ev(SYN, 0), ev(A, 2), ev(SYN, 0)] {
            w.write(&e, Origin::Local);
        }
        rec.lock().unwrap().clear();
        assert!(w.release_all());
        assert_eq!(*rec.lock().unwrap(), vec![(ctrl, 0), (A, 0), (SYN, 0)]);
        assert!(!w.release_all(), "nothing left");
        assert!(lock(&w.shared.pressed).is_empty());
    }

    const DELAY: Duration = Duration::from_millis(150);

    fn key(value: i32, origin: Origin) -> WriterMsg {
        WriterMsg::Event(InputEvent::Raw(ev(A, value)), origin)
    }

    #[tokio::test(start_paused = true)]
    async fn device_stays_for_the_close_delay_after_the_last_event() {
        for (msgs, stays, case) in [
            (vec![key(1, Origin::Local)], DELAY, "key released on close"),
            (vec![key(1, Origin::Local), key(0, Origin::Local)], DELAY, "key released before"),
            (vec![], Duration::ZERO, "nothing written"),
        ] {
            let (w, _) = fw();
            let (tx, rx) = crate::testing::channel::unbounded::<WriterMsg>(crate::testing::stats::register("closing"));
            for msg in msgs {
                let _ = tx.send(msg);
            }
            let _ = tx.send(WriterMsg::Close);
            let start = Instant::now();
            writer_task(w, rx, DELAY).await;
            assert_eq!(start.elapsed(), stays, "{case}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn close_delay_counts_from_a_release_without_an_event() {
        let link = Uuid::from_u128(1);
        for release in [WriterMsg::ReleaseAll, WriterMsg::Unlinked(link)] {
            let (w, rec) = fw();
            let (tx, rx) = crate::testing::channel::unbounded::<WriterMsg>(crate::testing::stats::register("closing"));
            let task = tokio::spawn(writer_task(w, rx, DELAY));
            let _ = tx.send(key(1, Origin::Node(link)));
            tokio::time::sleep(DELAY).await;
            let released = Instant::now();
            let _ = tx.send(release);
            tokio::time::sleep(DELAY / 3).await;
            assert!(rec.lock().unwrap().contains(&(A, 0)));
            let _ = tx.send(WriterMsg::Close);
            task.await.unwrap();
            assert_eq!(released.elapsed(), DELAY);
        }
    }

    /// Two threads close a Writer at the same time. Its device takes a moment to go away, or until one of them returned.
    #[test]
    fn every_close_waits_for_the_device() {
        struct Dev(std_mpsc::Receiver<bool>, Arc<AtomicBool>);
        impl OutputDevice for Dev {
            fn write(&mut self, _: &EvdevInputEvent) -> std::io::Result<()> {
                Ok(())
            }
        }
        impl Drop for Dev {
            fn drop(&mut self) {
                let _ = self.0.recv_timeout(Duration::from_millis(300));
                self.1.store(true, Ordering::SeqCst);
            }
        }
        pyo3::prepare_freethreaded_python();
        let destroyed = Arc::new(AtomicBool::new(false));
        let (returned_tx, returned) = std_mpsc::channel();
        let (tx, rx) = queue();
        let fw = fw_for(tx, Box::new(Dev(returned, destroyed.clone())));
        let (shared, transformer) = (fw.shared.clone(), fw.transformer.clone());
        let writer = Arc::new(Writer { id: Uuid::new_v4(), shared: shared.clone(), transformer });
        let closers: Vec<_> = (0..2)
            .map(|_| {
                let (writer, destroyed, returned) = (writer.clone(), destroyed.clone(), returned_tx.clone());
                std::thread::spawn(move || {
                    Python::with_gil(|py| writer.close(py, 3_600_000.0)).unwrap();
                    let was_destroyed = destroyed.load(Ordering::SeqCst);
                    let _ = returned.send(was_destroyed);
                    was_destroyed
                })
            })
            .collect();
        // both have asked for it before the Writer gets to it
        while shared.tx.stats().queued.load(Ordering::Relaxed) < 2 {
            std::thread::yield_now();
        }
        get_runtime().spawn(writer_task(fw, rx, Duration::ZERO));
        assert_eq!(closers.into_iter().map(|c| c.join().unwrap()).collect::<Vec<_>>(), [true, true]);
    }

    #[tokio::test]
    async fn a_panic_finishes_the_writer_after_its_device() {
        struct Dev(Arc<Mutex<Option<bool>>>, std::sync::Weak<Shared>);
        impl OutputDevice for Dev {
            fn write(&mut self, _: &EvdevInputEvent) -> std::io::Result<()> {
                panic!("write")
            }
        }
        impl Drop for Dev {
            fn drop(&mut self) {
                *lock(&self.0) = self.1.upgrade().map(|w| w.finished.load(Ordering::SeqCst));
            }
        }
        let finished_before = Arc::new(Mutex::new(None));
        let (tx, rx) = queue();
        let _ = tx.send(key(1, Origin::Local));
        let mut w = fw_for(tx, Box::new(Rec(Default::default())));
        let shared = w.shared.clone();
        w.out = Box::new(Dev(finished_before.clone(), Arc::downgrade(&shared)));
        assert!(tokio::spawn(writer_task(w, rx, DELAY)).await.unwrap_err().is_panic());
        assert_eq!(*lock(&finished_before), Some(false));
        assert!(shared.finished.load(Ordering::SeqCst));
    }

    #[test]
    fn shutdown_waits_for_writers_that_are_closing_already() {
        struct Dev(Arc<AtomicBool>);
        impl OutputDevice for Dev {
            fn write(&mut self, _: &EvdevInputEvent) -> std::io::Result<()> {
                Ok(())
            }
        }
        impl Drop for Dev {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let destroyed = Arc::new(AtomicBool::new(false));
        let (mut w, _) = fw();
        w.out = Box::new(Dev(destroyed.clone()));
        let shared = w.shared.clone();
        lock(&WRITERS).push(Arc::downgrade(&shared));
        let (tx, rx) = crate::testing::channel::unbounded::<WriterMsg>(crate::testing::stats::register("closing"));
        let _ = tx.send(key(1, Origin::Local));
        let _ = tx.send(WriterMsg::Close); // as when the Writer is freed
        get_runtime().spawn(writer_task(w, rx, DELAY));
        while !shared.closed.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        close_all(std::time::Instant::now() + Duration::from_secs(60));
        assert!(destroyed.load(Ordering::SeqCst));
    }

    const B: EventCode = EventCode::EV_KEY(EV_KEY::KEY_B);

    fn dev(n: u32) -> Origin {
        Origin::Device { link: Uuid::from_u128(n as u128), source: SourceId(SourceId::FIRST_DEVICE + n) }
    }

    fn take(rec: &Recorded) -> Vec<(EventCode, i32)> {
        std::mem::take(&mut *rec.lock().unwrap())
    }

    fn pressed(w: &FrameWriter) -> Vec<u16> {
        lock(&w.shared.pressed).iter().copied().collect()
    }

    #[test]
    fn frame_with_a_dropped_and_a_written_key_ends() {
        let (mut w, rec) = fw();
        let (d1, d2, c) = (dev(1), dev(2), EventCode::EV_KEY(EV_KEY::KEY_C));
        w.write(&ev(A, 1), d1);
        w.write(&ev(SYN, 0), d1);
        for e in [ev(A, 1), ev(B, 1), ev(SYN, 0), ev(B, 0), ev(A, 0), ev(SYN, 0), ev(c, 1), ev(SYN, 0)] {
            w.write(&e, d2);
        }
        let expected = [(A, 1), (SYN, 0), (B, 1), (SYN, 0), (B, 0), (SYN, 0), (c, 1), (SYN, 0)];
        assert_eq!(take(&rec), expected);
    }

    #[test]
    fn key_is_released_by_its_last_holder() {
        let (mut w, rec) = fw();
        let (d1, d2) = (dev(1), dev(2));
        for (e, o) in [(ev(A, 1), d1), (ev(SYN, 0), d1), (ev(A, 1), d2), (ev(SYN, 0), d2)] {
            w.write(&e, o);
        }
        assert_eq!(take(&rec), vec![(A, 1), (SYN, 0)], "second down and its now empty frame are dropped");
        for (e, o) in [(ev(A, 2), d2), (ev(SYN, 0), d2), (ev(A, 0), d1), (ev(SYN, 0), d1)] {
            w.write(&e, o);
        }
        assert_eq!(take(&rec), vec![(A, 2), (SYN, 0)], "repeats of a holder pass, d2 still holds a");
        assert_eq!(pressed(&w), vec![EV_KEY::KEY_A as u16]);
        w.write(&ev(A, 0), d2);
        w.end_frame();
        assert_eq!(take(&rec), vec![(A, 0), (SYN, 0)]);
        assert!(pressed(&w).is_empty());
    }

    #[test]
    fn unmatched_events_are_dropped() {
        let (mut w, rec) = fw();
        let (d1, d2) = (dev(1), dev(2));
        w.write(&ev(A, 0), d1);
        w.write(&ev(A, 2), d1);
        w.write(&ev(A, 1), d1);
        w.write(&ev(A, 1), d1);
        w.write(&ev(A, 2), d2);
        w.write(&ev(A, 0), d2);
        w.end_frame();
        assert_eq!(take(&rec), vec![(A, 1), (SYN, 0)], "only d1's first down is written");
        w.write(&ev(A, 0), d1);
        w.end_frame();
        assert_eq!(take(&rec), vec![(A, 0), (SYN, 0)], "a double down from one holder isn't counted twice");
    }

    #[test]
    fn script_and_node_are_holders_of_their_own() {
        let (mut w, rec) = fw();
        let mapper = Origin::Node(Uuid::from_u128(7));
        w.write(&ev(A, 1), dev(1));
        // a mapper releases with another source's tag: still one holder
        w.write(&ev(A, 1), mapper);
        w.write(&ev(A, 1), Origin::Local);
        w.write(&ev(A, 0), Origin::Local);
        w.write(&ev(A, 0), dev(1));
        w.end_frame();
        assert_eq!(take(&rec), vec![(A, 1), (SYN, 0)]);
        w.write(&ev(A, 0), mapper);
        w.end_frame();
        assert_eq!(take(&rec), vec![(A, 0), (SYN, 0)]);
    }

    #[test]
    fn release_where_drops_one_upstream() {
        let (mut w, rec) = fw();
        let (d1, d2) = (dev(1), dev(2));
        for (e, o) in [(ev(A, 1), d1), (ev(B, 1), d1), (ev(A, 1), d2)] {
            w.write(&e, o);
        }
        w.end_frame();
        take(&rec);
        assert!(w.release_where(|o| o.link() == d1.link()));
        assert_eq!(take(&rec), vec![(B, 0), (SYN, 0)], "a is still held by d2");
        assert!(!w.release_where(|o| o.link() == d1.link()), "nothing left for d1");
        assert_eq!(pressed(&w), vec![EV_KEY::KEY_A as u16]);
        w.write(&ev(A, 0), d1);
        w.end_frame();
        assert!(take(&rec).is_empty(), "d1's late release is unmatched");
        assert!(w.release_all());
        assert_eq!(take(&rec), vec![(A, 0), (SYN, 0)]);
        w.write(&ev(A, 0), d2);
        w.end_frame();
        assert!(take(&rec).is_empty(), "release_all() forgot d2's hold");
    }

    #[test]
    fn syn_dropped_is_not_written() {
        let (mut w, rec) = fw();
        w.write(&ev(EventCode::EV_SYN(EV_SYN::SYN_DROPPED), 0), Origin::Local);
        w.end_frame();
        assert!(rec.lock().unwrap().is_empty());
    }

    #[test]
    fn virtual_keys_and_modifiers_are_not_written() {
        let (mut w, rec) = fw();
        use crate::modifier::{VirtualId, VirtualKind};
        let nav = VirtualId::register(VirtualKind::Modifier, "writer_nav").unwrap().key().event_code;
        let launch = VirtualId::register(VirtualKind::Key, "writer_launch").unwrap().key().event_code;
        let bogus = EventCode::EV_UNK { event_type: crate::modifier::VIRTUAL_EVENT_TYPE, event_code: 1000 };
        for e in [ev(nav, 1), ev(A, 1), ev(nav, 2), ev(launch, 1), ev(bogus, 1), ev(launch, 0), ev(nav, 0), ev(A, 0)] {
            w.write(&e, Origin::Local);
        }
        w.end_frame();
        assert_eq!(*rec.lock().unwrap(), vec![(A, 1), (SYN, 0), (A, 0), (SYN, 0)]);
        assert!(lock(&w.shared.pressed).is_empty());
        assert!(w.holders.is_empty(), "virtual keys must not be counted as holds");
    }

    #[test]
    fn key_names() {
        assert_eq!(crate::device::py::key_name(EV_KEY::KEY_LEFTCTRL as u16), "left_ctrl");
        assert_eq!(crate::device::py::key_name(EV_KEY::BTN_LEFT as u16), "btn_left");
    }
}
