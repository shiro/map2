//! Modifier types.
//!
//! - [`Modifier`]: one concrete, pressable (sided) modifier key.
//! - [`ModifierSet`]: a set of concrete modifiers. Used for *state* (what is held on the input or output side).
//! - [`ModifierKind`]: a side-less kind (ctrl/shift/alt/meta). [`KindSet`] is a set of kinds.
//! - [`ModifierPattern`]: what a mapping *requires* (source side) or *emits* (destination side). A kind can be
//!   required on an exact side (`{left_ctrl}a`) or on either side (`^a`).
//!
//! - [`VirtualId`]: a virtual key (`%launch`) or virtual modifier (`&nav`). Both are keys that only exist inside
//!   map2: they travel between nodes like keys, can be matched by any mapper and are dropped by the Writer.
//!
//! Bit layout of [`ModifierSet`]: bits 0..8 are the 8 hardware modifiers (see [`Modifier::bit`]), bit `8 + id` is
//! virtual modifier `id` ([`VirtualId::bit`]).

use std::fmt;
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Sub};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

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
        ModifierSet::hw(0b11 << (self.index() * 2))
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
    /// A virtual modifier (`&nav`): no kind, no side, never written to an output device.
    Virtual(VirtualId),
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

    pub const fn bit(self) -> u16 {
        match self {
            Modifier::LeftCtrl => 0,
            Modifier::RightCtrl => 1,
            Modifier::LeftShift => 2,
            Modifier::RightShift => 3,
            Modifier::LeftAlt => 4,
            Modifier::RightAlt => 5,
            Modifier::LeftMeta => 6,
            Modifier::RightMeta => 7,
            Modifier::Virtual(id) => id.bit(),
        }
    }

    /// Inverse of [`Modifier::bit`].
    const fn from_bit(bit: u16) -> Self {
        if bit < 8 { Modifier::ALL[bit as usize] } else { Modifier::Virtual(VirtualId(bit - 8)) }
    }

    /// The hardware kind; None for virtual modifiers.
    pub const fn kind(self) -> Option<ModifierKind> {
        match self {
            Modifier::LeftCtrl | Modifier::RightCtrl => Some(ModifierKind::Ctrl),
            Modifier::LeftShift | Modifier::RightShift => Some(ModifierKind::Shift),
            Modifier::LeftAlt | Modifier::RightAlt => Some(ModifierKind::Alt),
            Modifier::LeftMeta | Modifier::RightMeta => Some(ModifierKind::Meta),
            Modifier::Virtual(_) => None,
        }
    }

    /// The side; None for virtual modifiers.
    pub const fn side(self) -> Option<Side> {
        match self {
            Modifier::Virtual(_) => None,
            m if m.bit().is_multiple_of(2) => Some(Side::Left),
            _ => Some(Side::Right),
        }
    }

    fn info(self) -> Option<&'static HardwareModifier> {
        match self {
            Modifier::Virtual(_) => None,
            m => Some(&HARDWARE_MODIFIERS[m.bit() as usize]),
        }
    }

    /// The evdev key of a hardware modifier; None for virtual modifiers.
    pub fn ev_key(self) -> Option<EV_KEY> {
        self.info().map(|i| i.key)
    }

    /// The key that presses this modifier (for a virtual modifier: [`VirtualId::key`]).
    pub fn key(self) -> Key {
        match self {
            Modifier::Virtual(id) => id.key(),
            m => HARDWARE_MODIFIERS[m.bit() as usize].key.into(),
        }
    }

    pub fn from_ev_key(key: EV_KEY) -> Option<Self> {
        HARDWARE_MODIFIERS.iter().find(|m| m.key == key).map(|m| m.modifier)
    }

    pub fn from_key(key: &Key) -> Option<Self> {
        match key.event_code {
            EventCode::EV_KEY(key) => Self::from_ev_key(key),
            ref code => VirtualId::from_event_code(code)
                .filter(|id| id.kind() == Some(VirtualKind::Modifier))
                .map(Modifier::Virtual),
        }
    }

    /// Canonical name, e.g. `"left_ctrl"` or `"&nav"`. Round-trips through the parser (`{left_ctrl}`, `{&nav}`).
    pub fn canonical_name(self) -> &'static str {
        match self {
            Modifier::Virtual(id) => id.display_name(),
            m => HARDWARE_MODIFIERS[m.bit() as usize].names[0],
        }
    }

    /// All names (aliases) of a hardware modifier key, canonical first; empty for virtual modifiers.
    pub fn names(self) -> &'static [&'static str] {
        self.info().map(|i| i.names).unwrap_or(&[])
    }

    /// XKB keycode (evdev code + 8); None for virtual modifiers.
    pub fn xkb_keycode(self) -> Option<u32> {
        self.info().map(|i| i.xkb_keycode)
    }

    /// Resolves a sided name like `"left_ctrl"`, `"lctrl"`, `"leftctrl"`, `"altgr"`.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = normalize_name(name);
        HARDWARE_MODIFIERS.iter().find(|m| m.names.iter().any(|n| normalize_name(n) == name)).map(|m| m.modifier)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// virtual keys and modifiers

/// Virtual keys and modifiers share one id range; ids map to [`ModifierSet`] bits `8 + id`, so this is also the
/// size of that range.
pub const MAX_VIRTUAL_NAMES: usize = SET_BITS - 8;
/// Longest accepted virtual name (without the `&`/`%` sigil).
pub const MAX_VIRTUAL_NAME_LEN: usize = 32;
/// Event type of virtual key/modifier events (`EV_UNK`, code = [`VirtualId`]). Outside the kernel's 16-bit type
/// range, so it can't collide with a real event; the Writer drops it.
pub const VIRTUAL_EVENT_TYPE: u32 = 0x1_0000;

/// What a virtual name is: `&nav` is a modifier, `%launch` a key.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum VirtualKind {
    Modifier,
    Key,
}

impl VirtualKind {
    pub const fn sigil(self) -> char {
        match self {
            VirtualKind::Modifier => '&',
            VirtualKind::Key => '%',
        }
    }

    pub const fn from_sigil(c: char) -> Option<Self> {
        match c {
            '&' => Some(VirtualKind::Modifier),
            '%' => Some(VirtualKind::Key),
            _ => None,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            VirtualKind::Modifier => "virtual modifier",
            VirtualKind::Key => "virtual key",
        }
    }

    const fn code(self) -> u8 {
        match self {
            VirtualKind::Modifier => 1,
            VirtualKind::Key => 2,
        }
    }
}

/// A registered virtual key or modifier. Ids are allocated on first use of a name and never freed.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Ord, PartialOrd, Debug)]
pub struct VirtualId(u16);

/// Why a virtual name was rejected. `name` is without the sigil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VirtualNameError {
    /// Not `[a-z][a-z0-9_]*`, at most [`MAX_VIRTUAL_NAME_LEN`] characters.
    Invalid { kind: VirtualKind, name: String },
    /// The name is already used by the other kind.
    Clash { kind: VirtualKind, name: String },
    /// All [`MAX_VIRTUAL_NAMES`] ids are taken.
    Full { kind: VirtualKind, name: String },
}

impl VirtualNameError {
    pub fn message(&self) -> String {
        match self {
            VirtualNameError::Invalid { kind, name } => {
                format!("invalid {} name '{}{name}'", kind.label(), kind.sigil())
            }
            VirtualNameError::Clash { kind, name } => {
                let other = if *kind == VirtualKind::Key { VirtualKind::Modifier } else { VirtualKind::Key };
                format!(
                    "'{}{name}' can't be a {}: '{name}' is already a {} ('{}{name}')",
                    kind.sigil(),
                    kind.label(),
                    other.label(),
                    other.sigil()
                )
            }
            VirtualNameError::Full { kind, name } => format!(
                "can't create '{}{name}': at most {MAX_VIRTUAL_NAMES} virtual keys and modifiers can exist",
                kind.sigil()
            ),
        }
    }

    pub fn hint(&self) -> String {
        match self {
            VirtualNameError::Invalid { kind, .. } => format!(
                "names use lowercase letters, digits and '_', start with a letter and are at most \
                 {MAX_VIRTUAL_NAME_LEN} characters long, e.g. '{{{}nav}}'",
                kind.sigil()
            ),
            VirtualNameError::Clash { .. } => "a name is either a virtual modifier or a virtual key".to_string(),
            VirtualNameError::Full { .. } => "names are never freed; reuse existing names".to_string(),
        }
    }
}

impl fmt::Display for VirtualNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}; {}", self.message(), self.hint())
    }
}

impl std::error::Error for VirtualNameError {}

/// Checks the syntax of a virtual name (without the sigil).
pub fn is_valid_virtual_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some('a'..='z'))
        && chars.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_'))
        && name.len() <= MAX_VIRTUAL_NAME_LEN
}

/// Kind of each id (0 = unused), readable without a lock: [`Modifier::from_key`] runs for every key event.
static VIRTUAL_KINDS: [AtomicU8; MAX_VIRTUAL_NAMES] = [const { AtomicU8::new(0) }; MAX_VIRTUAL_NAMES];
/// Display names (`"&nav"`, `"%launch"`) by id; leaked so they can be handed out as `&'static str`.
static VIRTUAL_NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

fn virtual_names() -> std::sync::MutexGuard<'static, Vec<&'static str>> {
    VIRTUAL_NAMES.lock().unwrap_or_else(|e| e.into_inner())
}

impl VirtualId {
    /// The id of `name` (without sigil) as `kind`, registering it on first use.
    pub fn register(kind: VirtualKind, name: &str) -> Result<Self, VirtualNameError> {
        let err = |make: fn(VirtualKind, String) -> VirtualNameError| Err(make(kind, name.to_string()));
        if !is_valid_virtual_name(name) {
            return err(|kind, name| VirtualNameError::Invalid { kind, name });
        }
        let mut names = virtual_names();
        if let Some(id) = Self::find(&names, name) {
            return if id.kind() == Some(kind) {
                Ok(id)
            } else {
                err(|kind, name| VirtualNameError::Clash { kind, name })
            };
        }
        if names.len() >= MAX_VIRTUAL_NAMES {
            return err(|kind, name| VirtualNameError::Full { kind, name });
        }
        let id = VirtualId(names.len() as u16);
        names.push(Box::leak(format!("{}{name}", kind.sigil()).into_boxed_str()));
        VIRTUAL_KINDS[id.0 as usize].store(kind.code(), Ordering::Release);
        Ok(id)
    }

    /// The id of an already registered name; `Ok(None)` if it was never used, an error for invalid names or a name
    /// of the other kind.
    pub fn lookup(kind: VirtualKind, name: &str) -> Result<Option<Self>, VirtualNameError> {
        if !is_valid_virtual_name(name) {
            return Err(VirtualNameError::Invalid { kind, name: name.to_string() });
        }
        match Self::find(&virtual_names(), name) {
            Some(id) if id.kind() != Some(kind) => Err(VirtualNameError::Clash { kind, name: name.to_string() }),
            found => Ok(found),
        }
    }

    fn find(names: &[&'static str], name: &str) -> Option<Self> {
        names.iter().position(|n| &n[1..] == name).map(|i| VirtualId(i as u16))
    }

    pub fn kind(self) -> Option<VirtualKind> {
        match VIRTUAL_KINDS.get(self.0 as usize)?.load(Ordering::Acquire) {
            1 => Some(VirtualKind::Modifier),
            2 => Some(VirtualKind::Key),
            _ => None,
        }
    }

    /// Bit in [`ModifierSet`].
    pub const fn bit(self) -> u16 {
        8 + self.0
    }

    /// `"&nav"` / `"%launch"`: the name in state sets, callbacks and key syntax (`{&nav}`).
    pub fn display_name(self) -> &'static str {
        virtual_names().get(self.0 as usize).copied().unwrap_or("%?")
    }

    /// The key that represents this name in events, input tracking and the emitter.
    pub const fn key(self) -> Key {
        Key { event_code: EventCode::EV_UNK { event_type: VIRTUAL_EVENT_TYPE, event_code: self.0 as u32 } }
    }

    /// The registered virtual key or modifier of an event code.
    pub fn from_event_code(code: &EventCode) -> Option<Self> {
        match *code {
            EventCode::EV_UNK { event_type: VIRTUAL_EVENT_TYPE, event_code }
                if event_code < MAX_VIRTUAL_NAMES as u32 =>
            {
                let id = VirtualId(event_code as u16);
                id.kind().map(|_| id)
            }
            _ => None,
        }
    }
}

/// True for events of the virtual event type (also unregistered ids).
pub fn is_virtual_event(code: &EventCode) -> bool {
    matches!(code, EventCode::EV_UNK { event_type: VIRTUAL_EVENT_TYPE, .. })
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

const WORDS: usize = 8;
const SET_BITS: usize = WORDS * 64;
const HW_MASK: u64 = 0xff;

/// A set of concrete modifiers (state): the 8 hardware modifiers and virtual modifiers. `Copy`, 64 bytes.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Default, Ord, PartialOrd)]
pub struct ModifierSet([u64; WORDS]);

impl ModifierSet {
    pub const EMPTY: Self = ModifierSet([0; WORDS]);

    fn map2(self, other: Self, f: fn(u64, u64) -> u64) -> Self {
        let mut out = [0; WORDS];
        let mut i = 0;
        while i < WORDS {
            out[i] = f(self.0[i], other.0[i]);
            i += 1;
        }
        ModifierSet(out)
    }

    const fn hw(bits: u64) -> Self {
        let mut out = [0; WORDS];
        out[0] = bits;
        ModifierSet(out)
    }

    /// The hardware modifiers as a bit field (index = [`Modifier::bit`]).
    pub const fn hardware_bits(self) -> u8 {
        self.0[0] as u8
    }

    pub const fn single(m: Modifier) -> Self {
        let mut s = Self::EMPTY;
        s.0[m.bit() as usize / 64] = 1 << (m.bit() % 64);
        s
    }

    pub fn insert(&mut self, m: Modifier) {
        self.0[m.bit() as usize / 64] |= 1 << (m.bit() % 64);
    }

    pub fn remove(&mut self, m: Modifier) {
        self.0[m.bit() as usize / 64] &= !(1 << (m.bit() % 64));
    }

    pub fn set(&mut self, m: Modifier, value: bool) {
        if value { self.insert(m) } else { self.remove(m) }
    }

    pub fn with(mut self, m: Modifier) -> Self {
        self.insert(m);
        self
    }

    pub const fn contains(self, m: Modifier) -> bool {
        self.0[m.bit() as usize / 64] & (1 << (m.bit() % 64)) != 0
    }

    pub fn is_empty(self) -> bool {
        self == Self::EMPTY
    }

    pub fn len(self) -> u32 {
        self.0.iter().map(|w| w.count_ones()).sum()
    }

    /// `other` is a subset of this set.
    pub fn contains_all(self, other: Self) -> bool {
        (other - self).is_empty()
    }

    /// Either side of `kind` is in the set.
    pub const fn contains_kind(self, kind: ModifierKind) -> bool {
        self.0[0] & kind.both().0[0] != 0
    }

    /// The bits of `kind` in this set (0, 1 or 2 modifiers).
    pub const fn of_kind(self, kind: ModifierKind) -> ModifierSet {
        Self::hw(self.0[0] & kind.both().0[0])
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
        Self::hw(self.0[0] & HW_MASK)
    }

    pub const fn virtual_only(self) -> Self {
        let mut s = self;
        s.0[0] &= !HW_MASK;
        s
    }

    /// Hardware modifiers in table order, then virtual modifiers by id.
    pub fn iter(self) -> impl Iterator<Item = Modifier> {
        self.0.into_iter().enumerate().flat_map(|(i, mut word)| {
            std::iter::from_fn(move || {
                (word != 0).then(|| {
                    let bit = word.trailing_zeros();
                    word &= word - 1;
                    Modifier::from_bit(i as u16 * 64 + bit as u16)
                })
            })
        })
    }

    /// Keeps the hardware modifiers and the virtual modifiers in `known` (those a node's mappings mention): virtual
    /// modifiers a node doesn't know about don't affect its matching.
    pub fn masked_virtual(self, known: ModifierSet) -> Self {
        self.hardware() | (self & known)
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

    /// Key events that turn `from` into `to`: releases first, then presses, each in [`ModifierSet::iter`] order.
    /// No SYN.
    pub fn diff(from: Self, to: Self) -> Vec<KeyAction> {
        let releases = (from - to).iter().map(|m| KeyAction::new(m.key(), 0));
        let presses = (to - from).iter().map(|m| KeyAction::new(m.key(), 1));
        releases.chain(presses).collect()
    }

    /// Candidate patterns that match this held set, most specific first. For each held kind there are two options:
    /// the exact held sides or "either side". At most 2^4 candidates; one when nothing is held.
    /// Doesn't allocate (it runs on every key press).
    pub fn candidates(self) -> impl Iterator<Item = ModifierPattern> {
        let mut held_kinds = [ModifierKind::Ctrl; 4];
        let mut n = 0;
        for k in ModifierKind::ALL {
            if self.contains_kind(k) {
                held_kinds[n] = k;
                n += 1;
            }
        }
        let count = 1usize << n;
        let mut subsets = [0u8; 16];
        for (i, s) in subsets.iter_mut().enumerate() {
            *s = i as u8;
        }
        // fewer "any" kinds first == more exact kinds first
        subsets[..count].sort_by_key(|s| (s.count_ones(), *s));
        (0..count).map(move |i| {
            let s = subsets[i];
            let mut pattern = ModifierPattern::from_set(self);
            for (i, k) in held_kinds[..n].iter().enumerate() {
                if s & (1 << i) != 0 {
                    pattern.exact = pattern.exact - k.both();
                    pattern.any.insert(*k);
                }
            }
            pattern
        })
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
        self.map2(rhs, |a, b| a | b)
    }
}

impl BitOrAssign for ModifierSet {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = *self | rhs;
    }
}

impl BitAnd for ModifierSet {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        self.map2(rhs, |a, b| a & b)
    }
}

impl BitAndAssign for ModifierSet {
    fn bitand_assign(&mut self, rhs: Self) {
        *self = *self & rhs;
    }
}

impl Sub for ModifierSet {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        self.map2(rhs, |a, b| a & !b)
    }
}

impl fmt::Debug for ModifierSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut set = f.debug_set();
        for m in self.iter() {
            set.entry(&format_args!("{}", m.canonical_name()));
        }
        set.finish()
    }
}

/// A set of modifier kinds (4 bits).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Default, Ord, PartialOrd)]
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
    /// `*` (mapping sources only): also matches while other modifiers are held.
    pub wildcard: bool,
}

impl ModifierPattern {
    pub const EMPTY: Self = ModifierPattern { exact: ModifierSet::EMPTY, any: KindSet::EMPTY, wildcard: false };

    pub const fn from_set(exact: ModifierSet) -> Self {
        ModifierPattern { exact, any: KindSet::EMPTY, wildcard: false }
    }

    pub fn any_of(kind: ModifierKind) -> Self {
        ModifierPattern { any: KindSet::EMPTY.with(kind), ..Self::EMPTY }
    }

    /// No modifiers required and no `*`.
    pub fn is_empty(self) -> bool {
        self.exact.is_empty() && self.any.is_empty() && !self.wildcard
    }

    /// How many modifiers (exact or either side) the pattern requires: among matching `*` patterns the most
    /// specific one wins.
    pub fn specificity(self) -> u32 {
        self.exact.len() + self.any.iter().count() as u32
    }

    /// The modifiers of `held` this pattern accounts for: what a matching mapping consumes. Everything for an exact
    /// match; for a `*` match only the required ones, the extra modifiers stay with the output.
    pub fn consumed(self, held: ModifierSet) -> ModifierSet {
        let mut required = self.exact;
        for k in self.any.iter() {
            required |= k.both();
        }
        held & required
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
        if let Some(kind) = m.kind() {
            self.any.remove(kind);
        }
        self.exact.insert(m);
    }

    /// Union of two patterns. An exact requirement wins over "either side" for the same kind.
    pub fn merge(self, other: Self) -> Self {
        let mut out = ModifierPattern {
            exact: self.exact | other.exact,
            any: KindSet::EMPTY,
            wildcard: self.wildcard || other.wildcard,
        };
        for k in self.any.iter().chain(other.any.iter()) {
            out.add_any(k);
        }
        out
    }

    /// Exact-match semantics: every held kind must be accounted for, and the held virtual modifiers must equal the
    /// required ones. Callers first drop virtual modifiers the node doesn't know ([`ModifierSet::masked_virtual`]).
    /// A `*` pattern only needs its required modifiers to be held.
    pub fn matches(self, held: ModifierSet) -> bool {
        if self.wildcard {
            return self.required_satisfied_by(held);
        }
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

    /// Whether `held` contains every modifier the pattern requires (exact ones, and one side of each "either side"
    /// kind), ignoring extra modifiers. Real and virtual modifiers count the same. For a `*` pattern this is the
    /// whole match; once it turns false a held `*` mapping breaks out.
    pub fn required_satisfied_by(self, held: ModifierSet) -> bool {
        held.contains_all(self.exact) && self.any.iter().all(|k| held.contains_kind(k))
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

    /// Key-syntax prefix: `*`, then `{left_ctrl}`/`{&nav}` for exact modifiers, sigils for "either side" kinds.
    pub fn to_prefix_string(self) -> String {
        let mut out = if self.wildcard { "*".to_string() } else { String::new() };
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
            assert_eq!(hw.modifier.ev_key(), Some(hw.key));
            assert_eq!(hw.xkb_keycode, hw.key as u32 + 8);
            assert_eq!(Modifier::hardware(hw.modifier.kind().unwrap(), hw.modifier.side().unwrap()), hw.modifier);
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
        assert_eq!(ModifierSet::EMPTY.candidates().collect::<Vec<_>>(), vec![ModifierPattern::EMPTY]);

        let held = set(&[Modifier::RightCtrl]);
        assert_eq!(
            held.candidates().collect::<Vec<_>>(),
            vec![ModifierPattern::from_set(held), ModifierPattern::any_of(Ctrl)]
        );

        let held = set(&[Modifier::LeftCtrl, Modifier::LeftShift, Modifier::RightAlt, Modifier::LeftMeta]);
        let c: Vec<_> = held.candidates().collect();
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

    fn virt(name: &str) -> Modifier {
        Modifier::Virtual(VirtualId::register(VirtualKind::Modifier, name).unwrap())
    }

    #[test]
    fn virtual_registry() {
        use VirtualKind::{Key as VKey, Modifier as VMod};
        let nav = VirtualId::register(VMod, "mod_reg_nav").unwrap();
        assert_eq!(VirtualId::register(VMod, "mod_reg_nav"), Ok(nav));
        assert_eq!(VirtualId::lookup(VMod, "mod_reg_nav"), Ok(Some(nav)));
        assert_eq!(VirtualId::lookup(VMod, "mod_reg_never"), Ok(None));
        assert_eq!(nav.kind(), Some(VMod));
        assert_eq!(nav.display_name(), "&mod_reg_nav");
        let launch = VirtualId::register(VKey, "mod_reg_launch").unwrap();
        assert_eq!(launch.display_name(), "%mod_reg_launch");
        // one name, one kind
        let clash = VirtualId::register(VKey, "mod_reg_nav").unwrap_err();
        assert_eq!(clash, VirtualNameError::Clash { kind: VKey, name: "mod_reg_nav".into() });
        assert_eq!(
            clash.message(),
            "'%mod_reg_nav' can't be a virtual key: 'mod_reg_nav' is already a virtual modifier ('&mod_reg_nav')"
        );
        assert!(VirtualId::lookup(VMod, "mod_reg_launch").is_err());
        let long = "a".repeat(MAX_VIRTUAL_NAME_LEN + 1);
        for bad in ["", "Nav", "1nav", "_nav", "na-v", "na v", "nav!", "é", &long] {
            assert_eq!(
                VirtualId::register(VKey, bad),
                Err(VirtualNameError::Invalid { kind: VKey, name: bad.to_string() }),
                "{bad}"
            );
        }
        assert!(VirtualId::register(VKey, &"a".repeat(MAX_VIRTUAL_NAME_LEN)).is_ok());
        assert!(VirtualId::register(VKey, "l2_x9").is_ok());
        // only registered ids of the virtual type are virtual keys
        assert_eq!(VirtualId::from_event_code(&nav.key().event_code), Some(nav));
        let unused = EventCode::EV_UNK { event_type: VIRTUAL_EVENT_TYPE, event_code: MAX_VIRTUAL_NAMES as u32 - 1 };
        assert_eq!(VirtualId::from_event_code(&unused), None);
        assert!(is_virtual_event(&unused));
        let huge = EventCode::EV_UNK { event_type: VIRTUAL_EVENT_TYPE, event_code: 1 << 20 };
        assert_eq!(VirtualId::from_event_code(&huge), None);
    }

    #[test]
    fn virtual_modifier_basics() {
        let nav = virt("mod_test_nav");
        assert_eq!(nav.kind(), None);
        assert_eq!(nav.side(), None);
        assert!(matches!(nav, Modifier::Virtual(_)));
        assert_eq!(nav.canonical_name(), "&mod_test_nav");
        assert_eq!(nav.ev_key(), None);
        assert_eq!(nav.xkb_keycode(), None);
        assert_eq!(Modifier::from_key(&nav.key()), Some(nav));
        assert!(nav.key().is_modifier() && nav.key().is_virtual());
        assert_eq!(nav.key().canonical_name(), "&mod_test_nav");
        // a virtual key is a key, not a modifier
        let launch = VirtualId::register(VirtualKind::Key, "mod_test_launch").unwrap().key();
        assert_eq!(Modifier::from_key(&launch), None);
        assert!(launch.is_virtual() && !launch.is_modifier());
        assert_eq!(launch.canonical_name(), "%mod_test_launch");
    }

    #[test]
    fn sets_with_virtual_bits() {
        let nav = virt("mod_test_set_a");
        let sym = virt("mod_test_set_b");
        let s = set(&[sym, Modifier::RightShift, nav]);
        assert_eq!(s.iter().collect::<Vec<_>>(), vec![Modifier::RightShift, nav, sym]);
        assert_eq!(s.len(), 3);
        assert_eq!(s.hardware(), set(&[Modifier::RightShift]));
        assert_eq!(s.virtual_only(), set(&[nav, sym]));
        assert_eq!(s.names(), vec!["right_shift", "&mod_test_set_a", "&mod_test_set_b"]);
        assert_eq!(s.masked_virtual(set(&[sym])), set(&[Modifier::RightShift, sym]));
        assert_eq!(format!("{s:?}"), "{right_shift, &mod_test_set_a, &mod_test_set_b}");
        assert!(s.contains_all(set(&[nav])) && !set(&[nav]).contains_all(s));
        // the highest bit works like any other
        let last = Modifier::Virtual(VirtualId(MAX_VIRTUAL_NAMES as u16 - 1));
        let hi = set(&[last, Modifier::LeftCtrl]);
        assert!(hi.contains(last) && hi.len() == 2);
        assert_eq!(hi.iter().collect::<Vec<_>>(), vec![Modifier::LeftCtrl, last]);
        assert_eq!((hi - set(&[last])), set(&[Modifier::LeftCtrl]));
        let mut u = ModifierSet::EMPTY;
        assert!(u.update(&nav.key(), 1));
        assert!(!u.update(&nav.key(), 2));
        assert_eq!(u, set(&[nav]));
        assert!(u.update(&nav.key(), 0));
        assert!(u.is_empty());
        // diff: releases first (hardware then virtual), then presses
        let d = ModifierSet::diff(set(&[nav, Modifier::LeftCtrl]), set(&[sym, Modifier::LeftShift]));
        assert_eq!(
            d,
            vec![
                KeyAction::new(KEY_LEFTCTRL.into(), 0),
                KeyAction::new(nav.key(), 0),
                KeyAction::new(KEY_LEFTSHIFT.into(), 1),
                KeyAction::new(sym.key(), 1),
            ]
        );
    }

    #[test]
    fn patterns_with_virtual_bits() {
        let nav = virt("mod_test_pat_a");
        let sym = virt("mod_test_pat_b");
        let mut p = ModifierPattern::EMPTY;
        p.add_exact(nav);
        assert!(p.matches(set(&[nav])));
        assert!(!p.matches(ModifierSet::EMPTY));
        assert!(!p.matches(set(&[nav, sym])), "exact: an extra virtual modifier doesn't match");
        assert!(!ModifierPattern::EMPTY.matches(set(&[nav])));
        // with either-side ctrl
        p.add_any(Ctrl);
        assert!(p.matches(set(&[nav, Modifier::RightCtrl])));
        assert!(!p.matches(set(&[Modifier::RightCtrl])));
        assert_eq!(p.to_prefix_string(), "{&mod_test_pat_a}^");
        assert_eq!(p.resolve(set(&[Modifier::RightCtrl])), set(&[nav, Modifier::RightCtrl]));
        // candidates keep virtual bits exact and don't multiply
        let held = set(&[nav, Modifier::LeftCtrl]);
        let c: Vec<_> = held.candidates().collect();
        assert_eq!(c.len(), 2);
        assert!(c.iter().all(|p| p.exact.contains(nav) && p.matches(held)));
        assert!(c.contains(&p));
    }

    #[test]
    fn wildcard_patterns() {
        let nav = virt("mod_test_wild");
        let star = |p: ModifierPattern| ModifierPattern { wildcard: true, ..p };
        let any = star(ModifierPattern::EMPTY);
        assert!(!any.is_empty());
        assert!(any.matches(ModifierSet::EMPTY));
        assert!(any.matches(set(&[nav, Modifier::LeftShift])));
        assert_eq!(any.consumed(set(&[nav, Modifier::LeftShift])), ModifierSet::EMPTY);
        let star_nav = star(ModifierPattern::from_set(set(&[nav])));
        assert!(star_nav.matches(set(&[nav])));
        assert!(star_nav.matches(set(&[nav, Modifier::RightShift])));
        assert!(!star_nav.matches(set(&[Modifier::RightShift])));
        assert_eq!(star_nav.consumed(set(&[nav, Modifier::RightShift])), set(&[nav]));
        assert_eq!(star_nav.to_prefix_string(), "*{&mod_test_wild}");
        let star_ctrl = star(ModifierPattern::any_of(Ctrl));
        assert!(star_ctrl.matches(set(&[Modifier::RightCtrl, Modifier::LeftAlt])));
        assert!(!star_ctrl.matches(set(&[Modifier::LeftAlt])));
        assert_eq!(star_ctrl.consumed(set(&[Modifier::RightCtrl, Modifier::LeftAlt])), set(&[Modifier::RightCtrl]));
        assert_eq!(star_ctrl.specificity(), 1);
        assert_eq!(any.specificity(), 0);
        // for an exact match, everything held is consumed
        let exact = ModifierPattern::any_of(Ctrl);
        assert_eq!(exact.consumed(set(&[Modifier::LeftCtrl])), set(&[Modifier::LeftCtrl]));
        assert!(star(ModifierPattern::EMPTY).merge(exact).wildcard);
    }

    #[test]
    fn required_modifiers_satisfied_by_held() {
        let nav = virt("mod_test_req");
        let ls = Modifier::LeftShift;
        // exact (real and virtual) requirements: extras are fine, a missing one is not
        let p = ModifierPattern::from_set(set(&[nav, Modifier::LeftCtrl]));
        assert!(p.required_satisfied_by(set(&[nav, Modifier::LeftCtrl, ls])));
        assert!(!p.required_satisfied_by(set(&[Modifier::LeftCtrl, ls])));
        assert!(!p.required_satisfied_by(set(&[nav, Modifier::RightCtrl])));
        // "either side" needs one side of the kind
        let ctrl = ModifierPattern::any_of(Ctrl);
        assert!(ctrl.required_satisfied_by(set(&[Modifier::RightCtrl])));
        assert!(ctrl.required_satisfied_by(set(&[Modifier::LeftCtrl, Modifier::RightCtrl])));
        assert!(!ctrl.required_satisfied_by(set(&[ls])));
        // nothing required: always satisfied
        assert!(ModifierPattern::EMPTY.required_satisfied_by(ModifierSet::EMPTY));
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
