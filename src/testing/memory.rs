//! In-memory I/O backends, selected at runtime while a `map2.testing.session()` is active.
//!
//! - Output: Writers created during a session record into a per-writer buffer instead of `/dev/uinput`.
//! - Input: Readers/Watchers created during a session don't touch udev/evdev. (A fake device hub will
//!   plug in here once the D3 device-watching seam exists.)

use evdev_rs::InputEvent as EvdevInputEvent;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use uuid::Uuid;

static ACTIVE: AtomicBool = AtomicBool::new(false);

static OUTPUTS: Mutex<Option<HashMap<Uuid, Vec<EvdevInputEvent>>>> = Mutex::new(None);

/// True while a testing session is active: nodes constructed now must use the memory backends.
pub fn memory_backend() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

pub(crate) fn set_active(on: bool) {
    ACTIVE.store(on, Ordering::SeqCst);
}

/// Record one event written by the memory-backed writer `id` (SYN events included).
pub fn record(id: &Uuid, ev: EvdevInputEvent) {
    let mut out = OUTPUTS.lock().unwrap_or_else(|e| e.into_inner());
    out.get_or_insert_with(HashMap::new).entry(*id).or_default().push(ev);
}

/// Remove and return everything writer `id` has written so far.
pub fn take(id: &Uuid) -> Vec<EvdevInputEvent> {
    let mut out = OUTPUTS.lock().unwrap_or_else(|e| e.into_inner());
    out.get_or_insert_with(HashMap::new).remove(id).unwrap_or_default()
}

/// Copy of everything writer `id` has written and not yet taken.
pub fn peek(id: &Uuid) -> Vec<EvdevInputEvent> {
    let out = OUTPUTS.lock().unwrap_or_else(|e| e.into_inner());
    out.as_ref().and_then(|o| o.get(id).cloned()).unwrap_or_default()
}

pub(crate) fn clear() {
    *OUTPUTS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

static EXIT_REQUESTS: Mutex<Vec<i32>> = Mutex::new(Vec::new());

/// `map2.exit(code)` inside a session records the code instead of exiting the process.
pub fn record_exit(code: i32) {
    EXIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner()).push(code);
}

pub fn take_exit_requests() -> Vec<i32> {
    std::mem::take(&mut *EXIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner()))
}
