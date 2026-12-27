//! Whether Caps Lock is on for the desktop, as far as map2 can tell.
//!
//! The desktop keeps the lock state itself. map2 follows the Caps Lock presses that reach it: those written by a
//! Writer and those of keyboards that are read without a grab. A press that map2 swallows or remaps doesn't count. The
//! state at the start comes from the light of the first keyboard that has one. The light of a grabbed keyboard no longer
//! changes (the kernel drops what others write to it), the one of an ungrabbed keyboard is always right.

use std::sync::Mutex;

#[derive(Clone, Copy)]
struct CapsLock {
    on: bool,
    /// a press while the lock is on turns it off when the key is released
    off_on_release: bool,
    /// a press or a light change was seen: `on` no longer depends on the light at the start
    followed: bool,
}

const OFF: CapsLock = CapsLock { on: false, off_on_release: false, followed: false };

static STATE: Mutex<CapsLock> = Mutex::new(OFF);

fn state() -> std::sync::MutexGuard<'static, CapsLock> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn is_on() -> bool {
    state().on
}

/// The light of a keyboard that was just opened.
pub fn light_at_open(on: bool) {
    let mut s = state();
    if !s.followed {
        s.on |= on;
    }
}

/// The desktop changed the light of a keyboard.
pub fn light_changed(on: bool) {
    *state() = CapsLock { on, off_on_release: false, followed: true };
}

/// The desktop got a Caps Lock key event with this value.
pub fn key(value: i32) {
    let mut s = state();
    s.followed = true;
    match value {
        1 if s.on => s.off_on_release = true,
        1 => s.on = true,
        0 if s.off_on_release => (s.on, s.off_on_release) = (false, false),
        _ => {}
    }
}

/// Forgets everything (start and end of a `map2.testing` session).
pub fn reset() {
    *state() = OFF;
}
