use std::sync::Arc;

use futures::future::BoxFuture;
use pyo3::prelude::*;

use super::callback::{self, CallInfo, Callback, CallbackReturn, parse_anyhow_to_py};
use super::engine::{KeyEngine, KeyTable, ModifierScope};
use super::mapping_functions::*;
use super::routing::*;
use super::shell::{MappingTable, NodeCore, NodeShared, edit, spawn_task};
use super::state::*;
use crate::event::InputEvent;
use crate::node_util::lock;
use crate::xkb_transformer_registry::{TransformerParams, XKB_TRANSFORMER_REGISTRY};
use crate::*;

static ID_COUNTER: AtomicU32 = AtomicU32::new(0);

#[derive(Default, Clone)]
pub struct MapperTable {
    pub mappings: Mappings,
    pub fallback_handler: Option<Arc<Callback>>,
    pub relative_handler: Option<Arc<Callback>>,
    pub absolute_handler: Option<Arc<Callback>>,
}

impl MappingTable for MapperTable {}

impl KeyTable for MapperTable {
    fn mappings(&self) -> &Mappings {
        &self.mappings
    }
    fn fallback(&self) -> Option<Arc<Callback>> {
        self.fallback_handler.clone()
    }
}

pub type MapperLink = NodeShared<MapperTable>;

/// Remaps keys. Mappings are looked up when a key goes down; its repeat and release always follow what the press
/// did. Callbacks mapped to a key run on every state (`down`, `repeat`, `up`) as `callback(key, state)`.
///
/// `Mapper(*, name=None, model=None, layout=None, variant=None, options=None, modifier_scope="shared")`: the
/// keyboard layout options default to `map2.default(...)` / `XKB_DEFAULT_*` / `us`. `modifier_scope`: which held
/// modifiers a key is matched against — `"shared"` (any device), `"physical"` (same physical device, e.g. all event
/// nodes of one receiver) or `"node"` (same device node).
#[pyclass(weakref, module = "map2")]
pub struct Mapper {
    pub link: Arc<MapperLink>,
}

pub(crate) struct MapperCore {
    pub(crate) engine: KeyEngine,
}

impl MapperCore {
    async fn handle_event(&mut self, shared: &Arc<MapperLink>, ev: EvdevInputEvent, src: SourceId) {
        self.engine.emitter.source = src;
        if let Some(key) = Key::from_key_event(&ev.event_code) {
            self.engine.handle_key(shared, src, key, ev.value, true).await;
            return;
        }
        match ev.event_code {
            EventCode::EV_REL(_) | EventCode::EV_ABS(_) => {
                let handler = {
                    let table = lock(&shared.table);
                    match ev.event_code {
                        EventCode::EV_REL(_) => table.relative_handler.clone(),
                        _ => table.absolute_handler.clone(),
                    }
                };
                let Some(handler) = handler else {
                    self.engine.emitter.passthrough_other(ev);
                    return;
                };
                let hop = self.engine.emitter.hop;
                shared.flush(self.engine.emitter.output_mut(), hop.saturating_add(1));
                let info = CallInfo {
                    node_name: shared.name.clone(),
                    key: format!("{:?}", ev.event_code)
                        .to_lowercase()
                        .replace("ev_rel(", "")
                        .replace("ev_abs(", "")
                        .replace(')', ""),
                    state: "",
                    value: Some(ev.value),
                    extra: vec![],
                    hop,
                };
                let ret = callback::call(handler, info, shared.transformer.clone()).await;
                self.engine.emitter.note(|| {
                    let which = if matches!(ev.event_code, EventCode::EV_REL(_)) { "relative" } else { "absolute" };
                    format!("{which} handler: {}", super::engine::return_note(&ret))
                });
                match ret {
                    CallbackReturn::Nothing => {}
                    CallbackReturn::PassThrough => self.engine.emitter.passthrough_other(ev),
                    CallbackReturn::Seq(seq) => self.engine.emitter.emit_seq(&seq),
                }
            }
            _ => self.engine.emitter.passthrough_other(ev),
        }
    }
}

impl NodeCore for MapperCore {
    type Table = MapperTable;
    const KIND: &'static str = "Mapper";

    fn emitter(&mut self) -> &mut Emitter {
        &mut self.engine.emitter
    }

    fn handle<'a>(&'a mut self, shared: &'a Arc<MapperLink>, msg: NodeMsg) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            match msg {
                NodeMsg::Event(InputEvent::Raw(ev), src) => self.handle_event(shared, ev, src).await,
                NodeMsg::Control(c, _) => {
                    self.engine.control(&c);
                }
                NodeMsg::SourceClosing(_) => {}
                NodeMsg::SourceGone(src) => self.engine.source_gone(shared, src, true).await,
                NodeMsg::Unlinked(key, src) => self.engine.handle_key(shared, src, key, 0, true).await,
                NodeMsg::Handover(key, from, to) => self.engine.handover(key, from, to),
            }
        })
    }

    fn changes_state(&self, msg: &NodeMsg) -> bool {
        // relative/absolute handlers may emit keys (`"{a down}"`); other non-key events are only forwarded
        match msg {
            NodeMsg::Event(InputEvent::Raw(ev), _) => {
                matches!(ev.event_code, EventCode::EV_REL(_) | EventCode::EV_ABS(_)) || !is_passthrough_event(msg)
            }
            _ => true,
        }
    }

    fn snapshot(&self, seq: u64) -> NodeSnapshot {
        self.engine.snapshot(seq, NodeExtra::None)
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

fn make_handle(py: Python, link: Arc<MapperLink>) -> PyResult<PyObject> {
    Ok(Py::new(py, Mapper { link })?.into_any())
}

pub(crate) fn transformer_from(
    model: Option<String>,
    layout: Option<String>,
    variant: Option<String>,
    options: Option<String>,
) -> PyResult<Arc<crate::xkb::XKBTransformer>> {
    XKB_TRANSFORMER_REGISTRY
        .get(&TransformerParams::new(model, layout, variant, options))
        .map_err(|err| pyo3::exceptions::PyValueError::new_err(format!("invalid keyboard layout: {err}")))
}

pub(crate) fn node_name(name: Option<String>, prefix: &str, counter: &AtomicU32) -> String {
    name.unwrap_or_else(|| format!("{prefix} {}", node_util::next_id(counter)))
}

crate::node_pymethods! {
#[pymethods]
impl Mapper {
    /// `Mapper(*, name=None, model=None, layout=None, variant=None, options=None, modifier_scope="shared")`.
    /// The keyboard layout options default to `map2.default(...)` / `XKB_DEFAULT_*` / `us`. `modifier_scope`:
    /// which held modifiers a key is matched against — `"shared"` (any device), `"physical"` (same physical
    /// device, e.g. all event nodes of one receiver) or `"node"` (same device node).
    #[new]
    #[pyo3(signature = (*, name = None, model = None, layout = None, variant = None, options = None, modifier_scope = "shared"))]
    pub fn new(
        py: Python,
        name: Option<String>,
        model: Option<String>,
        layout: Option<String>,
        variant: Option<String>,
        options: Option<String>,
        modifier_scope: &str,
    ) -> PyResult<Py<Self>> {
        let scope = ModifierScope::parse(modifier_scope)?;
        let name = node_name(name, "mapper", &ID_COUNTER);
        let transformer = transformer_from(model, layout, variant, options)?;
        let (link, rx) = MapperLink::new(name, transformer, make_handle);
        spawn_task(&link, rx, MapperCore { engine: KeyEngine::new(true, scope) });
        super::shell::register_node(Arc::downgrade(&link) as std::sync::Weak<dyn super::shell::ControlTarget>);
        let obj = Py::new(py, Mapper { link: link.clone() })?;
        link.set_handle(py, obj.bind(py).as_any());
        Ok(obj)
    }

    /// Map `src` (a key with optional modifiers and state, e.g. `"a"`, `"^a"`, `"{left_ctrl}a"`, `"{&nav}h"`,
    /// `"%launch"`, `"a down"`; a leading `*` also matches while extra modifiers are held) to `dst`: a key sequence
    /// string, or a callable. A key without state mapped to a single key holds that key while the source is held
    /// (`"{&nav}"` holds a virtual modifier); mapped to a longer sequence, the sequence is typed on press.
    /// Callables are called on every state as `callback(key, state)` (see the module docs for return values);
    /// `async def` callables run on map2's asyncio loop and the node waits for them before handling its next event.
    pub fn map(&self, src: &str, dst: &Bound<PyAny>) -> PyResult<()> {
        let src_parsed = parse_source(src, &self.link.transformer)?;
        let parsed = parse_destination(dst, &self.link.transformer)?;
        warn_literal_destination(dst, &format!("Mapper.map({src:?}, ...)"))?;
        edit(&self.link.table, |t| insert_mapping(&mut t.mappings, src_parsed, parsed)).map(drop)
    }

    /// Map a key to a single key action (`map_key("a", "b")`, `map_key("a down", "{b down}")`).
    pub fn map_key(&self, src: &str, dst: &str) -> PyResult<()> {
        let src = parse_source(src, &self.link.transformer)?;
        let dst = parse_key_action_with_mods(dst, Some(&self.link.transformer)).map_err(parse_anyhow_to_py)?;
        edit(&self.link.table, |t| insert_mapping(&mut t.mappings, src, Destination::Seq(vec![dst]))).map(drop)
    }

    /// Call `handler(key, state)` for every key event that has no mapping. Return values as for `map()`
    /// (`True` forwards the event).
    pub fn map_fallback(&self, handler: &Bound<PyAny>) -> PyResult<()> {
        let cb = Callback::new(handler)?;
        drop(edit(&self.link.table, |t| t.fallback_handler.replace(cb)));
        Ok(())
    }

    /// Call `handler(axis, value)` for relative events (`"rel_x"`, 5). Return `True` to forward the event.
    pub fn map_relative(&self, handler: &Bound<PyAny>) -> PyResult<()> {
        let cb = Callback::new(handler)?;
        drop(edit(&self.link.table, |t| t.relative_handler.replace(cb)));
        Ok(())
    }

    /// Call `handler(axis, value)` for absolute events. Return `True` to forward the event.
    pub fn map_absolute(&self, handler: &Bound<PyAny>) -> PyResult<()> {
        let cb = Callback::new(handler)?;
        drop(edit(&self.link.table, |t| t.absolute_handler.replace(cb)));
        Ok(())
    }

    /// Make `src` do nothing.
    pub fn nop(&self, src: &str) -> PyResult<()> {
        let src = parse_source(src, &self.link.transformer)?;
        edit(&self.link.table, |t| insert_nop(&mut t.mappings, src)).map(drop)
    }

    /// Without arguments: return a snapshot of the mappings and handlers. With a snapshot: restore it. This is a
    /// *mapping* snapshot only: held keys finish under the mapping they were pressed with; call `reset()` first if
    /// you want everything released.
    #[pyo3(signature = (existing = None))]
    pub fn snapshot(&self, existing: Option<&KeyMapperSnapshot>) -> Option<KeyMapperSnapshot> {
        if let Some(existing) = existing {
            drop(edit(&self.link.table, |t| std::mem::replace(t, existing.table.clone())));
            return None;
        }
        Some(KeyMapperSnapshot { table: lock(&self.link.table).clone() })
    }
}
}

/// Opaque mapping snapshot returned by `Mapper.snapshot()`.
#[pyclass(module = "map2", name = "MapperSnapshot")]
pub struct KeyMapperSnapshot {
    table: MapperTable,
}
