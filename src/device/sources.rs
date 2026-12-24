//! Event source ids: one per device connection, plus the physical device they belong to.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::node::state::SourceId;

/// Ids below this are reserved for the engine (`SourceId::UPSTREAM`, `SourceId::SCRIPT`, ...).
const FIRST_DEVICE_SOURCE: u32 = 16;
static NEXT: AtomicU32 = AtomicU32::new(FIRST_DEVICE_SOURCE);

struct Registry {
    physical_ids: HashMap<String, u32>,
    sources: HashMap<SourceId, u32>,
    /// device label per source, for trace lines (kept after `release`: nodes report the source as gone later)
    labels: HashMap<SourceId, String>,
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    let mut guard = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    let reg = guard.get_or_insert_with(|| Registry {
        physical_ids: HashMap::new(),
        sources: HashMap::new(),
        labels: HashMap::new(),
    });
    f(reg)
}

/// Allocates the source id of a new device connection.
/// `label` describes the device in trace lines (`"My Keyboard (/dev/input/event3)"`).
pub fn allocate(physical_id: &str, label: String) -> SourceId {
    let id = SourceId(NEXT.fetch_add(1, Ordering::Relaxed));
    with(|reg| {
        reg.labels.insert(id, label);
        let n = reg.physical_ids.len() as u32;
        let phys = *reg.physical_ids.entry(physical_id.to_string()).or_insert(n);
        reg.sources.insert(id, phys);
    });
    id
}

/// The physical device a source belongs to (sources of one physical device share it); `None` for
/// non-device sources and released ids.
pub fn physical_id(source: SourceId) -> Option<u32> {
    with(|reg| reg.sources.get(&source).copied())
}

/// How a source is shown in trace lines: the device label, `script` or `upstream`.
pub fn label(source: SourceId) -> String {
    if !source.is_device() {
        return source.label();
    }
    with(|reg| reg.labels.get(&source).cloned()).unwrap_or_else(|| source.label())
}

/// Forgets a source after its device connection ended and downstream nodes were told.
pub fn release(source: SourceId) {
    with(|reg| {
        reg.sources.remove(&source);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_grouping() {
        let a = allocate("usb-1", "a".into());
        let b = allocate("usb-1", "b".into());
        let c = allocate("usb-2", "c".into());
        assert!(a.0 >= FIRST_DEVICE_SOURCE && a != b);
        assert_eq!(physical_id(a), physical_id(b));
        assert_ne!(physical_id(a), physical_id(c));
        assert_eq!(label(c), "c");
        assert_eq!(label(SourceId::SCRIPT), "script");
        release(a);
        assert_eq!(physical_id(a), None);
    }
}
