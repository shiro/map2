//! Deterministic testing support, always compiled (decision 3: `map2.testing` ships in release wheels).
//!
//! Hook API for node implementations (see the module docs of each item):
//! - [`channel::unbounded`]: tracked node input queues. `recv()` yields
//!   `(item, Token)`; keep the token until the item is fully handled.
//! - [`stats::register`]: per-node counters; call `NodeStats::record_panic()` from `catch_unwind`.
//! - [`sleep`] / [`now`]: the clock seam (virtual in sessions). `sleep` parks the caller's token.
//! - [`spawn`]: spawn a background task that holds a token for its lifetime (e.g. a timer task).
//! - [`Token`]: manual in-flight token for work that isn't driven by a tracked channel.
//! - [`errors::report_callback_error`]: callback error capture.
//! - [`memory::memory_backend`] / [`memory::record`]: runtime backend selection for I/O nodes.

pub mod channel;
pub mod clock;
pub mod devices;
pub mod errors;
pub mod inflight;
pub mod memory;
pub mod notation;
pub mod python;
pub mod stats;
pub mod window;

pub use clock::{now, sleep};
pub use inflight::Token;
pub use memory::memory_backend;

use std::future::Future;

/// Spawn a task on the map2 runtime that holds an in-flight token until it finishes (or is aborted).
pub fn spawn<F>(fut: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let token = Token::new();
    crate::python::get_runtime().spawn(async move {
        let _token = token;
        fut.await
    })
}

/// Whether a `map2.testing.session()` is active.
pub fn session_active() -> bool {
    memory::memory_backend()
}

static CLOSING_PAUSE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// See [`pause_closing`]; zero for no pause.
pub fn set_closing_pause(pause: std::time::Duration) {
    CLOSING_PAUSE_MS.store(pause.as_millis() as u64, std::sync::atomic::Ordering::Relaxed);
}

/// Called where a Reader, Device or Writer starts to close: lets a test check that `settle()` waits for the rest.
pub fn pause_closing() {
    let pause = CLOSING_PAUSE_MS.load(std::sync::atomic::Ordering::Relaxed);
    if pause > 0 {
        std::thread::sleep(std::time::Duration::from_millis(pause));
    }
}
