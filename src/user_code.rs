//! Running user Python code, and the rule that keeps calls made from it from deadlocking.
//!
//! **The rule.** Code that map2 calls (mapping callbacks, hotplug callbacks, window callbacks, device filter
//! callables, `on_shutdown` hooks, the `on_error` handler, `logging` handlers fed by map2) runs inside a
//! [`UserCode`] scope. Inside that scope no map2 call ever blocks waiting for a node, a device task, a reader or
//! watcher thread, a writer or any other map2 thread:
//! - calls that would wait (`sync()`, `reset()`, `release_all()`, `Writer.flush()`, `Device.grab()`,
//!   `Reader.close()`, `map2.reset_all()`, `map2.shutdown()`, ...) queue their work in order and return at once;
//! - calls where not waiting makes no sense (`map2.wait()`, `map2.testing.settle()`) raise `RuntimeError`.
//!
//! The thread running user code may itself be what a wait would wait for (a node busy running the callback, a
//! reader thread running `on_connect`), so not waiting is the only way to rule out deadlocks; the timeouts are a
//! backstop for other stalls, not what resolves a callback's call.
//!
//! Every place that may block checks [`may_wait`]. Every place that calls into Python user code enters the scope
//! with [`enter`] (or [`run`]). A companion rule: no Rust lock is held while calling into Python (or dropping a
//! Python object, which can run `__del__`), while acquiring the GIL, or while waiting for another thread; waits
//! release the GIL (`allow_threads`).

use std::cell::Cell;
use std::marker::PhantomData;

use pyo3::PyErr;
use pyo3::exceptions::PyRuntimeError;

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Guard: "this thread is running user code called by map2". Not `Send`: the scope belongs to the thread.
pub struct UserCode {
    _not_send: PhantomData<*const ()>,
}

/// Marks the current thread as running user code until the guard is dropped. Nests.
pub fn enter() -> UserCode {
    DEPTH.with(|d| d.set(d.get() + 1));
    UserCode { _not_send: PhantomData }
}

impl Drop for UserCode {
    fn drop(&mut self) {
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

/// Runs `f` (which calls into user Python code) inside a [`UserCode`] scope.
pub fn run<R>(f: impl FnOnce() -> R) -> R {
    let _scope = enter();
    f()
}

/// Whether this thread is running user code called by map2.
pub fn in_user_code() -> bool {
    DEPTH.with(|d| d.get() > 0)
}

/// Whether the current thread may block waiting for another map2 thread: not inside user code, and not on the
/// async runtime (whose workers drive the nodes).
pub fn may_wait() -> bool {
    !in_user_code() && tokio::runtime::Handle::try_current().is_err()
}

/// The error for calls that only make sense when they can wait (`map2.wait()`, `settle()`).
pub fn cannot_wait(what: &str) -> PyErr {
    PyRuntimeError::new_err(format!(
        "{what} can't be called from a map2 callback: it would wait for map2, which is busy running the callback"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_nests_and_unwinds() {
        assert!(may_wait());
        {
            let _a = enter();
            assert!(in_user_code() && !may_wait());
            {
                let _b = enter();
                assert!(!may_wait());
            }
            assert!(!may_wait(), "still inside the outer scope");
        }
        assert!(may_wait());
        let r = std::panic::catch_unwind(|| run(|| panic!("boom")));
        assert!(r.is_err());
        assert!(may_wait(), "a panic leaves the scope");
    }

    #[test]
    fn runtime_threads_never_wait() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(async { assert!(!may_wait()) });
        assert!(may_wait());
    }

    #[test]
    fn scope_is_per_thread() {
        let _a = enter();
        assert!(std::thread::spawn(may_wait).join().unwrap());
    }
}
