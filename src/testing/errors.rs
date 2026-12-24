//! Callback error capture for `map2.testing` (policy "collect") and the "inside a callback" marker.

use pyo3::prelude::*;
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TestErrorPolicy {
    /// Not in a testing session: production behaviour applies.
    Off = 0,
    /// Store errors; the next `settle()`/`advance()` raises `map2.testing.CallbackError`.
    Collect = 1,
}

static POLICY: AtomicU8 = AtomicU8::new(TestErrorPolicy::Off as u8);

pub struct CapturedError {
    /// Where it happened, e.g. the node name and event.
    pub context: String,
    pub message: String,
    pub err: Option<PyErr>,
}

static INBOX: Mutex<Vec<CapturedError>> = Mutex::new(Vec::new());

pub fn set_policy(p: TestErrorPolicy) {
    POLICY.store(p as u8, Ordering::SeqCst);
}

pub fn policy() -> TestErrorPolicy {
    match POLICY.load(Ordering::SeqCst) {
        1 => TestErrorPolicy::Collect,
        _ => TestErrorPolicy::Off,
    }
}

/// Report an error raised by (or caused by the return value of) a user callback.
///
/// Returns `true` if the testing session captured it; the caller must then **not** print/exit and should
/// continue as if the callback returned nothing. Returns `false` outside a collecting session: the caller
/// applies the production error policy.
pub fn report_callback_error(context: impl Into<String>, err: anyhow::Error) -> bool {
    if policy() != TestErrorPolicy::Collect {
        return false;
    }
    let message = format!("{err}");
    let err = err.downcast::<PyErr>().ok();
    INBOX.lock().unwrap_or_else(|e| e.into_inner()).push(CapturedError { context: context.into(), message, err });
    true
}

/// Same as [`report_callback_error`] for a `PyErr`.
pub fn report_py_error(context: impl Into<String>, err: PyErr) -> bool {
    report_callback_error(context, anyhow::Error::from(err))
}

pub fn take() -> Vec<CapturedError> {
    std::mem::take(&mut *INBOX.lock().unwrap_or_else(|e| e.into_inner()))
}

pub fn pending() -> usize {
    INBOX.lock().unwrap_or_else(|e| e.into_inner()).len()
}

thread_local! {
    static IN_CALLBACK: Cell<u32> = const { Cell::new(0) };
}

/// Guard marking "this thread is running a map2 user callback". `settle()` refuses to run inside one.
pub struct CallbackScope(());

pub fn callback_scope() -> CallbackScope {
    IN_CALLBACK.with(|c| c.set(c.get() + 1));
    CallbackScope(())
}

impl Drop for CallbackScope {
    fn drop(&mut self) {
        IN_CALLBACK.with(|c| c.set(c.get().saturating_sub(1)));
    }
}

pub fn in_callback() -> bool {
    IN_CALLBACK.with(|c| c.get() > 0)
}
