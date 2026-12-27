//! Whether Caps Lock and Num Lock are on for the desktop, as far as map2 can tell.
//!
//! The desktop keeps the lock state itself. map2 follows the presses of the lock keys that reach it: those written by
//! a Writer and those of keyboards that are read without a grab. A press that map2 swallows or remaps doesn't count.
//! The state at the start comes from the light of the first keyboard that has one. The light of an ungrabbed keyboard
//! is always right, the one of a grabbed keyboard changes only on desktops that set it on every keyboard.

use std::sync::Mutex;

use evdev_rs::enums::EV_LED;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LockKey {
    Caps,
    Num,
}

impl LockKey {
    pub const ALL: [LockKey; 2] = [LockKey::Caps, LockKey::Num];

    /// The light that shows the lock.
    pub fn light(self) -> EV_LED {
        match self {
            LockKey::Caps => EV_LED::LED_CAPSL,
            LockKey::Num => EV_LED::LED_NUML,
        }
    }

    pub fn from_light(light: EV_LED) -> Option<Self> {
        Self::ALL.into_iter().find(|lock| lock.light() == light)
    }
}

#[derive(Clone, Copy)]
struct State {
    on: bool,
    /// a press while the lock is on turns it off when the key is released
    off_on_release: bool,
    /// a press or a light change was seen: `on` no longer depends on the light at the start
    followed: bool,
}

const OFF: State = State { on: false, off_on_release: false, followed: false };

/// By [`LockKey`].
static STATES: Mutex<[State; 2]> = Mutex::new([OFF; 2]);

fn edit<R>(lock: LockKey, f: impl FnOnce(&mut State) -> R) -> R {
    f(&mut crate::node_util::lock(&STATES)[lock as usize])
}

pub fn is_on(lock: LockKey) -> bool {
    edit(lock, |s| s.on)
}

/// The light of a keyboard that was just opened.
pub fn light_at_open(lock: LockKey, on: bool) {
    edit(lock, |s| {
        if !s.followed {
            s.on |= on;
        }
    });
}

/// The desktop changed the light of a keyboard.
pub fn light_changed(lock: LockKey, on: bool) {
    edit(lock, |s| *s = State { on, off_on_release: false, followed: true });
}

/// The desktop got an event of the lock key with this value.
pub fn key(lock: LockKey, value: i32) {
    edit(lock, |s| {
        s.followed = true;
        match value {
            1 if s.on => s.off_on_release = true,
            1 => s.on = true,
            0 if s.off_on_release => (s.on, s.off_on_release) = (false, false),
            _ => {}
        }
    });
}

/// Forgets everything (start and end of a `map2.testing` session).
pub fn reset() {
    *crate::node_util::lock(&STATES) = [OFF; 2];
}
