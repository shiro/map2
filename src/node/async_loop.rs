//! The asyncio event loop that runs `async def` mapping callbacks.
//!
//! An `async def` callback (or any callback that returns a coroutine) is called like a regular callback, on the
//! node's blocking-pool thread; the coroutine it returns is then run on one map2-owned asyncio event loop running in
//! a daemon thread ("map2-asyncio"). The node awaits it (without blocking a runtime thread or holding the GIL) and
//! uses its return value like a regular callback's. The node handles its next event only after the coroutine
//! finished, so key order through the node is preserved and a slow coroutine delays that node.
//!
//! No deadlock, and no node stuck forever:
//! - The loop thread and the loop's default executor threads are daemon threads, so work left running there never
//!   holds up the end of the script or map2's atexit shutdown (see `_DaemonExecutor`).
//! - The loop thread and the loop's default executor threads (`asyncio.to_thread`, `run_in_executor(None, ...)`)
//!   are map2 threads (see [`crate::user_code`]): map2 calls made there never wait (doing-calls queue their work in
//!   order and return `None`; wait-only calls such as `sync()` and `map2.wait()` / `settle()` raise `RuntimeError`).
//! - The node waits at most [`timeout`] (5000 ms, `map2.default(async_timeout=...)`) for a coroutine. After that the coroutine is cancelled, the event is
//!   dropped and an error is reported; the node goes on with its next event. This also covers coroutines that wait
//!   for something that needs the node itself (its next events), and a loop blocked by a synchronous call
//!   (`time.sleep()`): such a loop is then considered blocked, and later coroutines are dropped right away (with an
//!   error) instead of waiting, until the loop runs again.
//! - Every scheduled coroutine finishes its job exactly once: with its result, its exception, as cancelled, or as
//!   lost (the loop stopped, was stopped by user code, or died; reported as an error). Jobs are tracked so a loop that
//!   goes away finishes the jobs it still had.
//! - map2's shutdown (after the graph settled, before the writers close) and the end of a `map2.testing` session
//!   stop the loop within their time bound: pending coroutines are cancelled (their events dropped silently) and a
//!   loop that doesn't stop in time is abandoned (its jobs are finished as cancelled). Coroutines of events handled
//!   later during that shutdown aren't run; afterwards the next coroutine starts a new loop.
//! - No Rust lock is held while Python runs here, and the node awaits without the GIL.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pyo3::prelude::*;
use pyo3::sync::GILOnceCell;
use tokio::sync::oneshot;

use super::callback::{CallInfo, CallbackReturn};
use crate::testing::Token;
use crate::xkb::XKBTransformer;

/// How long a node waits for a coroutine by default.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

static TIMEOUT_MS: AtomicU64 = AtomicU64::new(DEFAULT_TIMEOUT.as_millis() as u64);

/// How long a node waits for a coroutine before cancelling it.
pub fn timeout() -> Duration {
    Duration::from_millis(TIMEOUT_MS.load(Ordering::SeqCst))
}

/// Overrides [`timeout`] (`map2.testing`); `None` restores the default.
pub fn set_timeout(t: Option<Duration>) {
    TIMEOUT_MS.store(t.unwrap_or(DEFAULT_TIMEOUT).as_millis() as u64, Ordering::SeqCst);
}

const LOOP_PY: &str = r#"
import asyncio
import concurrent.futures
import inspect
import queue
import threading
import time

# a loop that hasn't run a probe this long after a coroutine timed out is considered blocked
PROBE_GRACE = 0.2

_lock = threading.Lock()
_current = None
_stopped = False
_jobs = {}  # unfinished job -> [Loop, concurrent future, coroutine until its wrapper starts, wrapper]


def _discard(job):
    with _lock:
        _jobs.pop(job, None)


def _close_unstarted(entry, wrapper_too=False):
    # a coroutine whose wrapper never started is closed, so Python doesn't warn it was never awaited; the wrapper
    # itself only once its loop is closed (nothing can step it any more)
    coro, entry[2] = entry[2], None
    wrapper = entry[3] if wrapper_too and coro is not None else None
    for c in (coro, wrapper):
        if c is not None:
            try:
                c.close()
            except BaseException:  # noqa: BLE001
                pass


async def _run_job(coro, job):
    with _lock:
        entry = _jobs.get(job)
        if entry is None or entry[2] is None:
            return  # finished meanwhile (timed out, loop stopped): coro was closed
        entry[2] = None
    job.started()
    try:
        result = await coro
    except asyncio.CancelledError:
        job.cancelled()
        raise
    except GeneratorExit:
        job.lost("the coroutine was closed before it finished")
        raise
    except BaseException as e:  # noqa: BLE001 - reported through map2's error policy
        job.failed(e)
    else:
        if inspect.isawaitable(result):
            if inspect.iscoroutine(result):
                result.close()
            job.failed(TypeError(
                f"the coroutine returned an awaitable ({type(result).__name__}); await it in the callback instead"
            ))
        else:
            job.done(result)
    finally:
        _discard(job)


class _DaemonExecutor(concurrent.futures.ThreadPoolExecutor):
    """The loop's default executor (asyncio.to_thread, run_in_executor(None, ...)), on daemon threads.

    ThreadPoolExecutor's workers are non-daemon threads that concurrent.futures joins from threading._shutdown(),
    which runs before atexit hooks: work still running there (asyncio.to_thread(time.sleep, 8) in a coroutine that
    was cancelled long ago) would hold up the end of the script and map2's atexit shutdown, forever if it never
    returns. These workers aren't known to concurrent.futures and don't keep the process alive. A subclass because
    asyncio requires a ThreadPoolExecutor; it only uses the base class's attributes (_max_workers), none of its
    machinery.
    """

    def __init__(self):
        super().__init__(thread_name_prefix="map2-asyncio-executor")
        self._m2_lock = threading.Lock()
        self._m2_queue = queue.SimpleQueue()
        self._m2_idle = threading.Semaphore(0)
        self._m2_threads = []
        self._m2_closed = False

    def submit(self, fn, /, *args, **kwargs):
        with self._m2_lock:
            if self._m2_closed:
                raise RuntimeError("cannot schedule new futures after shutdown")
            fut = concurrent.futures.Future()
            if not self._m2_idle.acquire(blocking=False) and len(self._m2_threads) < self._max_workers:
                th = threading.Thread(
                    target=self._m2_work, name=f"map2-asyncio-executor_{len(self._m2_threads)}", daemon=True
                )
                try:
                    th.start()
                except BaseException:  # noqa: BLE001 - e.g. interpreter shutdown: a running worker takes it
                    if not self._m2_threads:
                        raise
                else:
                    self._m2_threads.append(th)
            self._m2_queue.put((fut, fn, args, kwargs))
            return fut

    def _m2_work(self):
        _mark_thread()
        while True:
            item = self._m2_queue.get()
            if item is None:
                self._m2_queue.put(None)  # wakes the next worker
                return
            fut, fn, args, kwargs = item
            del item
            if fut.set_running_or_notify_cancel():
                try:
                    result = fn(*args, **kwargs)
                except BaseException as e:  # noqa: BLE001 - handed to the awaiting coroutine
                    fut.set_exception(e)
                    del e
                else:
                    fut.set_result(result)
                    del result
            del fut, fn, args, kwargs
            self._m2_idle.release()

    def shutdown(self, wait=True, *, cancel_futures=False):
        with self._m2_lock:
            self._m2_closed = True
            threads = list(self._m2_threads)
        if cancel_futures:
            while True:
                try:
                    item = self._m2_queue.get_nowait()
                except queue.Empty:
                    break
                if item is not None:
                    item[0].cancel()
        self._m2_queue.put(None)
        if wait:
            for th in threads:
                if th is not threading.current_thread():
                    th.join()


class Loop:
    def __init__(self):
        self.loop = asyncio.new_event_loop()
        self.executor = _DaemonExecutor()
        self.loop.set_default_executor(self.executor)
        self.stopping = False
        self.ended = False  # run_forever returned: no new jobs (set under _lock)
        self.probe_sent = None
        self.thread = threading.Thread(target=self._run, name="map2-asyncio", daemon=True)
        self.thread.start()

    def _run(self):
        _mark_thread()
        asyncio.set_event_loop(self.loop)
        why = "map2's asyncio loop was stopped by a callback; event dropped"
        try:
            self.loop.run_forever()
        except BaseException as e:  # noqa: BLE001 - e.g. KeyboardInterrupt raised by a loop callback
            why = f"map2's asyncio loop died ({e!r}); event dropped"
        finally:
            with _lock:
                self.ended = True
            self._wind_down(None if self.stopping else why)

    def _wind_down(self, why):
        # every job of this loop finishes: reported as lost unless map2 itself stopped the loop
        self.finish_all(why)
        loop = self.loop
        try:
            tasks = [t for t in asyncio.all_tasks(loop) if not t.done()]
            for task in tasks:
                task.cancel()
            if tasks:
                loop.run_until_complete(asyncio.wait(tasks, timeout=1.0))
        except BaseException:  # noqa: BLE001
            pass
        try:
            loop.run_until_complete(loop.shutdown_asyncgens())
        except BaseException:  # noqa: BLE001
            pass
        try:
            self.executor.shutdown(wait=False, cancel_futures=True)
        except BaseException:  # noqa: BLE001
            pass
        try:
            loop.close()
        except BaseException:  # noqa: BLE001
            pass
        # jobs scheduled just before the loop ended
        self.finish_all(why, closed=True)

    def finish_all(self, why, closed=False):
        with _lock:
            mine = [(job, entry) for job, entry in _jobs.items() if entry[0] is self]
            for job, entry in mine:
                del _jobs[job]
                _close_unstarted(entry, wrapper_too=closed)
        for job, _ in mine:
            if why is None:
                job.cancelled()
            else:
                job.lost(why)

    def alive(self):
        return self.thread.is_alive() and not self.ended and not self.loop.is_closed() and not self.stopping

    def responsive(self):
        sent = self.probe_sent
        return sent is None or time.monotonic() - sent < PROBE_GRACE

    def probe(self):
        if self.probe_sent is not None:
            return
        self.probe_sent = time.monotonic()
        try:
            self.loop.call_soon_threadsafe(self._probe_ok)
        except RuntimeError:
            pass

    def _probe_ok(self):
        self.probe_sent = None

    def stop(self, timeout):
        deadline = time.monotonic() + max(0.0, timeout)
        self.stopping = True
        loop = self.loop
        if threading.current_thread() is self.thread:
            for task in asyncio.all_tasks(loop):
                task.cancel()
            loop.stop()
            return

        async def cancel_all():
            me = asyncio.current_task()
            tasks = [t for t in asyncio.all_tasks() if t is not me]
            for task in tasks:
                task.cancel()
            if tasks:
                await asyncio.wait(tasks, timeout=max(0.0, deadline - time.monotonic()))

        try:
            fut = asyncio.run_coroutine_threadsafe(cancel_all(), loop)
            try:
                fut.result(max(0.0, deadline - time.monotonic()))
            finally:
                fut.cancel()
        except Exception:  # noqa: BLE001 - closed loop, timeout: the thread is abandoned below
            pass
        try:
            loop.call_soon_threadsafe(loop.stop)
        except RuntimeError:
            pass
        self.thread.join(max(0.0, deadline - time.monotonic()))
        # a loop that didn't stop in time (blocked by a synchronous call) is abandoned
        self.finish_all(None)


def schedule(coro, job):
    """Runs coro on the loop (starting one if needed). The job always finishes, now or later."""
    global _current
    try:
        with _lock:
            if _stopped:
                lp = None
            else:
                if _current is None or not _current.alive():
                    _current = Loop()
                lp = _current
                if lp.responsive():
                    _jobs[job] = [lp, None, coro, None]
    except BaseException as e:  # noqa: BLE001
        coro.close()
        job.lost(f"map2 couldn't start its asyncio loop ({e!r}); event dropped")
        return
    if lp is None:
        coro.close()
        job.cancelled()
        return
    if job not in _jobs:
        coro.close()
        job.lost(
            "map2's asyncio loop is blocked (a coroutine made a blocking call such as time.sleep()); event dropped"
        )
        return
    wrapper = _run_job(coro, job)
    with _lock:
        entry = _jobs.get(job)
        if entry is not None:
            entry[3] = wrapper
    try:
        fut = asyncio.run_coroutine_threadsafe(wrapper, lp.loop)
    except BaseException:  # noqa: BLE001 - the loop closed meanwhile
        wrapper.close()
        with _lock:
            entry = _jobs.pop(job, None)
            if entry is not None:
                _close_unstarted(entry)
        job.lost("map2's asyncio loop stopped; event dropped")
        return
    with _lock:
        entry = _jobs.get(job)
        if entry is not None:
            entry[1] = fut


def timed_out(job):
    """The node stopped waiting for job: cancel its coroutine and check whether the loop is blocked."""
    with _lock:
        entry = _jobs.pop(job, None)
        if entry is not None:
            _close_unstarted(entry)
    if entry is None:
        return
    lp, fut = entry[0], entry[1]
    if fut is not None:
        try:
            fut.cancel()
        except Exception:  # noqa: BLE001
            pass
    lp.probe()


def stop(timeout):
    """Stops the loop; schedule() refuses coroutines until resume()."""
    global _current, _stopped
    with _lock:
        lp, _current = _current, None
        _stopped = True
    if lp is not None:
        lp.stop(timeout)


def resume():
    global _stopped
    with _lock:
        _stopped = False
"#;

static MODULE: GILOnceCell<Py<PyModule>> = GILOnceCell::new();

/// The helper module if an async callback ever loaded it. Loading it imports asyncio and concurrent.futures, which
/// fails during interpreter shutdown ("can't register atexit after shutdown"): stop/resume must not load it.
fn loaded_module(py: Python<'_>) -> Option<&Bound<'_, PyModule>> {
    MODULE.get(py).map(|m| m.bind(py))
}

/// The embedded helper module (once per interpreter).
fn module(py: Python<'_>) -> PyResult<&Bound<'_, PyModule>> {
    MODULE
        .get_or_try_init(py, || -> PyResult<Py<PyModule>> {
            let code = std::ffi::CString::new(LOOP_PY).expect("no NUL in source");
            let m = PyModule::from_code(py, &code, c"map2/_async_loop.py", c"map2._async_loop")?;
            m.add("_mark_thread", wrap_pyfunction!(_mark_thread, py)?)?;
            Ok(m.unbind())
        })
        .map(|m| m.bind(py))
}

/// Loads the helper module. Without it, the first coroutine does.
pub fn load(py: Python) -> PyResult<()> {
    module(py).map(drop)
}

/// Marks the loop thread and its executor threads as map2 threads (see [`crate::user_code`]): map2 calls made there
/// never wait.
#[pyfunction]
fn _mark_thread() {
    crate::user_code::mark_map2_thread();
}

/// Whether `obj` is a coroutine object (the result of calling an `async def` function).
pub fn is_coroutine(obj: &Bound<PyAny>) -> PyResult<bool> {
    static ISCOROUTINE: GILOnceCell<Py<PyAny>> = GILOnceCell::new();
    let py = obj.py();
    let f = ISCOROUTINE.get_or_try_init(py, || -> PyResult<Py<PyAny>> {
        Ok(py.import("inspect")?.getattr("iscoroutine")?.unbind())
    })?;
    f.bind(py).call1((obj,))?.is_truthy()
}

/// A coroutine scheduled on the loop; await it with [`await_result`].
pub struct Pending {
    rx: oneshot::Receiver<CallbackReturn>,
    job: Py<AsyncJob>,
}

/// Schedules `coro` on the loop. The job always finishes (possibly right away, e.g. while the loop is stopped);
/// the coroutine holds an in-flight token until then.
pub fn schedule(
    py: Python,
    coro: &Bound<PyAny>,
    info: &CallInfo,
    transformer: &Arc<XKBTransformer>,
) -> PyResult<Pending> {
    let (tx, rx) = oneshot::channel();
    let job = Py::new(
        py,
        AsyncJob {
            token: Mutex::new(Some(Token::new())),
            tx: Mutex::new(Some(tx)),
            started: AtomicBool::new(false),
            info: info.clone(),
            transformer: transformer.clone(),
        },
    )?;
    if let Err(err) = module(py).and_then(|m| m.call_method1("schedule", (coro, job.clone_ref(py)))) {
        let _ = coro.call_method1("close", ());
        job.borrow(py).lost(py, &format!("failed to schedule the coroutine: {err}"));
    }
    Ok(Pending { rx, job })
}

/// Waits (without the GIL) for the coroutine's result, at most [`timeout`]. On timeout the coroutine is cancelled,
/// an error is reported and the event is dropped.
pub async fn await_result(pending: Pending) -> CallbackReturn {
    let limit = timeout();
    let Pending { rx, job } = pending;
    match tokio::time::timeout(limit, rx).await {
        // a dropped sender (the job went away) counts as "nothing"
        Ok(r) => r.unwrap_or_default(),
        Err(_) => {
            // the node goes on right away; cancelling and reporting need the GIL: not on a runtime worker
            let token = Token::new();
            tokio::task::spawn_blocking(move || {
                Python::with_gil(|py| {
                    let started = job.borrow(py).started.load(Ordering::SeqCst);
                    let why = if started {
                        format!(
                            "async callback still running after {}: cancelled, event dropped (a node handles \
                             nothing else while it awaits a coroutine; start long work with asyncio.create_task())",
                            crate::conversions::fmt_ms(limit)
                        )
                    } else {
                        format!(
                            "async callback didn't start within {} (map2's asyncio loop is blocked): event \
                             dropped",
                            crate::conversions::fmt_ms(limit)
                        )
                    };
                    // claim the job (report) before cancelling: the cancellation would finish it silently
                    job.borrow(py).lost(py, &why);
                    if let Ok(m) = module(py) {
                        let _ = m.call_method1("timed_out", (job.clone_ref(py),));
                    }
                });
                drop(token);
            });
            CallbackReturn::Nothing
        }
    }
}

/// Stops the loop: cancels pending coroutines and waits for them and the thread, all within `timeout`. Called by
/// map2's shutdown and at the end of a testing session; coroutines are refused until [`resume`]. A
/// `KeyboardInterrupt` while waiting is returned.
pub fn stop(py: Python, timeout: Duration) -> PyResult<()> {
    // no async callback ever ran: there is no loop to stop (and loading the module now would fail at exit)
    let Some(m) = loaded_module(py) else { return Ok(()) };
    match m.call_method1("stop", (timeout.as_secs_f64(),)) {
        Ok(_) => Ok(()),
        Err(err) if err.is_instance_of::<pyo3::exceptions::PyKeyboardInterrupt>(py) => Err(err),
        Err(err) => {
            crate::logging::log_exception(py, "failed to stop the asyncio loop of async callbacks", &err);
            Ok(())
        }
    }
}

/// Lets the next coroutine start a new loop.
pub fn resume(py: Python) {
    if let Some(m) = loaded_module(py) {
        let _ = m.call_method1("resume", ());
    }
}

/// One scheduled coroutine: hands its parsed return value to the waiting node and releases its in-flight token.
/// Finishes once; later calls do nothing.
#[pyclass(module = "map2", name = "_AsyncCallbackJob")]
pub struct AsyncJob {
    token: Mutex<Option<Token>>,
    tx: Mutex<Option<oneshot::Sender<CallbackReturn>>>,
    started: AtomicBool,
    info: CallInfo,
    transformer: Arc<XKBTransformer>,
}

impl AsyncJob {
    /// Claims the job: only the first caller gets the sender (and must call [`Self::send`]).
    fn claim(&self) -> Option<oneshot::Sender<CallbackReturn>> {
        self.tx.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn send(&self, tx: oneshot::Sender<CallbackReturn>, ret: CallbackReturn) {
        let _ = tx.send(ret);
        // after the send: the node's own token covers what it does with the result
        let token = self.token.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(token);
    }
}

#[pymethods]
impl AsyncJob {
    /// Called by `_run_job` in the coroutine's task right before it runs the coroutine.
    fn started(&self, py: Python) {
        self.started.store(true, Ordering::SeqCst);
        // events the coroutine (and tasks / to_thread calls it starts) injects continue the event's hop count
        crate::hops::set_async_context(py, self.info.hop.saturating_add(1));
    }

    fn done(&self, py: Python, result: &Bound<PyAny>) {
        let Some(tx) = self.claim() else { return };
        let ret = match super::callback::parse_return(py, result.clone().unbind(), &self.transformer) {
            Ok(r) => r,
            Err(err) => {
                super::callback::report_error(py, err, &self.info);
                CallbackReturn::Nothing
            }
        };
        self.send(tx, ret);
    }

    fn failed(&self, py: Python, exc: &Bound<PyAny>) {
        let Some(tx) = self.claim() else { return };
        super::callback::report_error(py, PyErr::from_value(exc.clone()), &self.info);
        self.send(tx, CallbackReturn::Nothing);
    }

    fn cancelled(&self) {
        if let Some(tx) = self.claim() {
            self.send(tx, CallbackReturn::Nothing);
        }
    }

    /// The coroutine won't produce a result (loop stopped or blocked, node timed out): reported as an error.
    fn lost(&self, py: Python, why: &str) {
        let Some(tx) = self.claim() else { return };
        super::callback::report_error(py, pyo3::exceptions::PyRuntimeError::new_err(why.to_string()), &self.info);
        self.send(tx, CallbackReturn::Nothing);
    }
}
