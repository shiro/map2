use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use pyo3::prelude::*;

use super::callback::{self, CallInfo, Callback, CallbackReturn, parse_anyhow_to_py};
use super::mapper::{node_name, transformer_from};
use super::mapping_functions::*;
use super::routing::*;
use super::shell::{MappingTable, NodeCore, NodeShared, edit, spawn_task, start_timer};
use super::state::*;
use crate::event::InputEvent;
use crate::node_util::lock;
use crate::*;

static ID_COUNTER: AtomicU32 = AtomicU32::new(0);

/// Upper bound for `timeout` (longer windows delay every chord key that doesn't end up in a chord).
const MAX_TIMEOUT: i64 = 1000;

#[derive(Clone)]
pub struct Chord {
    pub action: RuntimeAction,
    /// display name, e.g. "a+b" (keys in mapping order)
    pub name: String,
}

#[derive(Default, Clone)]
pub struct ChordTable {
    /// sorted key set -> chord
    pub mappings: HashMap<Vec<Key>, Chord>,
}

impl ChordTable {
    fn chorded(&self, key: &Key) -> bool {
        self.mappings.keys().any(|ks| ks.contains(key))
    }

    /// Some mapping has `set` as a strict subset.
    fn has_superset(&self, set: &[Key]) -> bool {
        self.mappings.keys().any(|ks| ks.len() > set.len() && set.iter().all(|k| ks.contains(k)))
    }
}

impl MappingTable for ChordTable {}

pub type ChordMapperLink = NodeShared<ChordTable>;

/// Maps chords (keys pressed together within `timeout` milliseconds, default 50) to sequences or callbacks. Keys that don't
/// form a chord pass through. Chord callbacks are called once when the chord fires, as `callback(chord, state)`, e.g.
/// `("j+k", "down")`.
///
/// `ChordMapper(*, name=None, model=None, layout=None, variant=None, options=None, timeout=50)`.
#[pyclass(weakref, module = "map2")]
pub struct ChordMapper {
    pub link: Arc<ChordMapperLink>,
}

fn sorted(keys: &[Key]) -> Vec<Key> {
    let mut v = keys.to_vec();
    v.sort();
    v.dedup();
    v
}

#[derive(Default)]
struct ChordCore {
    input: InputTracker,
    emitter: Emitter,
    script: ScriptHolds,
    /// held chord-candidate keys in press order (pending or consumed)
    stack: Vec<Key>,
    /// keys that fired a chord (or are ignored after a reset); their repeat/up are swallowed
    consumed: HashSet<Key>,
    /// passthrough holds: key -> holder id
    held: HashMap<Key, u64>,
    next_id: u64,
    timer_id: u64,
    timer_running: bool,
    /// source of the latest key event; a chord timeout's output is attributed to it
    key_src: SourceId,
    timeout: Duration,
}

impl ChordCore {
    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn pending(&self) -> Vec<Key> {
        self.stack.iter().filter(|k| !self.consumed.contains(k)).copied().collect()
    }

    fn press_through(&mut self, key: Key) {
        let id = self.new_id();
        self.held.insert(key, id);
        self.emitter.press(HolderId::Activation(id), key);
    }

    fn release_through(&mut self, key: Key) {
        if let Some(id) = self.held.remove(&key) {
            self.emitter.release(HolderId::Activation(id), key);
        }
    }

    fn tap(&mut self, key: Key) {
        // a plain press/release keeps whatever modifiers the user holds (emit_seq would lift them)
        let id = self.new_id();
        self.emitter.press(HolderId::Activation(id), key);
        self.emitter.release(HolderId::Activation(id), key);
    }

    fn cancel_timer(&mut self) {
        self.timer_id += 1;
        self.timer_running = false;
    }

    fn start_timer(&mut self, shared: &Arc<ChordMapperLink>) {
        self.timer_id += 1;
        self.timer_running = true;
        start_timer(&shared.tx, self.timeout, self.timer_id, self.emitter.hop);
    }

    /// Pending keys become ordinary held keys (pressed downstream); the stack is cleared.
    fn flush_as_presses(&mut self) {
        for k in self.pending() {
            self.press_through(k);
        }
        self.stack.clear();
    }

    /// Pending keys are typed as taps and their later release is swallowed; the stack is cleared.
    fn flush_as_taps(&mut self) {
        for k in self.pending() {
            self.tap(k);
            self.consumed.insert(k);
        }
        self.stack.clear();
    }

    async fn call(&mut self, shared: &Arc<ChordMapperLink>, cb: &Arc<Callback>, name: &str, state: &'static str) {
        let hop = self.emitter.hop;
        shared.flush(self.emitter.output_mut(), hop.saturating_add(1));
        let info = CallInfo {
            node_name: shared.name.clone(),
            key: name.to_string(),
            state,
            value: None,
            extra: vec![("chord", name.to_string())],
            hop,
        };
        if let CallbackReturn::Seq(seq) = callback::call(cb.clone(), info, shared.transformer.clone()).await {
            self.emitter.emit_seq(&seq);
        }
    }

    async fn fire(&mut self, shared: &Arc<ChordMapperLink>, set: &[Key], chord: Chord) {
        self.cancel_timer();
        self.emitter.note(|| format!("chord \"{}\" fired", chord.name));
        for k in set {
            self.consumed.insert(*k);
        }
        match chord.action {
            RuntimeAction::ActionSequence(seq) => self.emitter.emit_seq(&seq),
            RuntimeAction::PythonCallback(cb) => self.call(shared, &cb, &chord.name, "down").await,
            RuntimeAction::Hold(dst) => self.emitter.emit_seq(&[
                KeyActionWithMods::new(dst.key, 1, dst.modifiers),
                KeyActionWithMods::new(dst.key, 0, dst.modifiers),
            ]),
            RuntimeAction::NOP => {}
        }
    }

    /// Decides what to do with the current stack after a chord key went down.
    async fn evaluate(&mut self, shared: &Arc<ChordMapperLink>, new_key: Key) {
        let set = sorted(&self.stack);
        let (exact, superset, overlap) = {
            let table = lock(&shared.table);
            let exact = table.mappings.get(&set).cloned();
            let superset = table.has_superset(&set);
            // overlap: dropping an already consumed key gives a chord with the new key
            let overlap = if exact.is_none() {
                self.stack.iter().filter(|k| self.consumed.contains(k) && **k != new_key).find_map(|c| {
                    let sub: Vec<Key> = set.iter().filter(|k| *k != c).copied().collect();
                    table.mappings.get(&sub).cloned().map(|chord| (*c, sub, chord))
                })
            } else {
                None
            };
            (exact, superset, overlap)
        };
        match (exact, overlap) {
            (Some(chord), _) if !superset => self.fire(shared, &set, chord).await,
            (None, Some((dropped, sub, chord))) => {
                self.stack.retain(|k| *k != dropped);
                self.fire(shared, &sub, chord).await;
            }
            _ if superset || self.pending().len() == 1 => {
                self.emitter.note(|| "held back: waiting for a chord".to_string());
                self.start_timer(shared)
            }
            _ => {
                // no chord can come out of this
                self.cancel_timer();
                self.emitter.note(|| "no chord matches: typed as taps".to_string());
                self.flush_as_taps();
            }
        }
    }

    async fn on_timeout(&mut self, shared: &Arc<ChordMapperLink>) {
        self.timer_running = false;
        self.emitter.note(|| "chord timeout".to_string());
        self.decide(shared).await;
    }

    /// Ends the wait for more keys: a complete chord fires, otherwise the pending keys are typed.
    async fn decide(&mut self, shared: &Arc<ChordMapperLink>) {
        let set = sorted(&self.stack);
        let chord = lock(&shared.table).mappings.get(&set).cloned();
        if let Some(chord) = chord
            && !self.pending().is_empty()
        {
            self.fire(shared, &set, chord).await;
            return;
        }
        if self.pending().len() == 1 {
            self.flush_as_presses();
        } else {
            self.flush_as_taps();
        }
    }

    async fn on_key(&mut self, shared: &Arc<ChordMapperLink>, src: SourceId, key: Key, value: i32) {
        let edge = self.input.update(src, key, value);
        if edge == Edge::Spurious {
            return;
        }
        if key.is_modifier() {
            // the pending keys were pressed before this change: they go out first, with the modifiers held then
            if edge != Edge::Inner && !self.pending().is_empty() {
                self.cancel_timer();
                self.emitter.note(|| "modifier changed: no longer waiting for a chord".to_string());
                self.decide(shared).await;
            }
            match value {
                1 => {
                    if edge == Edge::Press {
                        self.press_through(key)
                    }
                }
                0 => {
                    if edge == Edge::Release {
                        self.release_through(key)
                    }
                }
                _ => self.emitter.repeat(key),
            }
            return;
        }
        match value {
            1 => {
                if edge != Edge::Press {
                    return;
                }
                let chorded = lock(&shared.table).chorded(&key);
                let others_on_stack =
                    self.input.held().iter().filter(|k| **k != key && !k.is_modifier()).all(|k| self.stack.contains(k));
                if chorded && others_on_stack {
                    if !self.stack.contains(&key) {
                        self.stack.push(key);
                    }
                    self.cancel_timer();
                    self.evaluate(shared, key).await;
                } else {
                    self.cancel_timer();
                    self.flush_as_presses();
                    self.press_through(key);
                }
            }
            0 => {
                if edge != Edge::Release {
                    return;
                }
                if let Some(pos) = self.stack.iter().position(|k| *k == key) {
                    if !self.consumed.contains(&key) {
                        // a quick tap of an exact chord that also has a larger chord: fire it now
                        let set = sorted(&self.stack);
                        let chord = lock(&shared.table).mappings.get(&set).cloned();
                        if let Some(chord) = chord {
                            self.fire(shared, &set, chord).await;
                        }
                    }
                    self.stack.remove(pos);
                    if !self.consumed.remove(&key) {
                        // released before the chord was decided: it was a plain tap; the pending keys pressed before
                        // it go out first
                        self.cancel_timer();
                        let earlier: Vec<Key> =
                            self.stack[..pos].iter().filter(|k| !self.consumed.contains(k)).copied().collect();
                        self.stack.retain(|k| !earlier.contains(k));
                        for k in earlier {
                            self.press_through(k);
                        }
                        self.tap(key);
                        if !self.pending().is_empty() {
                            self.start_timer(shared);
                        }
                    }
                } else if self.consumed.remove(&key) {
                    // part of a fired chord
                } else {
                    self.cancel_timer();
                    self.flush_as_taps();
                    self.release_through(key);
                }
            }
            _ => {
                if self.consumed.contains(&key) || !self.stack.is_empty() {
                    return;
                }
                self.emitter.repeat(key);
            }
        }
    }
}

impl NodeCore for ChordCore {
    type Table = ChordTable;
    const KIND: &'static str = "ChordMapper";

    fn emitter(&mut self) -> &mut Emitter {
        &mut self.emitter
    }

    fn handle<'a>(&'a mut self, shared: &'a Arc<ChordMapperLink>, msg: NodeMsg) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            match msg {
                NodeMsg::Event(InputEvent::Raw(ev), src) => {
                    self.emitter.source = src;
                    match Key::from_key_event(&ev.event_code) {
                        Some(key) => {
                            self.key_src = src;
                            self.on_key(shared, src, key, ev.value).await;
                            self.emitter.settle();
                        }
                        None => self.emitter.passthrough_other(ev),
                    }
                }
                NodeMsg::Unlinked(key, src) => {
                    self.emitter.source = src;
                    self.on_key(shared, src, key, 0).await;
                    self.emitter.settle();
                }
                NodeMsg::Handover(key, from, to) => {
                    self.input.handover(key, from, to);
                }
                NodeMsg::SourceClosing(_) => {}
                NodeMsg::SourceGone(src) => {
                    self.emitter.source = src;
                    for key in self.input.held_by(src) {
                        self.on_key(shared, src, key, 0).await;
                    }
                    self.input.drop_source(src);
                    self.emitter.settle();
                    let input = &self.input;
                    self.emitter.source_gone(src, |k| input.successor(k));
                    if self.key_src == src {
                        self.key_src = SourceId::SCRIPT;
                    }
                }
                NodeMsg::Control(Control::Timer(id), _) => {
                    if id == self.timer_id && self.timer_running {
                        self.emitter.source = self.key_src;
                        self.on_timeout(shared).await;
                        self.emitter.settle();
                    }
                }
                NodeMsg::Control(c, _) => {
                    self.emitter.source = SourceId::SCRIPT;
                    match c {
                        Control::Reset | Control::ReleaseAll => {
                            let reset = matches!(c, Control::Reset);
                            self.emitter.release_all();
                            self.script.clear();
                            self.held.clear();
                            if reset {
                                // pending keys are dropped (never emitted); release_all keeps them and their timer
                                self.cancel_timer();
                                self.stack.clear();
                            }
                            // everything still held (but not pending) is ignored until released; modifiers always
                            // pass through, so they never need to be listed
                            for k in self.input.held() {
                                if !k.is_modifier() && (reset || !self.stack.contains(&k)) {
                                    self.consumed.insert(k);
                                }
                            }
                        }
                        Control::Press(..) | Control::Release(..) | Control::Tap(..) | Control::EmitSeq(..) => {
                            self.script.control(&mut self.emitter, &c)
                        }
                        Control::Sync | Control::Timer(_) | Control::Interrupt => {}
                    }
                }
            }
        })
    }

    fn changes_state(&self, msg: &NodeMsg) -> bool {
        !is_passthrough_event(msg)
    }

    fn snapshot(&self, seq: u64) -> NodeSnapshot {
        let mut consumed: Vec<Key> = self.consumed.iter().copied().collect();
        consumed.sort();
        NodeSnapshot {
            seq,
            pressed: self.input.pairs(),
            modifiers: self.input.held_modifiers(),
            output: self.emitter.down(),
            active: vec![],
            outputs: vec![],
            extra: NodeExtra::Chord { pending: self.pending(), consumed },
        }
    }

    fn output(&mut self) -> &mut Vec<(EvdevInputEvent, SourceId)> {
        self.emitter.output_mut()
    }

    fn take_handovers(&mut self) -> Vec<(Key, SourceId, SourceId)> {
        self.emitter.take_handovers()
    }

    fn recover(&mut self) {
        self.cancel_timer();
        self.flush_as_presses();
        self.emitter.settle();
    }
}

fn make_handle(py: Python, link: Arc<ChordMapperLink>) -> PyResult<PyObject> {
    Ok(Py::new(py, ChordMapper { link })?.into_any())
}

crate::node_pymethods! {
#[pymethods]
impl ChordMapper {
    #[new]
    #[pyo3(signature = (*, name = None, model = None, layout = None, variant = None, options = None, timeout = 50))]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        py: Python,
        name: Option<String>,
        model: Option<String>,
        layout: Option<String>,
        variant: Option<String>,
        options: Option<String>,
        timeout: i64,
    ) -> PyResult<Py<Self>> {
        if !(1..=MAX_TIMEOUT).contains(&timeout) {
            return Err(pyo3::exceptions::PyValueError::new_err(format!(
                "timeout must be between 1 and {MAX_TIMEOUT} (milliseconds), got {timeout}"
            )));
        }
        let name = node_name(name, "ChordMapper", &ID_COUNTER);
        let transformer = transformer_from(model, layout, variant, options)?;
        let (link, rx) = ChordMapperLink::new(name, transformer, make_handle);
        spawn_task(&link, rx, ChordCore { timeout: Duration::from_millis(timeout as u64), ..Default::default() });
        super::shell::register_node(Arc::downgrade(&link) as std::sync::Weak<dyn super::shell::ControlTarget>);
        let obj = Py::new(py, ChordMapper { link: link.clone() })?;
        link.set_handle(py, obj.bind(py).as_any());
        Ok(obj)
    }

    /// Map a chord (2 or more plain keys, e.g. `["j", "k"]`) to a key sequence string or a callable
    /// `callback(chord, state)`.
    #[pyo3(signature = (keys, to, /))]
    pub fn map(&self, keys: Vec<String>, to: &Bound<PyAny>) -> PyResult<()> {
        let keys = keys
            .iter()
            .map(|x| parse_key(x, Some(&self.link.transformer)).map_err(parse_anyhow_to_py))
            .collect::<PyResult<Vec<_>>>()?;
        let set = sorted(&keys);
        if set.len() < 2 {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "a chord needs at least 2 different keys, e.g. map([\"j\", \"k\"], ...)",
            ));
        }
        if set.iter().any(|k| k.is_modifier()) {
            return Err(pyo3::exceptions::PyValueError::new_err("modifier keys can't be part of a chord"));
        }
        let action = match parse_destination(to, &self.link.transformer)? {
            Destination::Seq(seq) => RuntimeAction::ActionSequence(seq.to_key_actions_with_mods().into()),
            Destination::Callback(cb) => RuntimeAction::PythonCallback(cb),
        };
        warn_literal_destination(to, "ChordMapper.map(...)")?;
        let name = keys.iter().map(|k| k.canonical_name()).collect::<Vec<_>>().join("+");
        drop(edit(&self.link.table, |t| t.mappings.insert(set, Chord { action, name })));
        Ok(())
    }

    /// Mapping snapshot (see `Mapper.snapshot`).
    #[pyo3(signature = (existing = None))]
    pub fn snapshot(&self, existing: Option<&ChordMapperSnapshot>) -> Option<ChordMapperSnapshot> {
        if let Some(existing) = existing {
            drop(edit(&self.link.table, |t| std::mem::replace(t, existing.table.clone())));
            return None;
        }
        Some(ChordMapperSnapshot { table: lock(&self.link.table).clone() })
    }
}
}

/// Opaque mapping snapshot returned by `ChordMapper.snapshot()`.
#[pyclass(module = "map2", name = "ChordMapperSnapshot")]
#[derive(Clone)]
pub struct ChordMapperSnapshot {
    table: ChordTable,
}
