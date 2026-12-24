//! Deterministic testing support, always compiled (decision 3: `map2.testing` ships in release wheels).
//!
//! Hook API for node implementations (see the module docs of each item):
//! - [`channel::bounded`] / [`channel::unbounded`]: tracked node input queues. `recv()` yields
//!   `(item, Token)`; keep the token until the item is fully handled.
//! - [`stats::register`]: per-node counters; call `NodeStats::record_panic()` from `catch_unwind`.
//! - [`sleep`] / [`now`]: the clock seam (virtual in sessions). `sleep` parks the caller's token.
//! - [`spawn`]: spawn a background task that holds a token for its lifetime (e.g. a timer task).
//! - [`Token`]: manual in-flight token for work that isn't driven by a tracked channel.
//! - [`errors::report_callback_error`] / [`errors::callback_scope`]: callback error capture.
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
