//! Key handling core shared by Mapper and ModifierMapper.
//!
//! Each pressed input key gets an [`Activation`] when it goes down. The repeat and up actions are captured at that
//! moment, so a key's release always undoes what its press did, even if the mappings or the modifiers changed in the
//! meantime ("release follows press").
//!
//! Break-out (maintainer decision 1): when a modifier change makes an active mapping no longer match (e.g. `^a -> b`
//! and ctrl is released while `a` is held), the mapping's output is released right away (`b up`, or the callback is
//! called with `"up"`) and the remaining repeat/up events of the physically held key are ignored. Mappings without
//! modifiers (`a -> b`, `capslock -> leftctrl`) are not affected by modifier changes. Pressing another key while a
//! mapping holds modifiers lifted (`^a -> b`, then `c`) or adds some (`a -> +b`, then `c`) breaks out of it as well,
//! so the new key sees the real modifiers.

use std::sync::Arc;
use std::time::Instant;

use evdev_rs::enums::EventCode;

use super::callback::{self, CallInfo, Callback, CallbackReturn};
use super::mapping_functions::{Mappings, RuntimeAction};
use super::shell::{MappingTable, NodeShared};
use super::state::*;
use crate::modifier::{Modifier, ModifierPattern, ModifierSet};
use crate::node_util::lock;
use crate::*;

/// A mapping table usable by the [`KeyEngine`].
pub trait KeyTable: MappingTable {
    fn mappings(&self) -> &Mappings;
    fn fallback(&self) -> Option<Arc<Callback>>;
}

/// Which held modifiers a key event is matched against (`Mapper(modifier_scope=...)`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ModifierScope {
    /// modifiers held on any source count (default)
    #[default]
    Shared,
    /// only modifiers from the same physical device (all event nodes of one keyboard/receiver)
    Physical,
    /// only modifiers from the same device node (connection)
    Node,
}

impl ModifierScope {
    pub fn parse(s: &str) -> pyo3::PyResult<Self> {
        match s {
            "shared" => Ok(Self::Shared),
            "physical" => Ok(Self::Physical),
            "node" => Ok(Self::Node),
            other => Err(pyo3::exceptions::PyValueError::new_err(format!(
                "modifier_scope must be 'shared', 'physical' or 'node', got '{other}'"
            ))),
        }
    }

    /// The scope key of events from `src`. Synthetic sources (script, upstream without a device) use the shared
    /// scope.
    pub fn key(self, src: SourceId) -> u64 {
        if !src.is_device() {
            return 0;
        }
        match self {
            ModifierScope::Shared => 0,
            ModifierScope::Physical => {
                crate::device::sources::physical_id(src).map(|p| 1 + p as u64).unwrap_or((1 << 40) | src.0 as u64)
            }
            ModifierScope::Node => (1 << 40) | src.0 as u64,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ActKind {
    /// unmapped: forwarded; its repeat/up are forwarded too
    Passthrough,
    /// `a -> b`: holds output keys while the input key is held
    Hold,
    /// tap/sequence/nop: output complete; repeat/up run only what was mapped explicitly
    Mapped,
    /// Python callback: called again on repeat and up
    Callback,
    /// fallback handler (no mapping matched)
    Fallback,
    /// ignored until released (after a reset or a break-out)
    Swallowed,
}

impl ActKind {
    pub fn name(self) -> &'static str {
        match self {
            ActKind::Passthrough => "passthrough",
            ActKind::Hold => "hold",
            ActKind::Mapped => "consumed",
            ActKind::Callback | ActKind::Fallback => "callback",
            ActKind::Swallowed => "swallowed",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Activation {
    pub id: u64,
    pub key: Key,
    pub src: SourceId,
    /// modifier scope key of `src`
    pub scope: u64,
    /// the pattern that matched (EMPTY for passthrough/fallback)
    pub pattern: ModifierPattern,
    pub kind: ActKind,
    pub on_repeat: Option<RuntimeAction>,
    pub on_up: Option<RuntimeAction>,
    pub hold_key: Option<Key>,
    /// holds modifiers downstream that are meant for its output key only (`a -> +b`)
    pub output_mods: bool,
    /// the original key was forwarded (passthrough, or a callback returned True)
    pub passed: bool,
    pub since: Instant,
}

impl Activation {
    fn counts_as_modifier(&self) -> bool {
        self.key.is_modifier()
            && match self.kind {
                ActKind::Passthrough | ActKind::Fallback => true,
                ActKind::Callback => self.passed,
                _ => false,
            }
    }

    /// The pattern of the mapping source that matched (see [`ActiveInfo::trigger`]).
    fn trigger_mods(&self) -> Option<ModifierPattern> {
        match self.kind {
            ActKind::Passthrough | ActKind::Fallback => None,
            _ => Some(self.pattern),
        }
    }

    /// What this activation does, for trace lines (`mapping "^a": hold b`).
    fn trace_desc(&self) -> String {
        let t = || trigger(self.pattern, &self.key);
        match self.kind {
            ActKind::Passthrough if self.pattern.is_empty() => "passthrough".to_string(),
            ActKind::Passthrough => format!("mapping \"{}\" (no down action): passthrough", t()),
            ActKind::Fallback => "fallback handler".to_string(),
            ActKind::Hold => match self.hold_key {
                Some(k) => format!("mapping \"{}\": hold {}", t(), trigger(ModifierPattern::EMPTY, &k)),
                None => format!("mapping \"{}\": hold", t()),
            },
            ActKind::Mapped => format!("mapping \"{}\"", t()),
            ActKind::Callback => format!("mapping \"{}\": callback", t()),
            ActKind::Swallowed => {
                "swallowed: held across reset()/release_all() or a break-out, ignored until released".to_string()
            }
        }
    }
}

use super::state::trigger;

/// Trace note for what a callback returned.
pub(crate) fn return_note(ret: &CallbackReturn) -> String {
    match ret {
        CallbackReturn::Nothing => "callback returned nothing to emit".to_string(),
        CallbackReturn::Seq(_) => "callback returned a key sequence".to_string(),
        CallbackReturn::PassThrough => "callback returned True: passthrough".to_string(),
    }
}

/// The actions mapped to a key under one pattern.
#[derive(Clone, Debug)]
pub struct Plan {
    pub pattern: ModifierPattern,
    pub down: Option<RuntimeAction>,
    pub repeat: Option<RuntimeAction>,
    pub up: Option<RuntimeAction>,
}

impl Plan {
    /// Explicit-state mappings whose modifiers line up (`"#1 down" -> "^a down"`, `"#1 up" -> "^a up"`, repeat
    /// mapped to nothing or to the same modifiers): the down sequence leaves its last modifiers held (and the
    /// trigger's modifiers lifted) until the up sequence runs, instead of restoring in between.
    pub fn held_modifiers(&self) -> Option<ModifierPattern> {
        let (Some(RuntimeAction::ActionSequence(down)), Some(RuntimeAction::ActionSequence(up))) =
            (&self.down, &self.up)
        else {
            return None;
        };
        let (dl, uf, ul) = (down.last()?, up.first()?, up.last()?);
        if dl.value != TYPE_DOWN {
            return None;
        }
        let compatible = match &self.repeat {
            Some(RuntimeAction::ActionSequence(rep)) => {
                let (rf, rl) = (rep.first()?, rep.last()?);
                dl.modifiers == rf.modifiers && rl.modifiers == uf.modifiers
            }
            None => dl.modifiers == self.pattern && self.pattern == ul.modifiers,
            Some(_) => dl.modifiers == uf.modifiers,
        };
        compatible.then_some(dl.modifiers)
    }
}

/// The virtual modifiers the mapping patterns mention (`{&nav}h` → `&nav`). Others are ignored for matching, so a
/// node that knows nothing about `&nav` behaves the same whether or not `&nav` is held.
pub fn known_virtual(mappings: &Mappings) -> ModifierSet {
    let mut known = ModifierSet::EMPTY;
    for k in mappings.keys() {
        known |= k.modifiers.exact.virtual_only();
    }
    known
}

/// `held` as the node's matching sees it: unknown virtual modifiers dropped (see [`known_virtual`]).
pub fn matching_view(mappings: &Mappings, held: ModifierSet) -> ModifierSet {
    if held.virtual_only().is_empty() { held } else { held.masked_virtual(known_virtual(mappings)) }
}

/// Finds the pattern for which `key` has any mapping (down, repeat or up): the most specific exact pattern, else
/// the matching `*` pattern that requires the most modifiers. `held` must already be the [`matching_view`].
pub fn lookup_plan(mappings: &Mappings, key: Key, held: ModifierSet) -> Option<Plan> {
    if mappings.is_empty() {
        return None;
    }
    let plan = |pattern| {
        let get = |value| mappings.get(&KeyActionWithMods::new(key, value, pattern)).cloned();
        let (down, repeat, up) = (get(1), get(2), get(0));
        (down.is_some() || repeat.is_some() || up.is_some()).then_some(Plan { pattern, down, repeat, up })
    };
    held.candidates().into_iter().find_map(plan).or_else(|| {
        let wildcards =
            mappings.keys().filter(|k| k.key == key).map(|k| k.modifiers).filter(|p| p.wildcard && p.matches(held));
        // ties: prefer exact sides, then an arbitrary but fixed order
        plan(wildcards.max_by_key(|p| (p.specificity(), p.exact.len(), p.exact, p.any))?)
    })
}

/// Key name passed to callbacks: the character the key types with the current modifiers (`"a"`, `"A"`), `"space"`,
/// `"tab"`, `"enter"`, or the canonical key name (`"left_ctrl"`, `"f13"`, `"btn_left"`).
pub fn callback_key_name(key: &Key, mods: ModifierSet, transformer: &crate::xkb::XKBTransformer) -> String {
    match key.event_code {
        EventCode::EV_KEY(KEY_SPACE) => "space".to_string(),
        EventCode::EV_KEY(KEY_TAB) => "tab".to_string(),
        EventCode::EV_KEY(KEY_ENTER) => "enter".to_string(),
        EventCode::EV_KEY(k) if !key.is_modifier() => {
            transformer.raw_to_utf(&k, mods).unwrap_or_else(|| key.canonical_name())
        }
        _ => key.canonical_name(),
    }
}

pub fn state_name(value: i32) -> &'static str {
    match value {
        0 => "up",
        1 => "down",
        _ => "repeat",
    }
}

#[derive(Default)]
pub struct KeyEngine {
    pub input: InputTracker,
    pub emitter: Emitter,
    pub active: crate::fast_hash::FastMap<(SourceId, Key), Activation>,
    next_id: u64,
    script: ScriptHolds,
    /// whether unmapped modifier keys go to the fallback handler (Mapper: yes, ModifierMapper: no)
    pub fallback_for_modifiers: bool,
    pub scope: ModifierScope,
    /// modifiers the node itself holds downstream outside of any activation (a ModifierMapper's `hold=` key); hold
    /// mappings lift them like the modifiers that triggered the mapping, so explicit mappings aren't combined with
    /// them
    pub lifted: ModifierSet,
}

impl KeyEngine {
    pub fn new(fallback_for_modifiers: bool, scope: ModifierScope) -> Self {
        Self { fallback_for_modifiers, scope, ..Default::default() }
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Modifiers used for matching (over all scopes): held modifiers whose key is forwarded unmapped.
    pub fn effective_mods(&self) -> ModifierSet {
        self.active.values().filter(|a| a.counts_as_modifier()).filter_map(|a| Modifier::from_key(&a.key)).collect()
    }

    /// Effective modifiers within one scope (see [`ModifierScope`]); the shared scope sees all modifiers.
    pub fn effective_mods_in(&self, scope: u64) -> ModifierSet {
        self.active
            .values()
            .filter(|a| a.counts_as_modifier() && (scope == 0 || a.scope == scope))
            .filter_map(|a| Modifier::from_key(&a.key))
            .collect()
    }

    /// Effective modifiers within `scope` as this node's matching sees them (see [`matching_view`]).
    fn matching_mods_in<M: KeyTable>(&self, shared: &Arc<NodeShared<M>>, scope: u64) -> ModifierSet {
        let eff = self.effective_mods_in(scope);
        if eff.virtual_only().is_empty() {
            return eff;
        }
        matching_view(lock(&shared.table).mappings(), eff)
    }

    /// Calls a callback for `key`/`value` (flushing pending output first so ordering is kept).
    async fn call<M: KeyTable>(
        &mut self,
        shared: &Arc<NodeShared<M>>,
        cb: &Arc<Callback>,
        key: Key,
        value: i32,
    ) -> CallbackReturn {
        let hop = self.emitter.hop;
        shared.flush(self.emitter.output_mut(), hop.saturating_add(1));
        let info = CallInfo {
            node_name: shared.name.clone(),
            key: callback_key_name(&key, self.effective_mods().hardware(), &shared.transformer),
            state: state_name(value),
            value: None,
            extra: vec![],
            hop,
        };
        callback::call(cb.clone(), info, shared.transformer.clone()).await
    }

    fn apply_return(&mut self, act: &mut Activation, ret: CallbackReturn, value: i32) {
        self.emitter.note(|| return_note(&ret));
        match ret {
            CallbackReturn::Nothing => {}
            CallbackReturn::Seq(seq) => self.emitter.emit_seq(&seq),
            CallbackReturn::PassThrough => match value {
                1 => {
                    self.emitter.press(HolderId::Activation(act.id), act.key);
                    act.passed = true;
                }
                2 if act.passed => self.emitter.repeat(act.key),
                _ => {}
            },
        }
    }

    async fn run_action<M: KeyTable>(
        &mut self,
        shared: &Arc<NodeShared<M>>,
        act: &mut Activation,
        action: RuntimeAction,
        value: i32,
    ) {
        match action {
            RuntimeAction::NOP => {}
            RuntimeAction::ActionSequence(seq) => self.emitter.emit_seq(&seq),
            RuntimeAction::Hold(dst) => {
                // only meaningful on down; elsewhere treat as a tap
                self.emitter.emit_seq(&[
                    KeyActionWithMods::new(dst.key, 1, dst.modifiers),
                    KeyActionWithMods::new(dst.key, 0, dst.modifiers),
                ]);
            }
            RuntimeAction::PythonCallback(cb) => {
                let ret = self.call(shared, &cb, act.key, value).await;
                self.apply_return(act, ret, value);
            }
        }
    }

    /// Releases an activation's output now and ignores the rest of its key's events.
    async fn break_out<M: KeyTable>(&mut self, shared: &Arc<NodeShared<M>>, k: (SourceId, Key), why: &str) {
        let Some(mut act) = self.active.remove(&k) else { return };
        self.emitter.note(|| format!("break-out of mapping \"{}\" ({why})", trigger(act.pattern, &act.key)));
        if act.kind == ActKind::Hold {
            // like a release: the held key first
            self.emitter.release_holder(HolderId::Activation(act.id));
        }
        if let Some(up) = act.on_up.take() {
            self.run_action(shared, &mut act, up, 0).await;
        }
        self.emitter.release_holder(HolderId::Activation(act.id));
        self.emitter.clear_mask_of(act.id);
        act.kind = ActKind::Swallowed;
        act.on_repeat = None;
        act.passed = false;
        act.hold_key = None;
        act.output_mods = false;
        self.active.insert(k, act);
    }

    /// Break out of every mapping (in `scope`) whose required modifiers no longer match `eff`.
    async fn break_out_mismatched<M: KeyTable>(&mut self, shared: &Arc<NodeShared<M>>, eff: ModifierSet, scope: u64) {
        let mut keys: Vec<((SourceId, Key), u64)> = self
            .active
            .iter()
            .filter(|(_, a)| scope == 0 || a.scope == scope)
            .filter(|(_, a)| matches!(a.kind, ActKind::Hold | ActKind::Mapped | ActKind::Callback))
            // exact mappings need `eff` to match; `*` mappings only need the modifiers their pattern requires, extra
            // modifiers coming and going pass through
            .filter(|(_, a)| !a.pattern.is_empty() && !a.pattern.matches(eff))
            .map(|(k, a)| (*k, a.id))
            .collect();
        keys.sort_by_key(|(_, id)| *id);
        for (k, _) in keys {
            self.break_out(shared, k, "its modifiers changed").await;
        }
    }

    /// Break out of every held layer mapping (`map("h", "{left}")` style), so a key that is still held doesn't
    /// combine with a modifier pressed later (ModifierMapper `hold=`).
    pub async fn break_out_holds<M: KeyTable>(&mut self, shared: &Arc<NodeShared<M>>) {
        let mut keys: Vec<((SourceId, Key), u64)> =
            self.active.iter().filter(|(_, a)| a.kind == ActKind::Hold).map(|(k, a)| (*k, a.id)).collect();
        keys.sort_by_key(|(_, id)| *id);
        for (k, _) in keys {
            self.break_out(shared, k, "the ModifierMapper hold key engaged").await;
        }
    }

    /// Break out of the holds that change the modifiers for their output: those that add modifiers nobody else holds
    /// and the one that currently has modifiers lifted (if any).
    async fn break_out_modified<M: KeyTable>(&mut self, shared: &Arc<NodeShared<M>>) {
        let own: Vec<HolderId> =
            self.active.values().filter(|a| a.output_mods).map(|a| HolderId::Activation(a.id)).collect();
        let adding = self.emitter.modifiers_held_only_by(&own);
        let mut keys: Vec<((SourceId, Key), u64)> = self
            .active
            .iter()
            .filter(|(_, a)| adding.contains(&HolderId::Activation(a.id)))
            .map(|(k, a)| (*k, a.id))
            .collect();
        keys.sort_by_key(|(_, id)| *id);
        for (k, _) in keys {
            self.break_out(shared, k, "another key was pressed").await;
        }
        let Some(owner) = self.emitter.mask_owner() else { return };
        let k = self.active.iter().find(|(_, a)| a.id == owner).map(|(k, _)| *k);
        match k {
            Some(k) => self.break_out(shared, k, "another key was pressed").await,
            None => self.emitter.clear_mask(),
        }
    }

    /// Handles a key event. `mappings_enabled = false` forwards new presses unmapped (ModifierMapper with its
    /// trigger up).
    pub async fn handle_key<M: KeyTable>(
        &mut self,
        shared: &Arc<NodeShared<M>>,
        src: SourceId,
        key: Key,
        value: i32,
        mappings_enabled: bool,
    ) {
        self.emitter.source = src;
        match value {
            1 => self.on_press(shared, src, key, mappings_enabled).await,
            0 => self.on_release(shared, src, key).await,
            _ => self.on_repeat(shared, src, key).await,
        }
        self.emitter.settle();
    }

    async fn on_press<M: KeyTable>(
        &mut self,
        shared: &Arc<NodeShared<M>>,
        src: SourceId,
        key: Key,
        mappings_enabled: bool,
    ) {
        let edge = self.input.update(src, key, 1);
        if edge == Edge::Inner && self.active.contains_key(&(src, key)) {
            self.emitter.note(|| "ignored: already held (duplicate press)".to_string());
            return; // duplicate down from the same source
        }
        let is_mod = key.is_modifier();
        let scope = self.scope.key(src);
        let (eff, eff_with_key, plan, fallback) = {
            let table = lock(&shared.table);
            let eff = matching_view(table.mappings(), self.effective_mods_in(scope));
            let eff_with_key = match Modifier::from_key(&key) {
                Some(m) => matching_view(table.mappings(), eff.with(m)),
                None => eff,
            };
            let (plan, fallback) = if mappings_enabled {
                let plan = lookup_plan(table.mappings(), key, eff);
                // virtual modifiers never go to the fallback handler: they keep flowing to later nodes
                let is_virtual_mod = is_mod && key.is_virtual();
                let wants_fallback = !is_virtual_mod && (!is_mod || self.fallback_for_modifiers);
                let fallback = if plan.is_none() && wants_fallback { table.fallback() } else { None };
                (plan, fallback)
            } else {
                (None, None)
            };
            (eff, eff_with_key, plan, fallback)
        };

        if is_mod {
            // an unmapped modifier changes the effective modifiers
            let mapped_down = plan.as_ref().map(|p| p.down.is_some()).unwrap_or(false);
            if !mapped_down {
                self.break_out_mismatched(shared, eff_with_key, scope).await;
            }
        } else {
            self.break_out_modified(shared).await;
            self.emitter.settle();
        }

        let id = self.new_id();
        let holder = HolderId::Activation(id);
        let mut act = Activation {
            id,
            key,
            src,
            scope,
            pattern: ModifierPattern::EMPTY,
            kind: ActKind::Passthrough,
            on_repeat: None,
            on_up: None,
            hold_key: None,
            output_mods: false,
            passed: false,
            since: crate::testing::now(),
        };

        match plan {
            None => match fallback {
                Some(cb) => {
                    act.kind = ActKind::Fallback;
                    self.emitter.note(|| "no mapping: fallback handler".to_string());
                    act.on_repeat = Some(RuntimeAction::PythonCallback(cb.clone()));
                    act.on_up = Some(RuntimeAction::PythonCallback(cb.clone()));
                    let ret = self.call(shared, &cb, key, 1).await;
                    self.apply_return(&mut act, ret, 1);
                }
                None => {
                    self.emitter.note(|| {
                        if mappings_enabled { "no mapping: passthrough" } else { "mappings inactive: passthrough" }
                            .to_string()
                    });
                    self.emitter.press(holder, key);
                    act.passed = true;
                }
            },
            Some(plan) => {
                let split_hold = plan.held_modifiers();
                act.pattern = plan.pattern;
                act.on_repeat = plan.repeat;
                act.on_up = plan.up;
                let t = || trigger(plan.pattern, &key);
                match plan.down {
                    None => {
                        self.emitter.note(|| format!("mapping \"{}\" (no down action): passthrough", t()));
                        self.emitter.press(holder, key);
                        act.passed = true;
                    }
                    Some(RuntimeAction::NOP) => {
                        self.emitter.note(|| format!("mapping \"{}\": nop", t()));
                        act.kind = ActKind::Mapped;
                    }
                    Some(RuntimeAction::ActionSequence(seq)) => {
                        self.emitter.note(|| format!("mapping \"{}\": sequence", t()));
                        act.kind = ActKind::Mapped;
                        if let Some(held) = split_hold {
                            let mods = held.resolve(self.emitter.physical_mods() | self.emitter.logical_mods());
                            self.emitter.set_mask(id, (plan.pattern.consumed(eff) | self.lifted) - mods);
                            self.emitter.settle();
                            for m in mods.iter() {
                                self.emitter.press(holder, m.key());
                            }
                            act.output_mods = seq.last().is_some_and(|a| !a.key.is_modifier());
                        }
                        self.emitter.emit_seq(&seq);
                    }
                    Some(RuntimeAction::Hold(dst)) => {
                        self.emitter.note(|| format!("mapping \"{}\": hold {}", t(), trigger(dst.modifiers, &dst.key)));
                        act.kind = ActKind::Hold;
                        let mods = dst.modifiers.resolve(self.emitter.physical_mods() | self.emitter.logical_mods());
                        // lift the modifiers that triggered the mapping but aren't part of its output (for `*`: only the
                        // required ones, extra modifiers stay held with the output)
                        self.emitter.set_mask(id, (plan.pattern.consumed(eff) | self.lifted) - mods);
                        self.emitter.settle();
                        for m in mods.iter() {
                            self.emitter.press(holder, m.key());
                        }
                        self.emitter.press(holder, dst.key);
                        act.hold_key = Some(dst.key);
                        act.output_mods = !dst.key.is_modifier();
                    }
                    Some(RuntimeAction::PythonCallback(cb)) => {
                        self.emitter.note(|| format!("mapping \"{}\": callback", t()));
                        act.kind = ActKind::Callback;
                        let ret = self.call(shared, &cb, key, 1).await;
                        if is_mod && matches!(ret, CallbackReturn::PassThrough) {
                            // forwarded: it counts from now on, as if it was unmapped
                            self.break_out_mismatched(shared, eff_with_key, scope).await;
                        }
                        self.apply_return(&mut act, ret, 1);
                    }
                }
            }
        }
        self.active.insert((src, key), act);
    }

    async fn on_repeat<M: KeyTable>(&mut self, shared: &Arc<NodeShared<M>>, src: SourceId, key: Key) {
        if self.input.update(src, key, 2) == Edge::Spurious {
            self.emitter.note(|| "ignored: not pressed on this node".to_string());
            return;
        }
        let Some(mut act) = self.active.remove(&(src, key)) else { return };
        self.emitter.note(|| act.trace_desc());
        match act.kind {
            ActKind::Swallowed => {}
            ActKind::Hold => {
                if let Some(k) = act.hold_key {
                    self.emitter.repeat(k);
                }
                if let Some(a) = act.on_repeat.clone() {
                    self.run_action(shared, &mut act, a, 2).await;
                }
            }
            ActKind::Passthrough => {
                self.emitter.repeat(key);
                if let Some(a) = act.on_repeat.clone() {
                    self.run_action(shared, &mut act, a, 2).await;
                }
            }
            ActKind::Mapped | ActKind::Callback | ActKind::Fallback => {
                if let Some(a) = act.on_repeat.clone() {
                    self.run_action(shared, &mut act, a, 2).await;
                }
            }
        }
        self.active.insert((src, key), act);
    }

    async fn on_release<M: KeyTable>(&mut self, shared: &Arc<NodeShared<M>>, src: SourceId, key: Key) {
        if self.input.update(src, key, 0) == Edge::Spurious {
            self.emitter.note(|| "ignored: not pressed on this node".to_string());
            return;
        }
        let Some(mut act) = self.active.remove(&(src, key)) else { return };
        self.emitter.note(|| act.trace_desc());
        let was_effective = act.counts_as_modifier();
        let holder = HolderId::Activation(act.id);
        match act.kind {
            ActKind::Swallowed => {}
            ActKind::Passthrough | ActKind::Hold => {
                self.emitter.release_holder(holder);
                if let Some(a) = act.on_up.take() {
                    self.run_action(shared, &mut act, a, 0).await;
                }
            }
            ActKind::Mapped | ActKind::Callback | ActKind::Fallback => {
                if let Some(a) = act.on_up.take() {
                    self.run_action(shared, &mut act, a, 0).await;
                }
            }
        }
        self.emitter.release_holder(holder);
        self.emitter.clear_mask_of(act.id);
        if was_effective {
            let eff = self.matching_mods_in(shared, act.scope);
            self.break_out_mismatched(shared, eff, act.scope).await;
        }
    }

    /// A device connection ended: release its still-held keys like ordinary key-ups, then forget the source.
    pub async fn source_gone<M: KeyTable>(
        &mut self,
        shared: &Arc<NodeShared<M>>,
        src: SourceId,
        mappings_enabled: bool,
    ) {
        for key in self.input.held_by(src) {
            self.handle_key(shared, src, key, 0, mappings_enabled).await;
        }
        self.input.drop_source(src);
        self.active.retain(|(s, _), _| *s != src);
        self.emitter.settle();
        let input = &self.input;
        self.emitter.source_gone(src, |k| input.successor(k));
    }

    /// The upstream node handed `key` over from `from` to `to` (see `NodeMsg::Handover`): the activation moves to the
    /// new source, no mapping runs.
    pub fn handover(&mut self, key: Key, from: SourceId, to: SourceId) {
        if !self.input.handover(key, from, to) {
            return;
        }
        if let Some(mut act) = self.active.remove(&(from, key)) {
            act.src = to;
            self.active.insert((to, key), act);
        }
    }

    /// Releases everything held downstream; every held input key is ignored until released.
    pub fn release_all(&mut self) {
        self.emitter.release_all();
        for a in self.active.values_mut() {
            a.kind = ActKind::Swallowed;
            a.on_repeat = None;
            a.on_up = None;
            a.passed = false;
            a.hold_key = None;
            a.output_mods = false;
        }
        self.script.clear();
    }

    /// Output-side control messages shared by all key nodes. Returns false for messages it doesn't handle.
    pub fn control(&mut self, c: &Control) -> bool {
        self.emitter.source = SourceId::SCRIPT;
        match c {
            Control::Reset | Control::ReleaseAll => self.release_all(),
            Control::Press(..) | Control::Release(..) | Control::Tap(..) | Control::EmitSeq(..) => {
                self.script.control(&mut self.emitter, c)
            }
            Control::Sync | Control::Timer(_) | Control::Interrupt => {}
        }
        self.emitter.settle();
        true
    }

    pub fn snapshot(&self, seq: u64, extra: NodeExtra) -> NodeSnapshot {
        let mut active: Vec<ActiveInfo> = self
            .active
            .values()
            .map(|a| ActiveInfo {
                id: a.id,
                key: a.key,
                source: a.src,
                trigger_mods: a.trigger_mods(),
                kind: a.kind.name(),
                since: a.since,
            })
            .collect();
        active.sort_by_key(|a| a.since);
        NodeSnapshot {
            seq,
            pressed: self.input.pairs(),
            modifiers: self.effective_mods(),
            output: self.emitter.down(),
            active,
            outputs: self.emitter.activation_holds(),
            extra,
        }
    }

    /// After a panic: drop activations whose state may be inconsistent, keep the emitter (it knows what is down).
    pub fn recover(&mut self) {
        for a in self.active.values_mut() {
            if a.kind != ActKind::Passthrough {
                a.kind = ActKind::Swallowed;
            }
        }
        self.emitter.settle();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::mapper::MapperTable;
    use crate::node::mapping_functions::{Destination, insert_mapping};
    use crate::xkb::XKBTransformer;

    fn setup(maps: &[(&str, &str)]) -> (Arc<NodeShared<MapperTable>>, KeyEngine) {
        let t = Arc::new(XKBTransformer::new("pc105", "us", None, None).unwrap());
        let (shared, rx) = NodeShared::<MapperTable>::new("test".into(), t.clone(), |py, _| Ok(py.None()));
        std::mem::forget(rx);
        for (src, dst) in maps {
            let src = parse_mapping_source(src, Some(&t)).unwrap();
            // "=x" means map_key semantics (single key action with flags), otherwise a sequence
            let dst = match dst.strip_prefix('=') {
                Some(d) => vec![parse_key_action_with_mods(d, Some(&t)).unwrap()],
                None => parse_key_sequence(dst, Some(&t)).unwrap(),
            };
            insert_mapping(&mut lock(&shared.table).mappings, src, Destination::Seq(dst)).unwrap();
        }
        (shared, KeyEngine::new(true, ModifierScope::Shared))
    }

    fn fmt(evs: &[(EvdevInputEvent, SourceId)]) -> String {
        evs.iter()
            .map(|(e, _)| e)
            .filter(|e| Key::from_key_event(&e.event_code).is_some())
            .map(|e| {
                let name = Key { event_code: e.event_code }.canonical_name();
                match e.value {
                    1 => format!("+{name}"),
                    0 => format!("-{name}"),
                    _ => format!("={name}"),
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn run(shared: &Arc<NodeShared<MapperTable>>, e: &mut KeyEngine, input: &str) -> String {
        run_src(shared, e, input, SourceId::UPSTREAM)
    }

    fn run_src(shared: &Arc<NodeShared<MapperTable>>, e: &mut KeyEngine, input: &str, src: SourceId) -> String {
        push(shared, e, input, src);
        fmt(&e.emitter.take_output())
    }

    /// Handles `input` from `src` and leaves the output in the emitter.
    fn push(shared: &Arc<NodeShared<MapperTable>>, e: &mut KeyEngine, input: &str, src: SourceId) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            for tok in input.split_whitespace() {
                let (value, name) = match tok.chars().next().unwrap() {
                    '+' => (1, &tok[1..]),
                    '-' => (0, &tok[1..]),
                    '=' => (2, &tok[1..]),
                    _ => panic!("bad token {tok}"),
                };
                let key = Key { event_code: crate::testing::notation::key_code(name).unwrap() };
                e.handle_key(shared, src, key, value, true).await;
            }
        });
    }

    #[test]
    fn break_out_on_modifier_release() {
        let (s, mut e) = setup(&[("#q", "t")]);
        // break1/break2: releasing meta releases t right away, q's later events are ignored
        assert_eq!(run(&s, &mut e, "+leftmeta +q -leftmeta"), "+left_meta -left_meta +t -t");
        assert_eq!(run(&s, &mut e, "=q -q"), "");
        assert!(e.emitter.down().is_empty());
    }

    #[test]
    fn break_out_on_other_key() {
        // break3: pressing another key releases t and restores meta for it
        let (s, mut e) = setup(&[("#q", "t")]);
        assert_eq!(run(&s, &mut e, "+leftmeta +q +w"), "+left_meta -left_meta +t -t +left_meta +w");
        assert_eq!(run(&s, &mut e, "-q -w -leftmeta"), "-w -left_meta");
    }

    #[test]
    fn break_out_on_modifier_press() {
        // break4
        let (s, mut e) = setup(&[("#q", "t")]);
        assert_eq!(
            run(&s, &mut e, "+leftmeta +q +leftshift -leftshift -q"),
            "+left_meta -left_meta +t -t +left_shift +left_meta -left_shift"
        );
    }

    #[test]
    fn either_side_and_specific_side() {
        let (s, mut e) = setup(&[("^a", "x"), ("{right_ctrl}a", "y")]);
        assert_eq!(
            run(&s, &mut e, "+rightctrl +a -a -rightctrl"),
            "+right_ctrl -right_ctrl +y -y +right_ctrl -right_ctrl"
        );
        assert_eq!(run(&s, &mut e, "+leftctrl +a -a -leftctrl"), "+left_ctrl -left_ctrl +x -x +left_ctrl -left_ctrl");
    }

    #[test]
    fn ctrl_rollover_keeps_ctrl_for_next_key() {
        let (s, mut e) = setup(&[("^a", "b")]);
        assert_eq!(
            run(&s, &mut e, "+leftctrl +a +c -a -c -leftctrl"),
            "+left_ctrl -left_ctrl +b -b +left_ctrl +c -c -left_ctrl"
        );
    }

    #[test]
    fn plain_remaps_survive_modifier_changes() {
        let (s, mut e) = setup(&[("a", "b"), ("capslock", "{leftctrl}")]);
        assert_eq!(run(&s, &mut e, "+a +leftshift =a -a -leftshift"), "+b +left_shift =b -b -left_shift");
        assert_eq!(
            run(&s, &mut e, "+capslock +c +leftshift -leftshift -c -capslock"),
            "+left_ctrl +c +left_shift -left_shift -c -left_ctrl"
        );
    }

    #[test]
    fn modded_destination_reuses_held_side() {
        let (s, mut e) = setup(&[("^a", "=^b")]);
        assert_eq!(run(&s, &mut e, "+rightctrl +a -a -rightctrl"), "+right_ctrl +b -b -right_ctrl");
    }

    #[test]
    fn sequences_lift_and_restore_modifiers() {
        let (s, mut e) = setup(&[("^a", "xy")]);
        assert_eq!(
            run(&s, &mut e, "+leftctrl +a =a -a -leftctrl"),
            "+left_ctrl -left_ctrl +x -x +y -y +left_ctrl -left_ctrl"
        );
    }

    #[test]
    fn release_follows_press_across_mapping_changes() {
        let (s, mut e) = setup(&[("a", "b")]);
        assert_eq!(run(&s, &mut e, "+a"), "+b");
        lock(&s.table).mappings.clear();
        assert_eq!(run(&s, &mut e, "=a -a"), "=b -b");
        assert_eq!(run(&s, &mut e, "+a -a"), "+a -a");
    }

    #[test]
    fn release_all_swallows_held_keys() {
        let (s, mut e) = setup(&[("a", "b")]);
        assert_eq!(run(&s, &mut e, "+a +leftshift"), "+b +left_shift");
        e.release_all();
        assert_eq!(fmt(&e.emitter.take_output()), "-b -left_shift");
        assert!(e.effective_mods().is_empty());
        assert_eq!(run(&s, &mut e, "=a -a -leftshift"), "");
        assert_eq!(run(&s, &mut e, "+a -a"), "+b -b");
    }

    #[test]
    fn explicit_up_mapping_without_down() {
        let (s, mut e) = setup(&[("a up", "x")]);
        assert_eq!(run(&s, &mut e, "+a -a"), "+a -a +x -x");
    }

    #[test]
    fn split_mapping_keeps_modifiers_between_down_and_up() {
        let (s, mut e) = setup(&[("#1 down", "=^a down"), ("#1 up", "=^a up")]);
        lock(&s.table).mappings.insert(
            KeyActionWithMods::new(KEY_1.into(), 2, ModifierPattern::any_of(crate::modifier::ModifierKind::Meta)),
            RuntimeAction::NOP,
        );
        assert_eq!(
            run(&s, &mut e, "+leftmeta +1 -1 -leftmeta"),
            "+left_meta -left_meta +left_ctrl +a -a -left_ctrl +left_meta -left_meta"
        );
        // not compatible: no repeat mapping, modifiers restored in between
        let (s, mut e) = setup(&[("#3 down", "=^c down"), ("#3 up", "=^c up")]);
        assert_eq!(
            run(&s, &mut e, "+leftmeta +3 -3 -leftmeta"),
            "+left_meta -left_meta +left_ctrl +c -left_ctrl +left_meta -left_meta +left_ctrl -c -left_ctrl +left_meta -left_meta"
        );
    }

    #[test]
    fn modifier_scope() {
        let (kbd1, kbd2) = (SourceId(20), SourceId(21));
        let (s, mut e) = setup(&[("^a", "b")]);
        assert_eq!(run_src(&s, &mut e, "+leftctrl", kbd1), "+left_ctrl");
        assert_eq!(run_src(&s, &mut e, "+a -a", kbd2), "-left_ctrl +b -b +left_ctrl");

        let (s, mut e) = setup(&[("^a", "b")]);
        e.scope = ModifierScope::Node;
        assert_eq!(run_src(&s, &mut e, "+leftctrl", kbd1), "+left_ctrl");
        assert_eq!(run_src(&s, &mut e, "+a -a", kbd2), "+a -a");
        assert_eq!(run_src(&s, &mut e, "+a -a", kbd1), "-left_ctrl +b -b +left_ctrl");
    }

    #[test]
    fn source_gone_releases_held_keys() {
        let dev = SourceId(30);
        let (s, mut e) = setup(&[("a", "b")]);
        assert_eq!(run_src(&s, &mut e, "+a +leftshift", dev), "+b +left_shift");
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(e.source_gone(&s, dev, true));
        assert_eq!(fmt(&e.emitter.take_output()), "-b -left_shift");
        assert!(e.input.held().is_empty());
    }

    fn tags(e: &mut KeyEngine) -> Vec<u32> {
        e.emitter
            .take_output()
            .iter()
            .filter(|(ev, _)| matches!(ev.event_code, EventCode::EV_KEY(_)))
            .map(|(_, s)| s.0)
            .collect()
    }

    #[test]
    fn output_keeps_the_source_of_each_press() {
        let (kbd1, kbd2) = (SourceId(20), SourceId(21));
        // ^a -> b, ctrl on kbd1, a on kbd2: ctrl's lift and restore stay attributed to kbd1
        let (s, mut e) = setup(&[("^a", "b")]);
        run_src(&s, &mut e, "+leftctrl", kbd1);
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(async {
            e.handle_key(&s, kbd2, KEY_A.into(), 1, true).await;
            e.handle_key(&s, kbd2, KEY_A.into(), 0, true).await;
            e.handle_key(&s, kbd1, KEY_LEFTCTRL.into(), 0, true).await;
        });
        // "+left_ctrl" was taken by run_src; then -ctrl +b -b +ctrl -ctrl
        assert_eq!(tags(&mut e), vec![20, 21, 21, 20, 20]);

        // script press/release are tagged script, whatever was handled in between
        let (s, mut e) = setup(&[]);
        e.control(&Control::Press(KEY_LEFTSHIFT.into(), ModifierPattern::EMPTY));
        assert_eq!(tags(&mut e), vec![1]);
        assert_eq!(run_src(&s, &mut e, "+a -a", kbd1), "+a -a");
        e.control(&Control::Release(KEY_LEFTSHIFT.into()));
        assert_eq!(tags(&mut e), vec![1]);

        // same key on two sources; the first one goes away while the second still holds it: handed over
        let (s, mut e) = setup(&[]);
        run_src(&s, &mut e, "+leftshift", kbd1);
        run_src(&s, &mut e, "+leftshift", kbd2);
        rt.block_on(e.source_gone(&s, kbd1, true));
        // not pressed again: reported as a handover
        assert_eq!(fmt(&e.emitter.take_output()), "");
        assert_eq!(e.emitter.take_handovers(), vec![(KEY_LEFTSHIFT.into(), kbd1, kbd2)]);
        assert_eq!(e.emitter.down_tag(&KEY_LEFTSHIFT.into()), Some(kbd2));
        run_src(&s, &mut e, "-leftshift", kbd2);
        assert!(e.emitter.down().is_empty());
    }

    /// Feeds `evs` (tagged output of an upstream engine) into `e` as key events.
    fn feed(shared: &Arc<NodeShared<MapperTable>>, e: &mut KeyEngine, evs: Vec<(EvdevInputEvent, SourceId)>) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            for (ev, src) in evs {
                let key = Key { event_code: ev.event_code };
                e.handle_key(shared, src, key, ev.value, true).await;
            }
        });
    }

    #[test]
    fn handover_does_not_rerun_mappings_downstream() {
        let (kbd1, kbd2) = (SourceId(20), SourceId(21));
        let (s1, mut up) = setup(&[]);
        let (s2, mut down) = setup(&[("b", "xy")]);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        // b is held on both keyboards; the mapping runs once
        for src in [kbd1, kbd2] {
            push(&s1, &mut up, "+b", src);
            let evs = up.emitter.take_output();
            feed(&s2, &mut down, evs);
        }
        assert_eq!(fmt(&down.emitter.take_output()), "+x -x +y -y");
        // kbd1 is unplugged: upstream hands b over to kbd2, downstream moves its activation and stays quiet
        rt.block_on(up.source_gone(&s1, kbd1, true));
        assert_eq!(fmt(&up.emitter.take_output()), "");
        for (key, from, to) in up.emitter.take_handovers() {
            down.handover(key, from, to);
        }
        rt.block_on(down.source_gone(&s2, kbd1, true));
        assert_eq!(fmt(&down.emitter.take_output()), "");
        assert!(down.active.contains_key(&(kbd2, KEY_B.into())));
        assert!(down.input.held_by(kbd1).is_empty());
        assert_eq!(down.input.held_by(kbd2), vec![KEY_B.into()]);
        // the release from kbd2 ends the activation (nothing left held, no second run)
        push(&s1, &mut up, "-b", kbd2);
        let evs = up.emitter.take_output();
        assert_eq!(evs.len(), 1);
        feed(&s2, &mut down, evs);
        assert_eq!(fmt(&down.emitter.take_output()), "");
        assert!(down.active.is_empty() && down.input.held().is_empty());
    }

    #[test]
    fn virtual_modifier_layer_and_lifting() {
        let (s, mut e) = setup(&[("{&eng_nav}h", "=left"), ("x", "y")]);
        // the mapping consumes &eng_nav like ^h -> left consumes ctrl: lifted downstream while left is held
        assert_eq!(
            run(&s, &mut e, "+&eng_nav +h =h -h -&eng_nav"),
            "+&eng_nav -&eng_nav +left =left -left +&eng_nav -&eng_nav"
        );
        // exact semantics: x -> y doesn't fire while &eng_nav is held, x passes through unchanged
        assert_eq!(run(&s, &mut e, "+&eng_nav +x -x -&eng_nav"), "+&eng_nav +x -x -&eng_nav");
        assert_eq!(run(&s, &mut e, "+x -x"), "+y -y");
        assert_eq!(e.effective_mods(), ModifierSet::EMPTY);
    }

    #[test]
    fn unknown_virtual_modifiers_are_ignored_for_matching() {
        let (s, mut e) = setup(&[("x", "y"), ("^a", "b")]);
        crate::modifier::VirtualId::register(crate::modifier::VirtualKind::Modifier, "eng_other").unwrap();
        // this node's mappings never mention &eng_other: it passes through and doesn't block or lift anything
        assert_eq!(run(&s, &mut e, "+&eng_other +x -x"), "+&eng_other +y -y");
        assert_eq!(run(&s, &mut e, "+leftctrl +a -a -leftctrl"), "+left_ctrl -left_ctrl +b -b +left_ctrl -left_ctrl");
        // releasing it doesn't break out of anything
        assert_eq!(run(&s, &mut e, "+x -&eng_other -x"), "+y -&eng_other -y");
        assert!(e.effective_mods().is_empty());
    }

    #[test]
    fn hold_a_virtual_modifier() {
        let (s, mut e) = setup(&[("capslock", "={&eng_hold}")]);
        assert_eq!(run(&s, &mut e, "+capslock =capslock +a -a -capslock"), "+&eng_hold =&eng_hold +a -a -&eng_hold");
        // sequences: {&x down} stays held until {&x up}
        let (s, mut e) = setup(&[("f1", "{&eng_hold down}"), ("f2", "{&eng_hold up}")]);
        assert_eq!(run(&s, &mut e, "+f1 -f1 +a -a"), "+&eng_hold +a -a");
        assert_eq!(run(&s, &mut e, "+f2 -f2"), "-&eng_hold");
    }

    #[test]
    fn break_out_on_virtual_modifier_release() {
        let (s, mut e) = setup(&[("{&eng_brk}h", "=left")]);
        assert_eq!(run(&s, &mut e, "+&eng_brk +h"), "+&eng_brk -&eng_brk +left");
        // releasing &eng_brk while h is held releases left right away; h's later events are ignored
        assert_eq!(run(&s, &mut e, "-&eng_brk"), "-left");
        assert_eq!(run(&s, &mut e, "=h -h"), "");
        assert!(e.emitter.down().is_empty());
    }

    #[test]
    fn release_all_and_source_gone_release_virtual_modifiers() {
        let (s, mut e) = setup(&[("capslock", "={&eng_rel}")]);
        assert_eq!(run(&s, &mut e, "+capslock +&eng_rel2"), "+&eng_rel +&eng_rel2");
        e.release_all();
        assert_eq!(fmt(&e.emitter.take_output()), "-&eng_rel2 -&eng_rel");
        assert_eq!(run(&s, &mut e, "-capslock -&eng_rel2"), "");

        let dev = SourceId(31);
        assert_eq!(run_src(&s, &mut e, "+capslock +&eng_rel2 +a", dev), "+&eng_rel +&eng_rel2 +a");
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(e.source_gone(&s, dev, true));
        assert_eq!(fmt(&e.emitter.take_output()), "-a -&eng_rel -&eng_rel2");
        assert!(e.input.held().is_empty());
    }

    #[test]
    fn virtual_keys_are_keys() {
        let (s, mut e) = setup(&[("%eng_key", "=b"), ("{&eng_vk_nav}%eng_key", "c"), ("^%eng_key", "d")]);
        assert_eq!(run(&s, &mut e, "+%eng_key =%eng_key -%eng_key"), "+b =b -b");
        assert_eq!(
            run(&s, &mut e, "+&eng_vk_nav +%eng_key -%eng_key -&eng_vk_nav"),
            "+&eng_vk_nav -&eng_vk_nav +c -c +&eng_vk_nav -&eng_vk_nav"
        );
        assert_eq!(
            run(&s, &mut e, "+leftctrl +%eng_key -%eng_key -leftctrl"),
            "+left_ctrl -left_ctrl +d -d +left_ctrl -left_ctrl"
        );
        // unmapped: passes through like any key, and isn't a modifier
        let (s, mut e) = setup(&[("^a", "x")]);
        assert_eq!(run(&s, &mut e, "+%eng_key"), "+%eng_key");
        assert!(e.effective_mods().is_empty());
        assert_eq!(
            run(&s, &mut e, "+leftctrl +a -a -leftctrl -%eng_key"),
            "+left_ctrl -left_ctrl +x -x +left_ctrl -left_ctrl -%eng_key"
        );
    }

    #[test]
    fn wildcard_keeps_extra_modifiers_for_single_keys() {
        let (s, mut e) = setup(&[("*{&eng_w}h", "=left"), ("*j", "=down")]);
        // nothing extra held: like an exact mapping
        assert_eq!(run(&s, &mut e, "+&eng_w +h -h -&eng_w"), "+&eng_w -&eng_w +left -left +&eng_w -&eng_w");
        // shift held: shift+left; only the required &eng_w is lifted
        assert_eq!(
            run(&s, &mut e, "+leftshift +&eng_w +h -h -&eng_w -leftshift"),
            "+left_shift +&eng_w -&eng_w +left -left +&eng_w -&eng_w -left_shift"
        );
        // no requirement at all
        assert_eq!(
            run(&s, &mut e, "+j -j +rightalt +leftctrl +j -j -leftctrl -rightalt"),
            "+down -down +right_alt +left_ctrl +down -down -left_ctrl -right_alt"
        );
    }

    #[test]
    fn wildcard_sequences_lift_extra_modifiers() {
        let (s, mut e) = setup(&[("*{&eng_ws}t", "hi")]);
        assert_eq!(
            run(&s, &mut e, "+leftctrl +&eng_ws +t -t -&eng_ws -leftctrl"),
            "+left_ctrl +&eng_ws -left_ctrl -&eng_ws +h -h +i -i +left_ctrl +&eng_ws -&eng_ws -left_ctrl"
        );
    }

    #[test]
    fn exact_wins_then_most_specific_wildcard() {
        let (s, mut e) =
            setup(&[("*h", "=a"), ("*{&eng_p}h", "=b"), ("*{&eng_p}^h", "=c"), ("{&eng_p}h", "=d"), ("+h", "=e")]);
        assert_eq!(run(&s, &mut e, "+h -h"), "+a -a");
        assert_eq!(run(&s, &mut e, "+&eng_p +h -h"), "+&eng_p -&eng_p +d -d +&eng_p");
        assert_eq!(run(&s, &mut e, "+leftalt +h -h -leftalt"), "+left_alt -&eng_p +b -b +&eng_p -left_alt");
        assert_eq!(
            run(&s, &mut e, "+leftctrl +leftalt +h -h -leftalt -leftctrl -&eng_p"),
            "+left_ctrl +left_alt -left_ctrl -&eng_p +c -c +left_ctrl +&eng_p -left_alt -left_ctrl -&eng_p"
        );
        // exact +h beats *h
        assert_eq!(
            run(&s, &mut e, "+leftshift +h -h -leftshift"),
            "+left_shift -left_shift +e -e +left_shift -left_shift"
        );
    }

    #[test]
    fn wildcard_keeps_holding_through_extra_modifier_changes() {
        let (s, mut e) = setup(&[("*{&eng_h}h", "=left"), ("{&eng_h}x", "=y")]);
        assert_eq!(run(&s, &mut e, "+&eng_h +h"), "+&eng_h -&eng_h +left");
        // a modifier the pattern doesn't require, pressed and released while held, is passed through
        assert_eq!(run(&s, &mut e, "+leftshift =h"), "+left_shift =left");
        assert_eq!(run(&s, &mut e, "-leftshift"), "-left_shift");
        // the lifted virtual modifier is restored with the release, then released
        assert_eq!(run(&s, &mut e, "-h -&eng_h"), "-left +&eng_h -&eng_h");
        assert!(e.emitter.down().is_empty());
        // exact mappings break out too
        assert_eq!(run(&s, &mut e, "+&eng_h +x -&eng_h =x -x"), "+&eng_h -&eng_h +y -y");
        assert!(e.emitter.down().is_empty());
    }

    #[test]
    fn wildcard_breaks_out_when_a_required_modifier_is_released() {
        let (s, mut e) = setup(&[("*{&eng_b}h", "=left"), ("*^j", "=down")]);
        assert_eq!(run(&s, &mut e, "+&eng_b +h"), "+&eng_b -&eng_b +left");
        assert_eq!(run(&s, &mut e, "-&eng_b"), "-left");
        assert_eq!(run(&s, &mut e, "=h -h"), "");
        assert!(e.emitter.down().is_empty());
        assert_eq!(run(&s, &mut e, "+leftctrl +j"), "+left_ctrl -left_ctrl +down");
        assert_eq!(run(&s, &mut e, "-leftctrl =j -j"), "-down");
        assert!(e.emitter.down().is_empty());
    }

    #[test]
    fn wildcard_trigger_string() {
        let (s, mut e) = setup(&[("*{&eng_t}h", "=left")]);
        run(&s, &mut e, "+&eng_t +h");
        let snap = e.snapshot(0, NodeExtra::None);
        let h = snap.active.iter().find(|a| a.key == Key::from(KEY_H)).unwrap();
        assert_eq!(h.trigger().as_deref(), Some("*{&eng_t}h"));
    }

    fn traced(s: &Arc<NodeShared<MapperTable>>, e: &mut KeyEngine, input: &str) -> (String, Vec<String>) {
        e.emitter.trace = Some(Box::default());
        let out = run(s, e, input);
        (out, e.emitter.trace.take().unwrap().notes)
    }

    #[test]
    fn trace_notes() {
        let (s, mut e) = setup(&[("^a", "b"), ("x", "hello")]);
        assert!(run(&s, &mut e, "+q -q") == "+q -q" && e.emitter.trace.is_none(), "no notes unless tracing");
        assert_eq!(traced(&s, &mut e, "+leftctrl").1, ["no mapping: passthrough"]);
        assert_eq!(traced(&s, &mut e, "+a").1, ["mapping \"^a\": hold b"]);
        let (out, notes) = traced(&s, &mut e, "-leftctrl");
        assert_eq!(out, "-b");
        assert_eq!(notes, ["passthrough", "break-out of mapping \"^a\" (its modifiers changed)"]);
        assert_eq!(
            traced(&s, &mut e, "-a").1,
            ["swallowed: held across reset()/release_all() or a break-out, ignored until released"]
        );
        assert_eq!(traced(&s, &mut e, "-a").1, ["ignored: not pressed on this node"]);
        assert_eq!(traced(&s, &mut e, "+x").1, ["mapping \"x\": sequence"]);
        assert_eq!(traced(&s, &mut e, "-x").1, ["mapping \"x\""]);
    }

    /// The snapshot keeps raw (source, key) and (activation, key) pairs; the read side sorts, groups and formats.
    #[test]
    fn snapshot_views() {
        let names = |keys: &[Key]| keys.iter().map(|k| k.canonical_name()).collect::<Vec<_>>().join(" ");
        let (kbd1, kbd2) = (SourceId(20), SourceId(21));
        let (s, mut e) = setup(&[("^a", "b"), ("c", "xy"), ("{f13}", "{f14}")]);
        run_src(&s, &mut e, "+c +f13", kbd2);
        run_src(&s, &mut e, "+leftctrl +a", kbd1);
        run_src(&s, &mut e, "+leftctrl", kbd2);
        let snap = e.snapshot(7, NodeExtra::None);
        assert_eq!(snap.seq, 7);
        assert_eq!(names(&snap.pressed_keys()), "left_ctrl a c f13");
        assert_eq!(snap.pressed_keys(), e.input.held());
        let by_source: Vec<(SourceId, String)> =
            snap.pressed_by_source().iter().map(|(s, keys)| (*s, names(keys))).collect();
        assert_eq!(by_source, vec![(kbd1, "left_ctrl a".to_string()), (kbd2, "left_ctrl c f13".to_string())]);
        assert!(snap.is_pressed(&KEY_F13.into()) && !snap.is_pressed(&KEY_B.into()));
        // in activation order (by id: presses this close together can share a timestamp)
        let mut sorted: Vec<&ActiveInfo> = snap.active.iter().collect();
        sorted.sort_by_key(|a| a.id);
        let active: Vec<(String, Option<String>, &str, String)> =
            sorted.iter().map(|a| (a.key.canonical_name(), a.trigger(), a.kind, names(&snap.outputs_of(a)))).collect();
        let s = |x: &str| x.to_string();
        assert_eq!(
            active,
            vec![
                (s("c"), Some(s("c")), "consumed", s("")),
                (s("f13"), Some(s("{f13}")), "hold", s("f14")),
                (s("left_ctrl"), None, "passthrough", s("left_ctrl")),
                (s("a"), Some(s("^a")), "hold", s("b")),
                (s("left_ctrl"), None, "passthrough", s("left_ctrl")),
            ]
        );
        for a in &snap.active {
            assert_eq!(snap.outputs_of(a), e.emitter.held_by(HolderId::Activation(a.id)));
        }
    }

    #[test]
    fn down_only_mapping_swallows_up() {
        let (s, mut e) = setup(&[("a down", "x")]);
        assert_eq!(run(&s, &mut e, "+a =a -a"), "+x -x");
    }
}
