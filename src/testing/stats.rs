//! Per-node counters (received / dropped / queued / panics), exposed as `map2.testing.stats()`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

#[derive(Debug, Default)]
pub struct NodeStats {
    name: Mutex<String>,
    /// The testing session the node was created in, see [`SESSION`].
    session: u64,
    pub received: AtomicU64,
    pub dropped: AtomicU64,
    pub queued: AtomicU64,
    pub panics: AtomicU64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatsSnapshot {
    pub name: String,
    pub received: u64,
    pub dropped: u64,
    pub queued: u64,
    pub panics: u64,
}

static REGISTRY: Mutex<Vec<Weak<NodeStats>>> = Mutex::new(Vec::new());
/// Totals survive node destruction; reset by `testing.session()`.
static TOTAL_DROPPED: AtomicU64 = AtomicU64::new(0);
static TOTAL_PANICS: AtomicU64 = AtomicU64::new(0);
/// Counts `reset_totals()` calls. The totals leave out nodes of earlier sessions: one that is still referenced can
/// be reset by `map2.reset_all()` and then writes to a node that was closed back then.
static SESSION: AtomicU64 = AtomicU64::new(0);

impl NodeStats {
    pub fn name(&self) -> String {
        self.name.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn set_name(&self, name: impl Into<String>) {
        *self.name.lock().unwrap_or_else(|e| e.into_inner()) = name.into();
    }
    pub fn record_drop(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
        if self.session == SESSION.load(Ordering::Relaxed) {
            TOTAL_DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }
    /// Call from the node shell's `catch_unwind` handler.
    pub fn record_panic(&self) {
        self.panics.fetch_add(1, Ordering::Relaxed);
        TOTAL_PANICS.fetch_add(1, Ordering::Relaxed);
    }
    pub fn snapshot(&self) -> StatsSnapshot {
        StatsSnapshot {
            name: self.name(),
            received: self.received.load(Ordering::Relaxed),
            dropped: self.dropped.load(Ordering::Relaxed),
            queued: self.queued.load(Ordering::Relaxed),
            panics: self.panics.load(Ordering::Relaxed),
        }
    }
}

/// Register a node's stats block. Keep the returned `Arc` in the node (it is held weakly here).
pub fn register(name: impl Into<String>) -> Arc<NodeStats> {
    let session = SESSION.load(Ordering::Relaxed);
    let stats = Arc::new(NodeStats { name: Mutex::new(name.into()), session, ..Default::default() });
    let mut reg = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    reg.retain(|w| w.strong_count() > 0);
    reg.push(Arc::downgrade(&stats));
    stats
}

/// Record a panic for a node that has no stats block at hand.
pub fn record_panic_global() {
    TOTAL_PANICS.fetch_add(1, Ordering::Relaxed);
}

/// Snapshots of all live nodes, in registration order.
pub fn snapshot_all() -> Vec<StatsSnapshot> {
    let reg = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    reg.iter().filter_map(|w| w.upgrade()).map(|s| s.snapshot()).collect()
}

/// (dropped, panics) totals since the last reset, including nodes that no longer exist. Drops of nodes created
/// before the reset aren't counted.
pub fn totals() -> (u64, u64) {
    (TOTAL_DROPPED.load(Ordering::Relaxed), TOTAL_PANICS.load(Ordering::Relaxed))
}

pub fn reset_totals() {
    SESSION.fetch_add(1, Ordering::Relaxed);
    TOTAL_DROPPED.store(0, Ordering::Relaxed);
    TOTAL_PANICS.store(0, Ordering::Relaxed);
}
