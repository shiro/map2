//! Running user Python code, and the rule that keeps calls made from it from deadlocking.
//!
//! **The rule.** Only threads map2 didn't create (the main thread, threads the script started) ever block waiting
//! for map2. On every thread map2 owns (reader/watcher control threads, the window dispatcher, the shutdown thread,
//! the async runtime's workers and blocking pool, ...) and inside every [`UserCode`] scope (mapping callbacks,
//! hotplug callbacks, window callbacks, device filter callables, `on_shutdown` hooks, the `on_error` handler,
//! `logging` handlers fed by map2), no map2 call blocks waiting for a node, a device task, a reader or watcher
//! thread, a writer or any other map2 thread:
//! - calls that would wait (`sync()`, `reset()`, `release_all()`, `Writer.flush()`, `Device.grab()`,
//!   `Reader.close()`, `map2.reset_all()`, `map2.shutdown()`, ...) queue their work in order and return at once;
//! - calls where not waiting makes no sense (`map2.wait()`, `map2.testing.settle()`) raise `RuntimeError`.
//!
//! The scope alone isn't enough: Python can run user code on any thread that holds the GIL, outside any scope
//! (a `__del__` run by a decref or by the cyclic GC, a value returned by a callback and dropped later). Marking
//! the threads themselves covers that. Threads are marked when map2 spawns them ([`spawn_map2_thread`]) or, for
//! the async runtime, in its `on_thread_start` hook ([`mark_map2_thread`]). On other threads, finalizers run by the
//! cyclic GC don't wait either ([`_gc_phase`]): the GC may have interrupted code holding a Python lock map2's threads
//! need.
//!
//! The thread running user code may itself be what a wait would wait for (a node busy running the callback, a
//! reader thread running `on_connect`), so not waiting is the only way to rule out deadlocks; the timeouts are a
//! backstop for other stalls, not what resolves a callback's call.
//!
//! Every place that may block for map2 checks [`may_wait`] and waits with [`wait_recv`] / [`wait_until`], which
//! release the GIL and run Python signal handlers between short slices (Ctrl+C stays prompt). map2's own
//! machinery (the shutdown sequence, a reader waiting for its device tasks) waits with [`internal_wait_until`] /
//! [`internal_recv`]; those never wait for the calling thread. Every place that calls into Python user code enters
//! the scope with [`enter`] (or [`run`]). A companion rule: no Rust lock is held while calling into Python (or
//! dropping a Python object, which can run `__del__`), while acquiring the GIL, or while waiting for another
//! thread.
//!
//! A user callback that blocks on its own (joins a thread that waits for its node, waits on an event only its node
//! sets) can't be interrupted. The watchdog reports user code that runs on a map2 thread for longer than
//! [`slow_threshold`] (2000 ms by default, `map2.default(slow_callback=...)`), once per call, without interrupting it.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use pyo3::exceptions::PyRuntimeError;
use pyo3::{PyErr, PyResult, Python};

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
    static MAP2_THREAD: Cell<bool> = const { Cell::new(false) };
    /// the cyclic GC is collecting on this thread (finalizers may run): see [`_gc_phase`]
    static IN_GC: Cell<bool> = const { Cell::new(false) };
    /// how often this thread waited for map2: see [`blocking_waits`]
    static WAITS: Cell<u64> = const { Cell::new(0) };
    /// hop count events injected from the running callback start at (see [`crate::hops`])
    static EVENT_HOP: Cell<Option<u32>> = const { Cell::new(None) };
}

/// How long user code may run on a map2 thread before the watchdog reports it, by default
/// (`map2.default(slow_callback=...)`).
pub const SLOW_USER_CODE: Duration = Duration::from_secs(2);

static SLOW_USER_CODE_MS: AtomicU64 = AtomicU64::new(SLOW_USER_CODE.as_millis() as u64);

/// The watchdog's current threshold (see [`SLOW_USER_CODE`]).
pub fn slow_threshold() -> Duration {
    Duration::from_millis(SLOW_USER_CODE_MS.load(Ordering::Relaxed))
}

/// Sets [`slow_threshold`]; `None` restores [`SLOW_USER_CODE`].
pub fn set_slow_threshold(t: Option<Duration>) {
    SLOW_USER_CODE_MS.store(t.unwrap_or(SLOW_USER_CODE).as_millis() as u64, Ordering::Relaxed);
}

/// Slice length of the interruptible waits: how long Ctrl+C may take to interrupt a wait.
const WAIT_SLICE: Duration = Duration::from_millis(50);

/// Marks the current thread as owned by map2: it never waits for map2 (see the module docs).
pub fn mark_map2_thread() {
    MAP2_THREAD.with(|m| m.set(true));
}

/// Whether map2 created the current thread.
pub fn is_map2_thread() -> bool {
    MAP2_THREAD.with(|m| m.get())
}

/// Spawns a named thread owned by map2 (marked with [`mark_map2_thread`]). Every thread map2 starts goes through
/// here (the async runtime's threads are marked by its `on_thread_start` hook).
pub fn spawn_map2_thread<T: Send + 'static>(
    name: &str,
    f: impl FnOnce() -> T + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<T>> {
    std::thread::Builder::new().name(name.into()).spawn(move || {
        mark_map2_thread();
        f()
    })
}

/// Guard: "this thread is running user code called by map2". Not `Send`: the scope belongs to the thread.
pub struct UserCode {
    watched: Option<u64>,
    /// the [`event_hop`] to restore when the scope ends (`Some` only for [`enter_event`] scopes)
    restore_hop: Option<Option<u32>>,
    _not_send: PhantomData<*const ()>,
}

/// Marks the current thread as running user code until the guard is dropped. Nests. `what` describes the code for
/// the watchdog (e.g. "callback of 'm' for 'a' (down)"); it's only evaluated for the outermost scope on a map2
/// thread.
pub fn enter(what: impl FnOnce() -> String) -> UserCode {
    let outer = DEPTH.with(|d| {
        let v = d.get();
        d.set(v + 1);
        v == 0
    });
    let watched = (outer && is_map2_thread()).then(|| watchdog::start(what()));
    UserCode { watched, restore_hop: None, _not_send: PhantomData }
}

/// Like [`enter`], for code that runs on behalf of an event (a mapping callback): events it injects (`send()`,
/// `press()`, ...) start at hop `hop` (the event's hop + 1, see [`crate::hops`]) until the scope ends. Nested scopes
/// entered with [`enter`] keep the value.
pub fn enter_event(what: impl FnOnce() -> String, hop: u32) -> UserCode {
    let mut scope = enter(what);
    scope.restore_hop = Some(EVENT_HOP.with(|h| h.replace(Some(hop))));
    scope
}

/// The hop count set by the innermost [`enter_event`] scope on this thread, if any.
pub fn event_hop() -> Option<u32> {
    EVENT_HOP.with(|h| h.get())
}

impl Drop for UserCode {
    fn drop(&mut self) {
        if let Some(prev) = self.restore_hop {
            EVENT_HOP.with(|h| h.set(prev));
        }
        if let Some(id) = self.watched {
            watchdog::finish(id);
        }
        let depth = DEPTH.with(|d| {
            let v = d.get().saturating_sub(1);
            d.set(v);
            v
        });
        if depth == 0 {
            crate::shutdown::after_user_code();
        }
    }
}

/// The user code the watchdog would report if it ran for too long.
pub fn watched() -> Vec<String> {
    watchdog::running()
}

/// Runs `f` (which calls into user Python code) inside a [`UserCode`] scope. Whatever `f` returns that may hold
/// Python objects should be dropped inside `f`: dropping it can run `__del__`.
pub fn run<R>(what: impl FnOnce() -> String, f: impl FnOnce() -> R) -> R {
    let _scope = enter(what);
    f()
}

/// Whether this thread is running user code called by map2.
pub fn in_user_code() -> bool {
    DEPTH.with(|d| d.get() > 0)
}

/// Whether the current thread may block waiting for another map2 thread: not a map2 thread, not inside user code,
/// not running finalizers of the cyclic GC, and not on the async runtime (whose workers drive the nodes).
pub fn may_wait() -> bool {
    !is_map2_thread() && !in_user_code() && !in_gc() && tokio::runtime::Handle::try_current().is_err()
}

/// Whether the cyclic GC is collecting on this thread, i.e. a `__del__` it runs is calling us.
pub fn in_gc() -> bool {
    IN_GC.with(|g| g.get())
}

/// `gc.callbacks` entry (registered at import): marks the collecting thread for the duration of a collection.
///
/// The GC runs finalizers at whatever point the thread happened to be, possibly while it holds Python-internal locks
/// that map2's threads need to run Python code: `threading`'s `_active_limbo_lock` (a collection right after
/// `Thread._delete()` removed the thread, which `threading.current_thread()` on a new map2 thread waits for), an
/// import lock (a collection in the middle of an import). A map2 call there that waits for map2 threads would only
/// end by its timeout, and a long run of such finalizers keeps the lock (and everything waiting for it) for as long.
/// So, like user code, finalizers run by the GC never wait.
#[pyo3::pyfunction]
pub fn _gc_phase(phase: &str, _info: &pyo3::Bound<pyo3::PyAny>) {
    IN_GC.with(|g| g.set(phase == "start"));
}

/// How many waits for map2 the current thread has started. The tests compare it before and after a call that must not
/// wait.
pub fn blocking_waits() -> u64 {
    WAITS.with(|w| w.get())
}

/// Every wait of a call that user code can make for one of map2's threads counts itself.
pub fn count_wait() {
    WAITS.with(|w| w.set(w.get() + 1));
}

/// The error for calls that only make sense when they can wait (`map2.wait()`, `settle()`).
pub fn cannot_wait(what: &str) -> PyErr {
    PyRuntimeError::new_err(format!(
        "{what} can't be called from a map2 callback or a map2 thread: it would wait for map2, which may be busy \
         running the caller"
    ))
}

/// The error for calls that only wait (`sync()`, `Writer.flush()`) when [`may_wait`] is false. They have nothing to
/// queue, so unlike calls that do something they can't return quietly.
pub fn cannot_wait_here(call: &str) -> PyErr {
    PyRuntimeError::new_err(format!(
        "{call} can't wait inside a callback or on a map2 thread; calls made here are applied in order anyway"
    ))
}

/// The `map2.Timeout` for `what` ("Mapper 'nav'") not finishing `call` ("reset()") within `timeout`.
pub fn timed_out(what: &str, call: &str, timeout: Duration) -> PyErr {
    crate::error::timeout_err(format!("{what} didn't finish {call} within {}", crate::conversions::fmt_ms(timeout)))
}

/// Waits up to `timeout` for a message on `rx`, with the GIL released, in short slices with Python signal handlers
/// run in between (a `KeyboardInterrupt` is returned as `Err`). For waits in a [`may_wait`] context.
pub fn wait_recv<T: Send>(py: Python, mut rx: Receiver<T>, timeout: Duration) -> PyResult<Option<T>> {
    count_wait();
    let deadline = Instant::now() + timeout;
    loop {
        let slice = deadline.saturating_duration_since(Instant::now()).min(WAIT_SLICE);
        // the receiver isn't Sync: it moves into the GIL-released section and back
        let (res, back) = py.allow_threads(move || (rx.recv_timeout(slice), rx));
        rx = back;
        match res {
            Ok(v) => return Ok(Some(v)),
            Err(RecvTimeoutError::Disconnected) => return Ok(None),
            Err(RecvTimeoutError::Timeout) => {}
        }
        py.check_signals()?;
        if Instant::now() >= deadline {
            return Ok(None);
        }
    }
}

/// Waits until `done()` or `deadline`, like [`wait_recv`]. Returns `done()`. Asks often at first: what is waited for,
/// e.g. a Writer that closes, usually takes well under a millisecond.
pub fn wait_until(py: Python, deadline: Instant, done: impl Fn() -> bool + Sync) -> PyResult<bool> {
    count_wait();
    let mut pause = Duration::from_micros(50);
    loop {
        if done() {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        let slice = deadline.saturating_duration_since(Instant::now()).min(pause);
        pause = (pause * 2).min(Duration::from_millis(5));
        py.allow_threads(|| std::thread::sleep(slice));
        py.check_signals()?;
    }
}

/// A bounded wait that is part of map2's own machinery (shutdown sequencing, a reader thread finishing a device
/// task). Allowed on any thread, never waits for the calling thread; call without the GIL. Returns `done()`.
pub fn internal_wait_until(deadline: Instant, done: impl Fn() -> bool) -> bool {
    count_wait();
    while !done() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

/// Like [`internal_wait_until`], for a reply channel.
pub fn internal_recv<T>(rx: &Receiver<T>, deadline: Instant) -> Option<T> {
    count_wait();
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok()
}

/// Reports user code that has been running on a map2 thread for longer than [`slow_threshold`].
mod watchdog {
    use super::*;

    struct Running {
        what: String,
        start: Instant,
        reported: bool,
    }

    static RUNNING: Mutex<BTreeMap<u64, Running>> = Mutex::new(BTreeMap::new());
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    static STARTED: std::sync::Once = std::sync::Once::new();

    fn lock() -> std::sync::MutexGuard<'static, BTreeMap<u64, Running>> {
        RUNNING.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn start(what: String) -> u64 {
        STARTED.call_once(|| {
            if let Err(err) = spawn_map2_thread("map2-watchdog", watch) {
                eprintln!("map2: failed to start the watchdog thread: {err}");
            }
        });
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        lock().insert(id, Running { what, start: Instant::now(), reported: false });
        id
    }

    pub fn finish(id: u64) {
        lock().remove(&id);
    }

    /// The user code that is watched now.
    pub fn running() -> Vec<String> {
        lock().values().map(|r| r.what.clone()).collect()
    }

    fn watch() {
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let threshold = slow_threshold();
            let slow: Vec<(String, Duration)> = lock()
                .values_mut()
                .filter(|r| !r.reported && r.start.elapsed() >= threshold)
                .map(|r| {
                    r.reported = true;
                    (r.what.clone(), r.start.elapsed())
                })
                .collect();
            for (what, took) in slow {
                if unsafe { pyo3::ffi::Py_IsInitialized() } == 0 {
                    return;
                }
                Python::with_gil(|py| {
                    let err = crate::error::map2_err(
                        crate::error::Map2Exc::Error,
                        format!(
                            "{what} has been running for {} and hasn't returned yet; its node handles nothing \
                             else until it does",
                            crate::conversions::fmt_ms(Duration::from_millis(took.as_millis() as u64))
                        ),
                    );
                    crate::error::report_callback_error(py, err, &what);
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> UserCode {
        enter(|| "test".into())
    }

    /// The Python tests can only check that the watchdog waits at least this long.
    #[test]
    fn default_slow_threshold() {
        assert_eq!(SLOW_USER_CODE, Duration::from_secs(2));
    }

    #[test]
    fn scope_nests_and_unwinds() {
        assert!(may_wait());
        {
            let _a = scope();
            assert!(in_user_code() && !may_wait());
            {
                let _b = scope();
                assert!(!may_wait());
            }
            assert!(!may_wait(), "still inside the outer scope");
        }
        assert!(may_wait());
        let r = std::panic::catch_unwind(|| run(|| "test".into(), || panic!("boom")));
        assert!(r.is_err());
        assert!(may_wait(), "a panic leaves the scope");
    }

    #[test]
    fn wait_until_notices_soon() {
        pyo3::prepare_freethreaded_python();
        let wait = || {
            let asked = std::sync::atomic::AtomicBool::new(false);
            let start = Instant::now();
            // true when asked for the second time
            let done = || asked.swap(true, Ordering::Relaxed);
            assert!(Python::with_gil(|py| wait_until(py, start + Duration::from_secs(60), done)).unwrap());
            start.elapsed()
        };
        // the quickest of many, as any of them can be held up
        let quickest = (0..50).map(|_| wait()).min().unwrap();
        assert!(quickest < Duration::from_millis(4), "{quickest:?}");
    }

    #[test]
    fn event_hop_is_scoped() {
        assert_eq!(event_hop(), None);
        {
            let _a = enter_event(|| "test".into(), 3);
            assert_eq!(event_hop(), Some(3));
            {
                let _b = scope();
                assert_eq!(event_hop(), Some(3), "plain scopes inherit");
                let _c = enter_event(|| "test".into(), 7);
                assert_eq!(event_hop(), Some(7));
            }
            assert_eq!(event_hop(), Some(3));
            assert_eq!(std::thread::spawn(event_hop).join().unwrap(), None, "other threads start at 0");
        }
        assert_eq!(event_hop(), None);
    }

    #[test]
    fn runtime_threads_never_wait() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(async { assert!(!may_wait()) });
        assert!(may_wait());
    }

    #[test]
    fn scope_is_per_thread() {
        let _a = scope();
        assert!(std::thread::spawn(may_wait).join().unwrap());
    }

    #[test]
    fn map2_threads_never_wait() {
        assert!(!spawn_map2_thread("t", may_wait).unwrap().join().unwrap());
        assert!(spawn_map2_thread("t", is_map2_thread).unwrap().join().unwrap());
        assert!(!is_map2_thread() && may_wait());
    }

    #[test]
    fn internal_waits_are_bounded() {
        let start = Instant::now();
        assert!(!internal_wait_until(start + Duration::from_millis(20), || false));
        let (_tx, rx) = std::sync::mpsc::channel::<()>();
        assert!(internal_recv(&rx, Instant::now() + Duration::from_millis(20)).is_none());
    }
}
