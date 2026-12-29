//! Clean shutdown, `map2.wait()`, `map2.exit()` and signal handling.
//!
//! One shutdown path, run from `atexit`, `with map2.session():`, `map2.exit()`,
//! `map2.shutdown()` and the end of `wait()` on `exit()`:
//! 1. run `on_shutdown` hooks (writers still alive, hooks may send),
//! 2. close every Watcher and Window, and every Reader: devices send synthetic key-ups through the still-linked graph, ungrab,
//! 3. wait (bounded) until the mappers processed those releases (and running `async def` callbacks finished), then
//!    cancel the async callbacks still running and stop their event loop (async callbacks of later events aren't
//!    run),
//! 4. close every Writer: flush, release everything still held, short settle, destroy uinput.
//!
//! Hooks run once: shutdown takes the registered hooks, so a later shutdown (e.g. `atexit` after
//! `with map2.session():`) doesn't repeat them. Afterwards every node that existed is closed.
//!
//! A second Ctrl+C while shutting down skips the waiting: releases are queued without waiting
//! and the process exits with status 130.
//!
//! From user code (callbacks, see [`crate::user_code`]) nothing here waits: `map2.shutdown()` starts the
//! sequence on its own thread and returns, `map2.exit()` takes effect once the callback returned, and
//! `map2.wait()` raises.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use pyo3::exceptions::{PyKeyboardInterrupt, PySystemExit};
use pyo3::types::PyTuple;

use crate::node_util::lock;
use crate::python::*;

/// The shutdown that is running.
struct Running {
    /// a new number for each shutdown
    id: u64,
    thread: ThreadId,
    /// how long the end of the script waits for it: its timeout, counted again from each hook and from the end of
    /// the hooks, which take the time they need
    limit: Instant,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);
static NEXT_ID: AtomicU64 = AtomicU64::new(0);
/// On top of [`Running::limit`]: the waits of the sequence end a little after its timeout.
const LIMIT_SLACK: Duration = Duration::from_millis(500);
/// What a shutdown gets at least (if its timeout isn't shorter) after it waited for another one.
const MIN_TIMEOUT: Duration = Duration::from_millis(100);
/// Registered `on_shutdown` hooks; the flag marks hooks registered inside a `map2.testing`
/// session (dropped when it ends). Each hook runs once, at the first shutdown after it was
/// registered.
static HOOKS: Mutex<Vec<(Py<PyAny>, bool)>> = Mutex::new(Vec::new());
/// Set by `exit()` until the resulting `SystemExit` is raised, so repeated requests are no-ops.
static EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);
static SIGNAL_HANDLERS_INSTALLED: AtomicBool = AtomicBool::new(false);

/// Why `wait()` woke up.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Wake {
    Signal(String),
    Exit(i32),
}

struct WaitState {
    /// `wait()` is running
    active: bool,
    /// why it ends, see [`WaitState::wake`]
    reason: Option<Wake>,
}

static WAIT: Mutex<WaitState> = Mutex::new(WaitState { active: false, reason: None });
static WAKE_CV: Condvar = Condvar::new();
static EXIT_CODE: AtomicI32 = AtomicI32::new(0);

impl WaitState {
    /// Notes `reason` if `wait()` is running. The first one counts, but a signal doesn't make an `exit()` that comes
    /// right after it get lost.
    fn wake(&mut self, reason: Wake) -> bool {
        if self.active && matches!((&self.reason, &reason), (None, _) | (Some(Wake::Signal(_)), Wake::Exit(_))) {
            self.reason = Some(reason);
        }
        self.active
    }
}

/// Ends `wait()`; false if it isn't running.
fn wake(reason: Wake) -> bool {
    let active = lock(&WAIT).wake(reason);
    WAKE_CV.notify_all();
    active
}

/// Takes the `exit()` that the last `wait()` left pending because it raised.
fn take_undelivered_exit() -> Option<i32> {
    let mut w = lock(&WAIT);
    if w.active {
        return None;
    }
    match w.reason.take() {
        Some(Wake::Exit(code)) => Some(code),
        _ => None,
    }
}

fn is_main_thread(py: Python) -> bool {
    fn check(py: Python) -> PyResult<bool> {
        let threading = py.import("threading")?;
        let current = threading.call_method0("current_thread")?;
        let main = threading.call_method0("main_thread")?;
        Ok(current.is(&main))
    }
    check(py).unwrap_or(false)
}

/// Runs `f` (map2 machinery that waits for map2 threads, bounded by `deadline`) on its own map2 thread and waits
/// for it until `deadline` with signal handlers running, so a second Ctrl+C is prompt. A `KeyboardInterrupt` is
/// returned as `Err`; `Ok(None)` if `f` didn't finish in time.
fn run_bounded<T: Send + 'static>(
    py: Python,
    name: &str,
    deadline: Instant,
    f: impl FnOnce() -> T + Send + 'static,
) -> PyResult<Option<T>> {
    let (tx, rx) = std::sync::mpsc::channel();
    if let Err(err) = crate::user_code::spawn_map2_thread(name, move || {
        let _ = tx.send(f());
    }) {
        crate::logging::warn(format!("failed to start the {name} thread: {err}"));
        return Ok(None);
    }
    crate::user_code::wait_recv(py, rx, deadline.saturating_duration_since(Instant::now()))
}

/// Skips the waiting: queues the releases and ends the process.
fn emergency_exit(status: i32) -> ! {
    crate::node::reader::emergency_close_all();
    crate::node::writer::emergency_release_all();
    // give the writer tasks a moment to write the releases
    std::thread::sleep(Duration::from_millis(50));
    unsafe { libc::_exit(status) }
}

/// `map2.default(shutdown_timeout=...)` default.
pub const DEFAULT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);

static SHUTDOWN_TIMEOUT_MS: AtomicU64 = AtomicU64::new(DEFAULT_SHUTDOWN_TIMEOUT.as_millis() as u64);

/// The timeout of shutdowns that don't pass one: at interpreter exit, after `map2.exit()`, `map2.shutdown()` and
/// `map2.session()` without `timeout`.
pub fn default_timeout() -> Duration {
    Duration::from_millis(SHUTDOWN_TIMEOUT_MS.load(Ordering::SeqCst))
}

/// Sets [`default_timeout`] (`map2.default(shutdown_timeout=...)`); `None` restores the default.
pub fn set_default_timeout(t: Option<Duration>) {
    SHUTDOWN_TIMEOUT_MS.store(t.unwrap_or(DEFAULT_SHUTDOWN_TIMEOUT).as_millis() as u64, Ordering::SeqCst);
}

/// A Python `timeout` argument: milliseconds, or `None` for [`default_timeout`].
fn timeout_or_default(timeout: Option<f64>) -> Duration {
    timeout.map(crate::conversions::duration_ms).unwrap_or_else(default_timeout)
}

/// The shutdown sequence (see module docs). Idempotent; returns once done or after ~`timeout`.
/// From user code it only starts the sequence on a separate thread (see [`shutdown_in_background`]).
pub fn shutdown_impl(py: Python, timeout: Duration) -> PyResult<()> {
    if !crate::user_code::may_wait() {
        shutdown_in_background(timeout);
        return Ok(());
    }
    shutdown_after_others(py, timeout, false)
}

/// Waits for a shutdown that another thread runs, up to `timeout`, then runs the sequence in what is left of it.
/// `at_exit`: the script ends, which would cut the other one off, so it gets the time it may take.
fn shutdown_after_others(py: Python, timeout: Duration, at_exit: bool) -> PyResult<()> {
    let deadline = Instant::now() + timeout;
    let mut waited_for = None;
    loop {
        match wait_for_others(py, deadline, at_exit, &mut waited_for) {
            Ok(true) => {}
            Ok(false) => {
                if at_exit {
                    crate::logging::warn(
                        "the script ends while a map2.shutdown() that a callback or another thread started is still \
                         running: on_shutdown hooks may not have finished",
                    );
                }
                return Ok(());
            }
            Err(err) if err.is_instance_of::<PyKeyboardInterrupt>(py) => emergency_exit(130),
            // nothing handles an exception at exit, e.g. the SystemExit of a SIGTERM
            Err(err) if at_exit => emergency_exit(exit_status(py, &err)),
            Err(err) => return Err(err),
        }
        let left = deadline.saturating_duration_since(Instant::now()).max(MIN_TIMEOUT.min(timeout));
        if run_shutdown(py, left, 0)? {
            return Ok(());
        }
    }
}

/// Returns whether no other thread runs a shutdown (any more). At exit, only one of them gets time after `deadline`:
/// the one in `waited_for`, that was running then. Otherwise a thread that starts one after the other would keep the
/// script alive.
fn wait_for_others(py: Python, deadline: Instant, at_exit: bool, waited_for: &mut Option<u64>) -> PyResult<bool> {
    let this = std::thread::current().id();
    let other = || lock(&RUNNING).as_ref().filter(|r| r.thread != this).map(|r| (r.id, r.limit));
    while let Some((id, limit)) = other() {
        let another = waited_for.replace(id).is_some_and(|last| last != id);
        let until = if at_exit { deadline.max(limit + LIMIT_SLACK) } else { deadline };
        let now = Instant::now();
        if now >= until || another && now >= deadline {
            return Ok(false);
        }
        // its limit moves on with each hook: look again after this one
        crate::user_code::wait_until(py, until, || other().is_none_or(|(now, _)| now != id))?;
    }
    Ok(true)
}

/// The exit status of a script that ends with `err`.
fn exit_status(py: Python, err: &PyErr) -> i32 {
    if !err.is_instance_of::<PySystemExit>(py) {
        return 1;
    }
    match err.value(py).getattr("code") {
        Ok(code) if code.is_none() => 0,
        Ok(code) => code.extract().unwrap_or(1),
        Err(_) => 1,
    }
}

/// Ends [`RUNNING`], also when a hook panics.
struct Finish;

impl Drop for Finish {
    fn drop(&mut self) {
        // async callbacks were refused since step 3b; the next one starts a new loop
        Python::with_gil(crate::node::async_loop::resume);
        *lock(&RUNNING) = None;
    }
}

/// Moves the limit of the running shutdown on, see [`Running::limit`].
fn extend_limit(timeout: Duration) {
    if let Some(running) = &mut *lock(&RUNNING) {
        running.limit = Instant::now() + timeout;
    }
}

/// Runs the sequence, unless one is running; returns whether it did (or this thread is running it already).
/// `held`: in-flight tokens held by the caller itself (not waited for in step 3).
fn run_shutdown(py: Python, timeout: Duration, held: isize) -> PyResult<bool> {
    let this = std::thread::current().id();
    {
        let mut running = lock(&RUNNING);
        if let Some(running) = &*running {
            return Ok(running.thread == this);
        }
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        *running = Some(Running { id, thread: this, limit: Instant::now() + timeout });
    }
    let _finish = Finish;
    shutdown_steps(py, timeout, held).map(|()| true)
}

/// Runs the shutdown sequence on its own thread, for `map2.shutdown()` called from user code: the sequence waits
/// for the nodes, and the calling thread may be what they wait for. Holds an in-flight token, so
/// `map2.testing.settle()` returns once the shutdown finished.
fn shutdown_in_background(timeout: Duration) {
    if lock(&RUNNING).is_some() {
        return;
    }
    let token = crate::testing::Token::new();
    let spawned = crate::user_code::spawn_map2_thread("map2-shutdown", move || {
        Python::with_gil(|py| {
            if let Err(err) = run_shutdown(py, timeout, 1) {
                crate::error::report_callback_error(py, err, "map2.shutdown()");
            }
        });
        drop(token);
    });
    if let Err(err) = spawned {
        crate::logging::warn(format!("failed to start the shutdown thread: {err}"));
    }
}

fn shutdown_steps(py: Python, timeout: Duration, held: isize) -> PyResult<()> {
    {
        let deadline = Instant::now() + timeout;

        // 1. user hooks (registration order), as user code: map2 calls in them don't wait
        let hooks: Vec<(Py<PyAny>, bool)> = std::mem::take(&mut *lock(&HOOKS));
        for (hook, _) in hooks {
            extend_limit(timeout);
            // the hook's return value is dropped inside the scope: its __del__ is user code too
            if let Err(err) = crate::user_code::run(|| "on_shutdown hook".into(), || hook.call0(py).map(drop)) {
                if err.is_instance_of::<PyKeyboardInterrupt>(py) {
                    emergency_exit(130);
                }
                crate::error::report_callback_error(py, err, "on_shutdown hook");
            }
        }

        extend_limit(timeout);

        // 2. watchers and windows, whose callbacks could open devices again; readers: synthetic releases, ungrab
        crate::node::watcher::close_all();
        crate::window::close_all();
        let reader_deadline = Instant::now() + timeout / 2;
        let closed = run_bounded(py, "map2-shutdown-readers", reader_deadline + Duration::from_millis(50), move || {
            crate::device::py::close_all_standalone(reader_deadline);
            crate::node::reader::close_all(reader_deadline)
        });
        match closed {
            // the readers' Python objects are dropped here, with the GIL held
            Ok(closed) => drop(closed),
            Err(_) => emergency_exit(130),
        }

        // 3. let the graph process the releases (bounded)
        let settle_deadline = deadline.min(Instant::now() + timeout / 4);
        if crate::user_code::wait_until(py, settle_deadline, || crate::testing::inflight::count() <= held).is_err() {
            emergency_exit(130);
        }

        // 3b. async callbacks: cancel what's still running and stop their event loop (they may have sent keys
        // during 3, so the writers are still alive)
        let loop_timeout = deadline.saturating_duration_since(Instant::now()).min(timeout / 4);
        if crate::node::async_loop::stop(py, loop_timeout).is_err() {
            emergency_exit(130);
        }
        // the cancelled callbacks resolve on the nodes (which then go on with the events queued behind them, and may
        // write): wait for that too, or the writers below close first and drop those events
        let moved_on = deadline.min(Instant::now() + timeout / 4);
        if crate::user_code::wait_until(py, moved_on, || crate::testing::inflight::count() <= held).is_err() {
            emergency_exit(130);
        }

        // 4. writers: flush, release_all, destroy
        let writer_deadline = deadline.max(Instant::now() + Duration::from_millis(100));
        let closed = run_bounded(py, "map2-shutdown-writers", writer_deadline + Duration::from_millis(50), move || {
            crate::node::writer::close_all(writer_deadline)
        });
        if closed.is_err() {
            emergency_exit(130);
        }

        // 5. nodes that outlive the sequence (mappers, filterless Readers) refuse further use
        crate::node::shell::close_all_nodes();
        Ok(())
    }
}

/// Called when a `map2.testing` session ends: forgets the hooks registered during it.
pub fn drop_session_hooks(py: Python) {
    let dropped: Vec<_> = {
        let mut hooks = lock(&HOOKS);
        let (session, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut *hooks).into_iter().partition(|(_, s)| *s);
        *hooks = keep;
        session
    };
    py.allow_threads(move || drop(dropped));
}

/// Release every key map2 pressed, ungrab all devices and destroy all virtual devices.
/// Idempotent. Runs automatically at interpreter exit. In a callback it starts the shutdown and
/// returns at once. `timeout` (milliseconds) defaults to `map2.default(shutdown_timeout=...)`, 1000.
#[pyfunction]
#[pyo3(signature = (timeout=None))]
pub fn shutdown(py: Python, timeout: Option<f64>) -> PyResult<()> {
    shutdown_impl(py, timeout_or_default(timeout))
}

/// Registers `fn()` to run at the start of the next shutdown (devices still grabbed, writers
/// alive). Each hook runs once; hooks registered inside a `map2.testing` session are dropped when
/// it ends. Returns `fn`, so it can be used as a decorator.
#[pyfunction]
pub fn on_shutdown(py: Python, callback: PyObject) -> PyResult<PyObject> {
    if !callback.bind(py).is_callable() {
        return Err(PyTypeError::new_err(format!(
            "on_shutdown() expects a callable, not {}",
            crate::conversions::get_py_type(callback.bind(py))
        )));
    }
    crate::node::callback::reject_async(callback.bind(py), "on_shutdown()")?;
    lock(&HOOKS).push((callback.clone_ref(py), crate::testing::session_active()));
    Ok(callback)
}

#[pyfunction]
fn _atexit(py: Python) -> PyResult<()> {
    shutdown_after_others(py, default_timeout(), true)
}

/// Records the signal while `wait()` runs.
#[pyfunction]
fn _wait_signal_handler(py: Python, signum: i32, _frame: PyObject) -> PyResult<()> {
    let name = py
        .import("signal")?
        .getattr("Signals")?
        .call1((signum,))
        .and_then(|s| s.getattr("name"))
        .and_then(|n| n.extract::<String>())
        .unwrap_or_else(|_| format!("signal {signum}"));
    wake(Wake::Signal(name));
    Ok(())
}

/// Default SIGTERM/SIGHUP handler outside `wait()`: unwind with `SystemExit(128 + signum)` so
/// `finally`/`with`/atexit cleanup runs.
#[pyfunction]
fn _exit_signal_handler(signum: i32, _frame: PyObject) -> PyResult<()> {
    Err(PySystemExit::new_err(128 + signum))
}

/// Installs SIGTERM/SIGHUP handlers (only where the handler is still the default, and only from
/// the main thread). Called when the first Reader/Writer is created.
pub fn install_signal_handlers(py: Python) {
    if crate::testing::session_active() || SIGNAL_HANDLERS_INSTALLED.load(Ordering::SeqCst) || !is_main_thread(py) {
        return;
    }
    SIGNAL_HANDLERS_INSTALLED.store(true, Ordering::SeqCst);
    let _ = (|| -> PyResult<()> {
        let signal = py.import("signal")?;
        let default = signal.getattr("SIG_DFL")?;
        let handler = wrap_pyfunction!(_exit_signal_handler, py)?;
        for name in ["SIGTERM", "SIGHUP"] {
            let signum = signal.getattr(name)?;
            if signal.call_method1("getsignal", (&signum,))?.eq(&default)? {
                signal.call_method1("signal", (&signum, &handler))?;
            }
        }
        Ok(())
    })();
}

/// Blocks until one of `signals` arrives, `map2.exit()` is called from a callback, or `timeout`
/// milliseconds pass.
///
/// Returns the signal name (e.g. `"SIGINT"`) or `None` on timeout. After `map2.exit(code)` from a
/// callback, shuts down and raises `SystemExit(code)`. With `raise_errors=True`, the first
/// error raised by a callback in the background is re-raised here.
#[pyfunction]
#[pyo3(signature = (*, signals=None, timeout=None, raise_errors=false))]
pub fn wait(
    py: Python,
    signals: Option<Vec<String>>,
    timeout: Option<f64>,
    raise_errors: bool,
) -> PyResult<Option<String>> {
    if !crate::user_code::may_wait() {
        return Err(crate::user_code::cannot_wait("map2.wait()"));
    }
    // [T] testing hook: returns immediately inside map2.testing.session()
    if crate::testing::session_active() {
        return Ok(None);
    }
    let signals = signals.unwrap_or_else(|| vec!["SIGINT".into(), "SIGTERM".into(), "SIGHUP".into()]);
    let deadline = timeout.map(|t| Instant::now() + crate::conversions::duration_ms(t));
    let signal_mod = py.import("signal")?;
    {
        let mut w = lock(&WAIT);
        w.active = true;
        // an `exit()` that couldn't be delivered because the last `wait()` raised is still pending
        w.reason = w.reason.take().filter(|r| matches!(r, Wake::Exit(_)));
    }

    let mut previous: Vec<(Bound<PyAny>, Bound<PyAny>)> = vec![];
    let result = (|| -> PyResult<()> {
        // temporarily route the listed signals to us (signal handlers only work on the main thread)
        if is_main_thread(py) {
            let handler = wrap_pyfunction!(_wait_signal_handler, py)?;
            for name in &signals {
                let signum = signal_mod.getattr(name.as_str()).map_err(|_| {
                    PyValueError::new_err(format!("unknown signal '{name}', expected names like 'SIGINT'"))
                })?;
                let prev = signal_mod.call_method1("getsignal", (&signum,))?;
                signal_mod.call_method1("signal", (&signum, &handler))?;
                previous.push((signum, prev));
            }
        }
        loop {
            let woken = py.allow_threads(|| {
                let guard = lock(&WAIT);
                let (guard, _) = WAKE_CV
                    .wait_timeout_while(guard, Duration::from_millis(50), |w| w.reason.is_none())
                    .unwrap_or_else(|e| e.into_inner());
                guard.reason.is_some()
            });
            py.check_signals()?;
            if raise_errors
                && crate::error::background_error_count() > 0
                && let Some(err) = crate::error::take_background_error(py)
            {
                return Err(err);
            }
            if woken || deadline.is_some_and(|d| Instant::now() >= d) {
                return Ok(());
            }
        }
    })();
    for (signum, prev) in previous.into_iter().rev() {
        let _ = signal_mod.call_method1("signal", (signum, prev));
    }
    // taken only now, so nothing that arrives after the loop ended is lost
    let reason = {
        let mut w = lock(&WAIT);
        w.active = false;
        if result.is_ok() { w.reason.take() } else { None }
    };
    result?;

    match reason {
        None => Ok(None),
        Some(Wake::Signal(name)) => Ok(Some(name)),
        Some(Wake::Exit(code)) => {
            EXIT_REQUESTED.store(false, Ordering::SeqCst);
            shutdown_impl(py, default_timeout())?;
            Err(PySystemExit::new_err(code))
        }
    }
}

/// Exits the script cleanly with `code`: from the main thread, shuts down and raises
/// `SystemExit(code)`; from a callback, makes `wait()` (or the main thread) do that once the
/// callback returned.
#[pyfunction]
#[pyo3(signature = (code=None))]
pub fn exit(py: Python, code: Option<i32>) -> PyResult<()> {
    let code = code.unwrap_or(0);
    // [T] testing hook: recorded instead of exiting inside map2.testing.session()
    if crate::testing::session_active() {
        crate::testing::memory::record_exit(code);
        return Ok(());
    }
    let main = is_main_thread(py);
    let exit_here = main && crate::user_code::may_wait();
    let undelivered = if exit_here { take_undelivered_exit() } else { None };
    // repeated requests while one is pending are ignored: the first code wins
    if EXIT_REQUESTED.swap(true, Ordering::SeqCst) && undelivered.is_none() {
        return Ok(());
    }
    if exit_here {
        EXIT_REQUESTED.store(false, Ordering::SeqCst);
        shutdown_impl(py, default_timeout())?;
        return Err(PySystemExit::new_err(undelivered.unwrap_or(code)));
    }
    EXIT_CODE.store(code, Ordering::SeqCst);
    if wake(Wake::Exit(code)) {
        return Ok(());
    }
    if main {
        // a callback running on the main thread (e.g. `Reader.on_connect()` calling it for the devices
        // already open): raising here would only end the callback
        EXIT_AFTER_USER_CODE.with(|c| c.set(true));
        return Ok(());
    }
    raise_exit_in_main_thread(py)
}

thread_local! {
    static EXIT_AFTER_USER_CODE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Called by [`crate::user_code`] when a thread leaves user code: performs a `map2.exit()` deferred by a
/// callback that ran on the main thread.
pub fn after_user_code() {
    if EXIT_AFTER_USER_CODE.with(|c| c.replace(false)) {
        Python::with_gil(|py| {
            if let Err(err) = raise_exit_in_main_thread(py) {
                crate::error::report_callback_error(py, err, "map2.exit()");
            }
        });
    }
}

/// Raises `SystemExit(EXIT_CODE)` in the main thread asynchronously (at its next Python instruction).
fn raise_exit_in_main_thread(py: Python) -> PyResult<()> {
    let main_ident: std::os::raw::c_ulong =
        py.import("threading")?.call_method0("main_thread")?.getattr("ident")?.extract()?;
    let exc_type = exit_exception_type(py)?;
    unsafe {
        pyo3::ffi::PyThreadState_SetAsyncExc(main_ident as _, exc_type.as_ptr());
    }
    Ok(())
}

/// A `SystemExit` subclass instantiated without arguments by `PyThreadState_SetAsyncExc`; it
/// picks up the code passed to `map2.exit()`.
fn exit_exception_type(py: Python) -> PyResult<Bound<PyAny>> {
    static TYPE: pyo3::sync::GILOnceCell<Py<PyAny>> = pyo3::sync::GILOnceCell::new();
    let ty = TYPE.get_or_try_init(py, || -> PyResult<Py<PyAny>> {
        let code = c"class MapExit(SystemExit):\n    def __init__(self, *args):\n        super().__init__(*(args or (_code(),)))\n";
        let globals = PyDict::new(py);
        globals.set_item("_code", wrap_pyfunction!(_exit_code, py)?)?;
        py.run(code, Some(&globals), None)?;
        Ok(globals.get_item("MapExit")?.ok_or_else(|| PyRuntimeError::new_err("MapExit missing"))?.unbind())
    })?;
    Ok(ty.bind(py).clone())
}

#[pyfunction]
fn _exit_code() -> i32 {
    // the pending request is being delivered
    EXIT_REQUESTED.store(false, Ordering::SeqCst);
    EXIT_CODE.load(Ordering::SeqCst)
}

/// Context manager returned by `map2.session()`: shuts down when the block ends, whatever the
/// cause.
#[pyclass(module = "map2")]
pub struct Session {
    timeout: Option<f64>,
}

#[pymethods]
impl Session {
    fn __enter__(slf: Py<Self>) -> Py<Self> {
        slf
    }

    #[pyo3(signature = (*_args))]
    fn __exit__(&self, py: Python, _args: &Bound<PyTuple>) -> PyResult<bool> {
        shutdown_impl(py, timeout_or_default(self.timeout))?;
        Ok(false)
    }
}

/// `with map2.session(): ...` shuts map2 down when the block ends (`timeout` as for `map2.shutdown()`).
#[pyfunction]
#[pyo3(signature = (*, timeout=None))]
pub fn session(timeout: Option<f64>) -> Session {
    Session { timeout }
}

/// Adds the shutdown API to the module and registers the atexit hook.
pub fn register(py: Python, m: &Bound<PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(shutdown, m)?)?;
    m.add_function(wrap_pyfunction!(on_shutdown, m)?)?;
    m.add_function(wrap_pyfunction!(wait, m)?)?;
    m.add_function(wrap_pyfunction!(exit, m)?)?;
    m.add_function(wrap_pyfunction!(session, m)?)?;
    m.add_class::<Session>()?;
    py.import("atexit")?.call_method1("register", (wrap_pyfunction!(_atexit, py)?,))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_wins_over_a_signal() {
        let (signal, exit) = (Wake::Signal("SIGINT".into()), Wake::Exit(3));
        let mut wait = WaitState { active: true, reason: None };
        assert!(wait.wake(signal.clone()) && wait.wake(exit.clone()));
        assert_eq!(wait.reason, Some(exit.clone()));
        assert!(wait.wake(signal) && wait.wake(Wake::Exit(4)));
        assert_eq!(wait.reason, Some(exit), "the first code");
        let mut idle = WaitState { active: false, reason: None };
        assert!(!idle.wake(Wake::Exit(3)) && idle.reason.is_none());
    }
}
