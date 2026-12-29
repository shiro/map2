//! The generic node shell shared by Mapper, ModifierMapper, ChordMapper and TextMapper.
//!
//! - [`NodeShared`]: what Python handles, links and the node task share: name, links, the mapping table (behind a
//!   short-lived `std::sync::Mutex`, never held across `.await` or a Python call), the published state snapshot and
//!   the node's input queue.
//! - The runtime state (input tracking, emitter, activations) is owned by the node task alone ([`NodeCore`]);
//!   Python talks to it with in-band control messages, so every Python method is safe from any thread.
//! - Methods that wait for the node (`sync()`, `reset()`, ...) never wait from user code (callbacks): they queue
//!   the control message in order and return (see [`crate::user_code`] for the rule).
//! - Ownership: links keep their targets alive; a node never references its own Python handle strongly (it keeps a
//!   weak reference and can re-create a handle); `prev` links are weak.

use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use arc_swap::ArcSwap;
use futures::FutureExt;
use futures::future::BoxFuture;
use pyo3::prelude::*;
use uuid::Uuid;

use super::routing::{LinkDst, LinkSrc, Origin};
use super::state::{Control, NodeMsg, NodeSnapshot, Reply, SharedSnapshot, SourceId, new_shared_snapshot};
use crate::event::InputEvent;
use crate::fast_hash::FastSet;
use crate::hops::Hop;
use crate::node_util::lock;
use crate::testing::channel::{Receiver, Sender};
use crate::testing::stats::NodeStats;
use crate::xkb::XKBTransformer;
use crate::*;

/// Runs `f` on the locked value and returns its result after the lock is released. Edits return what they
/// replaced, so old Python objects are dropped without the lock held (dropping one can run Python code).
pub fn edit<T, R>(m: &Mutex<T>, f: impl FnOnce(&mut T) -> R) -> R {
    let mut guard = lock(m);
    let r = f(&mut guard);
    drop(guard);
    r
}

/// A node's mapping table (mappings and handlers). `Default` is the empty table (`clear_mappings()`).
///
/// Edits made from Python must drop replaced values (callbacks) after the lock is released: dropping a Python
/// object can run Python code, which may call back into map2.
pub trait MappingTable: Default + Send + 'static {}

#[derive(Default)]
pub struct Links {
    pub prev: HashMap<Uuid, Weak<dyn LinkSrc>>,
    pub next: HashMap<Uuid, Arc<dyn LinkDst>>,
}

pub type MakeHandle<M> = fn(Python, Arc<NodeShared<M>>) -> PyResult<PyObject>;

pub struct NodeShared<M> {
    pub id: Uuid,
    pub name: String,
    pub transformer: Arc<XKBTransformer>,
    /// The node's queue: each message with its hop count (see [`crate::hops`]).
    pub tx: Sender<(NodeMsg, Hop)>,
    /// Keys that went down over each upstream link (by link id), released when the link is removed.
    link_keys: Mutex<HashMap<Uuid, FastSet<(SourceId, Key)>>>,
    /// Changed only under this lock, which also republishes `next` (see [`NodeShared::update_next`]).
    links: Mutex<Links>,
    /// The values of `links.next`, for the per-message path: reading it takes no lock and allocates nothing.
    next: ArcSwap<Vec<Arc<dyn LinkDst>>>,
    /// The node's state as of the last message that could change it (see [`NodeShared::state`]).
    pub snapshot: Arc<SharedSnapshot>,
    /// Number of messages the node has processed (`NodeState.seq`).
    pub seq: AtomicU64,
    pub table: Mutex<M>,
    pub stats: Arc<NodeStats>,
    /// Set by shutdown: the node refuses `send()`/`press()`/... with `map2.NodeClosed`.
    closed: AtomicBool,
    /// `weakref.ref` to the Python handle
    py_self: Mutex<Option<PyObject>>,
    make_handle: MakeHandle<M>,
    weak_self: Weak<NodeShared<M>>,
}

impl<M: MappingTable> NodeShared<M> {
    /// Creates the shared part and its queue. The caller spawns the task with [`spawn_task`].
    pub fn new(
        name: String,
        transformer: Arc<XKBTransformer>,
        make_handle: MakeHandle<M>,
    ) -> (Arc<Self>, Receiver<(NodeMsg, Hop)>) {
        let stats = crate::testing::stats::register(name.clone());
        let (tx, rx) = crate::testing::channel::unbounded(stats.clone());
        let shared = Arc::new_cyclic(|weak| NodeShared {
            id: Uuid::new_v4(),
            name,
            transformer,
            tx,
            link_keys: Mutex::new(HashMap::new()),
            links: Mutex::new(Links::default()),
            next: ArcSwap::from_pointee(Vec::new()),
            snapshot: new_shared_snapshot(),
            seq: AtomicU64::new(0),
            table: Mutex::new(M::default()),
            stats,
            closed: AtomicBool::new(false),
            py_self: Mutex::new(None),
            make_handle,
            weak_self: weak.clone(),
        });
        (shared, rx)
    }

    /// Remembers the Python handle (weakly) so `next()`/`prev()` of other nodes return the same object.
    pub fn set_handle(&self, py: Python, obj: &Bound<PyAny>) {
        if let Ok(r) = py.import("weakref").and_then(|w| w.getattr("ref")).and_then(|r| r.call1((obj,))) {
            let old = lock(&self.py_self).replace(r.unbind());
            drop(old);
        }
    }

    pub fn handle(&self, py: Python) -> PyObject {
        // no lock held while Python runs
        let weak = lock(&self.py_self).as_ref().map(|r| r.clone_ref(py));
        if let Some(r) = weak
            && let Ok(obj) = r.call0(py)
            && !obj.is_none(py)
        {
            return obj;
        }
        // the handle was dropped while the node stays alive through links: make a new one
        if let Some(me) = self.weak_self.upgrade()
            && let Ok(obj) = (self.make_handle)(py, me)
        {
            self.set_handle(py, obj.bind(py));
            return obj;
        }
        py.None()
    }

    /// Queues the release of the keys held over the removed link `id`, except those another link holds as well.
    fn release_link_keys(&self, id: &Uuid) {
        let mut links = lock(&self.link_keys);
        let Some(keys) = links.remove(id) else { return };
        if self.is_closed() {
            return; // shut down: everything is released already, and callbacks shouldn't run any more
        }
        let mut keys: Vec<_> = keys.into_iter().filter(|k| !links.values().any(|other| other.contains(k))).collect();
        keys.sort_by_key(|(src, key)| (key.is_modifier(), *key, *src));
        for (src, key) in keys {
            let _ = self.tx.send((NodeMsg::Unlinked(key, src), 0));
        }
    }

    pub fn next_links(&self) -> Vec<Arc<dyn LinkDst>> {
        self.next.load().as_ref().clone()
    }

    /// Changes the downstream links and republishes the list `flush` reads. Both happen under the links lock, so
    /// concurrent changes can't publish their lists out of order.
    /// `f` returns the targets it removes: dropping the last reference to a node unlinks it (see `Drop`), so no target
    /// may be dropped under the lock.
    fn update_next<R>(&self, f: impl FnOnce(&mut HashMap<Uuid, Arc<dyn LinkDst>>) -> R) -> R {
        let mut links = lock(&self.links);
        let r = f(&mut links.next);
        let old = self.next.swap(Arc::new(links.next.values().cloned().collect()));
        drop(links);
        drop(old);
        r
    }

    /// Sends the events in `out` to every linked destination with hop count `hop` and empties `out` (keeping its
    /// capacity).
    pub fn flush(&self, out: &mut Vec<(EvdevInputEvent, SourceId)>, hop: Hop) {
        if out.is_empty() {
            return;
        }
        let next = self.next.load();
        // the emitter keeps this node's output balanced across all its sources: one origin for all of it
        let origin = Origin::Node(self.id);
        let Some((last, rest)) = next.split_last() else {
            out.clear();
            return;
        };
        for (ev, src) in out.drain(..) {
            for n in rest {
                if n.send_from(InputEvent::Raw(ev.clone()), src, origin, hop).is_err() {
                    self.stats.record_drop();
                }
            }
            if last.send_from(InputEvent::Raw(ev), src, origin, hop).is_err() {
                self.stats.record_drop();
            }
        }
    }

    fn check_open(&self) -> PyResult<()> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(crate::error::node_closed(format!("node '{}'", self.name)));
        }
        Ok(())
    }

    /// Whether shutdown closed the node.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Queues an input event as if it came from `src`, with hop count `hop`.
    pub fn inject(&self, ev: EvdevInputEvent, src: SourceId, hop: Hop) -> PyResult<()> {
        self.check_open()?;
        self.tx
            .send((NodeMsg::Event(InputEvent::Raw(ev), src), hop))
            .map_err(|_| crate::error::node_closed(format!("node '{}'", self.name)))
    }

    /// Sends a control message in-band. With `wait`, blocks (GIL released, signal handlers running) until the node
    /// processed it, raising `map2.Timeout` ("<kind> '<name>' didn't finish <call> within ...") if `timeout` expired.
    /// Never waits from user code (callbacks) or a map2 thread: the message is queued in order and it returns (see
    /// [`crate::user_code`]). Output it causes (`press()`, `tap()`, ...) starts at the caller's hop count (see
    /// [`crate::hops::start_hop`]).
    pub fn control(&self, py: Python, c: Control, wait: bool, timeout: f64, kind: &str, call: &str) -> PyResult<()> {
        self.check_open()?;
        let hop = crate::hops::start_hop(py);
        let (reply, rx) = if wait && crate::user_code::may_wait() {
            let (tx, rx) = std::sync::mpsc::channel();
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        self.tx
            .send((NodeMsg::Control(c, reply), hop))
            .map_err(|_| crate::error::node_closed(format!("node '{}'", self.name)))?;
        match rx {
            Some(rx) => {
                let timeout = crate::conversions::duration_ms(timeout);
                match crate::user_code::wait_recv(py, rx, timeout)? {
                    Some(()) => Ok(()),
                    None => Err(crate::user_code::timed_out(&format!("{kind} '{}'", self.name), call, timeout)),
                }
            }
            None => Ok(()),
        }
    }

    pub fn snapshot(&self) -> Arc<NodeSnapshot> {
        self.snapshot.load_full()
    }

    /// The current state with its message count: a consistent pair, i.e. `snapshot` is the state after message
    /// `seq`. The node task only rebuilds the snapshot for messages that can change it, publishing it before it
    /// bumps `seq`; so a snapshot loaded after `seq` that isn't newer than `seq` is the state as of `seq`.
    pub fn state(&self) -> (Arc<NodeSnapshot>, u64) {
        loop {
            let seq = self.seq.load(Ordering::SeqCst);
            let snapshot = self.snapshot.load_full();
            if snapshot.seq <= seq {
                return (snapshot, seq);
            }
            // the node published a newer state in between: read again
            std::hint::spin_loop();
        }
    }
}

impl<M> Drop for NodeShared<M> {
    /// Nothing can release what the node holds downstream any more (a script that replaces a node while a key is
    /// down may drop it before it handled the release), so its links are removed like with `unlink_to()`.
    fn drop(&mut self) {
        let links = self.links.get_mut().unwrap_or_else(|e| e.into_inner());
        for target in std::mem::take(&mut links.next).into_values() {
            let _ = target.unlink_from(&self.id);
        }
    }
}

impl<M: MappingTable> LinkSrc for NodeShared<M> {
    fn id(&self) -> &Uuid {
        &self.id
    }
    fn link_to(&self, node: Arc<dyn LinkDst>) -> Result<()> {
        self.update_next(|next| next.insert(*node.id(), node));
        Ok(())
    }
    fn unlink_to(&self, id: &Uuid) -> Result<bool> {
        Ok(self.update_next(|next| next.remove(id)).is_some())
    }
    fn py_object(&self) -> Arc<PyObject> {
        Arc::new(Python::with_gil(|py| self.handle(py)))
    }
    fn clear_next(&self) -> Vec<Arc<dyn LinkDst>> {
        self.update_next(|next| next.drain().map(|(_, v)| v).collect())
    }
    fn next(&self) -> Vec<Arc<dyn LinkDst>> {
        self.next_links()
    }
}

impl<M: MappingTable> LinkDst for NodeShared<M> {
    fn id(&self) -> &Uuid {
        &self.id
    }
    fn link_from(&self, node: Arc<dyn LinkSrc>) -> Result<()> {
        lock(&self.links).prev.insert(*node.id(), Arc::downgrade(&node));
        Ok(())
    }
    fn unlink_from(&self, id: &Uuid) -> Result<bool> {
        let removed = lock(&self.links).prev.remove(id).is_some();
        if removed {
            self.release_link_keys(id);
        }
        Ok(removed)
    }
    fn upstream_freed(&self, id: &Uuid) {
        lock(&self.links).prev.remove(id);
        lock(&self.link_keys).remove(id);
    }
    fn send(&self, ev: InputEvent) -> Result<()> {
        self.send_from(ev, SourceId::UPSTREAM, Origin::Local, 0)
    }
    fn send_from(&self, ev: InputEvent, source: SourceId, origin: Origin, hop: Hop) -> Result<()> {
        let InputEvent::Raw(raw) = &ev;
        // held until the event is queued, so an unlink can't queue its releases in between
        let _held;
        if let Some(link) = origin.link()
            && raw.value != 2
            && let Some(key) = Key::from_key_event(&raw.event_code)
        {
            let mut links = lock(&self.link_keys);
            if raw.value == 1 && !lock(&self.links).prev.contains_key(link) {
                return Ok(()); // sent while the link was being removed: nothing would release it
            }
            let keys = links.entry(*link).or_default();
            if raw.value == 0 {
                keys.remove(&(source, key))
            } else {
                keys.insert((source, key))
            };
            _held = links;
        }
        self.tx.send((NodeMsg::Event(ev, source), hop)).map_err(|_| anyhow!("node '{}' is closed", self.name))
    }
    fn source_closing(&self, source: SourceId, hop: Hop) {
        let _ = self.tx.send((NodeMsg::SourceClosing(source), hop));
    }
    fn source_gone(&self, source: SourceId, hop: Hop) {
        let _ = self.tx.send((NodeMsg::SourceGone(source), hop));
    }
    fn handover(&self, key: crate::key_primitives::Key, from: SourceId, to: SourceId, hop: Hop) {
        // held until the message is queued, as in `send_from`
        let mut links = lock(&self.link_keys);
        for keys in links.values_mut() {
            if keys.remove(&(from, key)) {
                keys.insert((to, key));
            }
        }
        let _ = self.tx.send((NodeMsg::Handover(key, from, to), hop));
    }
    fn py_object(&self) -> Arc<PyObject> {
        Arc::new(Python::with_gil(|py| self.handle(py)))
    }
    fn clear_prev(&self) -> Vec<Arc<dyn LinkSrc>> {
        let prev: Vec<_> = lock(&self.links).prev.drain().collect();
        prev.iter().for_each(|(id, _)| self.release_link_keys(id));
        prev.into_iter().filter_map(|(_, v)| v.upgrade()).collect()
    }
    fn prev(&self) -> Vec<Arc<dyn LinkSrc>> {
        lock(&self.links).prev.values().filter_map(|v| v.upgrade()).collect()
    }
}

// ---------------------------------------------------------------------------------------------------------------
// registry (map2.reset_all)

/// Anything `map2.reset_all()` can reset. Writers should report `order() == 255` so they go last.
pub trait ControlTarget: Send + Sync {
    fn name(&self) -> String;
    /// Queues a control message; false if the node is gone.
    fn request(&self, c: Control, reply: Option<Reply>) -> bool;
    fn order(&self) -> u8 {
        100
    }
    /// Marks the node closed (shutdown).
    fn close(&self) {}
}

impl<M: MappingTable> ControlTarget for NodeShared<M> {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn request(&self, c: Control, reply: Option<Reply>) -> bool {
        self.tx.send((NodeMsg::Control(c, reply), 0)).is_ok()
    }
    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

static REGISTRY: Mutex<Vec<Weak<dyn ControlTarget>>> = Mutex::new(Vec::new());

pub fn register_node(target: Weak<dyn ControlTarget>) {
    let mut r = lock(&REGISTRY);
    r.retain(|w| w.strong_count() > 0);
    r.push(target);
}

/// Closes every live node (the last step of shutdown): `send()`, `press()`, `reset()`, ... raise
/// `map2.NodeClosed` afterwards. Events still arriving over links are processed normally.
pub fn close_all_nodes() {
    let targets: Vec<Arc<dyn ControlTarget>> = lock(&REGISTRY).iter().filter_map(|w| w.upgrade()).collect();
    for t in targets {
        t.close();
    }
}

/// `map2.reset_all(timeout=1000)` (milliseconds): `reset()` on every live node (mappers first, writers last) and wait for them.
/// Raises `map2.Timeout` if some node didn't finish within `timeout`. From user code (callbacks) every reset is
/// queued in order without waiting and it returns None: a node gets the releases of the nodes before it after its own reset,
/// which ignores them (the keys were held on its input when it reset), so the end state is the same.
#[pyfunction]
#[pyo3(signature = (timeout = 1000.0))]
pub fn reset_all(py: Python, timeout: f64) -> PyResult<()> {
    let timeout = crate::conversions::duration_ms(timeout);
    let mut targets: Vec<Arc<dyn ControlTarget>> = lock(&REGISTRY).iter().filter_map(|w| w.upgrade()).collect();
    targets.sort_by_key(|t| t.order());
    let can_wait = crate::user_code::may_wait();
    let deadline = std::time::Instant::now() + timeout;
    let mut stuck: Option<String> = None;
    // nodes are reset in order; each one is waited for before the next so writers see the releases first
    for t in targets {
        let (tx, rx) = std::sync::mpsc::channel();
        if !t.request(Control::Reset, if can_wait { Some(tx) } else { None }) || !can_wait {
            continue;
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if crate::user_code::wait_recv(py, rx, left)?.is_none() && stuck.is_none() {
            stuck = Some(t.name());
        }
    }
    match stuck {
        Some(name) => Err(crate::user_code::timed_out(&format!("'{name}'"), "reset() (map2.reset_all())", timeout)),
        None => Ok(()),
    }
}

/// Registers module-level functions of the node layer (`reset_all`).
pub fn register(m: &Bound<PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(reset_all, m)?)?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// node task

/// The runtime half of a node, owned by its task.
pub trait NodeCore: Send + 'static {
    type Table: MappingTable;
    /// Class name shown in trace lines (`"Mapper"`).
    const KIND: &'static str;
    /// The emitter all output goes through (tracing hooks into it).
    fn emitter(&mut self) -> &mut super::state::Emitter;
    /// Handles one message (control replies are sent by the runner afterwards).
    fn handle<'a>(&'a mut self, shared: &'a Arc<NodeShared<Self::Table>>, msg: NodeMsg) -> BoxFuture<'a, ()>;
    fn snapshot(&self, seq: u64) -> NodeSnapshot;
    /// Whether handling `msg` can change what [`NodeCore::snapshot`] returns. Rebuilding the snapshot is a large
    /// part of the per-message cost, and most messages are SYN_REPORTs that are just forwarded. Default: true.
    fn changes_state(&self, msg: &NodeMsg) -> bool {
        let _ = msg;
        true
    }
    /// The core's output buffer; the runner drains it with [`NodeShared::flush`] after every message.
    fn output(&mut self) -> &mut Vec<(EvdevInputEvent, SourceId)>;
    /// Keys the node handed over to another source while handling the message (see `Emitter::source_gone`).
    fn take_handovers(&mut self) -> Vec<(crate::key_primitives::Key, SourceId, SourceId)> {
        Vec::new()
    }
    /// Called after a panic while handling a message; should leave the core in a usable state.
    fn recover(&mut self) {}
}

pub fn spawn_task<C: NodeCore>(shared: &Arc<NodeShared<C::Table>>, mut rx: Receiver<(NodeMsg, Hop)>, core: C) {
    let weak = Arc::downgrade(shared);
    crate::python::get_runtime().spawn(async move {
        let mut runner = NodeRunner::new(core);
        while let Some(((msg, hop), token)) = rx.recv().await {
            let Some(shared) = weak.upgrade() else { break };
            runner.process(&shared, msg, hop).await;
            drop(shared);
            drop(token);
        }
    });
}

/// What the node task does with each message: enforce the hop limit (see [`crate::hops`]), handle it, send the output
/// (and source notifications) downstream with the next hop count, publish the state and reply to control messages. Separate from the task loop so the CPU benchmark
/// (`node::bench`) runs exactly this code.
pub(crate) struct NodeRunner<C> {
    pub core: C,
    seq: u64,
    guard: crate::hops::LoopGuard,
}

impl<C: NodeCore> NodeRunner<C> {
    pub fn new(core: C) -> Self {
        Self { core, seq: 0, guard: Default::default() }
    }

    pub async fn process(&mut self, shared: &Arc<NodeShared<C::Table>>, msg: NodeMsg, hop: Hop) {
        let core = &mut self.core;
        let name = &shared.name;
        let (mut msg, reply) = match msg {
            NodeMsg::Control(c, reply) => (NodeMsg::Control(c, None), reply),
            m => (m, None),
        };
        // the hop limit: one relaxed load and a compare per message; everything else only near the limit
        let max = crate::hops::max_hops();
        let mut dropped = false;
        if crate::hops::near_limit(hop, max) {
            if hop >= max {
                let (keep, report) = over_limit(&mut msg);
                dropped = !keep;
                if let Some(what) = report {
                    crate::hops::report_loop(shared.id, C::KIND, name, what, hop);
                }
            } else {
                crate::hops::record(name, hop);
            }
        }
        // the breadth guard: only events that went around more than LOOP_HOP nodes are counted
        let mut over_budget = false;
        if !dropped
            && hop > crate::hops::LOOP_HOP
            && let Some(budget) = crate::hops::max_loop_events()
            && let crate::hops::Verdict::Over { first } = self.guard.admit(budget)
        {
            let (keep, report) = over_limit(&mut msg);
            dropped = !keep;
            over_budget = dropped;
            if let Some(what) = report
                && first
            {
                self.guard.mark_reported();
                crate::hops::report_budget(C::KIND, name, what, budget);
            }
        }
        core.emitter().hop = hop;
        let changes_state = !dropped && core.changes_state(&msg);
        let gone = match &msg {
            NodeMsg::SourceGone(src) => Some(*src),
            _ => None,
        };
        let closing = match &msg {
            NodeMsg::SourceClosing(src) => Some(*src),
            _ => None,
        };
        // one relaxed load per message when tracing is off
        let traced = if crate::trace::enabled() && crate::trace::selected(name) {
            let traced = trace_input(&msg);
            if traced.is_some() {
                core.emitter().trace = Some(Box::default());
                if matches!(msg, NodeMsg::Event(_, SourceId::SCRIPT)) {
                    core.emitter().note(|| "sent with send()".to_string());
                }
                if crate::hops::near_limit(hop, max) {
                    core.emitter().note(|| format!("hop {hop} of max_hops={max}"));
                }
                if dropped {
                    let why = if over_budget { "loop event budget exceeded" } else { "hop limit reached" };
                    core.emitter().note(|| format!("dropped: {why} (map2.LoopError)"));
                }
            }
            traced
        } else {
            None
        };
        let res = if dropped { Ok(()) } else { AssertUnwindSafe(core.handle(shared, msg)).catch_unwind().await };
        let panicked = res.is_err();
        if let Err(panic) = res {
            shared.stats.record_panic();
            let what = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            crate::logging::warn(format!("internal error in node '{name}' (event dropped): {what}"));
            core.emitter().note(|| format!("internal error: {what}"));
            core.recover();
        }
        if traced.is_some() {
            core.output(); // records the output in the trace
        }
        if let Some((input, quiet)) = traced
            && let Some(t) = core.emitter().trace.take()
            && !(quiet && t.out.iter().all(crate::trace::is_noise) && t.notes.is_empty())
        {
            // before the output is sent, so this line usually precedes the downstream nodes' lines
            crate::trace::emit(crate::trace::node_line(C::KIND, name, &input, &t));
        }
        let next_hop = hop.saturating_add(1);
        shared.flush(core.output(), next_hop);
        if let Some(src) = closing {
            // ahead of the synthetic releases this node emits for the source: tell downstream
            for n in shared.next_links() {
                n.source_closing(src, next_hop);
            }
        }
        for (key, from, to) in core.take_handovers() {
            // after the output, before the SourceGone below: downstream moves its hold first
            for n in shared.next_links() {
                n.handover(key, from, to, next_hop);
            }
        }
        if let Some(src) = gone {
            // after this node released what the source held: tell downstream
            for n in shared.next_links() {
                n.source_gone(src, next_hop);
            }
        }
        self.seq += 1;
        if changes_state || panicked {
            shared.snapshot.store(Arc::new(core.snapshot(self.seq)));
        }
        shared.seq.store(self.seq, Ordering::SeqCst);
        if let Some(reply) = reply {
            let _ = reply.send(());
        }
    }
}

/// A message at the hop limit: whether to handle it anyway (possibly trimmed) and what to report as dropped.
/// Key releases and node-internal messages are always handled, so nothing stays stuck; key presses and repeats,
/// other events and output requests (`press()`, `tap()`, the presses of `send_after()`) are dropped. SYN/MSC events
/// are dropped silently.
fn over_limit(msg: &mut NodeMsg) -> (bool, Option<String>) {
    let key = |k: &Key| format!("'{}'", k.canonical_name());
    match msg {
        NodeMsg::Event(InputEvent::Raw(ev), _) => match Key::from_key_event(&ev.event_code) {
            Some(_) if ev.value == 0 => (true, None),
            Some(k) => (false, Some(format!("{} ({})", key(&k), if ev.value == 1 { "press" } else { "repeat" }))),
            None if crate::trace::is_noise(ev) => (false, None),
            None => (false, Some(format!("event {}", crate::testing::notation::render_one(ev)))),
        },
        NodeMsg::Control(c, _) => match c {
            Control::Press(k, _) => (false, Some(format!("press({})", key(k)))),
            Control::Tap(k, _) => (false, Some(format!("tap({})", key(k)))),
            Control::EmitSeq(seq) => {
                // releases go out, so `{x up}` still ends an earlier `{x down}`
                let first = seq.iter().find(|a| a.value != 0).map(|a| key(&a.key));
                seq.retain(|a| a.value == 0);
                let report = first.map(|k| format!("send_after() of {k}"));
                (!seq.is_empty(), report)
            }
            Control::Release(_)
            | Control::Reset
            | Control::ReleaseAll
            | Control::Sync
            | Control::Timer(_)
            | Control::Interrupt => (true, None),
        },
        NodeMsg::SourceGone(_) | NodeMsg::SourceClosing(_) | NodeMsg::Unlinked(..) | NodeMsg::Handover(..) => {
            (true, None)
        }
    }
}

/// How a message is shown in a trace line, and whether the line is "quiet" (left out unless the node emitted
/// something or noted anything). `None`: not traced (SYN/MSC events).
fn trace_input(msg: &NodeMsg) -> Option<(String, bool)> {
    let key = |k: &Key| k.canonical_name();
    Some(match msg {
        NodeMsg::Event(InputEvent::Raw(ev), _) => {
            if crate::trace::is_noise(ev) {
                return None;
            }
            (crate::testing::notation::render_one(ev), false)
        }
        NodeMsg::Control(c, _) => match c {
            Control::Reset => ("reset()".to_string(), false),
            Control::ReleaseAll => ("release_all()".to_string(), false),
            Control::Press(k, m) => (format!("press(\"{}{}\")", m.to_prefix_string(), key(k)), false),
            Control::Release(k) => (format!("release(\"{}\")", key(k)), false),
            Control::Tap(k, m) => (format!("tap(\"{}{}\")", m.to_prefix_string(), key(k)), false),
            Control::EmitSeq(_) => ("send_after()".to_string(), false),
            Control::Sync => ("sync()".to_string(), true),
            Control::Timer(_) => ("timer".to_string(), true),
            Control::Interrupt => ("interrupt()".to_string(), false),
        },
        NodeMsg::SourceGone(src) => (format!("{} disconnected", crate::device::sources::label(*src)), true),
        NodeMsg::SourceClosing(src) => (format!("{} closing", crate::device::sources::label(*src)), true),
        NodeMsg::Unlinked(k, _) => (format!("-{} (unlinked)", key(k)), false),
        NodeMsg::Handover(k, from, to) => (
            format!(
                "{} handed over from {} to {}",
                key(k),
                crate::device::sources::label(*from),
                crate::device::sources::label(*to)
            ),
            true,
        ),
    })
}

/// Starts a node timer: after `delay` (on the map2 clock), `Control::Timer(id)` is queued on the node with hop count
/// `hop` (the hop of the message that started it: delayed output counts as output of that message).
pub fn start_timer(tx: &Sender<(NodeMsg, Hop)>, delay: Duration, id: u64, hop: Hop) -> tokio::task::JoinHandle<()> {
    let tx = tx.clone();
    crate::testing::spawn(async move {
        crate::testing::sleep(delay).await;
        // [T] quiet: the node may be freed by now
        let _ = tx.send_quiet((NodeMsg::Control(Control::Timer(id), None), hop));
    })
}

// ---------------------------------------------------------------------------------------------------------------
// Python helpers shared by the node classes

/// Resolves a key name for `is_held` / `press` and similar: modifier kinds (`"ctrl"`) match either side.
pub enum KeyQuery {
    Kind(crate::modifier::ModifierKind),
    Key(Key),
    /// a virtual name that was never used: can't be held
    UnknownVirtual,
}

pub fn parse_key_query(name: &str, transformer: &XKBTransformer) -> PyResult<KeyQuery> {
    let trimmed = name.trim();
    let inner = trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')).unwrap_or(trimmed).trim();
    if let Some(kind) = crate::modifier::ModifierKind::from_name(inner) {
        return Ok(KeyQuery::Kind(kind));
    }
    // "&nav" / "{%launch}": queries don't register names
    let mut chars = inner.chars();
    if let Some(kind) = chars.next().and_then(crate::modifier::VirtualKind::from_sigil)
        && !chars.as_str().is_empty()
    {
        return match crate::modifier::VirtualId::lookup(kind, chars.as_str()) {
            Ok(Some(id)) => Ok(KeyQuery::Key(id.key())),
            Ok(None) => Ok(KeyQuery::UnknownVirtual),
            Err(e) => Err(pyo3::exceptions::PyValueError::new_err(e.to_string())),
        };
    }
    parse_key(trimmed, Some(transformer)).map(KeyQuery::Key).map_err(super::callback::parse_anyhow_to_py)
}

pub fn key_names(py: Python, keys: &[Key]) -> PyResult<PyObject> {
    let names: Vec<String> = keys.iter().map(|k| k.canonical_name()).collect();
    Ok(pyo3::types::PyFrozenSet::new(py, &names)?.into_any().unbind())
}

pub fn modifier_names(py: Python, mods: crate::modifier::ModifierSet) -> PyResult<PyObject> {
    Ok(pyo3::types::PyFrozenSet::new(py, mods.names())?.into_any().unbind())
}

/// Parses a single key action with optional modifiers for `press`/`tap` (`"a"`, `"^c"`, `"{left_shift}"`).
pub fn parse_press_key(raw: &str, transformer: &XKBTransformer) -> PyResult<(Key, crate::modifier::ModifierPattern)> {
    match parse_key_action_with_mods(raw, Some(transformer)).map_err(super::callback::parse_anyhow_to_py)? {
        ParsedKeyAction::KeyClickAction(a) => Ok((a.key, a.modifiers)),
        _ => Err(crate::error::parse_error(
            "expected a single key, optionally with modifier flags",
            raw,
            Some(0),
            Some("e.g. 'a', '^c' or 'left_shift'".to_string()),
        )),
    }
}

/// Common Python methods of all mapping nodes. The class must have a field `link: Arc<NodeShared<_>>`.
/// Usage: `node_pymethods! { #[pymethods] impl Mapper { /* class-specific methods */ } }`.
#[macro_export]
macro_rules! node_pymethods {
    (#[$attr:meta] impl $ty:ident { $($extra:tt)* }) => {
        // the attribute comes from the caller so pyo3's generated identifiers share the caller's hygiene
        #[$attr]
        impl $ty {
            $($extra)*

            /// Link this node's output to `target`. Cycles are allowed (see `map2.default(max_hops=...)`).
            pub fn link_to(&self, target: &Bound<PyAny>) -> PyResult<()> {
                (self.link.clone() as Arc<dyn LinkSrc>).py_link_to(target)
            }

            /// Remove the link from this node to `target`. Returns False if there was none.
            pub fn unlink_to(&self, target: &Bound<PyAny>) -> PyResult<bool> {
                (self.link.clone() as Arc<dyn LinkSrc>).py_unlink_to(target)
            }

            /// Remove all links from this node to other nodes.
            pub fn unlink_to_all(&self) {
                (self.link.clone() as Arc<dyn LinkSrc>).py_unlink_to_all();
            }

            /// Link `target`'s output to this node (same as `target.link_to(self)`).
            pub fn link_from(&self, target: &Bound<PyAny>) -> PyResult<()> {
                (self.link.clone() as Arc<dyn LinkDst>).py_link_from(target)
            }

            /// Remove the link from `target` to this node. Returns False if there was none.
            pub fn unlink_from(&self, target: &Bound<PyAny>) -> PyResult<bool> {
                (self.link.clone() as Arc<dyn LinkDst>).py_unlink_from(target)
            }

            /// Remove all links from other nodes to this node.
            pub fn unlink_from_all(&self) {
                (self.link.clone() as Arc<dyn LinkDst>).py_unlink_from_all();
            }

            /// Remove all links to and from this node.
            pub fn unlink_all(&self) {
                self.unlink_from_all();
                self.unlink_to_all();
            }

            /// Move this node's inputs to `target` and link `target` to this node (`a -> self` becomes
            /// `a -> target -> self`).
            pub fn insert_before(&self, target: &Bound<PyAny>) -> PyResult<()> {
                (self.link.clone() as Arc<dyn LinkDst>).py_insert_before(target)
            }

            /// Move this node's outputs to `target` and link this node to `target` (`self -> b` becomes
            /// `self -> target -> b`).
            pub fn insert_after(&self, target: &Bound<PyAny>) -> PyResult<()> {
                (self.link.clone() as Arc<dyn LinkSrc>).py_insert_after(target)
            }

            /// The node's name (`name=` constructor argument, or a generated one like "mapper 3").
            #[getter]
            pub fn name(&self) -> String {
                self.link.name.clone()
            }

            /// The nodes this node sends its output to.
            #[getter]
            pub fn next(&self, py: Python) -> Vec<PyObject> {
                self.link.next_links().into_iter().map(|v| v.py_object().clone_ref(py)).collect()
            }

            /// The nodes that send their output to this node.
            #[getter]
            pub fn prev(&self, py: Python) -> Vec<PyObject> {
                (self.link.clone() as Arc<dyn LinkDst>).prev().into_iter().map(|v| v.py_object().clone_ref(py)).collect()
            }

            /// Feed a key sequence into this node's input, as if it came from upstream (it goes through the
            /// mappings). Keys pressed this way are tracked separately and released by `reset()`.
            pub fn send(&self, py: Python, val: &str) -> PyResult<()> {
                let actions = parse_key_sequence(val, Some(&self.link.transformer))
                    .map_err($crate::node::callback::parse_anyhow_to_py)?
                    .to_key_actions();
                let hop = $crate::hops::start_hop(py);
                for action in actions {
                    self.link.inject(action.to_input_ev(), $crate::node::state::SourceId::SCRIPT, hop)?;
                }
                Ok(())
            }

            /// Emit a key sequence on this node's output (bypassing the mappings). `{x down}` stays held until
            /// `{x up}` or `reset()`.
            pub fn send_after(&self, py: Python, val: &str) -> PyResult<()> {
                let seq = parse_key_sequence(val, Some(&self.link.transformer))
                    .map_err($crate::node::callback::parse_anyhow_to_py)?
                    .to_key_actions_with_mods();
                self.link.control(py, $crate::node::state::Control::EmitSeq(seq), false, 0.0, "", "")?;
                Ok(())
            }

            /// One consistent snapshot of the node's state. Lock-free; safe from any thread and from callbacks.
            pub fn state(&self) -> $crate::node::state_py::NodeState {
                let (snapshot, seq) = self.link.state();
                $crate::node::state_py::NodeState::new(snapshot, seq)
            }

            /// Modifiers used for matching (held, not consumed by a mapping), e.g. `frozenset({'left_ctrl', '&nav'})`.
            #[getter]
            pub fn modifiers(&self, py: Python) -> PyResult<PyObject> {
                $crate::node::shell::modifier_names(py, self.link.snapshot().modifiers)
            }

            /// Keys held on this node's input (canonical names).
            #[getter]
            pub fn pressed_keys(&self, py: Python) -> PyResult<PyObject> {
                $crate::node::shell::key_names(py, &self.link.snapshot().pressed_keys())
            }

            /// Keys this node currently holds down on its output (canonical names).
            #[getter]
            pub fn output_keys(&self, py: Python) -> PyResult<PyObject> {
                $crate::node::shell::key_names(py, &self.link.snapshot().output)
            }

            /// True if `key` is held. Kind names (`"ctrl"`) match either side, sided names (`"left_ctrl"`) that side;
            /// virtual keys and modifiers are written `"%launch"` / `"&nav"`. On the input side, modifiers are checked
            /// against `modifiers` (what matching sees).
            #[pyo3(signature = (key, *, side = "input"))]
            pub fn is_held(&self, key: &str, side: &str) -> PyResult<bool> {
                $crate::node::state_py::is_held(&self.link.snapshot(), key, side, &self.link.transformer)
            }

            /// Release every key this node holds downstream, ignore keys currently held on the input until they
            /// are pressed again, and clear transient state (text buffer, pending chord, pending tap). Mappings are
            /// kept (see `clear_mappings()`). Raises `map2.Timeout` if waiting took longer than `timeout` milliseconds. Never waits in a callback: the
            /// reset is queued in order.
            #[pyo3(signature = (*, wait = true, timeout = 1000.0))]
            pub fn reset(&self, py: Python, wait: bool, timeout: f64) -> PyResult<()> {
                self.link.control(py, $crate::node::state::Control::Reset, wait, timeout, stringify!($ty), "reset()")
            }

            /// Release every key this node holds downstream and ignore keys currently held on the input until they
            /// are pressed again. Mappings and buffers are kept. Never waits in a callback.
            #[pyo3(signature = (*, wait = true, timeout = 1000.0))]
            pub fn release_all(&self, py: Python, wait: bool, timeout: f64) -> PyResult<()> {
                self.link.control(py, $crate::node::state::Control::ReleaseAll, wait, timeout, stringify!($ty), "release_all()")
            }

            /// Hold `key` on the output side (single-key syntax, modifier flags allowed: `"^c"`). Tracked, so
            /// `reset()` releases it.
            pub fn press(&self, py: Python, key: &str) -> PyResult<()> {
                let (key, mods) = $crate::node::shell::parse_press_key(key, &self.link.transformer)?;
                self.link.control(py, $crate::node::state::Control::Press(key, mods), false, 0.0, "", "")?;
                Ok(())
            }

            /// Drop a hold taken with `press()`. Keys also held by an active mapping stay down.
            pub fn release(&self, py: Python, key: &str) -> PyResult<()> {
                let (key, _) = $crate::node::shell::parse_press_key(key, &self.link.transformer)?;
                self.link.control(py, $crate::node::state::Control::Release(key), false, 0.0, "", "")?;
                Ok(())
            }

            /// Tap `key` (with modifier flags) on the output side.
            pub fn tap(&self, py: Python, key: &str) -> PyResult<()> {
                let (key, mods) = $crate::node::shell::parse_press_key(key, &self.link.transformer)?;
                self.link.control(py, $crate::node::state::Control::Tap(key, mods), false, 0.0, "", "")?;
                Ok(())
            }

            /// Block until every event queued to this node before the call has been processed. Raises
            /// `map2.Timeout` after `timeout` milliseconds, and `RuntimeError` in a callback (waiting there could
            /// deadlock).
            #[pyo3(signature = (timeout = 1000.0))]
            pub fn sync(&self, py: Python, timeout: f64) -> PyResult<()> {
                if !$crate::user_code::may_wait() {
                    return Err($crate::user_code::cannot_wait_here("sync()"));
                }
                self.link.control(py, $crate::node::state::Control::Sync, true, timeout, stringify!($ty), "sync()")
            }

            /// Remove all mappings and handlers. Keys held right now still release correctly.
            pub fn clear_mappings(&self) {
                // the old callbacks are dropped after the lock is released (dropping can run Python code)
                let old = std::mem::take(&mut *$crate::node_util::lock(&self.link.table));
                drop(old);
            }

            /// Whether map2 shut down: `send()`, `press()` and the other methods that feed or drive the node
            /// raise `map2.NodeClosed`.
            #[getter]
            pub fn closed(&self) -> bool {
                self.link.is_closed()
            }

            fn __repr__(&self) -> String {
                format!("<{} '{}'>", stringify!($ty), self.link.name)
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    use super::*;
    use crate::node::mapper::MapperTable;

    struct Counter(Uuid, AtomicUsize);

    impl LinkDst for Counter {
        fn id(&self) -> &Uuid {
            &self.0
        }
        fn link_from(&self, _node: Arc<dyn LinkSrc>) -> Result<()> {
            Ok(())
        }
        fn unlink_from(&self, _id: &Uuid) -> Result<bool> {
            Ok(false)
        }
        fn send(&self, _ev: InputEvent) -> Result<()> {
            self.1.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn py_object(&self) -> Arc<PyObject> {
            unreachable!()
        }
        fn clear_prev(&self) -> Vec<Arc<dyn LinkSrc>> {
            vec![]
        }
        fn prev(&self) -> Vec<Arc<dyn LinkSrc>> {
            vec![]
        }
    }

    fn counter() -> Arc<Counter> {
        Arc::new(Counter(Uuid::new_v4(), AtomicUsize::new(0)))
    }

    fn node() -> Arc<NodeShared<MapperTable>> {
        let t = Arc::new(XKBTransformer::new("pc105", "us", None, None).unwrap());
        let (shared, rx) = NodeShared::<MapperTable>::new("test".into(), t, |py, _| Ok(py.None()));
        std::mem::forget(rx);
        shared
    }

    fn events(n: usize) -> Vec<(EvdevInputEvent, SourceId)> {
        let key: Key = KEY_A.into();
        (0..n).map(|i| (key.to_input_ev((i % 2) as i32), SourceId::UPSTREAM)).collect()
    }

    #[test]
    fn a_press_that_arrives_after_its_link_was_removed_is_dropped() {
        let t = Arc::new(XKBTransformer::new("pc105", "us", None, None).unwrap());
        let (dst, mut rx) = NodeShared::<MapperTable>::new("dst".into(), t, |py, _| Ok(py.None()));
        let src = node();
        let mut press = |key: evdev_rs::enums::EV_KEY, value| {
            let ev = InputEvent::Raw(Key::from(key).to_input_ev(value));
            dst.send_from(ev, SourceId::UPSTREAM, Origin::Node(src.id), 0).unwrap();
            rx.try_recv().is_some()
        };
        dst.link_from(src.clone()).unwrap();
        assert!(press(KEY_A, 1) && press(KEY_A, 0));
        dst.unlink_from(&src.id).unwrap();
        assert!(!press(KEY_A, 1));
        assert!(press(KEY_A, 0)); // harmless without a press
    }

    #[test]
    fn flush_sends_every_event_to_every_destination_and_keeps_the_buffer() {
        let shared = node();
        let mut out = events(4);
        shared.flush(&mut out, 0); // no destinations: dropped
        assert!(out.is_empty());
        let (a, b) = (counter(), counter());
        shared.link_to(a.clone()).unwrap();
        out = events(4);
        let cap = out.capacity();
        shared.flush(&mut out, 0);
        assert_eq!(a.1.load(Ordering::SeqCst), 4);
        assert!(out.is_empty() && out.capacity() == cap);
        shared.link_to(b.clone()).unwrap();
        shared.flush(&mut events(3), 0);
        assert_eq!((a.1.load(Ordering::SeqCst), b.1.load(Ordering::SeqCst)), (7, 3));
        assert!(shared.unlink_to(a.id()).unwrap());
        shared.flush(&mut events(2), 0);
        assert_eq!((a.1.load(Ordering::SeqCst), b.1.load(Ordering::SeqCst)), (7, 5));
        assert_eq!(shared.clear_next().len(), 1);
        shared.flush(&mut events(2), 0);
        assert_eq!(b.1.load(Ordering::SeqCst), 5);
        assert!(shared.next_links().is_empty());
    }

    /// Links change while another thread flushes: a destination linked for the whole time gets every event, one that
    /// is linked once the change returned gets every later event, and one that was unlinked gets nothing more.
    #[test]
    fn link_changes_during_flush() {
        let shared = node();
        let fixed = counter();
        shared.link_to(fixed.clone()).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let flushed = Arc::new(AtomicUsize::new(0));
        let flusher = {
            let (shared, stop, flushed) = (shared.clone(), stop.clone(), flushed.clone());
            std::thread::spawn(move || {
                let mut out = Vec::new();
                while !stop.load(Ordering::SeqCst) {
                    out.extend(events(2));
                    shared.flush(&mut out, 0);
                    flushed.fetch_add(2, Ordering::SeqCst);
                }
            })
        };
        for _ in 0..2000 {
            let c = counter();
            shared.link_to(c.clone()).unwrap();
            // flushes that start after link_to returned reach `c`
            let start = flushed.load(Ordering::SeqCst);
            while flushed.load(Ordering::SeqCst) < start + 4 {
                std::thread::yield_now();
            }
            assert!(c.1.load(Ordering::SeqCst) >= 2);
            assert!(shared.unlink_to(c.id()).unwrap());
            // after unlink_to returned, at most the flush in progress still reaches `c`
            let start = flushed.load(Ordering::SeqCst);
            while flushed.load(Ordering::SeqCst) < start + 4 {
                std::thread::yield_now();
            }
            let n = c.1.load(Ordering::SeqCst);
            let start = flushed.load(Ordering::SeqCst);
            while flushed.load(Ordering::SeqCst) < start + 4 {
                std::thread::yield_now();
            }
            assert_eq!(c.1.load(Ordering::SeqCst), n);
        }
        stop.store(true, Ordering::SeqCst);
        flusher.join().unwrap();
        assert_eq!(fixed.1.load(Ordering::SeqCst), flushed.load(Ordering::SeqCst));
        assert_eq!(shared.next_links().len(), 1);
    }
}
