//! Clock seam: real time in production, a virtual clock inside `map2.testing.session()`.
//!
//! All map2 timing sites must use [`sleep`] / [`now`] instead of `tokio::time`.
//!
//! [`sleep`] **parks the caller's in-flight token**: it must only be awaited from a context that holds one
//! (a node loop while handling an event, or a task started with [`crate::testing::spawn`]). While parked the
//! work doesn't count for `settle()`; when the virtual clock fires the timer (`advance()`), the token is
//! unparked *before* the task is woken so `settle()` can't observe a spurious 0.

use super::inflight;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

static VIRTUAL: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotState {
    Parked,
    Fired,
    Cancelled,
}

struct Slot {
    at_ns: u64,
    epoch: u64,
    state: Mutex<(SlotState, Option<tokio::sync::oneshot::Sender<()>>)>,
}

impl Slot {
    /// Fire: unpark (+1) and wake. No-op if cancelled.
    fn fire(&self) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.0 != SlotState::Parked {
            return false;
        }
        st.0 = SlotState::Fired;
        inflight::inc_in(self.epoch);
        if let Some(tx) = st.1.take() {
            let _ = tx.send(());
        }
        true
    }
}

struct VClock {
    now_ns: u64,
    seq: u64,
    heap: BinaryHeap<Reverse<(u64, u64)>>,
    slots: std::collections::HashMap<u64, Arc<Slot>>,
    /// timers left over from a previous session: never fired, kept so their tasks stay parked.
    orphans: Vec<Arc<Slot>>,
}

fn vclock() -> &'static Mutex<VClock> {
    static V: OnceLock<Mutex<VClock>> = OnceLock::new();
    V.get_or_init(|| {
        Mutex::new(VClock { now_ns: 0, seq: 0, heap: BinaryHeap::new(), slots: Default::default(), orphans: vec![] })
    })
}

fn base() -> Instant {
    static B: OnceLock<Instant> = OnceLock::new();
    *B.get_or_init(Instant::now)
}

pub fn is_virtual() -> bool {
    VIRTUAL.load(Ordering::SeqCst)
}

/// Switch between virtual and real time. Switching resets virtual time to 0 and orphans pending timers.
pub fn set_virtual(on: bool) {
    let mut v = vclock().lock().unwrap_or_else(|e| e.into_inner());
    v.now_ns = 0;
    v.heap.clear();
    let slots: Vec<_> = v.slots.drain().map(|(_, s)| s).collect();
    v.orphans.extend(slots);
    VIRTUAL.store(on, Ordering::SeqCst);
}

/// Monotonic "now". Virtual: a fixed base instant + virtual elapsed time.
pub fn now() -> Instant {
    if is_virtual() { base() + Duration::from_nanos(vclock().lock().unwrap().now_ns) } else { Instant::now() }
}

/// Virtual time in ms since the session started (real mode: ms since first use).
pub fn now_ms() -> f64 {
    if is_virtual() { vclock().lock().unwrap().now_ns as f64 / 1e6 } else { base().elapsed().as_secs_f64() * 1e3 }
}

/// Re-increments the in-flight counter if the sleep is dropped while still parked.
struct ParkGuard {
    slot: Option<Arc<Slot>>,
    real_parked: bool,
    epoch: u64,
}

impl Drop for ParkGuard {
    fn drop(&mut self) {
        if let Some(slot) = &self.slot {
            let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.0 == SlotState::Parked {
                st.0 = SlotState::Cancelled;
                inflight::inc_in(self.epoch);
            }
        } else if self.real_parked {
            inflight::inc_in(self.epoch);
        }
    }
}

/// Sleep on the map2 clock. See the module docs: the caller must hold an in-flight token.
pub async fn sleep(d: Duration) {
    let epoch = inflight::epoch();
    if is_virtual() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let slot = {
            let mut v = vclock().lock().unwrap_or_else(|e| e.into_inner());
            let at_ns = v.now_ns.saturating_add(d.as_nanos().min(u64::MAX as u128) as u64);
            v.seq += 1;
            let seq = v.seq;
            let slot = Arc::new(Slot { at_ns, epoch, state: Mutex::new((SlotState::Parked, Some(tx))) });
            v.heap.push(Reverse((at_ns, seq)));
            v.slots.insert(seq, slot.clone());
            slot
        };
        inflight::dec_in(epoch);
        let _guard = ParkGuard { slot: Some(slot), real_parked: false, epoch };
        let _ = rx.await;
    } else {
        inflight::dec_in(epoch);
        let _guard = ParkGuard { slot: None, real_parked: true, epoch };
        tokio::time::sleep(d).await;
    }
}

/// Fire the earliest pending timer due at or before `target_ns`, moving virtual time to it.
/// Returns false if there is none. Cancelled timers are skipped.
pub(crate) fn fire_next(target_ns: u64) -> bool {
    loop {
        let slot = {
            let mut v = vclock().lock().unwrap_or_else(|e| e.into_inner());
            let Some(Reverse((at, seq))) = v.heap.peek().copied() else { return false };
            if at > target_ns {
                return false;
            }
            v.heap.pop();
            if at > v.now_ns {
                v.now_ns = at;
            }
            match v.slots.remove(&seq) {
                Some(s) => s,
                None => continue,
            }
        };
        if slot.fire() {
            return true;
        }
    }
}

pub(crate) fn now_ns() -> u64 {
    vclock().lock().unwrap().now_ns
}

pub(crate) fn set_now_ns(ns: u64) {
    let mut v = vclock().lock().unwrap();
    if ns > v.now_ns {
        v.now_ns = ns;
    }
}

/// Due times (virtual ns) of all live parked timers, sorted.
pub fn pending() -> Vec<u64> {
    let v = vclock().lock().unwrap_or_else(|e| e.into_inner());
    let mut out: Vec<u64> = v
        .slots
        .values()
        .filter(|s| s.state.lock().map(|s| s.0 == SlotState::Parked).unwrap_or(false))
        .map(|s| s.at_ns)
        .collect();
    out.sort();
    out
}
