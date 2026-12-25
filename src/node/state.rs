//! Per-node state model: input tracking, output tracking ([`Emitter`]), control messages and snapshots.
//!
//! Invariants the nodes rely on:
//! - **No up without a down**: the emitter only emits a key-up for a key it holds downstream.
//! - **No double down**: a second holder of a key doesn't re-emit the down.
//! - After every handled input event, [`Emitter::settle`] has run, so the downstream modifier state equals
//!   "modifiers somebody holds" minus the mask of the active hold mapping.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use evdev_rs::enums::EventCode;

use crate::event::InputEvent;
use crate::key_primitives::{Key, KeyActionWithMods};
use crate::modifier::{Modifier, ModifierSet, VIRTUAL_EVENT_TYPE};
use crate::*;

/// Where an event came from, as seen by one node. Upstream nodes are merged into [`SourceId::UPSTREAM`] for now;
/// per-device ids arrive with the Reader redesign (D13). Keys injected with `node.send()` use [`SourceId::SCRIPT`].
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Ord, PartialOrd, Default)]
pub struct SourceId(pub u32);

impl SourceId {
    pub const UPSTREAM: SourceId = SourceId(0);
    pub const SCRIPT: SourceId = SourceId(1);
    /// ids from here on are device connections (allocated by `crate::device::sources`)
    pub const FIRST_DEVICE: u32 = 16;

    pub fn is_device(self) -> bool {
        self.0 >= Self::FIRST_DEVICE
    }

    pub fn label(self) -> String {
        match self {
            SourceId::UPSTREAM => "upstream".to_string(),
            SourceId::SCRIPT => "script".to_string(),
            SourceId(n) => format!("source {n}"),
        }
    }
}

/// Reply channel of a control message; the sender blocks on it (with a timeout) unless it is the node itself.
pub type Reply = std::sync::mpsc::Sender<()>;

/// Messages on a node's queue. Control messages are processed in order with events, so e.g. `reset()` applies after
/// every event queued before the call.
pub enum NodeMsg {
    Event(InputEvent, SourceId),
    Control(Control, Option<Reply>),
    /// A device connection ended upstream (its key releases were sent before this): release what is still held
    /// for it and forget its per-source state.
    SourceGone(SourceId),
}

#[derive(Debug, Clone)]
pub enum Control {
    /// Release everything held downstream, ignore keys held on the input until pressed again, drop transient state.
    Reset,
    /// Release everything held downstream and ignore keys held on the input until pressed again.
    ReleaseAll,
    /// Hold a key (with modifiers) downstream on behalf of the script.
    Press(Key, crate::modifier::ModifierPattern),
    /// Drop the script's hold of a key.
    Release(Key),
    /// Tap a key (with modifiers) downstream.
    Tap(Key, crate::modifier::ModifierPattern),
    /// Emit a sequence on the output side (`send_after`).
    EmitSeq(Vec<KeyActionWithMods>),
    /// Barrier: replies once everything queued before it has been handled.
    Sync,
    /// A node timer fired (chord timeout, tap release). The id lets the node ignore stale timers.
    Timer(u64),
}

// ---------------------------------------------------------------------------------------------------------------
// input tracking

/// What a key event means for the merged input state.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Edge {
    /// first holder pressed it
    Press,
    /// last holder released it
    Release,
    /// repeat, or another source still holds / already holds it
    Inner,
    /// a release (or repeat) for a key this source never pressed
    Spurious,
}

#[derive(Default, Debug, Clone)]
pub struct InputTracker {
    by_source: HashMap<SourceId, HashSet<Key>>,
    count: HashMap<Key, u16>,
}

impl InputTracker {
    pub fn update(&mut self, src: SourceId, key: Key, value: i32) -> Edge {
        let set = self.by_source.entry(src).or_default();
        match value {
            1 => {
                if !set.insert(key) {
                    return Edge::Inner;
                }
                let c = self.count.entry(key).or_insert(0);
                *c += 1;
                if *c == 1 { Edge::Press } else { Edge::Inner }
            }
            0 => {
                if !set.remove(&key) {
                    return Edge::Spurious;
                }
                let c = self.count.entry(key).or_insert(1);
                *c = c.saturating_sub(1);
                if *c == 0 {
                    self.count.remove(&key);
                    Edge::Release
                } else {
                    Edge::Inner
                }
            }
            _ => {
                if set.contains(&key) {
                    Edge::Inner
                } else {
                    Edge::Spurious
                }
            }
        }
    }

    pub fn is_held(&self, key: &Key) -> bool {
        self.count.contains_key(key)
    }

    pub fn held(&self) -> Vec<Key> {
        let mut v: Vec<Key> = self.count.keys().copied().collect();
        v.sort();
        v
    }

    pub fn held_modifiers(&self) -> ModifierSet {
        self.count.keys().filter_map(Modifier::from_key).collect()
    }

    /// Keys held by `src` (e.g. to release them when the source goes away), in release order: other keys before
    /// modifiers, each group by key code (deterministic).
    pub fn held_by(&self, src: SourceId) -> Vec<Key> {
        let mut keys: Vec<Key> = self.by_source.get(&src).map(|s| s.iter().copied().collect()).unwrap_or_default();
        keys.sort_by_key(|k| (k.is_modifier(), *k));
        keys
    }

    /// Forgets a source; returns the keys it still held.
    pub fn drop_source(&mut self, src: SourceId) -> Vec<Key> {
        let keys: Vec<Key> = self.by_source.remove(&src).map(|s| s.into_iter().collect()).unwrap_or_default();
        for k in &keys {
            if let Some(c) = self.count.get_mut(k) {
                *c = c.saturating_sub(1);
                if *c == 0 {
                    self.count.remove(k);
                }
            }
        }
        keys
    }

    pub fn by_source(&self) -> Vec<(SourceId, Vec<Key>)> {
        let mut v: Vec<(SourceId, Vec<Key>)> = self
            .by_source
            .iter()
            .filter(|(_, s)| !s.is_empty())
            .map(|(src, s)| {
                let mut keys: Vec<Key> = s.iter().copied().collect();
                keys.sort();
                (*src, keys)
            })
            .collect();
        v.sort_by_key(|(s, _)| *s);
        v
    }
}

// ---------------------------------------------------------------------------------------------------------------
// output tracking

/// Who wants a key held downstream.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum HolderId {
    /// an input key's activation (mapping or passthrough)
    Activation(u64),
    /// `node.press()`
    Script,
    /// `{x down}` in an emitted sequence; stays down until `{x up}` or a reset
    Detached,
}

/// All output of a node goes through one emitter. It reference-counts holders per key, tracks what downstream sees
/// as pressed and emits events into an output buffer (`take_output`).
#[derive(Default, Debug)]
pub struct Emitter {
    holders: HashMap<Key, Vec<HolderId>>,
    /// physically down downstream, in press order
    down: Vec<Key>,
    /// modifiers that are logically held but must be physically up (owned by `mask_owner`)
    mask: ModifierSet,
    mask_owner: Option<u64>,
    out: Vec<(EvdevInputEvent, SourceId)>,
    /// source attached to emitted events (the source of the event being handled)
    pub source: SourceId,
}

impl Emitter {
    /// Emitted events with the source they are attributed to.
    pub fn take_output(&mut self) -> Vec<(EvdevInputEvent, SourceId)> {
        std::mem::take(&mut self.out)
    }

    pub fn has_output(&self) -> bool {
        !self.out.is_empty()
    }

    fn emit(&mut self, key: Key, value: i32) {
        self.out.push((key.to_input_ev(value), self.source));
        match value {
            1 => {
                if !self.down.contains(&key) {
                    self.down.push(key);
                }
            }
            0 => self.down.retain(|k| *k != key),
            _ => {}
        }
    }

    pub fn is_down(&self, key: &Key) -> bool {
        self.down.contains(key)
    }

    /// Keys physically held downstream, in press order.
    pub fn down(&self) -> &[Key] {
        &self.down
    }

    /// Keys held by `h`.
    pub fn held_by(&self, h: HolderId) -> Vec<Key> {
        let mut keys: Vec<Key> = self.holders.iter().filter(|(_, hs)| hs.contains(&h)).map(|(k, _)| *k).collect();
        keys.sort();
        keys
    }

    pub fn physical_mods(&self) -> ModifierSet {
        self.down.iter().filter_map(Modifier::from_key).collect()
    }

    /// Modifiers somebody holds.
    pub fn logical_mods(&self) -> ModifierSet {
        self.holders.iter().filter(|(_, h)| !h.is_empty()).filter_map(|(k, _)| Modifier::from_key(k)).collect()
    }

    /// Modifiers held explicitly (`press()` or `{shift down}`); emitted sequences keep them.
    pub fn explicit_mods(&self) -> ModifierSet {
        self.holders
            .iter()
            .filter(|(_, h)| h.iter().any(|h| matches!(h, HolderId::Script | HolderId::Detached)))
            .filter_map(|(k, _)| Modifier::from_key(k))
            .collect()
    }

    pub fn mask(&self) -> ModifierSet {
        self.mask
    }

    pub fn mask_owner(&self) -> Option<u64> {
        self.mask_owner
    }

    /// The latest hold owns the mask (modifiers it lifted for its output).
    pub fn set_mask(&mut self, owner: u64, mask: ModifierSet) {
        self.mask = mask;
        self.mask_owner = if mask.is_empty() { None } else { Some(owner) };
    }

    pub fn clear_mask_of(&mut self, owner: u64) {
        if self.mask_owner == Some(owner) {
            self.mask = ModifierSet::EMPTY;
            self.mask_owner = None;
        }
    }

    pub fn clear_mask(&mut self) {
        self.mask = ModifierSet::EMPTY;
        self.mask_owner = None;
    }

    /// Adds a holder; emits the down if nobody held the key (modifiers: subject to the mask, see `settle`).
    pub fn press(&mut self, h: HolderId, key: Key) {
        let hs = self.holders.entry(key).or_default();
        if !hs.contains(&h) {
            hs.push(h);
        }
        if let Some(m) = Modifier::from_key(&key)
            && self.mask.contains(m)
        {
            return;
        }
        if !self.is_down(&key) {
            self.emit(key, 1);
        }
    }

    /// Removes a holder; emits the up if it was the last one and the key is down.
    pub fn release(&mut self, h: HolderId, key: Key) {
        let empty = match self.holders.get_mut(&key) {
            Some(hs) => {
                hs.retain(|x| *x != h);
                hs.is_empty()
            }
            None => true,
        };
        if empty {
            self.holders.remove(&key);
            if self.is_down(&key) {
                self.emit(key, 0);
            }
        }
    }

    /// Releases every key held by `h`: other keys first (reverse press order), then modifiers.
    pub fn release_holder(&mut self, h: HolderId) {
        let mut keys = self.held_by(h);
        let order = |k: &Key| self.down.iter().position(|d| d == k).unwrap_or(usize::MAX);
        keys.sort_by_key(|k| (Modifier::from_key(k).is_some(), std::cmp::Reverse(order(k))));
        for k in keys {
            self.release(h, k);
        }
    }

    /// Emits a repeat if the key is down.
    pub fn repeat(&mut self, key: Key) {
        if self.is_down(&key) {
            self.emit(key, 2);
        }
    }

    /// Forwards a non-key event (or SYN) unchanged.
    pub fn passthrough_other(&mut self, ev: EvdevInputEvent) {
        self.out.push((ev, self.source));
    }

    /// Makes the physical modifiers equal `target`: releases first, then presses (table order).
    fn set_physical_mods(&mut self, target: ModifierSet) {
        let current = self.physical_mods();
        for action in ModifierSet::diff(current, target) {
            self.emit(action.key, action.value);
        }
    }

    /// Downstream modifiers := modifiers somebody holds − mask.
    pub fn settle(&mut self) {
        let target = self.logical_mods() - self.mask;
        self.set_physical_mods(target);
    }

    /// Emits a sequence (tap mappings, callback returns, `send_after`). For each key event the downstream modifiers
    /// are set to the action's modifiers (an "either side" modifier keeps a side that is already down) plus explicitly
    /// held modifiers; afterwards the modifier state is settled back. `{x down}` takes a [`HolderId::Detached`] hold,
    /// `{x up}` drops it.
    pub fn emit_seq(&mut self, seq: &[KeyActionWithMods]) {
        for action in seq {
            match action.key.event_code {
                EventCode::EV_KEY(_) | EventCode::EV_UNK { event_type: VIRTUAL_EVENT_TYPE, .. } => {
                    let is_mod = Modifier::from_key(&action.key).is_some();
                    if !is_mod {
                        // "either side" prefers a side that is down or held by someone
                        let current = self.physical_mods() | self.logical_mods();
                        let target = action.modifiers.resolve(current) | self.explicit_mods();
                        self.set_physical_mods(target);
                    }
                    match action.value {
                        1 => {
                            if is_mod {
                                self.press(HolderId::Detached, action.key);
                            } else {
                                if self.is_down(&action.key) {
                                    // re-press a key that is already down so the tap registers
                                    self.emit(action.key, 0);
                                }
                                let hs = self.holders.entry(action.key).or_default();
                                if !hs.contains(&HolderId::Detached) {
                                    hs.push(HolderId::Detached);
                                }
                                self.emit(action.key, 1);
                            }
                        }
                        0 => {
                            let held_otherwise = self
                                .holders
                                .get(&action.key)
                                .map(|hs| hs.iter().any(|h| *h != HolderId::Detached))
                                .unwrap_or(false);
                            if is_mod || held_otherwise {
                                self.release(HolderId::Detached, action.key);
                            } else {
                                if let Some(hs) = self.holders.get_mut(&action.key) {
                                    hs.retain(|h| *h != HolderId::Detached);
                                    if hs.is_empty() {
                                        self.holders.remove(&action.key);
                                    }
                                }
                                if self.is_down(&action.key) {
                                    self.emit(action.key, 0);
                                }
                            }
                        }
                        v => {
                            if self.is_down(&action.key) {
                                self.emit(action.key, v);
                            }
                        }
                    }
                }
                _ => self.out.push((action.key.to_input_ev(action.value), self.source)),
            }
        }
        self.settle();
    }

    /// Releases everything held downstream (non-modifiers first, in reverse press order, then modifiers) and drops
    /// all holders and the mask.
    pub fn release_all(&mut self) {
        self.holders.clear();
        self.clear_mask();
        let mut keys: Vec<Key> = self.down.clone();
        keys.reverse();
        keys.sort_by_key(|k| Modifier::from_key(k).is_some());
        for k in keys {
            self.emit(k, 0);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// snapshots

/// One held input key and what it is doing, for introspection.
#[derive(Debug, Clone)]
pub struct ActiveInfo {
    pub key: Key,
    pub source: SourceId,
    /// mapping source that matched, in key syntax (`"^a"`); None for passthrough
    pub trigger: Option<String>,
    /// "passthrough" | "hold" | "consumed" | "callback" | "swallowed"
    pub kind: &'static str,
    pub outputs: Vec<Key>,
    pub since: Instant,
}

#[derive(Debug, Clone, Default)]
pub enum NodeExtra {
    #[default]
    None,
    ModifierMapper {
        trigger_down: bool,
        tap_pending: bool,
    },
    Chord {
        pending: Vec<Key>,
        consumed: Vec<Key>,
    },
    Text {
        buffer: String,
    },
}

/// Immutable snapshot of a node, published by the node task after it handled a message.
#[derive(Debug, Clone, Default)]
pub struct NodeSnapshot {
    pub seq: u64,
    /// held on the input side, merged over sources (including keys swallowed by reset)
    pub pressed: Vec<Key>,
    pub pressed_by_source: Vec<(SourceId, Vec<Key>)>,
    /// modifiers used for matching
    pub modifiers: ModifierSet,
    /// held downstream by this node
    pub output: Vec<Key>,
    pub active: Vec<ActiveInfo>,
    pub extra: NodeExtra,
}

pub type SharedSnapshot = arc_swap::ArcSwap<NodeSnapshot>;

pub fn new_shared_snapshot() -> Arc<SharedSnapshot> {
    Arc::new(arc_swap::ArcSwap::from_pointee(NodeSnapshot::default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modifier::{ModifierKind, ModifierPattern};
    use evdev_rs::enums::EV_KEY::{self};

    fn k(key: EV_KEY) -> Key {
        key.into()
    }

    fn fmt(evs: &[(EvdevInputEvent, SourceId)]) -> String {
        evs.iter()
            .map(|(e, _)| {
                let name = Key { event_code: e.event_code }.canonical_name();
                match e.value {
                    1 => format!("+{name}"),
                    0 => format!("-{name}"),
                    2 => format!("={name}"),
                    v => format!("{name}:{v}"),
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn tracker_two_sources() {
        let mut t = InputTracker::default();
        let a = SourceId(10);
        let b = SourceId(11);
        assert_eq!(t.update(a, k(KEY_LEFTSHIFT), 1), Edge::Press);
        assert_eq!(t.update(b, k(KEY_LEFTSHIFT), 1), Edge::Inner);
        assert_eq!(t.update(a, k(KEY_LEFTSHIFT), 0), Edge::Inner);
        assert!(t.held_modifiers().contains(Modifier::LeftShift));
        assert_eq!(t.update(a, k(KEY_LEFTSHIFT), 0), Edge::Spurious);
        assert_eq!(t.update(b, k(KEY_LEFTSHIFT), 2), Edge::Inner);
        assert_eq!(t.update(b, k(KEY_LEFTSHIFT), 0), Edge::Release);
        assert!(t.held().is_empty());
        assert_eq!(t.update(a, k(KEY_A), 0), Edge::Spurious);
    }

    #[test]
    fn emitter_no_up_without_down_and_refcount() {
        let mut e = Emitter::default();
        e.release(HolderId::Activation(1), k(KEY_A));
        assert!(e.take_output().is_empty());
        e.press(HolderId::Activation(1), k(KEY_A));
        e.press(HolderId::Activation(2), k(KEY_A));
        assert_eq!(fmt(&e.take_output()), "+a");
        e.release(HolderId::Activation(1), k(KEY_A));
        assert!(e.take_output().is_empty());
        e.repeat(k(KEY_A));
        e.release(HolderId::Activation(2), k(KEY_A));
        assert_eq!(fmt(&e.take_output()), "=a -a");
        e.repeat(k(KEY_A));
        assert!(e.take_output().is_empty());
    }

    #[test]
    fn emitter_mask_and_settle() {
        let mut e = Emitter::default();
        e.press(HolderId::Activation(1), k(KEY_LEFTCTRL));
        assert_eq!(fmt(&e.take_output()), "+left_ctrl");
        // ^a -> b: lift ctrl while b is held
        e.set_mask(2, ModifierSet::single(Modifier::LeftCtrl));
        e.settle();
        e.press(HolderId::Activation(2), k(KEY_B));
        assert_eq!(fmt(&e.take_output()), "-left_ctrl +b");
        e.release_holder(HolderId::Activation(2));
        e.clear_mask_of(2);
        e.settle();
        assert_eq!(fmt(&e.take_output()), "-b +left_ctrl");
        // ctrl released while masked: no up emitted for something that isn't down
        e.set_mask(3, ModifierSet::single(Modifier::LeftCtrl));
        e.settle();
        e.take_output();
        e.release(HolderId::Activation(1), k(KEY_LEFTCTRL));
        e.clear_mask_of(3);
        e.settle();
        assert!(e.take_output().is_empty());
    }

    #[test]
    fn emitter_seq() {
        let mut e = Emitter::default();
        e.press(HolderId::Activation(1), k(KEY_RIGHTCTRL));
        e.take_output();
        let shift = ModifierPattern::any_of(ModifierKind::Shift);
        let ctrl = ModifierPattern::any_of(ModifierKind::Ctrl);
        e.emit_seq(&[
            KeyActionWithMods::new(k(KEY_H), 1, shift),
            KeyActionWithMods::new(k(KEY_H), 0, shift),
            KeyActionWithMods::new(k(KEY_C), 1, ctrl),
            KeyActionWithMods::new(k(KEY_C), 0, ctrl),
        ]);
        // ctrl lifted for H, the held right ctrl is reused for ^c, then settled back
        assert_eq!(fmt(&e.take_output()), "-right_ctrl +left_shift +h -h -left_shift +right_ctrl +c -c");
        // explicit {shift down} survives later actions
        e.emit_seq(&[
            KeyActionWithMods::new(k(KEY_LEFTSHIFT), 1, ModifierPattern::EMPTY),
            KeyActionWithMods::new(k(KEY_A), 1, ModifierPattern::EMPTY),
            KeyActionWithMods::new(k(KEY_A), 0, ModifierPattern::EMPTY),
        ]);
        assert_eq!(fmt(&e.take_output()), "+left_shift -right_ctrl +a -a +right_ctrl");
        assert!(e.is_down(&k(KEY_LEFTSHIFT)));
        // {b down} stays down until release_all
        e.emit_seq(&[KeyActionWithMods::new(k(KEY_B), 1, ModifierPattern::EMPTY)]);
        assert_eq!(fmt(&e.take_output()), "-right_ctrl +b +right_ctrl");
        e.release_all();
        assert_eq!(fmt(&e.take_output()), "-b -right_ctrl -left_shift");
        assert!(e.down().is_empty());
    }

    #[test]
    fn emitter_seq_tap_of_held_key_retriggers() {
        let mut e = Emitter::default();
        e.press(HolderId::Activation(1), k(KEY_A));
        e.take_output();
        e.emit_seq(&[
            KeyActionWithMods::new(k(KEY_A), 1, ModifierPattern::EMPTY),
            KeyActionWithMods::new(k(KEY_A), 0, ModifierPattern::EMPTY),
        ]);
        assert_eq!(fmt(&e.take_output()), "-a +a");
        assert!(e.is_down(&k(KEY_A)));
        e.release(HolderId::Activation(1), k(KEY_A));
        assert_eq!(fmt(&e.take_output()), "-a");
    }

    #[test]
    fn release_holder_order() {
        let mut e = Emitter::default();
        let h = HolderId::Activation(1);
        e.press(h, k(KEY_LEFTCTRL));
        e.press(h, k(KEY_A));
        e.press(h, k(KEY_B));
        e.take_output();
        e.release_holder(h);
        assert_eq!(fmt(&e.take_output()), "-b -a -left_ctrl");
    }
}
