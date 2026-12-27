use crate::*;

pub fn next_id(counter: &AtomicU32) -> u32 {
    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
}

/// Locks a mutex, also after another thread panicked while holding it.
pub fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
