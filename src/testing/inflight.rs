//! Global quiescence counter ("in-flight tokens").
//!
//! Rule: **one token per unit of runnable work.**
//! - Enqueueing an event into a node (via [`crate::testing::channel`]) takes a token; the receiving node
//!   loop holds it until the event (and all its synchronous downstream sends) has been handled.
//! - A spawned background task that will do work takes a token for its lifetime ([`crate::testing::spawn`]).
//! - Waiting on the clock ([`crate::testing::sleep`]) "parks" the current holder's token, and firing the timer
//!   unparks it.
//!
//! `map2.testing.settle()` waits until the counter is 0.
//!
//! Counts are tagged with an *epoch*. Starting or ending a testing session starts a new epoch with a zero
//! count, so work left stuck by one test (e.g. parked on an abandoned virtual timer) can't block the next.

use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

static COUNT: AtomicIsize = AtomicIsize::new(0);
static EPOCH: AtomicU64 = AtomicU64::new(0);
static LOCK: Mutex<()> = Mutex::new(());
static ZERO: Condvar = Condvar::new();

pub fn epoch() -> u64 {
    EPOCH.load(Ordering::SeqCst)
}

/// Increment the counter in the current epoch and return that epoch. Prefer [`Token`].
pub fn inc() -> u64 {
    let e = epoch();
    inc_in(e);
    e
}

/// Increment only if `epoch` is still current.
pub fn inc_in(epoch: u64) {
    if EPOCH.load(Ordering::SeqCst) == epoch {
        COUNT.fetch_add(1, Ordering::SeqCst);
    }
}

/// Decrement only if `epoch` is still current, waking `settle()` waiters when the count reaches 0.
pub fn dec_in(epoch: u64) {
    if EPOCH.load(Ordering::SeqCst) != epoch {
        return;
    }
    let prev = COUNT.fetch_sub(1, Ordering::SeqCst);
    if prev <= 1 {
        notify();
    }
}

fn notify() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    ZERO.notify_all();
}

/// Start a new epoch with a zero count; outstanding tokens of older epochs become no-ops.
pub fn new_epoch() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    EPOCH.fetch_add(1, Ordering::SeqCst);
    COUNT.store(0, Ordering::SeqCst);
    ZERO.notify_all();
}

/// Current value (diagnostics only).
pub fn count() -> isize {
    COUNT.load(Ordering::SeqCst)
}

/// Blocks the calling (non-async) thread until the counter is <= 0. Returns false on timeout.
pub fn wait_zero(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if COUNT.load(Ordering::SeqCst) <= 0 {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        g = ZERO.wait_timeout(g, deadline - now).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// RAII in-flight token: `+1` on creation, `-1` on drop (in the epoch it was created in).
#[derive(Debug)]
pub struct Token(u64);

impl Token {
    pub fn new() -> Self {
        Token(inc())
    }
}

impl Default for Token {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Token {
    fn drop(&mut self) {
        dec_in(self.0);
    }
}
