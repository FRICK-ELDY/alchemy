//! Application-boundary TX fault hook for voice load / loss E2E harnesses (`test-support` only).
//!
//! Guarantees:
//! - Compiled only under `#[cfg(any(test, feature = "test-support"))]`; never runs in production
//!   client builds.
//! - Delayed sends run on a dedicated background worker ordered by due time, so the 20 ms voice
//!   thread never stalls.
//! - `TxAction::Drop` returns `Ok(())` to `TxPath` so synthetic wire loss does not trigger
//!   `RelayLost` mute.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::audio_tx::{AudioSink, SinkError};

use super::bus::put_zenoh;

/// Decision returned by a test-support TX hook before an audio envelope reaches Zenoh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxAction {
    /// Publish immediately without artificial delay.
    SendNow,
    /// Drop the envelope silently (models wire loss without triggering `RelayLost` mute).
    Drop,
    /// Publish after the given delay on a background worker so the 20 ms voice loop never stalls.
    Delay(Duration),
}

/// Per-envelope TX fault hook used by load/loss E2E harnesses (`test-support` only).
pub type TxHook = Box<dyn FnMut(&[u8]) -> TxAction + Send>;

pub(super) struct HookedZenohSink {
    hook: TxHook,
    tx: mpsc::Sender<(Instant, Vec<u8>)>,
    closed: Arc<AtomicBool>,
}

impl HookedZenohSink {
    pub(super) fn spawn(
        publisher: zenoh::pubsub::Publisher<'static>,
        hook: TxHook,
    ) -> Result<Self> {
        let (tx, rx) = mpsc::channel::<(Instant, Vec<u8>)>();
        let closed = Arc::new(AtomicBool::new(false));
        let worker_closed = Arc::clone(&closed);
        thread::Builder::new()
            .name("voice-tx-fault".into())
            .spawn(move || {
                let mut heap: BinaryHeap<Reverse<(Instant, u64, Vec<u8>)>> = BinaryHeap::new();
                let mut order = 0u64;
                loop {
                    let now = Instant::now();
                    while let Some(Reverse((due, _, _))) = heap.peek() {
                        if *due <= now {
                            if let Some(Reverse((_, _, buf))) = heap.pop() {
                                if matches!(put_zenoh(&publisher, &buf), Err(SinkError::Closed)) {
                                    worker_closed.store(true, Ordering::Release);
                                    return;
                                }
                            }
                        } else {
                            break;
                        }
                    }
                    let wait = heap
                        .peek()
                        .map(|Reverse((due, _, _))| due.saturating_duration_since(Instant::now()));
                    let item = match wait {
                        Some(d) => match rx.recv_timeout(d) {
                            Ok(v) => Some(v),
                            Err(RecvTimeoutError::Timeout) => None,
                            Err(RecvTimeoutError::Disconnected) => break,
                        },
                        None => match rx.recv() {
                            Ok(v) => Some(v),
                            Err(_) => break,
                        },
                    };
                    if let Some((due, buf)) = item {
                        order = order.wrapping_add(1);
                        heap.push(Reverse((due, order, buf)));
                    }
                }
            })
            .context("spawn voice tx fault worker")?;
        Ok(Self { hook, tx, closed })
    }
}

impl AudioSink for HookedZenohSink {
    fn put(&mut self, envelope: &[u8]) -> Result<(), SinkError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(SinkError::Closed);
        }
        match (self.hook)(envelope) {
            TxAction::Drop => Ok(()),
            TxAction::SendNow => self
                .tx
                .send((Instant::now(), envelope.to_vec()))
                .map_err(|_| SinkError::Closed),
            TxAction::Delay(delay) => self
                .tx
                .send((Instant::now() + delay, envelope.to_vec()))
                .map_err(|_| SinkError::Closed),
        }
    }
}
