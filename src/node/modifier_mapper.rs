use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use pyo3::prelude::*;

use super::callback::{self, CallInfo, Callback, CallbackReturn, parse_anyhow_to_py};
use super::engine::{KeyEngine, KeyTable, ModifierScope, callback_key_name, lookup_plan, matching_view, state_name};
use super::mapper::{node_name, transformer_from};
use super::mapping_functions::*;
use super::routing::*;
use super::shell::{MappingTable, NodeCore, NodeShared, edit, spawn_task, start_timer};
use super::state::*;
use crate::event::InputEvent;
use crate::modifier::{Modifier, ModifierSet};
use crate::node_util::lock;
use crate::*;

static ID_COUNTER: AtomicU32 = AtomicU32::new(0);

#[derive(Default, Clone)]
pub struct ModifierMapperTable {
    pub mappings: Mappings,
    pub click_action: Option<RuntimeAction>,
    pub fallback_handler: Option<Arc<Callback>>,
}

impl MappingTable for ModifierMapperTable {}

impl KeyTable for ModifierMapperTable {
    fn mappings(&self) -> &Mappings {
        &self.mappings
    }
    fn fallback(&self) -> Option<Arc<Callback>> {
        self.fallback_handler.clone()
    }
}

pub type ModifierMapperLink = NodeShared<ModifierMapperTable>;

/// Turns a key into a custom modifier: while the trigger key is held, other keys use this node's mappings; keys
/// pressed while it is up pass through. Tapping the trigger alone runs the click action (by default it types the
/// trigger key itself). Regular and virtual modifiers always pass through and don't cancel the tap.
///
/// With `hold=` the trigger is a dual-role key: when a key without a mapping in this node is pressed while the
/// trigger is held, the trigger starts acting as `hold` (pressed downstream until the trigger is released) and the
/// key is forwarded, so `ModifierMapper("capslock", hold="left_ctrl")` is escape-or-ctrl with `map_click("{esc}")`.
/// Explicit mappings still win and run without `hold`; with a fallback handler set, `hold` is never engaged by a key
/// (only by `hold_after`).
///
/// `ModifierMapper(key, *, hold=None, hold_after=None, tap_duration=50, name=None, model=None, layout=None,
/// variant=None, options=None, modifier_scope="shared")`: `key` is the trigger key (a plain key such as `"tab"`,
/// `"capslock"` or `"%layer"`); `hold` a single key (also a virtual modifier such as `"&nav"`); `hold_after` makes
/// the trigger act as `hold` after being held that long on its own; `tap_duration` is how long the default click
/// holds the trigger key down; see `Mapper` for the other arguments.
#[pyclass(weakref, module = "map2")]
pub struct ModifierMapper {
    pub link: Arc<ModifierMapperLink>,
}

struct ModifierMapperCore {
    engine: KeyEngine,
    trigger: Key,
    trigger_down: bool,
    tap_pending: bool,
    timer_id: u64,
    tap_key_held: bool,
    /// sources that are ending: their releases are synthetic and never count as a tap
    closing: Vec<SourceId>,
    /// `hold=`: the key the trigger acts as once another (unmapped) key is pressed while it is held
    hold: Option<Key>,
    /// `hold_after=`: the trigger also becomes `hold` after being held this long on its own
    hold_after: Option<Duration>,
    /// `hold` is pressed downstream (by [`HolderId::DualRole`])
    holding: bool,
    /// id of the pending `hold_after` timer
    hold_timer: Option<u64>,
    /// `tap_duration=`: how long the default click holds the trigger key down
    tap_duration: Duration,
}

impl ModifierMapperCore {
    /// The trigger starts acting as its `hold` key: press it downstream (once) and cancel the tap.
    async fn engage_hold(&mut self, shared: &Arc<ModifierMapperLink>) {
        let Some(hold) = self.hold else { return };
        self.tap_pending = false;
        self.hold_timer = None;
        if self.holding {
            return;
        }
        // mapped keys run without `hold`: layer outputs that are still held (`h -> {left}`) are released first
        // (their repeats stop) instead of picking up the hold key
        self.engine.break_out_holds(shared).await;
        self.holding = true;
        self.engine.lifted =
            Modifier::from_key(&hold).map(|m| ModifierSet::EMPTY.with(m)).unwrap_or(ModifierSet::EMPTY);
        self.engine.emitter.press(HolderId::DualRole, hold);
        self.engine.emitter.settle();
    }

    /// Release the `hold` key (if the trigger acts as it) and cancel a pending `hold_after` timer.
    fn release_hold(&mut self) {
        self.hold_timer = None;
        if std::mem::take(&mut self.holding) {
            self.engine.lifted = ModifierSet::EMPTY;
            if let Some(hold) = self.hold {
                self.engine.emitter.release(HolderId::DualRole, hold);
            }
        }
    }

    /// Whether this node handles `key` itself while the trigger is held (an explicit mapping or the fallback
    /// handler), in which case it doesn't engage `hold`.
    fn handled_by_layer(&self, shared: &Arc<ModifierMapperLink>, src: SourceId, key: Key) -> bool {
        let table = lock(&shared.table);
        let eff = matching_view(&table.mappings, self.engine.effective_mods_in(self.engine.scope.key(src)));
        table.fallback_handler.is_some() || lookup_plan(&table.mappings, key, eff).is_some()
    }

    fn release_tap(&mut self) {
        if self.tap_key_held {
            self.tap_key_held = false;
            self.engine.emitter.release(HolderId::Detached, self.trigger);
        }
    }

    async fn run(&mut self, shared: &Arc<ModifierMapperLink>, action: RuntimeAction, value: i32) {
        match action {
            RuntimeAction::NOP => {}
            RuntimeAction::ActionSequence(seq) => self.engine.emitter.emit_seq(&seq),
            RuntimeAction::Hold(dst) => self.engine.emitter.emit_seq(&[
                KeyActionWithMods::new(dst.key, 1, dst.modifiers),
                KeyActionWithMods::new(dst.key, 0, dst.modifiers),
            ]),
            RuntimeAction::PythonCallback(cb) => {
                let hop = self.engine.emitter.hop;
                shared.flush(self.engine.emitter.output_mut(), hop.saturating_add(1));
                let info = CallInfo {
                    node_name: shared.name.clone(),
                    key: callback_key_name(
                        &self.trigger,
                        self.engine.input.held_modifiers().hardware(),
                        &shared.transformer,
                    ),
                    state: state_name(value),
                    value: None,
                    extra: vec![],
                    hop,
                };
                match callback::call(cb, info, shared.transformer.clone()).await {
                    CallbackReturn::Seq(seq) => self.engine.emitter.emit_seq(&seq),
                    // forwarding the trigger itself isn't meaningful here
                    CallbackReturn::PassThrough | CallbackReturn::Nothing => {}
                }
            }
        }
    }

    /// `unplugged`: the release is synthetic (the source or the link to it disappeared) and never counts as a tap.
    async fn handle_trigger(&mut self, shared: &Arc<ModifierMapperLink>, src: SourceId, value: i32, unplugged: bool) {
        self.engine.emitter.source = src;
        let edge = self.engine.input.update(src, self.trigger, value);
        // the trigger counts as held while any source holds it: only the first press and the last release act
        if !matches!((value, edge), (1, Edge::Press) | (0, Edge::Release)) {
            return;
        }
        match value {
            1 => {
                self.trigger_down = true;
                // (a second source pressing the trigger while it acts as `hold` doesn't bring the tap back)
                self.tap_pending = !self.holding;
                if let (Some(_), Some(delay), false) = (self.hold, self.hold_after, self.holding) {
                    self.timer_id += 1;
                    self.hold_timer = Some(self.timer_id);
                    start_timer(&shared.tx, delay, self.timer_id, self.engine.emitter.hop);
                }
                let action = lock(&shared.table)
                    .mappings
                    .get(&KeyActionWithMods::new(self.trigger, 1, crate::modifier::ModifierPattern::EMPTY))
                    .cloned();
                if let Some(action) = action {
                    self.run(shared, action, 1).await;
                }
            }
            0 => {
                if !std::mem::take(&mut self.trigger_down) {
                    return; // held across a reset: its release is ignored
                }
                self.release_hold();
                let (action, click) = {
                    let table = lock(&shared.table);
                    (
                        table
                            .mappings
                            .get(&KeyActionWithMods::new(self.trigger, 0, crate::modifier::ModifierPattern::EMPTY))
                            .cloned(),
                        table.click_action.clone(),
                    )
                };
                if let Some(action) = action {
                    self.run(shared, action, 0).await;
                }
                if std::mem::take(&mut self.tap_pending) && !unplugged {
                    match click {
                        Some(click) => self.run(shared, click, 0).await,
                        None => {
                            // tap the trigger key itself, held briefly so applications register it
                            self.release_tap();
                            self.engine.emitter.press(HolderId::Detached, self.trigger);
                            self.tap_key_held = true;
                            self.timer_id += 1;
                            start_timer(&shared.tx, self.tap_duration, self.timer_id, self.engine.emitter.hop);
                        }
                    }
                }
            }
            // repeats of the trigger do nothing (and don't cancel the pending tap)
            _ => {}
        }
        self.engine.emitter.settle();
    }
}

impl NodeCore for ModifierMapperCore {
    type Table = ModifierMapperTable;
    const KIND: &'static str = "ModifierMapper";

    fn emitter(&mut self) -> &mut Emitter {
        &mut self.engine.emitter
    }

    fn handle<'a>(&'a mut self, shared: &'a Arc<ModifierMapperLink>, msg: NodeMsg) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            match msg {
                NodeMsg::Event(InputEvent::Raw(ev), src) => match Key::from_key_event(&ev.event_code) {
                    Some(key) => {
                        // a pending tap of the trigger is released before anything else happens
                        if self.tap_key_held {
                            self.timer_id += 1;
                            self.release_tap();
                        }
                        if key == self.trigger {
                            let unplugged = self.closing.contains(&src);
                            self.handle_trigger(shared, src, ev.value, unplugged).await;
                            return;
                        }
                        if ev.value == 1 && self.trigger_down && !key.is_modifier() {
                            self.tap_pending = false;
                            if self.hold.is_some() && !self.holding && !self.handled_by_layer(shared, src, key) {
                                self.engine.emitter.source = src;
                                self.engage_hold(shared).await;
                            }
                        }
                        let enabled = self.trigger_down;
                        self.engine.handle_key(shared, src, key, ev.value, enabled).await;
                    }
                    None => {
                        self.engine.emitter.source = src;
                        self.engine.emitter.passthrough_other(ev)
                    }
                },
                NodeMsg::Unlinked(key, src) if key == self.trigger => self.handle_trigger(shared, src, 0, true).await,
                NodeMsg::Unlinked(key, src) => {
                    self.engine.handle_key(shared, src, key, 0, self.trigger_down).await;
                }
                NodeMsg::Handover(key, from, to) => self.engine.handover(key, from, to),
                NodeMsg::SourceClosing(src) => self.closing.push(src),
                NodeMsg::SourceGone(src) => {
                    self.closing.retain(|s| *s != src);
                    if self.engine.input.held_by(src).contains(&self.trigger) {
                        self.handle_trigger(shared, src, 0, true).await;
                    }
                    let enabled = self.trigger_down;
                    self.engine.source_gone(shared, src, enabled).await;
                }
                NodeMsg::Control(Control::Timer(id), _) => {
                    if self.hold_timer == Some(id) {
                        self.hold_timer = None;
                        if self.trigger_down && self.tap_pending {
                            self.engage_hold(shared).await;
                        }
                    } else if id == self.timer_id {
                        self.release_tap();
                    }
                }
                NodeMsg::Control(Control::Interrupt, _) => {
                    // the same as an unmapped key pressed while the trigger is held
                    if self.trigger_down {
                        self.tap_pending = false;
                        if self.hold.is_some() && !self.holding {
                            self.engine.emitter.source = SourceId::SCRIPT;
                            self.engage_hold(shared).await;
                        }
                    }
                }
                NodeMsg::Control(c, _) => {
                    if matches!(c, Control::Reset | Control::ReleaseAll) {
                        self.tap_key_held = false;
                        // the engine releases everything downstream, including `hold`; while the trigger stays
                        // held, the next unmapped key engages `hold` again (like the layer stays active)
                        self.holding = false;
                        self.hold_timer = None;
                        self.engine.lifted = ModifierSet::EMPTY;
                    }
                    if matches!(c, Control::Reset) {
                        self.tap_pending = false;
                        // the trigger stays physically held but no longer acts as a modifier until pressed again
                        self.trigger_down = false;
                    }
                    self.engine.control(&c);
                }
            }
        })
    }

    fn changes_state(&self, msg: &NodeMsg) -> bool {
        !is_passthrough_event(msg)
    }

    fn snapshot(&self, seq: u64) -> NodeSnapshot {
        self.engine.snapshot(
            seq,
            NodeExtra::ModifierMapper {
                trigger_down: self.trigger_down,
                tap_pending: self.tap_pending,
                holding: self.holding,
            },
        )
    }

    fn output(&mut self) -> &mut Vec<(EvdevInputEvent, SourceId)> {
        self.engine.emitter.output_mut()
    }

    fn take_handovers(&mut self) -> Vec<(Key, SourceId, SourceId)> {
        self.engine.emitter.take_handovers()
    }

    fn recover(&mut self) {
        self.engine.recover();
    }
}

fn make_handle(py: Python, link: Arc<ModifierMapperLink>) -> PyResult<PyObject> {
    Ok(Py::new(py, ModifierMapper { link })?.into_any())
}

crate::node_pymethods! {
#[pymethods]
impl ModifierMapper {
    /// `ModifierMapper(key, *, hold=None, hold_after=None, tap_duration=50, name=None, model=None,
    /// layout=None, variant=None, options=None, modifier_scope="shared")`: `key` is the trigger key (a plain key
    /// such as `"tab"` or `"capslock"`). `hold` makes it a dual-role key: pressing an unmapped key while the trigger
    /// is held presses `hold` (e.g. `"left_ctrl"`) until the trigger is released; `hold_after` also does so after
    /// the trigger was held that long on its own. `tap_duration` is how long the default click holds the trigger
    /// key down.
    #[new]
    #[pyo3(signature = (key, *, hold = None, hold_after = None, tap_duration = 50, name = None, model = None, layout = None, variant = None, options = None, modifier_scope = "shared"))]
    #[allow(clippy::too_many_arguments)] // Python keyword arguments
    pub fn new(
        py: Python,
        key: &str,
        hold: Option<&str>,
        hold_after: Option<i64>,
        tap_duration: i64,
        name: Option<String>,
        model: Option<String>,
        layout: Option<String>,
        variant: Option<String>,
        options: Option<String>,
        modifier_scope: &str,
    ) -> PyResult<Py<Self>> {
        let scope = ModifierScope::parse(modifier_scope)?;
        let name = node_name(name, "ModifierMapper", &ID_COUNTER);
        let transformer = transformer_from(model, layout, variant, options)?;
        let trigger = parse_key(key, Some(&transformer)).map_err(parse_anyhow_to_py)?;
        let hold = hold.map(|h| parse_key(h, Some(&transformer))).transpose().map_err(parse_anyhow_to_py)?;
        let hold_after = match hold_after {
            None => None,
            Some(_) if hold.is_none() => {
                return Err(pyo3::exceptions::PyValueError::new_err("hold_after requires hold"));
            }
            Some(ms) if ms <= 0 => {
                return Err(pyo3::exceptions::PyValueError::new_err(format!(
                    "hold_after must be positive, got {ms}"
                )));
            }
            Some(ms) => Some(Duration::from_millis(ms as u64)),
        };
        let tap_duration = crate::conversions::ms_value(tap_duration, "tap_duration", "ModifierMapper", 1)?;
        let (link, rx) = ModifierMapperLink::new(name, transformer, make_handle);
        let core = ModifierMapperCore {
            engine: KeyEngine::new(false, scope),
            trigger,
            trigger_down: false,
            tap_pending: false,
            timer_id: 0,
            tap_key_held: false,
            closing: Vec::new(),
            hold,
            hold_after,
            holding: false,
            hold_timer: None,
            tap_duration,
        };
        spawn_task(&link, rx, core);
        super::shell::register_node(Arc::downgrade(&link) as std::sync::Weak<dyn super::shell::ControlTarget>);
        let obj = Py::new(py, ModifierMapper { link: link.clone() })?;
        link.set_handle(py, obj.bind(py).as_any());
        Ok(obj)
    }

    /// Map `src` to `dst` while the trigger key is held (same syntax and semantics as `Mapper.map`).
    pub fn map(&self, src: &str, dst: &Bound<PyAny>) -> PyResult<()> {
        let src_parsed = parse_source(src, &self.link.transformer)?;
        let parsed = parse_destination(dst, &self.link.transformer)?;
        warn_literal_destination(dst, &format!("ModifierMapper.map({src:?}, ...)"))?;
        edit(&self.link.table, |t| insert_mapping(&mut t.mappings, src_parsed, parsed)).map(drop)
    }

    /// Map a key to a single key action while the trigger is held (see `Mapper.map_key`).
    pub fn map_key(&self, src: &str, dst: &str) -> PyResult<()> {
        let src = parse_source(src, &self.link.transformer)?;
        let dst = parse_key_action_with_mods(dst, Some(&self.link.transformer)).map_err(parse_anyhow_to_py)?;
        edit(&self.link.table, |t| insert_mapping(&mut t.mappings, src, Destination::Seq(vec![dst]))).map(drop)
    }

    /// What tapping the trigger alone does: a key sequence string or a callable `callback(key, state)` (called
    /// with state `"up"`). Default: tap the trigger key.
    pub fn map_click(&self, dst: &Bound<PyAny>) -> PyResult<()> {
        let action = match parse_destination(dst, &self.link.transformer)? {
            Destination::Seq(seq) => RuntimeAction::ActionSequence(seq.to_key_actions_with_mods().into()),
            Destination::Callback(cb) => RuntimeAction::PythonCallback(cb),
        };
        warn_literal_destination(dst, "ModifierMapper.map_click(...)")?;
        drop(edit(&self.link.table, |t| t.click_action.replace(action)));
        Ok(())
    }

    /// Call `handler(key, state)` for keys pressed while the trigger is held that have no mapping.
    pub fn map_fallback(&self, handler: &Bound<PyAny>) -> PyResult<()> {
        let cb = Callback::new(handler)?;
        drop(edit(&self.link.table, |t| t.fallback_handler.replace(cb)));
        Ok(())
    }

    /// Make `src` do nothing while the trigger is held.
    pub fn nop(&self, src: &str) -> PyResult<()> {
        let src = parse_source(src, &self.link.transformer)?;
        edit(&self.link.table, |t| insert_nop(&mut t.mappings, src)).map(drop)
    }

    /// Act as if another key was pressed while the trigger is held: the release no longer clicks and, with
    /// `hold`, the trigger starts acting as its hold key. Does nothing while the trigger is up. Queued in order with
    /// the node's input; never waits.
    pub fn interrupt(&self, py: Python) -> PyResult<()> {
        self.link.control(py, Control::Interrupt, false, 0.0, "", "")
    }

    /// Mapping snapshot (see `Mapper.snapshot`).
    #[pyo3(signature = (existing = None))]
    pub fn snapshot(&self, existing: Option<&ModifierMapperSnapshot>) -> Option<ModifierMapperSnapshot> {
        if let Some(existing) = existing {
            drop(edit(&self.link.table, |t| std::mem::replace(t, existing.table.clone())));
            return None;
        }
        Some(ModifierMapperSnapshot { table: lock(&self.link.table).clone() })
    }
}
}

/// Opaque mapping snapshot returned by `ModifierMapper.snapshot()`.
#[pyclass(module = "map2", name = "ModifierMapperSnapshot")]
pub struct ModifierMapperSnapshot {
    table: ModifierMapperTable,
}
