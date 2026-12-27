//! Per-node state model: input tracking, output tracking ([`Emitter`]), control messages and snapshots.
//!
//! Invariants the nodes rely on:
//! - **No up without a down**: the emitter only emits a key-up for a key it holds downstream.
//! - **No double down**: a second holder of a key doesn't re-emit the down.
//! - **Release follows the press's source**: every repeat and release a node emits for a key carries the same
//!   [`SourceId`] as the press it continues or ends ([`Emitter`] records the tag per held key). Downstream key nodes
//!   track keys per source and drop a release from a source that never pressed the key, so a mismatch would leave
//!   the key stuck there.
//! - After every handled input event, [`Emitter::settle`] has run, so the downstream modifier state equals
//!   "modifiers somebody holds" minus the mask of the active hold mapping.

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
    /// `key`, which this node's upstream node emitted tagged `from`, is now held for `to` (the source behind `from` went
    /// away, another one still holds the key). Not a press: moves the key's hold from `from` to `to` without running
    /// any mapping. Sent right before the `SourceGone(from)`.
    Handover(Key, SourceId, SourceId),
    /// The link that `key` arrived over from this source is gone: release it, as if the source ended.
    Unlinked(Key, SourceId),
    /// A device connection is about to end: the releases that follow are synthetic (an unplug, not the user).
    SourceClosing(SourceId),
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
    /// ModifierMapper: act as if another key was pressed while the trigger is held (cancels the click, engages
    /// `hold`). Other nodes ignore it.
    Interrupt,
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
    by_source: crate::fast_hash::FastMap<SourceId, crate::fast_hash::FastSet<Key>>,
    count: crate::fast_hash::FastMap<Key, u16>,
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

    /// Moves `key` from `from` to `to` without a release or a press (the merged state doesn't change). Returns
    /// whether it moved: if `to` holds the key as well (another upstream node pressed it), `from`'s hold stays and
    /// ends with its source.
    pub fn handover(&mut self, key: Key, from: SourceId, to: SourceId) -> bool {
        let holds = |src| self.by_source.get(&src).is_some_and(|s| s.contains(&key));
        if !holds(from) || holds(to) {
            return false;
        }
        self.by_source.entry(from).or_default().remove(&key);
        self.by_source.entry(to).or_default().insert(key);
        true
    }

    pub fn is_held(&self, key: &Key) -> bool {
        self.count.contains_key(key)
    }

    pub fn held(&self) -> Vec<Key> {
        let mut v: Vec<Key> = self.count.keys().copied().collect();
        v.sort();
        v
    }

    /// A source that holds `key` (the lowest id, for determinism), if any.
    pub fn source_holding(&self, key: &Key) -> Option<SourceId> {
        self.by_source.iter().filter(|(_, s)| s.contains(key)).map(|(src, _)| *src).min()
    }

    /// The source a key node attributes a key to after the source it was attributed to went away: another source
    /// still holding it on the input, else [`SourceId::SCRIPT`].
    pub fn successor(&self, key: &Key) -> SourceId {
        self.source_holding(key).unwrap_or(SourceId::SCRIPT)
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

    /// Every held (source, key), unordered: one allocation, for [`NodeSnapshot::pressed`].
    pub fn pairs(&self) -> Vec<(SourceId, Key)> {
        let mut v = Vec::with_capacity(self.count.len());
        for (src, keys) in &self.by_source {
            v.extend(keys.iter().map(|k| (*src, *k)));
        }
        v
    }
}

/// True for events that only pass through a node without touching its state (SYN_REPORT, MSC_SCAN, ...): every
/// node forwards events other than keys (real or virtual) unchanged. Mapper's relative/absolute handlers are the
/// exception, see `MapperCore::changes_state`.
pub fn is_passthrough_event(msg: &NodeMsg) -> bool {
    matches!(msg, NodeMsg::Event(InputEvent::Raw(ev), _) if Key::from_key_event(&ev.event_code).is_none())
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
    /// a ModifierMapper's `hold=` key while its trigger acts as that key
    DualRole,
}

/// All output of a node goes through one emitter. It reference-counts holders per key, tracks what downstream sees
/// as pressed and emits events into an output buffer (drained through `output_mut`).
///
/// Source tags: every key event goes out through [`Emitter::emit`], which tags a press with the source of the key's
/// first holder (the source that was being handled when that holder was added; [`SourceId::SCRIPT`] for
/// `press()`), remembers that tag while the key is down, and tags the key's repeats and its release with it, no
/// matter which source is being handled when they happen. A key held by several holders from different sources
/// keeps the tag of the press until it is released. [`Emitter::source_gone`] hands a key over to a remaining
/// holder's source when the source its press was tagged with goes away.
#[derive(Default, Debug)]
pub struct Emitter {
    /// holders of each key, in the order they were added, with the source they were added for
    holders: crate::fast_hash::FastMap<Key, Vec<(HolderId, SourceId)>>,
    /// physically down downstream, in press order, with the source tag of the press
    down: Vec<(Key, SourceId)>,
    /// modifiers that are logically held but must be physically up (owned by `mask_owner`)
    mask: ModifierSet,
    mask_owner: Option<u64>,
    out: Vec<(EvdevInputEvent, SourceId)>,
    /// keys handed over by `source_gone` (key, old tag, new tag), see [`Emitter::take_handovers`]
    handovers: Vec<(Key, SourceId, SourceId)>,
    /// the source being handled: new holders are attributed to it and non-key events are tagged with it. Set it to
    /// the input event's source before handling it, and to [`SourceId::SCRIPT`] for control messages.
    pub source: SourceId,
    /// hop count of the message being handled (set by the node shell, see [`crate::hops`]): output flushed while
    /// handling it carries `hop + 1`, timers started for it and callbacks called for it inherit it
    pub hop: crate::hops::Hop,
    /// set by the node shell while a message is handled with tracing on (`map2.trace()`): collects the output
    /// taken (including output flushed before a callback) and notes on what the node did
    pub trace: Option<Box<crate::trace::NodeTrace>>,
}

/// Bookkeeping for `press()` / `release()`: which modifiers a script press added for which key, so that
/// `release(key)` also drops them. Shared by every key node so they all behave the same.
#[derive(Default, Debug)]
pub struct ScriptHolds {
    mods: crate::fast_hash::FastMap<Key, ModifierSet>,
}

impl ScriptHolds {
    /// Holds `key` (and the modifiers of `mods`) for the script. Pressing a key again merges the modifiers, so a
    /// later release drops all of them.
    pub fn press(&mut self, emitter: &mut Emitter, key: Key, mods: crate::modifier::ModifierPattern) {
        let mods = mods.resolve(emitter.physical_mods() | emitter.logical_mods());
        for m in mods.iter() {
            emitter.press(HolderId::Script, m.key());
        }
        emitter.press(HolderId::Script, key);
        let entry = self.mods.entry(key).or_default();
        *entry |= mods;
    }

    /// Drops the script's hold on `key` and on the modifiers its press added (unless another script hold needs them).
    pub fn release(&mut self, emitter: &mut Emitter, key: Key) {
        emitter.release(HolderId::Script, key);
        if let Some(mods) = self.mods.remove(&key) {
            for m in mods.iter() {
                let still_needed = self.mods.values().any(|o| o.contains(m)) || self.mods.contains_key(&m.key());
                if !still_needed {
                    emitter.release(HolderId::Script, m.key());
                }
            }
        }
    }

    pub fn clear(&mut self) {
        self.mods.clear();
    }

    /// Handles the output-side controls shared by all key nodes (`Press`, `Release`, `Tap`, `EmitSeq`).
    pub fn control(&mut self, emitter: &mut Emitter, c: &Control) {
        match c {
            Control::Press(key, mods) => self.press(emitter, *key, *mods),
            Control::Release(key) => self.release(emitter, *key),
            Control::Tap(key, mods) => {
                emitter.emit_seq(&[KeyActionWithMods::new(*key, 1, *mods), KeyActionWithMods::new(*key, 0, *mods)])
            }
            Control::EmitSeq(seq) => emitter.emit_seq(seq),
            _ => {}
        }
    }
}

impl Emitter {
    /// Emitted events with the source they are attributed to (tests; nodes drain [`Emitter::output_mut`]).
    #[cfg(test)]
    pub fn take_output(&mut self) -> Vec<(EvdevInputEvent, SourceId)> {
        if let Some(t) = self.trace.as_mut() {
            t.out.extend(self.out.iter().map(|(e, _)| e.clone()));
        }
        std::mem::take(&mut self.out)
    }

    /// Handovers made by [`Emitter::source_gone`] since the last call. Send them to the next nodes (as
    /// `NodeMsg::Handover`) after the output and before `SourceGone`.
    pub fn take_handovers(&mut self) -> Vec<(Key, SourceId, SourceId)> {
        std::mem::take(&mut self.handovers)
    }

    /// Adds a trace note (formatted only while tracing).
    #[inline]
    pub fn note(&mut self, f: impl FnOnce() -> String) {
        if let Some(t) = self.trace.as_mut() {
            t.notes.push(f());
        }
    }

    /// The output buffer itself, for [`NodeShared::flush`](super::shell::NodeShared::flush) to drain (keeping its
    /// allocation for the next message). While tracing, the events are recorded in the trace here, so drain what
    /// this returns.
    pub fn output_mut(&mut self) -> &mut Vec<(EvdevInputEvent, SourceId)> {
        if let Some(t) = self.trace.as_mut() {
            t.out.extend(self.out.iter().map(|(e, _)| e.clone()));
        }
        &mut self.out
    }

    pub fn has_output(&self) -> bool {
        !self.out.is_empty()
    }

    /// The only place key events are emitted. A press of a key that isn't down is tagged with the source of its
    /// first holder (or the current source if nobody holds it, e.g. a tap) and the tag is recorded; a repeat or
    /// release is tagged with the recorded tag. Repeats and releases of keys that aren't down are dropped (no up
    /// without a down).
    fn emit(&mut self, key: Key, value: i32) {
        let pos = self.down.iter().position(|(k, _)| *k == key);
        let tag = match (value, pos) {
            (1, None) => {
                let tag = self.press_tag(&key);
                self.down.push((key, tag));
                tag
            }
            (0, Some(i)) => self.down.remove(i).1,
            (_, Some(i)) => self.down[i].1,
            (_, None) => return,
        };
        self.out.push((key.to_input_ev(value), tag));
    }

    /// Source tag for a new press of `key`.
    fn press_tag(&self, key: &Key) -> SourceId {
        self.holders.get(key).and_then(|hs| hs.first()).map(|(_, s)| *s).unwrap_or(self.source)
    }

    /// Adds a holder (attributed to the current source; the script's holds to [`SourceId::SCRIPT`]).
    fn add_holder(&mut self, h: HolderId, key: Key) {
        let src = if h == HolderId::Script { SourceId::SCRIPT } else { self.source };
        let hs = self.holders.entry(key).or_default();
        if !hs.iter().any(|(x, _)| *x == h) {
            hs.push((h, src));
        }
    }

    /// Removes a holder; returns whether the key has no holders left.
    fn remove_holder(&mut self, h: HolderId, key: Key) -> bool {
        let empty = match self.holders.get_mut(&key) {
            Some(hs) => {
                hs.retain(|(x, _)| *x != h);
                hs.is_empty()
            }
            None => true,
        };
        if empty {
            self.holders.remove(&key);
        }
        empty
    }

    pub fn is_down(&self, key: &Key) -> bool {
        self.down.iter().any(|(k, _)| k == key)
    }

    /// Keys physically held downstream, in press order.
    pub fn down(&self) -> Vec<Key> {
        self.down.iter().map(|(k, _)| *k).collect()
    }

    /// The source tag the press of a key held downstream was emitted with.
    pub fn down_tag(&self, key: &Key) -> Option<SourceId> {
        self.down.iter().find(|(k, _)| k == key).map(|(_, s)| *s)
    }

    /// Keys held by `h`.
    pub fn held_by(&self, h: HolderId) -> Vec<Key> {
        let mut keys: Vec<Key> =
            self.holders.iter().filter(|(_, hs)| hs.iter().any(|(x, _)| *x == h)).map(|(k, _)| *k).collect();
        keys.sort();
        keys
    }

    /// Every (activation id, key) hold, unordered: one allocation, for [`NodeSnapshot::outputs`].
    pub fn activation_holds(&self) -> Vec<(u64, Key)> {
        let mut v = Vec::new();
        for (k, hs) in &self.holders {
            v.extend(hs.iter().filter_map(|h| match h {
                (HolderId::Activation(id), _) => Some((*id, *k)),
                _ => None,
            }));
        }
        v
    }

    /// Those of `candidates` that hold a modifier nobody but them holds.
    pub fn modifiers_held_only_by(&self, candidates: &[HolderId]) -> Vec<HolderId> {
        self.holders
            .iter()
            .filter(|(k, hs)| k.is_modifier() && hs.iter().all(|(h, _)| candidates.contains(h)))
            .flat_map(|(_, hs)| hs.iter().map(|(h, _)| *h))
            .collect()
    }

    pub fn physical_mods(&self) -> ModifierSet {
        self.down.iter().filter_map(|(k, _)| Modifier::from_key(k)).collect()
    }

    /// Modifiers somebody holds.
    pub fn logical_mods(&self) -> ModifierSet {
        self.holders.iter().filter(|(_, h)| !h.is_empty()).filter_map(|(k, _)| Modifier::from_key(k)).collect()
    }

    /// Modifiers held explicitly (`press()` or `{shift down}`); emitted sequences keep them.
    pub fn explicit_mods(&self) -> ModifierSet {
        self.holders
            .iter()
            .filter(|(_, h)| h.iter().any(|(h, _)| matches!(h, HolderId::Script | HolderId::Detached)))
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
        self.add_holder(h, key);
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
        if self.remove_holder(h, key) {
            self.emit(key, 0);
        }
    }

    /// Releases every key held by `h`: other keys first (reverse press order), then modifiers.
    pub fn release_holder(&mut self, h: HolderId) {
        let mut keys = self.held_by(h);
        let order = |k: &Key| self.down.iter().position(|(d, _)| d == k).unwrap_or(usize::MAX);
        keys.sort_by_key(|k| (Modifier::from_key(k).is_some(), std::cmp::Reverse(order(k))));
        for k in keys {
            self.release(h, k);
        }
    }

    /// Emits a repeat if the key is down.
    pub fn repeat(&mut self, key: Key) {
        self.emit(key, 2);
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
                                self.add_holder(HolderId::Detached, action.key);
                                self.emit(action.key, 1);
                            }
                        }
                        0 => {
                            let held_otherwise = self
                                .holders
                                .get(&action.key)
                                .map(|hs| hs.iter().any(|(h, _)| *h != HolderId::Detached))
                                .unwrap_or(false);
                            if is_mod || held_otherwise {
                                self.release(HolderId::Detached, action.key);
                            } else {
                                self.remove_holder(HolderId::Detached, action.key);
                                self.emit(action.key, 0);
                            }
                        }
                        v => self.emit(action.key, v),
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
        let mut keys: Vec<Key> = self.down();
        keys.reverse();
        keys.sort_by_key(|k| Modifier::from_key(k).is_some());
        for k in keys {
            self.emit(k, 0);
        }
    }

    /// A source went away (after its keys were released). Downstream nodes will forget whatever they hold for
    /// `gone`, so nothing this node keeps down may stay attributed to it: holders added for `gone` that are still
    /// there (e.g. `{x down}` or a key also held by another source in nodes that merge sources) are attributed to
    /// `new_source(key)`, and every key still down whose press was tagged `gone` is handed over: it is re-tagged
    /// with its new first holder's source and recorded for [`Emitter::take_handovers`] (no new press goes out:
    /// downstream nodes move their hold without running mappings). A key down with no holder left is released. Afterwards the current source is
    /// [`SourceId::SCRIPT`].
    pub fn source_gone(&mut self, gone: SourceId, new_source: impl Fn(&Key) -> SourceId) {
        for (key, hs) in self.holders.iter_mut() {
            for (_, s) in hs.iter_mut() {
                if *s == gone {
                    *s = new_source(key);
                }
            }
        }
        self.source = SourceId::SCRIPT;
        let stale: Vec<Key> = self.down.iter().filter(|(_, s)| *s == gone).map(|(k, _)| *k).collect();
        for key in stale {
            let tag = self.press_tag(&key);
            if !self.holders.contains_key(&key) || tag == gone {
                self.emit(key, 0);
                continue;
            }
            if let Some(entry) = self.down.iter_mut().find(|(k, _)| *k == key) {
                entry.1 = tag;
            }
            self.handovers.push((key, gone, tag));
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// snapshots

/// One held input key and what it is doing, for introspection.
#[derive(Debug, Clone)]
pub struct ActiveInfo {
    /// the activation's id; [`NodeSnapshot::outputs_of`] finds the keys it holds downstream
    pub id: u64,
    pub key: Key,
    pub source: SourceId,
    /// modifiers of the mapping source that matched; None for passthrough (see [`ActiveInfo::trigger`])
    pub trigger_mods: Option<crate::modifier::ModifierPattern>,
    /// "passthrough" | "hold" | "consumed" | "callback" | "swallowed"
    pub kind: &'static str,
    pub since: Instant,
}

impl ActiveInfo {
    /// The mapping source that matched, in key syntax (`"^a"`); None for passthrough. Formatted when read, not
    /// for every snapshot.
    pub fn trigger(&self) -> Option<String> {
        Some(trigger(self.trigger_mods?, &self.key))
    }
}

/// A mapping trigger in key syntax: `"^a"`, `"*{&nav}h"`, `"{left_ctrl}{f1}"`.
pub fn trigger(pattern: crate::modifier::ModifierPattern, key: &Key) -> String {
    let name = key.canonical_name();
    let name = if name.chars().count() == 1 { name } else { format!("{{{name}}}") };
    format!("{}{}", pattern.to_prefix_string(), name)
}

#[derive(Debug, Clone, Default)]
pub enum NodeExtra {
    #[default]
    None,
    ModifierMapper {
        trigger_down: bool,
        tap_pending: bool,
        /// the trigger acts as its `hold=` key (pressed downstream)
        holding: bool,
    },
    Chord {
        pending: Vec<Key>,
        consumed: Vec<Key>,
    },
    Text {
        buffer: String,
    },
}

/// Immutable snapshot of a node, published by the node task after it handled a message that can change its state.
/// The node rebuilds it for most key events, so it holds the raw data in as few allocations as possible; sorting,
/// grouping and formatting happen when it is read (`NodeState`, `is_held`, ...).
#[derive(Debug, Clone, Default)]
pub struct NodeSnapshot {
    /// the message count when this snapshot was built (`NodeState.seq` comes from `NodeShared::state`)
    pub seq: u64,
    /// held on the input side, per source (including keys swallowed by reset), unordered
    pub pressed: Vec<(SourceId, Key)>,
    /// modifiers used for matching
    pub modifiers: ModifierSet,
    /// held downstream by this node, in press order
    pub output: Vec<Key>,
    /// in activation order
    pub active: Vec<ActiveInfo>,
    /// (activation id, key) for every key an activation holds downstream, unordered
    pub outputs: Vec<(u64, Key)>,
    pub extra: NodeExtra,
}

impl NodeSnapshot {
    /// Keys held on the input side, merged over sources, sorted.
    pub fn pressed_keys(&self) -> Vec<Key> {
        let mut keys: Vec<Key> = self.pressed.iter().map(|(_, k)| *k).collect();
        keys.sort();
        keys.dedup();
        keys
    }

    pub fn is_pressed(&self, key: &Key) -> bool {
        self.pressed.iter().any(|(_, k)| k == key)
    }

    /// Keys held on the input side per source, sorted by source and key; sources holding nothing are left out.
    pub fn pressed_by_source(&self) -> Vec<(SourceId, Vec<Key>)> {
        let mut pairs = self.pressed.clone();
        pairs.sort();
        let mut out: Vec<(SourceId, Vec<Key>)> = vec![];
        for (src, key) in pairs {
            match out.last_mut() {
                Some((s, keys)) if *s == src => keys.push(key),
                _ => out.push((src, vec![key])),
            }
        }
        out
    }

    /// Keys `a` holds downstream, sorted.
    pub fn outputs_of(&self, a: &ActiveInfo) -> Vec<Key> {
        let mut keys: Vec<Key> = self.outputs.iter().filter(|(id, _)| *id == a.id).map(|(_, k)| *k).collect();
        keys.sort();
        keys
    }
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

    /// Like `fmt`, with the source tag of each event (`+a@20`).
    fn fmt_src(evs: &[(EvdevInputEvent, SourceId)]) -> String {
        evs.iter()
            .map(|(e, s)| {
                let name = Key { event_code: e.event_code }.canonical_name();
                let v = match e.value {
                    1 => "+",
                    0 => "-",
                    _ => "=",
                };
                format!("{v}{name}@{}", s.0)
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Checks the invariant on an output stream: every repeat/release carries the tag of the press it continues or
    /// ends, and there is never a double down. `down` is updated to the keys left down.
    fn check_tags(evs: &[(EvdevInputEvent, SourceId)], down: &mut HashMap<Key, SourceId>) {
        for (e, s) in evs {
            let key = Key { event_code: e.event_code };
            match e.value {
                1 => {
                    let old = down.insert(key, *s);
                    assert!(old.is_none(), "double down {}", key.canonical_name());
                }
                v => {
                    let tag = down.get(&key).copied();
                    assert_eq!(tag, Some(*s), "{} {v} tagged {s:?}, press was {tag:?}", key.canonical_name());
                    if v == 0 {
                        down.remove(&key);
                    }
                }
            }
        }
    }

    #[test]
    fn emitter_release_keeps_press_source() {
        // the same key held for two sources: the last release carries the first press's tag
        let (s0, s1) = (SourceId(20), SourceId(21));
        let mut e = Emitter { source: s0, ..Default::default() };
        e.press(HolderId::Activation(1), k(KEY_A));
        e.source = s1;
        e.press(HolderId::Activation(2), k(KEY_A));
        e.source = s0;
        e.release(HolderId::Activation(1), k(KEY_A));
        e.source = s1;
        e.repeat(k(KEY_A));
        e.release(HolderId::Activation(2), k(KEY_A));
        assert_eq!(fmt_src(&e.take_output()), "+a@20 =a@20 -a@20");
    }

    #[test]
    fn emitter_modifier_lift_and_restore_keep_holder_source() {
        // ^a -> b with ctrl on source 20 and a on source 21
        let (kbd1, kbd2) = (SourceId(20), SourceId(21));
        let mut e = Emitter { source: kbd1, ..Default::default() };
        e.press(HolderId::Activation(1), k(KEY_LEFTCTRL));
        e.source = kbd2;
        e.set_mask(2, ModifierSet::single(Modifier::LeftCtrl));
        e.settle();
        e.press(HolderId::Activation(2), k(KEY_B));
        e.release_holder(HolderId::Activation(2));
        e.clear_mask_of(2);
        e.settle();
        // sequences lift and restore it the same way
        e.emit_seq(&[
            KeyActionWithMods::new(k(KEY_X), 1, ModifierPattern::EMPTY),
            KeyActionWithMods::new(k(KEY_X), 0, ModifierPattern::EMPTY),
        ]);
        e.source = kbd1;
        e.release(HolderId::Activation(1), k(KEY_LEFTCTRL));
        assert_eq!(
            fmt_src(&e.take_output()),
            "+left_ctrl@20 -left_ctrl@20 +b@21 -b@21 +left_ctrl@20 -left_ctrl@20 +x@21 -x@21 +left_ctrl@20 -left_ctrl@20"
        );
    }

    #[test]
    fn emitter_script_holds_are_tagged_script() {
        let mouse = SourceId(30);
        let mut e = Emitter { source: mouse, ..Default::default() };
        e.press(HolderId::Script, k(KEY_LEFTSHIFT));
        e.release(HolderId::Script, k(KEY_LEFTSHIFT));
        assert_eq!(fmt_src(&e.take_output()), "+left_shift@1 -left_shift@1");
    }

    #[test]
    fn emitter_release_all_keeps_press_sources() {
        let (s0, s1) = (SourceId(20), SourceId(21));
        let mut e = Emitter { source: s0, ..Default::default() };
        e.press(HolderId::Activation(1), k(KEY_LEFTSHIFT));
        e.press(HolderId::Activation(1), k(KEY_A));
        e.source = s1;
        e.press(HolderId::Activation(2), k(KEY_B));
        e.source = SourceId::SCRIPT;
        e.release_all();
        assert_eq!(fmt_src(&e.take_output()), "+left_shift@20 +a@20 +b@21 -b@21 -a@20 -left_shift@20");
    }

    #[test]
    fn emitter_source_gone_hands_over_keys_still_held() {
        let (s0, s1) = (SourceId(20), SourceId(21));
        // a held for both sources, pressed by s0; c only by s0 and released before s0 goes away
        let mut e = Emitter { source: s0, ..Default::default() };
        e.press(HolderId::Activation(1), k(KEY_A));
        e.press(HolderId::Activation(3), k(KEY_C));
        e.source = s1;
        e.press(HolderId::Activation(2), k(KEY_A));
        e.source = s0;
        e.release(HolderId::Activation(1), k(KEY_A));
        e.release(HolderId::Activation(3), k(KEY_C));
        // {shift down} latched while handling s0
        e.emit_seq(&[KeyActionWithMods::new(k(KEY_LEFTSHIFT), 1, ModifierPattern::EMPTY)]);
        e.take_output();
        e.source_gone(s0, |_| SourceId::SCRIPT);
        // a goes to its remaining holder (s1), the latched shift to the script: handed over, nothing is pressed again
        assert!(e.take_output().is_empty());
        assert_eq!(e.take_handovers(), vec![(k(KEY_A), s0, s1), (k(KEY_LEFTSHIFT), s0, SourceId::SCRIPT)]);
        assert_eq!(e.down_tag(&k(KEY_A)), Some(s1));
        e.release(HolderId::Activation(2), k(KEY_A));
        e.release_all();
        assert_eq!(fmt_src(&e.take_output()), "-a@21 -left_shift@1");
    }

    #[test]
    fn emitter_tags_are_consistent_under_random_use() {
        // seeded pseudo-random holders from three sources, masks, sequences, release_all and source_gone
        let keys = [KEY_A, KEY_B, KEY_LEFTSHIFT, KEY_LEFTCTRL, KEY_RIGHTALT];
        let mut seed: u64 = 0x5eed;
        let mut rnd = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let mut e = Emitter::default();
        let mut down = HashMap::new();
        for _ in 0..20000 {
            e.source = SourceId(20 + rnd(3) as u32);
            let key = k(keys[rnd(keys.len() as u64) as usize]);
            let h = match rnd(6) {
                0 => HolderId::Script,
                1 => HolderId::Detached,
                n => HolderId::Activation(n),
            };
            match rnd(12) {
                0..=3 => e.press(h, key),
                4..=7 => e.release(h, key),
                8 => e.repeat(key),
                9 => {
                    let mask = if rnd(2) == 0 { ModifierSet::single(Modifier::LeftCtrl) } else { ModifierSet::EMPTY };
                    e.set_mask(rnd(6), mask);
                    e.settle();
                }
                10 => e.emit_seq(&[
                    KeyActionWithMods::new(key, 1, ModifierPattern::any_of(ModifierKind::Shift)),
                    KeyActionWithMods::new(key, rnd(3) as i32, ModifierPattern::EMPTY),
                ]),
                _ => match rnd(4) {
                    0 => e.release_all(),
                    _ => {
                        let gone = SourceId(20 + rnd(3) as u32);
                        e.source_gone(gone, |_| SourceId::SCRIPT);
                    }
                },
            }
            let handovers = e.take_handovers();
            let evs = e.take_output();
            check_tags(&evs, &mut down);
            // a handover moves a down key to a new tag
            for (key, from, to) in handovers {
                assert_eq!(down.get(&key), Some(&from));
                assert_eq!(e.down_tag(&key), Some(to));
                down.insert(key, to);
            }
            let mut expected: Vec<Key> = down.keys().copied().collect();
            let mut actual = e.down();
            expected.sort();
            actual.sort();
            assert_eq!(expected, actual);
        }
        e.release_all();
        check_tags(&e.take_output(), &mut down);
        assert!(down.is_empty());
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
