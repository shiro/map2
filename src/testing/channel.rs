//! Tracked mpsc channels for node inputs.
//!
//! Every successfully enqueued item carries an in-flight [`Token`]; the receiver hands the token back with
//! the item and the node loop keeps it alive until the item is fully handled:
//!
//! ```ignore
//! let stats = crate::testing::stats::register(&name);
//! let (tx, mut rx) = crate::testing::channel::unbounded::<InputEvent>(stats);
//! spawn(async move {
//!     while let Some((ev, _token)) = rx.recv().await {
//!         handle(&state, ev).await; // _token dropped after handling => in-flight -1
//!     }
//! });
//! tx.send(ev)?; // in-flight +1
//! ```

use super::inflight::Token;
use super::stats::NodeStats;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;

pub struct Sender<T> {
    tx: mpsc::UnboundedSender<(T, Token)>,
    stats: Arc<NodeStats>,
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Self { tx: self.tx.clone(), stats: self.stats.clone() }
    }
}

pub struct Receiver<T> {
    rx: mpsc::UnboundedReceiver<(T, Token)>,
    stats: Arc<NodeStats>,
}

/// Unbounded tracked channel (never drops while the receiver is alive).
pub fn unbounded<T>(stats: Arc<NodeStats>) -> (Sender<T>, Receiver<T>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (Sender { tx, stats: stats.clone() }, Receiver { rx, stats })
}

impl<T> Sender<T> {
    /// Non-blocking send. If the receiver is gone, the item is returned and a drop is
    /// counted in the node's stats.
    pub fn send(&self, item: T) -> Result<(), T> {
        let token = Token::new();
        // count as queued *before* the receiver can see it, so `queued` never underflows
        self.stats.queued.fetch_add(1, Ordering::Relaxed);
        let res = self.tx.send((item, token)).map_err(|e| e.0);
        match res {
            Ok(()) => {
                self.stats.received.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Err((item, token)) => {
                self.stats.queued.fetch_sub(1, Ordering::Relaxed);
                self.stats.record_drop();
                drop(token);
                Err(item)
            }
        }
    }

    /// Like [`Sender::send`] but a failure isn't counted as a dropped event. For control messages whose loss is
    /// expected and harmless (e.g. "close" sent from `Drop` to a node that is already closed).
    pub fn send_quiet(&self, item: T) -> Result<(), T> {
        let token = Token::new();
        self.stats.queued.fetch_add(1, Ordering::Relaxed);
        let res = self.tx.send((item, token)).map_err(|e| e.0);
        res.map_err(|(item, token)| {
            self.stats.queued.fetch_sub(1, Ordering::Relaxed);
            drop(token);
            item
        })
    }

    pub fn stats(&self) -> &Arc<NodeStats> {
        &self.stats
    }

    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }
}

impl<T> Receiver<T> {
    /// Receive the next item together with its in-flight token. Keep the token until the item is handled.
    pub async fn recv(&mut self) -> Option<(T, Token)> {
        let v = self.rx.recv().await;
        if v.is_some() {
            self.stats.queued.fetch_sub(1, Ordering::Relaxed);
        }
        v
    }

    pub fn try_recv(&mut self) -> Option<(T, Token)> {
        let v = self.rx.try_recv().ok();
        if v.is_some() {
            self.stats.queued.fetch_sub(1, Ordering::Relaxed);
        }
        v
    }

    pub fn stats(&self) -> &Arc<NodeStats> {
        &self.stats
    }
}
