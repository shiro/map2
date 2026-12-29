//! Loop protection for node graphs with cycles: the hop counter.
//!
//! Links may form cycles (including a node linked to itself), and callbacks may send events back into nodes they
//! were called from. To keep such loops from running forever, every event on a node's queue carries a hop count
//! (next to the message, see `NodeShared::tx`):
//! - events from devices, and events injected by code that doesn't run on behalf of an event (the main thread,
//!   threads the script started), start at 0;
//! - whatever a node emits while handling a message (pass-through, remaps, sequences, callback returns, releases
//!   for a source that went away, ...) carries the message's hop + 1, and so does output a node emits later on
//!   behalf of it (timers started by it: ModifierMapper tap/hold, chord window, TextMapper replacement);
//! - calls that inject events from a callback (`send()`, `press()`, `tap()`, `send_after()`, `Reader.send()`, ...)
//!   start at the triggering event's hop + 1, each call afresh: from a sync callback through a thread-local set by
//!   the callback's user-code scope ([`crate::user_code::enter_event`]), from an `async def` callback through a
//!   Python context variable, so it follows the coroutine into `asyncio.create_task()` and `asyncio.to_thread()`.
//!
//! A node drops a message whose hop count reached the limit ([`max_hops`], `map2.default(max_hops=...)`, 64 by
//! default) and reports a `map2.LoopError` once per burst (see [`report_loop`]). Key releases and node-internal
//! messages (reset, timers, unplug notifications) are never dropped, so no key stays stuck: a release whose press was
//! dropped is ignored by the next node like any release of a key it doesn't hold.
//!
//! Cost on the event path: one `u32` beside each queued message, one relaxed atomic load and two compares per
//! message; the bookkeeping below only runs for events within [`TRAIL`] hops of the limit.

use crate::node_util::lock;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use pyo3::prelude::*;
use pyo3::sync::GILOnceCell;

/// A hop count.
pub type Hop = u32;

/// `map2.default(max_hops=...)` default.
pub const DEFAULT_MAX_HOPS: Hop = 64;

/// The last hops before the limit: recorded for the LoopError's node list and shown in trace lines.
pub const TRAIL: Hop = 8;

/// A burst of drops of one key at one node is reported once; it ends after this much quiet (on the map2 clock, so in
/// a testing session it lasts until `advance()`).
const BURST_GAP: Duration = Duration::from_millis(500);

static MAX_HOPS: AtomicU32 = AtomicU32::new(DEFAULT_MAX_HOPS);

/// `map2.default(max_loop_events=...)` default.
pub const DEFAULT_MAX_LOOP_EVENTS: u32 = 1000;

/// Events that passed more nodes than this count as "looping" for the breadth guard. Real chains (a few mappers,
/// a chord, a modifier) stay well below; a cycle gets past it after one round of a short loop.
pub const LOOP_HOP: Hop = 8;

/// 0 disables the breadth guard.
static MAX_LOOP_EVENTS: AtomicU32 = AtomicU32::new(DEFAULT_MAX_LOOP_EVENTS);

/// The breadth guard's budget: looping events one node accepts per burst (`None`: the guard is off).
#[inline]
pub fn max_loop_events() -> Option<u32> {
    match MAX_LOOP_EVENTS.load(Ordering::Relaxed) {
        0 => None,
        n => Some(n),
    }
}

/// Sets the budget (`None` disables the guard, `Some(n)` with n >= 1 sets it).
pub fn set_max_loop_events(n: Option<u32>) {
    MAX_LOOP_EVENTS.store(n.unwrap_or(0), Ordering::Relaxed);
}

/// Per-node state of the breadth guard (the hop limit bounds depth, this bounds fan-out: a cycle whose nodes
/// emit several events per event doubles them at every hop).
#[derive(Default)]
pub struct LoopGuard {
    count: u32,
    last: Option<Instant>,
    tripped: bool,
}

/// What the guard says about one looping message.
pub enum Verdict {
    Pass,
    /// Over budget: drop (exempt messages still pass); `first` is set for the first drop of a burst.
    Over {
        first: bool,
    },
}

/// Whether a burst that was last active at `last` has ended. The virtual clock of a new testing session starts over,
/// so `last` can be later than `now`.
fn burst_over(last: Instant, now: Instant) -> bool {
    now.checked_duration_since(last).is_none_or(|quiet| quiet >= BURST_GAP)
}

impl LoopGuard {
    /// Accounts for a message at a hop above [`LOOP_HOP`]; a burst ends after [`BURST_GAP`] without such messages.
    pub fn admit(&mut self, budget: u32) -> Verdict {
        let now = crate::testing::now();
        if self.last.is_none_or(|t| burst_over(t, now)) {
            self.count = 0;
            self.tripped = false;
        }
        self.last = Some(now);
        self.count = self.count.saturating_add(1);
        if self.count > budget { Verdict::Over { first: !self.tripped } } else { Verdict::Pass }
    }

    /// The first droppable message of the burst was reported.
    pub fn mark_reported(&mut self) {
        self.tripped = true;
    }
}

/// The hop limit: a node drops (most) messages whose hop count is at least this.
#[inline]
pub fn max_hops() -> Hop {
    MAX_HOPS.load(Ordering::Relaxed)
}

/// Sets the limit (`None`: the default). Values below 1 are clamped to 1.
pub fn set_max_hops(n: Option<Hop>) {
    MAX_HOPS.store(n.unwrap_or(DEFAULT_MAX_HOPS).max(1), Ordering::Relaxed);
}

/// Whether a message at `hop` is within [`TRAIL`] hops of `max`.
#[inline]
pub fn near_limit(hop: Hop, max: Hop) -> bool {
    hop.saturating_add(TRAIL) >= max
}

// ---------------------------------------------------------------------------------------------------------------
// context of calls made from user code

/// The context variable carrying the hop count into async callbacks and what they start.
fn context_var(py: Python<'_>) -> PyResult<&Bound<'_, PyAny>> {
    static VAR: GILOnceCell<Py<PyAny>> = GILOnceCell::new();
    VAR.get_or_try_init(py, || -> PyResult<Py<PyAny>> {
        Ok(py.import("contextvars")?.getattr("ContextVar")?.call1(("map2_hop",))?.unbind())
    })
    .map(|v| v.bind(py))
}

/// Sets the hop count in the current Python context (the task of an async callback, before its coroutine runs).
pub fn set_async_context(py: Python, hop: Hop) {
    if let Ok(var) = context_var(py) {
        let _ = var.call_method1("set", (hop,));
    }
}

/// The hop count events injected by the calling code start at: inside a sync callback (or code it calls) the
/// triggering event's hop + 1, inside an async callback's task (and tasks and `to_thread` calls it started) the same
/// through the context variable, anywhere else 0.
pub fn start_hop(py: Python) -> Hop {
    if let Some(h) = crate::user_code::event_hop() {
        return h;
    }
    context_var(py).and_then(|var| var.call_method1("get", (0,))).and_then(|v| v.extract::<Hop>()).unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------------------------
// reporting

/// Recent (node name, hop) pairs of messages handled near the limit, newest last.
static TRAIL_LOG: Mutex<VecDeque<(String, Hop)>> = Mutex::new(VecDeque::new());
const TRAIL_LOG_LEN: usize = 64;

/// When each (node, what) burst last dropped something.
static BURSTS: Mutex<Vec<(uuid::Uuid, String, Instant)>> = Mutex::new(Vec::new());

/// Records that the node `name` handled a message at `hop` (call only when [`near_limit`]).
pub fn record(name: &str, hop: Hop) {
    let mut log = lock(&TRAIL_LOG);
    if log.len() >= TRAIL_LOG_LEN {
        log.pop_front();
    }
    log.push_back((name.to_string(), hop));
}

/// The nodes that handled the hops right before `hop`, oldest first (at most `n`), from the trail log.
fn last_nodes(hop: Hop, n: usize) -> Vec<String> {
    let log = lock(&TRAIL_LOG);
    let mut out = Vec::new();
    let mut want = hop;
    for (name, h) in log.iter().rev() {
        if out.len() >= n || want == 0 {
            break;
        }
        if *h == want - 1 {
            out.push(name.clone());
            want -= 1;
        }
    }
    out.reverse();
    out
}

/// Forgets bursts and the trail (start/end of a `map2.testing` session).
pub fn reset() {
    lock(&TRAIL_LOG).clear();
    lock(&BURSTS).clear();
    set_max_hops(None);
    set_max_loop_events(Some(DEFAULT_MAX_LOOP_EVENTS));
}

/// Whether a drop of `what` at `node` starts a new burst (and should be reported).
fn new_burst(node: uuid::Uuid, what: &str) -> bool {
    let mut bursts = lock(&BURSTS);
    // with the lock held: another node must not store a later time in between, which would look like an ended burst
    let now = crate::testing::now();
    bursts.retain(|(_, _, t)| !burst_over(*t, now));
    match bursts.iter_mut().find(|(n, w, _)| *n == node && w == what) {
        Some(entry) => {
            entry.2 = now;
            false
        }
        None => {
            bursts.push((node, what.to_string(), now));
            true
        }
    }
}

/// The node `name` dropped `what` (`"'a' (press)"`) at `hop`: reports a `map2.LoopError` through the background
/// error policy unless this burst was reported already. Called on the node task; the report runs on the blocking
/// pool (it needs the GIL and may run the `on_error` handler), holding an in-flight token so `settle()` waits for it.
pub fn report_loop(node: uuid::Uuid, kind: &str, name: &str, what: String, hop: Hop) {
    if !new_burst(node, &what) {
        return;
    }
    let mut nodes = last_nodes(hop, 5);
    nodes.push(name.to_string());
    let path = nodes.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(" -> ");
    let message = format!(
        "{what} was dropped at {kind} '{name}': it went through {hop} nodes, the limit (map2.default(max_hops=...)) \
         is {max}. The node graph or a callback keeps sending it around in a loop. Last nodes: {path}",
        max = max_hops()
    );
    send_report(kind, name, message);
}

/// The node `name` went over its breadth budget (see [`LoopGuard`]) and dropped `what`: reports a `map2.LoopError`
/// (the caller reports once per burst).
pub fn report_budget(kind: &str, name: &str, what: String, budget: u32) {
    let message = format!(
        "{what} was dropped at {kind} '{name}': more than {budget} events came in around a loop within one burst, \
         the budget (map2.default(max_loop_events=...)). A loop in the node graph or a callback keeps fanning \
         events out; all looping events at this node are dropped until it goes quiet for a moment."
    );
    send_report(kind, name, message);
}

fn send_report(kind: &str, name: &str, message: String) {
    let context = format!("{kind} '{name}'");
    let node_name = name.to_string();
    let token = crate::testing::Token::new();
    let report = move || {
        Python::with_gil(|py| {
            let err = crate::error::map2_err(crate::error::Map2Exc::LoopError, message);
            let ctx = pyo3::types::PyDict::new(py);
            let _ = ctx.set_item("node", &node_name);
            crate::error::report_callback_error_ctx(py, err, &context, Some(ctx.into_any().unbind()));
        });
        drop(token);
    };
    match tokio::runtime::Handle::try_current() {
        Ok(h) => {
            h.spawn_blocking(report);
        }
        Err(_) => report(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trail_follows_decreasing_hops() {
        lock(&TRAIL_LOG).clear();
        for (n, h) in [("x", 3), ("a", 60), ("b", 61), ("other", 10), ("c", 62), ("a", 63)] {
            record(n, h);
        }
        assert_eq!(last_nodes(64, 5), ["a", "b", "c", "a"]);
        assert_eq!(last_nodes(64, 2), ["c", "a"]);
        lock(&TRAIL_LOG).clear();
    }

    #[test]
    fn bursts_are_reported_once() {
        let node = uuid::Uuid::new_v4();
        assert!(new_burst(node, "'a' (press)"));
        assert!(!new_burst(node, "'a' (press)"));
        assert!(new_burst(node, "'b' (press)"));
        assert!(new_burst(uuid::Uuid::new_v4(), "'a' (press)"));
    }

    #[test]
    fn a_burst_is_reported_once_while_other_nodes_drop_too() {
        let count = || {
            let node = uuid::Uuid::new_v4();
            (0..20_000).filter(|_| new_burst(node, "'a' (press)")).count()
        };
        // more than 4 only if a thread doesn't run at all for 500 ms in between; thousands without the lock
        let reports: usize = std::thread::scope(|s| {
            let threads: Vec<_> = (0..4).map(|_| s.spawn(count)).collect();
            threads.into_iter().map(|t| t.join().unwrap()).sum()
        });
        assert!(reports <= 40, "{reports} reports for 4 nodes");
    }
}
