//! The asyncio event loop that runs `async def` mapping callbacks.
//!
//! An `async def` callback (or any callback that returns a coroutine) is called like a regular callback, on the
//! node's blocking-pool thread; the coroutine it returns is then run on one map2-owned asyncio event loop running in
//! a daemon thread ("map2-asyncio"). The node awaits it (without blocking a runtime thread or holding the GIL) and
//! uses its return value like a regular callback's. The node handles its next event only after the coroutine
//! finished, so key order through the node is preserved and a slow coroutine delays that node.
//!
//! - The loop is created lazily by the first coroutine and stopped by map2's shutdown (after the graph settled,
//!   before the writers close): pending coroutines are cancelled (their events are dropped) and the thread is joined
//!   (bounded). Coroutines of events handled later during that shutdown aren't run; after shutdown, the next
//!   coroutine starts a new loop.
//! - Exceptions raised by the coroutine go through the background error policy ([`crate::error`]) and drop the event.
//! - The loop thread runs user code for its whole life (see [`crate::user_code`]): map2 calls made from it never
//!   wait (the node may be awaiting a coroutine that needs the loop), and `settle()` raises there.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use pyo3::prelude::*;
use pyo3::sync::GILOnceCell;
use tokio::sync::oneshot;

use super::callback::{CallInfo, CallbackReturn};
use crate::testing::Token;
use crate::xkb::XKBTransformer;

const LOOP_PY: &str = r#"
import asyncio
import threading


async def _run_job(coro, job):
    try:
        result = await coro
    except asyncio.CancelledError:
        job.cancelled()
        raise
    except BaseException as e:  # noqa: BLE001 - reported through map2's error policy
        job.failed(e)
    else:
        job.done(result)


class Loop:
    def __init__(self):
        self.loop = asyncio.new_event_loop()
        self.thread = threading.Thread(target=self._run, name="map2-asyncio", daemon=True)
        self.thread.start()

    def _run(self):
        _mark_thread()
        asyncio.set_event_loop(self.loop)
        try:
            self.loop.run_forever()
        finally:
            try:
                self.loop.run_until_complete(self.loop.shutdown_asyncgens())
            finally:
                self.loop.close()

    def alive(self):
        return self.thread.is_alive() and not self.loop.is_closed()

    def schedule(self, coro, job):
        wrapper = _run_job(coro, job)
        try:
            asyncio.run_coroutine_threadsafe(wrapper, self.loop)
        except BaseException:
            wrapper.close()
            coro.close()
            job.cancelled()
            raise

    def stop(self, timeout):
        loop = self.loop
        if loop.is_closed():
            return
        if threading.current_thread() is self.thread:
            # map2.shutdown() called from a coroutine: can't wait for ourselves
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
                await asyncio.wait(tasks, timeout=timeout)

        try:
            asyncio.run_coroutine_threadsafe(cancel_all(), loop).result(timeout + 0.1)
        except Exception:
            pass
        try:
            loop.call_soon_threadsafe(loop.stop)
        except RuntimeError:
            pass
        self.thread.join(timeout)


_lock = threading.Lock()
_current = None
_stopped = False


def schedule(coro, job):
    """Schedules coro on the running loop, starting one if needed. Returns False (coro closed) while stopped."""
    global _current
    try:
        with _lock:
            if _stopped:
                lp = None
            else:
                if _current is None or not _current.alive():
                    _current = Loop()
                lp = _current
    except BaseException:
        coro.close()
        job.cancelled()
        raise
    if lp is None:
        coro.close()
        job.cancelled()
        return False
    lp.schedule(coro, job)
    return True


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

/// The embedded helper module (once per interpreter).
fn module(py: Python<'_>) -> PyResult<&Bound<'_, PyModule>> {
    static MODULE: GILOnceCell<Py<PyModule>> = GILOnceCell::new();
    MODULE
        .get_or_try_init(py, || -> PyResult<Py<PyModule>> {
            let code = std::ffi::CString::new(LOOP_PY).expect("no NUL in source");
            let m = PyModule::from_code(py, &code, c"map2/_async_loop.py", c"map2._async_loop")?;
            m.add("_mark_thread", wrap_pyfunction!(_mark_thread, py)?)?;
            Ok(m.unbind())
        })
        .map(|m| m.bind(py))
}

/// Marks the loop thread as a map2 thread (see [`crate::user_code`]): map2 calls made there never wait.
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

/// Schedules `coro` on the loop. The receiver yields the parsed return value once it finished (`Nothing` if it
/// raised, returned an invalid value or was cancelled); `None` if the loop is stopped (shutdown) and the coroutine
/// was closed without running. The coroutine holds an in-flight token until it finishes.
pub fn schedule(
    py: Python,
    coro: &Bound<PyAny>,
    info: &CallInfo,
    transformer: &Arc<XKBTransformer>,
) -> PyResult<Option<oneshot::Receiver<CallbackReturn>>> {
    let (tx, rx) = oneshot::channel();
    let job = Py::new(
        py,
        AsyncJob {
            token: Mutex::new(Some(Token::new())),
            tx: Mutex::new(Some(tx)),
            info: info.clone(),
            transformer: transformer.clone(),
        },
    )?;
    let scheduled = module(py)?.call_method1("schedule", (coro, job))?.is_truthy()?;
    Ok(scheduled.then_some(rx))
}

/// Stops the loop: cancels pending coroutines, waits for them and the thread (each bounded by `timeout`).
/// Called by map2's shutdown; coroutines are refused until [`resume`].
pub fn stop(py: Python, timeout: Duration) {
    if let Err(err) = module(py).and_then(|m| m.call_method1("stop", (timeout.as_secs_f64(),))) {
        crate::logging::log_exception(py, "failed to stop the asyncio loop of async callbacks", &err);
    }
}

/// Lets the next coroutine start a new loop (end of shutdown).
pub fn resume(py: Python) {
    let _ = module(py).and_then(|m| m.call_method0("resume"));
}

/// One scheduled coroutine: hands its parsed return value to the waiting node and releases its in-flight token.
#[pyclass(module = "map2", name = "_AsyncCallbackJob")]
pub struct AsyncJob {
    token: Mutex<Option<Token>>,
    tx: Mutex<Option<oneshot::Sender<CallbackReturn>>>,
    info: CallInfo,
    transformer: Arc<XKBTransformer>,
}

impl AsyncJob {
    fn finish(&self, ret: CallbackReturn) {
        if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(ret);
        }
        // after the send: the node's own token covers what it does with the result
        drop(self.token.lock().unwrap_or_else(|e| e.into_inner()).take());
    }
}

#[pymethods]
impl AsyncJob {
    fn done(&self, py: Python, result: &Bound<PyAny>) {
        let ret = match super::callback::parse_return(py, result.clone().unbind(), &self.transformer) {
            Ok(r) => r,
            Err(err) => {
                super::callback::report_error(py, err, &self.info);
                CallbackReturn::Nothing
            }
        };
        self.finish(ret);
    }

    fn failed(&self, py: Python, exc: &Bound<PyAny>) {
        super::callback::report_error(py, PyErr::from_value(exc.clone()), &self.info);
        self.finish(CallbackReturn::Nothing);
    }

    fn cancelled(&self) {
        self.finish(CallbackReturn::Nothing);
    }
}
