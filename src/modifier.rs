//! Modifier types.
//!
//! - [`Modifier`]: one concrete, pressable (sided) modifier key.
//! - [`ModifierSet`]: a set of concrete modifiers. Used for *state* (what is held on the input or output side).
//! - [`ModifierKind`]: a side-less kind (ctrl/shift/alt/meta). [`KindSet`] is a set of kinds.
//! - [`ModifierPattern`]: what a mapping *requires* (source side) or *emits* (destination side). A kind can be
//!   required on an exact side (`{left_ctrl}a`) or on either side (`^a`).
//!
//! Bit layout of [`ModifierSet`]: bits 0..8 are the 8 hardware modifiers (see [`Modifier::bit`]); bits 8..64 are
//! reserved for virtual modifiers (see `mods.md`).

use std::fmt;
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not, Sub};

use evdev_rs::enums::{EV_KEY, EventCode};

use crate::key_primitives::{Key, KeyAction};

/// A side-less hardware modifier kind.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Ord, PartialOrd, Debug)]
pub enum ModifierKind {
    Ctrl,
    Shift,
    Alt,
    Meta,
}

impl ModifierKind {
    pub const ALL: [ModifierKind; 4] = [ModifierKind::Ctrl, ModifierKind::Shift, ModifierKind::Alt, ModifierKind::Meta];

    pub const fn index(self) -> u8 {
        match self {
            ModifierKind::Ctrl => 0,
            ModifierKind::Shift => 1,
            ModifierKind::Alt => 2,
            ModifierKind::Meta => 3,
        }
    }

    pub fn info(self) -> &'static KindInfo {
        &MODIFIER_KINDS[self.index() as usize]
    }

    /// The sigil used in key syntax (`^`, `+`, `!`, `#`).
    pub fn sigil(self) -> char {
        self.info().sigil
    }

    /// Canonical side-less name (`"ctrl"`, `"shift"`, `"alt"`, `"meta"`).
    pub fn name(self) -> &'static str {
        self.info().names[0]
    }

    pub fn from_sigil(ch: char) -> Option<Self> {
        MODIFIER_KINDS.iter().find(|k| k.sigil == ch).map(|k| k.kind)
    }

    /// Resolves a side-less name like `"ctrl"`, `"control"`, `"super"`. Case-insensitive, `-`/`_` ignored.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = normalize_name(name);
        MODIFIER_KINDS.iter().find(|k| k.names.iter().any(|n| normalize_name(n) == name)).map(|k| k.kind)
    }

    pub const fn left(self) -> Modifier {
        Modifier::hardware(self, Side::Left)
    }

    pub const fn right(self) -> Modifier {
        Modifier::hardware(self, Side::Right)
    }

    /// Both sides of this kind as a set.
    pub const fn both(self) -> ModifierSet {
        ModifierSet(0b11 << (self.index() * 2))
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum Side {
    Left,
    Right,
}

/// One concrete, pressable modifier. Sided, because what is tracked and emitted is always a real key.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Ord, PartialOrd, Debug)]
pub enum Modifier {
    LeftCtrl,
    RightCtrl,
    LeftShift,
    RightShift,
    LeftAlt,
    RightAlt,
    LeftMeta,
    RightMeta,
    // Virtual(VirtualId) is reserved for virtual modifiers (mods.md), bits 8..64.
}

impl Modifier {
    /// All hardware modifiers in table order (also the order `diff` emits them in).
    pub const ALL: [Modifier; 8] = [
        Modifier::LeftCtrl,
        Modifier::RightCtrl,
        Modifier::LeftShift,
        Modifier::RightShift,
        Modifier::LeftAlt,
        Modifier::RightAlt,
        Modifier::LeftMeta,
        Modifier::RightMeta,
    ];

    pub const fn hardware(kind: ModifierKind, side: Side) -> Self {
        match (kind, side) {
            (ModifierKind::Ctrl, Side::Left) => Modifier::LeftCtrl,
            (ModifierKind::Ctrl, Side::Right) => Modifier::RightCtrl,
            (ModifierKind::Shift, Side::Left) => Modifier::LeftShift,
            (ModifierKind::Shift, Side::Right) => Modifier::RightShift,
            (ModifierKind::Alt, Side::Left) => Modifier::LeftAlt,
            (ModifierKind::Alt, Side::Right) => Modifier::RightAlt,
            (ModifierKind::Meta, Side::Left) => Modifier::LeftMeta,
            (ModifierKind::Meta, Side::Right) => Modifier::RightMeta,
        }
    }

    pub const fn bit(self) -> u8 {
        self as u8
    }

    pub const fn kind(self) -> ModifierKind {
        match self {
            Modifier::LeftCtrl | Modifier::RightCtrl => ModifierKind::Ctrl,
            Modifier::LeftShift | Modifier::RightShift => ModifierKind::Shift,
            Modifier::LeftAlt | Modifier::RightAlt => ModifierKind::Alt,
            Modifier::LeftMeta | Modifier::RightMeta => ModifierKind::Meta,
        }
    }

    pub const fn side(self) -> Side {
        if self.bit().is_multiple_of(2) { Side::Left } else { Side::Right }
    }

    fn info(self) -> &'static HardwareModifier {
        &HARDWARE_MODIFIERS[self.bit() as usize]
    }

    pub fn ev_key(self) -> EV_KEY {
        self.info().key
    }

    pub fn key(self) -> Key {
        self.ev_key().into()
    }

    pub fn from_ev_key(key: EV_KEY) -> Option<Self> {
        HARDWARE_MODIFIERS.iter().find(|m| m.key == key).map(|m| m.modifier)
    }

    pub fn from_key(key: &Key) -> Option<Self> {
        match key.event_code {
            EventCode::EV_KEY(key) => Self::from_ev_key(key),
            _ => None,
        }
    }

    /// Canonical name, e.g. `"left_ctrl"`. Round-trips through the parser (`{left_ctrl}`).
    pub fn canonical_name(self) -> &'static str {
        self.info().names[0]
    }

    /// All names (aliases) of this modifier key, canonical first.
    pub fn names(self) -> &'static [&'static str] {
        self.info().names
    }

    /// XKB keycode (evdev code + 8).
    pub fn xkb_keycode(self) -> u32 {
        self.info().xkb_keycode
    }

    /// Resolves a sided name like `"left_ctrl"`, `"lctrl"`, `"leftctrl"`, `"altgr"`.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = normalize_name(name);
        HARDWARE_MODIFIERS.iter().find(|m| m.names.iter().any(|n| normalize_name(n) == name)).map(|m| m.modifier)
    }
}

/// Normalizes a key/modifier name: lowercase, `_` and `-` removed.
pub fn normalize_name(name: &str) -> String {
    name.chars().filter(|c| *c != '_' && *c != '-').flat_map(|c| c.to_lowercase()).collect()
}

pub struct KindInfo {
    pub kind: ModifierKind,
    pub sigil: char,
    /// Side-less names, canonical first. As a key to *emit*, these resolve to the left key.
    pub names: &'static [&'static str],
}

pub static MODIFIER_KINDS: [KindInfo; 4] = [
    KindInfo { kind: ModifierKind::Ctrl, sigil: '^', names: &["ctrl", "control"] },
    KindInfo { kind: ModifierKind::Shift, sigil: '+', names: &["shift"] },
    KindInfo { kind: ModifierKind::Alt, sigil: '!', names: &["alt"] },
    KindInfo { kind: ModifierKind::Meta, sigil: '#', names: &["meta", "super", "win"] },
];

pub struct HardwareModifier {
    pub modifier: Modifier,
    pub key: EV_KEY,
    /// Names, canonical first.
    pub names: &'static [&'static str],
    /// evdev code + 8
    pub xkb_keycode: u32,
}

// Linux (evdev). Index == Modifier::bit().
pub static HARDWARE_MODIFIERS: [HardwareModifier; 8] = [
    HardwareModifier {
        modifier: Modifier::LeftCtrl,
        key: EV_KEY::KEY_LEFTCTRL,
        names: &["left_ctrl", "leftctrl", "lctrl", "left_control", "lcontrol"],
        xkb_keycode: 29 + 8,
    },
    HardwareModifier {
        modifier: Modifier::RightCtrl,
        key: EV_KEY::KEY_RIGHTCTRL,
        names: &["right_ctrl", "rightctrl", "rctrl", "right_control", "rcontrol"],
        xkb_keycode: 97 + 8,
    },
    HardwareModifier {
        modifier: Modifier::LeftShift,
        key: EV_KEY::KEY_LEFTSHIFT,
        names: &["left_shift", "leftshift", "lshift"],
        xkb_keycode: 42 + 8,
    },
    HardwareModifier {
        modifier: Modifier::RightShift,
        key: EV_KEY::KEY_RIGHTSHIFT,
        names: &["right_shift", "rightshift", "rshift"],
        xkb_keycode: 54 + 8,
    },
    HardwareModifier {
        modifier: Modifier::LeftAlt,
        key: EV_KEY::KEY_LEFTALT,
        names: &["left_alt", "leftalt", "lalt"],
        xkb_keycode: 56 + 8,
    },
    HardwareModifier {
        modifier: Modifier::RightAlt,
        key: EV_KEY::KEY_RIGHTALT,
        names: &["right_alt", "rightalt", "ralt", "altgr", "alt_gr"],
        xkb_keycode: 100 + 8,
    },
    HardwareModifier {
        modifier: Modifier::LeftMeta,
        key: EV_KEY::KEY_LEFTMETA,
        names: &["left_meta", "leftmeta", "lmeta", "left_super", "lsuper", "left_win", "lwin"],
        xkb_keycode: 125 + 8,
    },
    HardwareModifier {
        modifier: Modifier::RightMeta,
        key: EV_KEY::KEY_RIGHTMETA,
        names: &["right_meta", "rightmeta", "rmeta", "right_super", "rsuper", "right_win", "rwin"],
        xkb_keycode: 126 + 8,
    },
];

const HW_MASK: u64 = 0xff;

/// A set of concrete modifiers (state). `Copy`, 8 bytes.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Default)]
pub struct ModifierSet(u64);

impl ModifierSet {
    pub const EMPTY: Self = ModifierSet(0);

    pub const fn from_bits(bits: u64) -> Self {
        ModifierSet(bits)
    }

    pub const fn bits(self) -> u64 {
        self.0
    }

    pub const fn single(m: Modifier) -> Self {
        ModifierSet(1 << m.bit())
    }

    pub fn insert(&mut self, m: Modifier) {
        self.0 |= 1 << m.bit();
    }

    pub fn remove(&mut self, m: Modifier) {
        self.0 &= !(1 << m.bit());
    }

    pub fn set(&mut self, m: Modifier, value: bool) {
        if value { self.insert(m) } else { self.remove(m) }
    }

    pub fn with(mut self, m: Modifier) -> Self {
        self.insert(m);
        self
    }

    pub const fn contains(self, m: Modifier) -> bool {
        self.0 & (1 << m.bit()) != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn len(self) -> u32 {
        self.0.count_ones()
    }

    /// Either side of `kind` is in the set.
    pub const fn contains_kind(self, kind: ModifierKind) -> bool {
        self.0 & kind.both().0 != 0
    }

    /// The bits of `kind` in this set (0, 1 or 2 modifiers).
    pub const fn of_kind(self, kind: ModifierKind) -> ModifierSet {
        ModifierSet(self.0 & kind.both().0)
    }

    /// The kinds that have at least one side in the set.
    pub fn kinds(self) -> KindSet {
        let mut out = KindSet::EMPTY;
        for k in ModifierKind::ALL {
            if self.contains_kind(k) {
                out.insert(k);
            }
        }
        out
    }

    pub const fn hardware(self) -> Self {
        ModifierSet(self.0 & HW_MASK)
    }

    pub const fn virtual_only(self) -> Self {
        ModifierSet(self.0 & !HW_MASK)
    }

    pub fn iter(self) -> impl Iterator<Item = Modifier> {
        Modifier::ALL.into_iter().filter(move |m| self.contains(*m))
    }

    /// Updates the set from a key event. Repeats (value 2) and non-modifier keys are ignored.
    /// Returns true if the set changed.
    pub fn update(&mut self, key: &Key, value: i32) -> bool {
        let Some(m) = Modifier::from_key(key) else { return false };
        let before = *self;
        match value {
            0 => self.remove(m),
            1 => self.insert(m),
            _ => {}
        }
        before != *self
    }

    /// Key events that turn `from` into `to`: releases first, then presses, each in table order. No SYN.
    pub fn diff(from: Self, to: Self) -> Vec<KeyAction> {
        let mut out = Vec::new();
        for m in Modifier::ALL {
            if from.contains(m) && !to.contains(m) {
                out.push(KeyAction::new(m.key(), 0));
            }
        }
        for m in Modifier::ALL {
            if !from.contains(m) && to.contains(m) {
                out.push(KeyAction::new(m.key(), 1));
            }
        }
        out
    }

    /// Candidate patterns that match this held set, most specific first. For each held kind there are two options:
    /// the exact held sides or "either side". At most 2^4 candidates; one when nothing is held.
    pub fn candidates(self) -> Vec<ModifierPattern> {
        let held_kinds: Vec<ModifierKind> = ModifierKind::ALL.into_iter().filter(|k| self.contains_kind(*k)).collect();
        let n = held_kinds.len();
        let mut subsets: Vec<u32> = (0..(1u32 << n)).collect();
        // fewer "any" kinds first == more exact kinds first
        subsets.sort_by_key(|s| (s.count_ones(), *s));
        subsets
            .into_iter()
            .map(|s| {
                let mut pattern = ModifierPattern { exact: self, any: KindSet::EMPTY };
                for (i, k) in held_kinds.iter().enumerate() {
                    if s & (1 << i) != 0 {
                        pattern.exact = pattern.exact - k.both();
                        pattern.any.insert(*k);
                    }
                }
                pattern
            })
            .collect()
    }

    /// Canonical names of the modifiers in the set.
    pub fn names(self) -> Vec<&'static str> {
        self.iter().map(|m| m.canonical_name()).collect()
    }
}

impl FromIterator<Modifier> for ModifierSet {
    fn from_iter<T: IntoIterator<Item = Modifier>>(iter: T) -> Self {
        let mut s = ModifierSet::EMPTY;
        for m in iter {
            s.insert(m);
        }
        s
    }
}

impl From<Modifier> for ModifierSet {
    fn from(m: Modifier) -> Self {
        ModifierSet::single(m)
    }
}

impl BitOr for ModifierSet {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        ModifierSet(self.0 | rhs.0)
    }
}

impl BitOrAssign for ModifierSet {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for ModifierSet {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        ModifierSet(self.0 & rhs.0)
    }
}

impl BitAndAssign for ModifierSet {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

impl Not for ModifierSet {
    type Output = Self;
    fn not(self) -> Self {
        ModifierSet(!self.0)
    }
}

impl Sub for ModifierSet {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        ModifierSet(self.0 & !rhs.0)
    }
}

impl fmt::Debug for ModifierSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut set = f.debug_set();
        for m in self.iter() {
            set.entry(&format_args!("{}", m.canonical_name()));
        }
        if !self.virtual_only().is_empty() {
            set.entry(&format_args!("virtual:{:#x}", self.virtual_only().0 >> 8));
        }
        set.finish()
    }
}

/// A set of modifier kinds (4 bits).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Default)]
pub struct KindSet(u8);

impl KindSet {
    pub const EMPTY: Self = KindSet(0);

    pub fn insert(&mut self, k: ModifierKind) {
        self.0 |= 1 << k.index();
    }

    pub fn remove(&mut self, k: ModifierKind) {
        self.0 &= !(1 << k.index());
    }

    pub const fn contains(self, k: ModifierKind) -> bool {
        self.0 & (1 << k.index()) != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn iter(self) -> impl Iterator<Item = ModifierKind> {
        ModifierKind::ALL.into_iter().filter(move |k| self.contains(*k))
    }

    pub fn with(mut self, k: ModifierKind) -> Self {
        self.insert(k);
        self
    }
}

impl fmt::Debug for KindSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter().map(|k| k.name())).finish()
    }
}

/// What a mapping source requires, or what a destination emits.
///
/// Invariant: for each kind, at most one of {exact bits of that kind, any bit of that kind} is set
/// (exact wins when combining, see [`ModifierPattern::merge`]).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Default)]
pub struct ModifierPattern {
    /// Concrete sided modifiers (and virtual modifiers).
    pub exact: ModifierSet,
    /// Kinds that may be held on either side (or both).
    pub any: KindSet,
}

impl ModifierPattern {
    pub const EMPTY: Self = ModifierPattern { exact: ModifierSet::EMPTY, any: KindSet::EMPTY };

    pub const fn from_set(exact: ModifierSet) -> Self {
        ModifierPattern { exact, any: KindSet::EMPTY }
    }

    pub fn any_of(kind: ModifierKind) -> Self {
        ModifierPattern { exact: ModifierSet::EMPTY, any: KindSet::EMPTY.with(kind) }
    }

    pub fn is_empty(self) -> bool {
        self.exact.is_empty() && self.any.is_empty()
    }

    /// Kinds this pattern mentions (exact or any).
    pub fn kinds(self) -> KindSet {
        let mut k = self.exact.kinds();
        for kind in self.any.iter() {
            k.insert(kind);
        }
        k
    }

    /// Adds "either side of `kind`" unless the kind is already required exactly.
    pub fn add_any(&mut self, kind: ModifierKind) {
        if !self.exact.contains_kind(kind) {
            self.any.insert(kind);
        }
    }

    /// Adds an exact modifier; replaces "either side" for that kind.
    pub fn add_exact(&mut self, m: Modifier) {
        self.any.remove(m.kind());
        self.exact.insert(m);
    }

    /// Union of two patterns. An exact requirement wins over "either side" for the same kind.
    pub fn merge(self, other: Self) -> Self {
        let mut out = ModifierPattern { exact: self.exact | other.exact, any: KindSet::EMPTY };
        for k in self.any.iter().chain(other.any.iter()) {
            out.add_any(k);
        }
        out
    }

    /// Exact-match semantics: every held kind must be accounted for.
    pub fn matches(self, held: ModifierSet) -> bool {
        for k in ModifierKind::ALL {
            let held_k = held.of_kind(k);
            if self.any.contains(k) {
                if held_k.is_empty() {
                    return false;
                }
            } else if held_k != self.exact.of_kind(k) {
                return false;
            }
        }
        held.virtual_only() == self.exact.virtual_only()
    }

    /// Concrete modifiers to emit. For an "either side" kind, a side already held in `current` is kept, otherwise
    /// the left side is used.
    pub fn resolve(self, current: ModifierSet) -> ModifierSet {
        let mut out = self.exact;
        for k in self.any.iter() {
            let cur = current.of_kind(k);
            if cur.is_empty() {
                out.insert(k.left());
            } else {
                out |= cur;
            }
        }
        out
    }

    /// Key-syntax prefix: sigils for "either side" kinds, `{left_ctrl}` for exact ones.
    pub fn to_prefix_string(self) -> String {
        let mut out = String::new();
        for m in self.exact.iter() {
            out.push('{');
            out.push_str(m.canonical_name());
            out.push('}');
        }
        for k in self.any.iter() {
            out.push(k.sigil());
        }
        out
    }
}

impl From<ModifierSet> for ModifierPattern {
    fn from(s: ModifierSet) -> Self {
        ModifierPattern::from_set(s)
    }
}

impl fmt::Debug for ModifierPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return write!(f, "ModifierPattern()");
        }
        write!(f, "ModifierPattern({})", self.to_prefix_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ModifierKind::*;
    use evdev_rs::enums::EV_KEY::*;

    fn set(ms: &[Modifier]) -> ModifierSet {
        ms.iter().copied().collect()
    }

    #[test]
    fn table_round_trip() {
        for (i, hw) in HARDWARE_MODIFIERS.iter().enumerate() {
            assert_eq!(hw.modifier.bit() as usize, i);
            assert_eq!(Modifier::from_ev_key(hw.key), Some(hw.modifier));
            assert_eq!(hw.modifier.ev_key(), hw.key);
            assert_eq!(hw.xkb_keycode, hw.key as u32 + 8);
            assert_eq!(Modifier::hardware(hw.modifier.kind(), hw.modifier.side()), hw.modifier);
            for name in hw.names {
                assert_eq!(Modifier::from_name(name), Some(hw.modifier), "{name}");
            }
        }
        assert_eq!(Modifier::from_name("LEFT-CTRL"), Some(Modifier::LeftCtrl));
        assert_eq!(Modifier::from_name("AltGr"), Some(Modifier::RightAlt));
        assert_eq!(Modifier::from_key(&KEY_A.into()), None);
        assert_eq!(ModifierKind::from_name("super"), Some(Meta));
        assert_eq!(ModifierKind::from_sigil('^'), Some(Ctrl));
        assert_eq!(ModifierKind::from_sigil('+'), Some(Shift));
        assert_eq!(ModifierKind::from_sigil('!'), Some(Alt));
        assert_eq!(ModifierKind::from_sigil('#'), Some(Meta));
    }

    #[test]
    fn update_ignores_repeat_and_non_modifiers() {
        let mut s = ModifierSet::EMPTY;
        assert!(s.update(&KEY_RIGHTSHIFT.into(), 1));
        assert_eq!(s, set(&[Modifier::RightShift]));
        assert!(!s.update(&KEY_RIGHTSHIFT.into(), 2));
        assert_eq!(s, set(&[Modifier::RightShift]));
        assert!(!s.update(&KEY_A.into(), 1));
        assert!(s.update(&KEY_RIGHTSHIFT.into(), 0));
        assert!(s.is_empty());
    }

    #[test]
    fn diff_releases_before_presses() {
        let from = set(&[Modifier::LeftCtrl, Modifier::RightShift]);
        let to = set(&[Modifier::LeftAlt, Modifier::RightShift, Modifier::RightMeta]);
        let d = ModifierSet::diff(from, to);
        assert_eq!(
            d,
            vec![
                KeyAction::new(KEY_LEFTCTRL.into(), 0),
                KeyAction::new(KEY_LEFTALT.into(), 1),
                KeyAction::new(KEY_RIGHTMETA.into(), 1),
            ]
        );
        assert!(ModifierSet::diff(to, to).is_empty());
    }

    #[test]
    fn matches_table() {
        let any_ctrl = ModifierPattern::any_of(Ctrl);
        let left_ctrl = ModifierPattern::from_set(set(&[Modifier::LeftCtrl]));
        let both_ctrl = ModifierPattern::from_set(set(&[Modifier::LeftCtrl, Modifier::RightCtrl]));

        assert!(any_ctrl.matches(set(&[Modifier::LeftCtrl])));
        assert!(any_ctrl.matches(set(&[Modifier::RightCtrl])));
        assert!(any_ctrl.matches(set(&[Modifier::LeftCtrl, Modifier::RightCtrl])));
        assert!(!any_ctrl.matches(ModifierSet::EMPTY));
        assert!(!any_ctrl.matches(set(&[Modifier::LeftCtrl, Modifier::LeftShift])));

        assert!(left_ctrl.matches(set(&[Modifier::LeftCtrl])));
        assert!(!left_ctrl.matches(set(&[Modifier::RightCtrl])));
        assert!(!left_ctrl.matches(set(&[Modifier::LeftCtrl, Modifier::RightCtrl])));

        assert!(both_ctrl.matches(set(&[Modifier::LeftCtrl, Modifier::RightCtrl])));
        assert!(!both_ctrl.matches(set(&[Modifier::LeftCtrl])));

        assert!(ModifierPattern::EMPTY.matches(ModifierSet::EMPTY));
        assert!(!ModifierPattern::EMPTY.matches(set(&[Modifier::LeftAlt])));

        // mixed: {left_ctrl}+
        let mut mixed = left_ctrl;
        mixed.add_any(Shift);
        assert!(mixed.matches(set(&[Modifier::LeftCtrl, Modifier::RightShift])));
        assert!(!mixed.matches(set(&[Modifier::RightCtrl, Modifier::RightShift])));
    }

    #[test]
    fn candidates_order_and_count() {
        assert_eq!(ModifierSet::EMPTY.candidates(), vec![ModifierPattern::EMPTY]);

        let held = set(&[Modifier::RightCtrl]);
        assert_eq!(held.candidates(), vec![ModifierPattern::from_set(held), ModifierPattern::any_of(Ctrl)]);

        let held = set(&[Modifier::LeftCtrl, Modifier::LeftShift, Modifier::RightAlt, Modifier::LeftMeta]);
        let c = held.candidates();
        assert_eq!(c.len(), 16);
        assert_eq!(c[0], ModifierPattern::from_set(held));
        assert_eq!(c[15].exact, ModifierSet::EMPTY);
        assert_eq!(c[15].any, KindSet::EMPTY.with(Ctrl).with(Shift).with(Alt).with(Meta));
        for p in &c {
            assert!(p.matches(held), "{p:?}");
        }
        // non-increasing number of exact kinds
        for w in c.windows(2) {
            assert!(w[0].exact.kinds().iter().count() >= w[1].exact.kinds().iter().count());
        }
    }

    #[test]
    fn resolve_keeps_held_side() {
        let p = ModifierPattern::any_of(Ctrl);
        assert_eq!(p.resolve(ModifierSet::EMPTY), set(&[Modifier::LeftCtrl]));
        assert_eq!(p.resolve(set(&[Modifier::RightCtrl])), set(&[Modifier::RightCtrl]));
        assert_eq!(p.resolve(set(&[Modifier::RightCtrl, Modifier::LeftShift])), set(&[Modifier::RightCtrl]));
        let exact = ModifierPattern::from_set(set(&[Modifier::RightAlt]));
        assert_eq!(exact.resolve(set(&[Modifier::LeftAlt])), set(&[Modifier::RightAlt]));
    }

    #[test]
    fn merge_exact_wins() {
        let mut a = ModifierPattern::any_of(Shift);
        a = a.merge(ModifierPattern::from_set(set(&[Modifier::LeftShift])));
        assert_eq!(a, ModifierPattern::from_set(set(&[Modifier::LeftShift])));
        assert_eq!(a.to_prefix_string(), "{left_shift}");
        let b = ModifierPattern::any_of(Ctrl).merge(ModifierPattern::any_of(Alt));
        assert_eq!(b.to_prefix_string(), "^!");
    }
}
