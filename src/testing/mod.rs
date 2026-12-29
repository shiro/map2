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

/// Moments that a test can stretch, see [`pause`].
#[derive(Clone, Copy)]
pub enum Moment {
    /// a Reader has opened a device and is about to call `on_connect`
    Connecting,
    /// a Reader, Device or Writer starts to close
    Closing,
}

static PAUSES_MS: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// See [`pause`]; zero for no pause.
pub fn set_pause(at: Moment, pause: std::time::Duration) {
    PAUSES_MS[at as usize].store(pause.as_millis() as u64, std::sync::atomic::Ordering::Relaxed);
}

/// Called at such a moment: lets a test do something in the middle of it, or check that `settle()` waits for the rest.
pub fn pause(at: Moment) {
    let pause = PAUSES_MS[at as usize].load(std::sync::atomic::Ordering::Relaxed);
    if pause > 0 {
        std::thread::sleep(std::time::Duration::from_millis(pause));
    }
}
