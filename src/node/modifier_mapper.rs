use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use pyo3::prelude::*;

use super::callback::{self, CallInfo, Callback, CallbackReturn, parse_anyhow_to_py};
use super::engine::{KeyEngine, KeyTable, ModifierScope, callback_key_name, state_name};
use super::mapper::{node_name, transformer_from};
use super::mapping_functions::*;
use super::routing::*;
use super::shell::{MappingTable, NodeCore, NodeShared, edit, lock, spawn_task, start_timer};
use super::state::*;
use crate::event::InputEvent;
use crate::*;

static ID_COUNTER: AtomicU32 = AtomicU32::new(0);

/// How long the trigger key's own tap is held when it is released without another key in between.
const TAP_HOLD: Duration = Duration::from_millis(50);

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
/// `ModifierMapper(key, *, name=None, model=None, layout=None, variant=None, options=None,
/// modifier_scope="shared")`: `key` is the trigger key (a plain key such as `"tab"` or `"capslock"`); see `Mapper`
/// for the other arguments.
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
}

impl ModifierMapperCore {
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
                shared.flush(self.engine.emitter.take_output());
                let info = CallInfo {
                    node_name: shared.name.clone(),
                    key: callback_key_name(
                        &self.trigger,
                        self.engine.input.held_modifiers().hardware(),
                        &shared.transformer,
                    ),
                    state: state_name(value).to_string(),
                    value: None,
                    extra: vec![],
                };
                match callback::call(cb, info, shared.transformer.clone()).await {
                    CallbackReturn::Seq(seq) => self.engine.emitter.emit_seq(&seq),
                    // forwarding the trigger itself isn't meaningful here
                    CallbackReturn::PassThrough | CallbackReturn::Nothing => {}
                }
            }
        }
    }

    /// `unplugged`: the release is synthetic (the source disappeared) and never counts as a tap.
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
                self.tap_pending = true;
                let action = lock(&shared.table)
                    .mappings
                    .get(&KeyActionWithMods::new(self.trigger, 1, crate::modifier::ModifierPattern::EMPTY))
                    .cloned();
                if let Some(action) = action {
                    self.run(shared, action, 1).await;
                }
            }
            0 => {
                self.trigger_down = false;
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
                            start_timer(&shared.tx, TAP_HOLD, self.timer_id);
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
                        }
                        let enabled = self.trigger_down;
                        self.engine.handle_key(shared, src, key, ev.value, enabled).await;
                    }
                    None => {
                        self.engine.emitter.source = src;
                        self.engine.emitter.passthrough_other(ev)
                    }
                },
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
                    if id == self.timer_id {
                        self.release_tap();
                    }
                }
                NodeMsg::Control(c, _) => {
                    if matches!(c, Control::Reset | Control::ReleaseAll) {
                        self.tap_key_held = false;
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

    fn snapshot(&self, seq: u64) -> NodeSnapshot {
        self.engine
            .snapshot(seq, NodeExtra::ModifierMapper { trigger_down: self.trigger_down, tap_pending: self.tap_pending })
    }

    fn take_output(&mut self) -> Vec<(EvdevInputEvent, SourceId)> {
        self.engine.emitter.take_output()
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
    /// `ModifierMapper(key, *, name=None, model=None, layout=None, variant=None, options=None)`: `key` is the
    /// trigger key (a plain key such as `"tab"` or `"capslock"`).
    #[new]
    #[pyo3(signature = (key, *, name = None, model = None, layout = None, variant = None, options = None, modifier_scope = "shared"))]
    #[allow(clippy::too_many_arguments)] // Python keyword arguments
    pub fn new(
        py: Python,
        key: &str,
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
        let (link, rx) = ModifierMapperLink::new(name, transformer, make_handle);
        let core = ModifierMapperCore {
            engine: KeyEngine::new(false, scope),
            trigger,
            trigger_down: false,
            tap_pending: false,
            timer_id: 0,
            tap_key_held: false,
            closing: Vec::new(),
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
            Destination::Seq(seq) => RuntimeAction::ActionSequence(seq.to_key_actions_with_mods()),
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
