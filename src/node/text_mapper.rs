use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use pyo3::prelude::*;

use super::callback::{self, CallInfo, CallbackReturn};
use super::mapper::{node_name, transformer_from};
use super::mapping_functions::*;
use super::routing::*;
use super::shell::{MappingTable, NodeCore, NodeShared, edit, spawn_task};
use super::state::*;
use super::suffix_tree::SuffixTree;
use crate::event::InputEvent;
use crate::modifier::{ModifierKind, ModifierPattern};
use crate::node_util::lock;
use crate::*;

static ID_COUNTER: AtomicU32 = AtomicU32::new(0);

/// Minimum size of the typed-text buffer, in characters; it grows to fit the longest hotstring.
const MIN_BUFFER: usize = 32;

#[derive(Clone)]
pub struct TextMapping {
    pub action: RuntimeAction,
    pub text: String,
}

#[derive(Default, Clone)]
pub struct TextTable {
    pub mappings: SuffixTree<TextMapping>,
    /// length of the longest mapped text, in characters
    pub longest: usize,
}

impl TextTable {
    /// How much typed text the node keeps for matching.
    fn buffer_len(&self) -> usize {
        self.longest.max(MIN_BUFFER)
    }
}

impl MappingTable for TextTable {}

pub type TextMapperLink = NodeShared<TextTable>;

/// Hotstrings: when the typed text ends with a mapped string, it is erased with backspaces and replaced by the
/// mapping (a key sequence) or a callback `callback(text, "down")` runs. All input passes through unchanged.
/// Typing with ctrl, left alt or meta held, Delete, Enter, Escape, Tab, navigation keys and mouse buttons reset the
/// buffer.
///
/// `TextMapper(*, name=None, model=None, layout=None, variant=None, options=None, callback_delay=10)`; the
/// layout decides which characters keys type. A hotstring callback runs `callback_delay` per erased character
/// after the backspaces were sent, so applications have processed them first.
#[pyclass(weakref, module = "map2")]
pub struct TextMapper {
    pub link: Arc<TextMapperLink>,
}

#[derive(Default)]
struct TextCore {
    input: InputTracker,
    emitter: Emitter,
    window: Vec<char>,
    script: ScriptHolds,
    /// passthrough holds: key -> holder id
    held: HashMap<Key, u64>,
    /// held keys whose repeats are ignored (hotstring trigger, keys held across a reset)
    swallow_repeat: std::collections::HashSet<Key>,
    next_id: u64,
    /// hotstring callbacks waiting for their delay: (timer id, callback, matched text, source of the trigger key)
    pending_callbacks: std::collections::VecDeque<(u64, Arc<super::callback::Callback>, String, SourceId)>,
    timer_id: u64,
    /// `callback_delay=`: per erased character
    callback_delay: Duration,
}

fn clears_buffer(key: &Key) -> bool {
    use evdev_rs::enums::EV_KEY;
    match key.event_code {
        EventCode::EV_KEY(k) => {
            matches!(
                k,
                EV_KEY::KEY_DELETE
                    | EV_KEY::KEY_ENTER
                    | EV_KEY::KEY_KPENTER
                    | EV_KEY::KEY_ESC
                    | EV_KEY::KEY_TAB
                    | EV_KEY::KEY_UP
                    | EV_KEY::KEY_DOWN
                    | EV_KEY::KEY_LEFT
                    | EV_KEY::KEY_RIGHT
                    | EV_KEY::KEY_HOME
                    | EV_KEY::KEY_END
                    | EV_KEY::KEY_PAGEUP
                    | EV_KEY::KEY_PAGEDOWN
                    | EV_KEY::KEY_INSERT
            ) || (k as u32) >= 0x100 // buttons
        }
        _ => false,
    }
}

impl TextCore {
    async fn on_key(&mut self, shared: &Arc<TextMapperLink>, src: SourceId, key: Key, value: i32) {
        let edge = self.input.update(src, key, value);
        match value {
            1 => {
                if edge != Edge::Press {
                    return;
                }
                self.next_id += 1;
                self.held.insert(key, self.next_id);
                self.emitter.press(HolderId::Activation(self.next_id), key);
                // virtual keys and modifiers aren't text: they pass through without touching the buffer
                if !key.is_modifier() && !key.is_virtual() {
                    self.record(shared, key).await;
                }
            }
            0 => {
                if edge != Edge::Release {
                    return;
                }
                self.swallow_repeat.remove(&key);
                if let Some(id) = self.held.remove(&key) {
                    self.emitter.release(HolderId::Activation(id), key);
                }
            }
            _ => {
                if !self.swallow_repeat.contains(&key) && self.held.contains_key(&key) {
                    self.emitter.repeat(key);
                    // the application sees the repeat as another keystroke: keep the buffer equal to the text on screen
                    if !key.is_modifier() && !key.is_virtual() {
                        self.record(shared, key).await;
                    }
                }
            }
        }
    }

    /// Records the character typed by `key` (on key down or forwarded auto-repeat, with the modifiers held now) and fires a hotstring.
    async fn record(&mut self, shared: &Arc<TextMapperLink>, key: Key) {
        use evdev_rs::enums::EV_KEY;
        let mods = self.input.held_modifiers();
        // shortcuts aren't text; AltGr (right alt) is allowed since it types characters
        if mods.contains_kind(ModifierKind::Ctrl)
            || mods.contains_kind(ModifierKind::Meta)
            || mods.contains(crate::modifier::Modifier::LeftAlt)
        {
            self.window.clear();
            return;
        }
        if key == Key::from(EV_KEY::KEY_BACKSPACE) {
            self.window.pop();
            return;
        }
        if clears_buffer(&key) {
            self.window.clear();
            return;
        }
        let EventCode::EV_KEY(k) = key.event_code else { return };
        if shared.transformer.is_caps_lock(&k) {
            return;
        }
        let typed = if crate::caps_lock::is_on() {
            shared.transformer.raw_to_char_with_caps_lock(&k, mods)
        } else {
            shared.transformer.raw_to_char(&k, mods)
        };
        let Some(ch) = typed else {
            self.window.clear();
            return;
        };
        self.window.push(ch);
        let hit = {
            let table = lock(&shared.table);
            let excess = self.window.len().saturating_sub(table.buffer_len());
            self.window.drain(..excess);
            table.mappings.longest_suffix(&self.window).map(|(n, m)| (n, m.clone()))
        };
        let Some((len, mapping)) = hit else { return };
        self.window.clear();
        // the trigger key is still held: don't let its auto-repeat type more characters
        self.swallow_repeat.insert(key);
        // release its output now: the character it typed is erased anyway, and a key left down on the output
        // device would be auto-repeated by the desktop and couldn't be typed by the replacement (`btw` -> `by the
        // way` ends with a `w`). Its physical release then emits nothing.
        if let Some(id) = self.held.remove(&key) {
            self.emitter.release(HolderId::Activation(id), key);
        }

        let backspace = Key::from(EV_KEY::KEY_BACKSPACE);
        let mut erase = Vec::with_capacity(len * 2);
        for _ in 0..len {
            erase.push(KeyActionWithMods::new(backspace, 1, ModifierPattern::EMPTY));
            erase.push(KeyActionWithMods::new(backspace, 0, ModifierPattern::EMPTY));
        }
        // emit_seq lifts held modifiers (e.g. shift) for the backspaces and restores them afterwards
        self.emitter.emit_seq(&erase);

        match mapping.action {
            RuntimeAction::ActionSequence(seq) => self.emitter.emit_seq(&seq),
            RuntimeAction::PythonCallback(cb) => {
                // give applications a moment to process the backspaces before the callback runs; the node keeps
                // processing input meanwhile (a timer, not a sleep)
                self.timer_id += 1;
                self.pending_callbacks.push_back((self.timer_id, cb, mapping.text.clone(), self.emitter.source));
                super::shell::start_timer(
                    &shared.tx,
                    self.callback_delay.saturating_mul(len as u32),
                    self.timer_id,
                    self.emitter.hop,
                );
            }
            RuntimeAction::Hold(dst) => self.emitter.emit_seq(&[
                KeyActionWithMods::new(dst.key, 1, dst.modifiers),
                KeyActionWithMods::new(dst.key, 0, dst.modifiers),
            ]),
            RuntimeAction::NOP => {}
        }
    }
}

impl TextCore {
    async fn run_callback(&mut self, shared: &Arc<TextMapperLink>, id: u64) {
        let Some(pos) = self.pending_callbacks.iter().position(|(i, ..)| *i == id) else { return };
        // callbacks run in order: anything scheduled earlier runs first
        let due: Vec<_> = self.pending_callbacks.drain(..=pos).collect();
        for (_, cb, text, src) in due {
            let hop = self.emitter.hop;
            shared.flush(self.emitter.output_mut(), hop.saturating_add(1));
            self.emitter.source = src;
            let info = CallInfo {
                node_name: shared.name.clone(),
                key: text.clone(),
                state: "down",
                value: None,
                extra: vec![("text", text)],
                hop,
            };
            if let CallbackReturn::Seq(seq) = callback::call(cb, info, shared.transformer.clone()).await {
                self.emitter.emit_seq(&seq);
            }
        }
    }
}

impl NodeCore for TextCore {
    type Table = TextTable;
    const KIND: &'static str = "TextMapper";

    fn emitter(&mut self) -> &mut Emitter {
        &mut self.emitter
    }

    fn handle<'a>(&'a mut self, shared: &'a Arc<TextMapperLink>, msg: NodeMsg) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            match msg {
                NodeMsg::Event(InputEvent::Raw(ev), src) => {
                    self.emitter.source = src;
                    match Key::from_key_event(&ev.event_code) {
                        Some(key) => {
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
                    for cb in self.pending_callbacks.iter_mut().filter(|cb| cb.3 == src) {
                        cb.3 = SourceId::SCRIPT;
                    }
                }
                NodeMsg::Control(c, _) => {
                    self.emitter.source = SourceId::SCRIPT;
                    match c {
                        Control::Reset | Control::ReleaseAll => {
                            self.emitter.release_all();
                            self.script.clear();
                            self.held.clear();
                            for k in self.input.held() {
                                self.swallow_repeat.insert(k);
                            }
                            if matches!(c, Control::Reset) {
                                self.window.clear();
                                self.pending_callbacks.clear();
                            }
                        }
                        Control::Press(..) | Control::Release(..) | Control::Tap(..) | Control::EmitSeq(..) => {
                            self.script.control(&mut self.emitter, &c)
                        }
                        Control::Timer(id) => self.run_callback(shared, id).await,
                        Control::Sync | Control::Interrupt => {}
                    }
                    self.emitter.settle();
                }
            }
        })
    }

    fn changes_state(&self, msg: &NodeMsg) -> bool {
        !is_passthrough_event(msg)
    }

    fn snapshot(&self, seq: u64) -> NodeSnapshot {
        NodeSnapshot {
            seq,
            pressed: self.input.pairs(),
            modifiers: self.input.held_modifiers(),
            output: self.emitter.down(),
            active: vec![],
            outputs: vec![],
            extra: NodeExtra::Text { buffer: self.window.iter().collect() },
        }
    }

    fn output(&mut self) -> &mut Vec<(EvdevInputEvent, SourceId)> {
        self.emitter.output_mut()
    }

    fn take_handovers(&mut self) -> Vec<(Key, SourceId, SourceId)> {
        self.emitter.take_handovers()
    }

    fn recover(&mut self) {
        self.window.clear();
        self.emitter.settle();
    }
}

fn make_handle(py: Python, link: Arc<TextMapperLink>) -> PyResult<PyObject> {
    Ok(Py::new(py, TextMapper { link })?.into_any())
}

crate::node_pymethods! {
#[pymethods]
impl TextMapper {
    #[new]
    #[pyo3(signature = (*, name = None, model = None, layout = None, variant = None, options = None, callback_delay = 10))]
    #[allow(clippy::too_many_arguments)] // Python keyword arguments
    pub fn new(
        py: Python,
        name: Option<String>,
        model: Option<String>,
        layout: Option<String>,
        variant: Option<String>,
        options: Option<String>,
        callback_delay: i64,
    ) -> PyResult<Py<Self>> {
        let callback_delay = crate::conversions::ms_value(callback_delay, "callback_delay", "TextMapper", 0)?;
        let name = node_name(name, "TextMapper", &ID_COUNTER);
        let transformer = transformer_from(model, layout, variant, options)?;
        let (link, rx) = TextMapperLink::new(name, transformer, make_handle);
        spawn_task(&link, rx, TextCore { callback_delay, ..Default::default() });
        super::shell::register_node(Arc::downgrade(&link) as std::sync::Weak<dyn super::shell::ControlTarget>);
        let obj = Py::new(py, TextMapper { link: link.clone() })?;
        link.set_handle(py, obj.bind(py).as_any());
        Ok(obj)
    }

    /// Map typed text `from` (plain text, taken literally, each character typeable on the node's layout) to a key
    /// sequence string or a callable `callback(text, "down")`.
    #[pyo3(signature = (text, to, /))]
    pub fn map(&self, text: &str, to: &Bound<PyAny>) -> PyResult<()> {
        let from = text;
        let chars: Vec<char> = from.chars().collect();
        if chars.is_empty() {
            return Err(pyo3::exceptions::PyValueError::new_err("TextMapper.map: 'text' must not be empty"));
        }
        for (i, c) in chars.iter().enumerate() {
            if c.is_control() || self.link.transformer.char_to_key(*c).is_none() {
                return Err(crate::error::parse_error(
                    format!("character '{}' can't be typed with the keyboard layout '{}'", c.escape_debug(), self.link.transformer.layout()),
                    from,
                    Some(i),
                    Some("TextMapper matches plain typed text; key names like {enter} aren't supported here".to_string()),
                ));
            }
        }
        let action = match parse_destination(to, &self.link.transformer)? {
            Destination::Seq(seq) => RuntimeAction::ActionSequence(seq.to_key_actions_with_mods().into()),
            Destination::Callback(cb) => RuntimeAction::PythonCallback(cb),
        };
        drop(edit(&self.link.table, |t| {
            t.longest = t.longest.max(chars.len());
            t.mappings.insert(&chars, TextMapping { action, text: from.to_string() })
        }));
        Ok(())
    }

    /// Mapping snapshot (see `Mapper.snapshot`).
    #[pyo3(signature = (existing = None))]
    pub fn snapshot(&self, existing: Option<&TextMapperSnapshot>) -> Option<TextMapperSnapshot> {
        if let Some(existing) = existing {
            drop(edit(&self.link.table, |t| std::mem::replace(t, existing.table.clone())));
            return None;
        }
        Some(TextMapperSnapshot { table: lock(&self.link.table).clone() })
    }
}
}

/// Opaque mapping snapshot returned by `TextMapper.snapshot()`.
#[pyclass(module = "map2", name = "TextMapperSnapshot")]
pub struct TextMapperSnapshot {
    table: TextTable,
}
