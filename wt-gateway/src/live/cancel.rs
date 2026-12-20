use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio::sync::Notify;

use crate::session::ConnectionId;

/// Sticky cancel handle for one live WT (x0162).
///
/// [`Self::signal`] sets a latch **before** notifying, so a revoke that races with
/// `select!` / outbound drain is not lost (unlike bare [`Notify::notify_waiters`]).
#[derive(Debug, Default)]
pub struct ConnCancel {
    flagged: AtomicBool,
    notify: Notify,
}

impl ConnCancel {
    pub fn is_cancelled(&self) -> bool {
        self.flagged.load(Ordering::Acquire)
    }

    pub fn signal(&self) {
        self.flagged.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    /// Resolves when [`Self::signal`] has run (including if it already ran).
    pub async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

/// Maps live [`ConnectionId`] → sticky cancel for world kick / deny (x0162).
///
/// [`AuthGateway::revoke`](crate::AuthGateway::revoke) updates the SessionTable; the
/// orchestrator must still close the WT and drop RoomBus — this registry bridges that gap.
#[derive(Debug, Default)]
pub struct ConnCancelRegistry {
    inner: std::sync::Mutex<HashMap<ConnectionId, Arc<ConnCancel>>>,
}

/// Unregisters a connection from [`ConnCancelRegistry`] on drop.
pub struct ConnCancelGuard {
    registry: Arc<ConnCancelRegistry>,
    id: ConnectionId,
}

impl Drop for ConnCancelGuard {
    fn drop(&mut self) {
        self.registry.unregister(self.id);
    }
}

impl ConnCancelRegistry {
    /// Register `id` for external revoke. Drop the returned guard to unregister.
    pub fn register(self: &Arc<Self>, id: ConnectionId) -> (Arc<ConnCancel>, ConnCancelGuard) {
        let cancel = Arc::new(ConnCancel::default());
        self.inner
            .lock()
            .expect("conn cancel registry")
            .insert(id, Arc::clone(&cancel));
        (
            cancel,
            ConnCancelGuard {
                registry: Arc::clone(self),
                id,
            },
        )
    }

    /// Sticky-signal cancel for `id` if registered. Returns whether a slot was found.
    pub fn signal(&self, id: ConnectionId) -> bool {
        let guard = self.inner.lock().expect("conn cancel registry");
        if let Some(c) = guard.get(&id) {
            c.signal();
            true
        } else {
            false
        }
    }

    /// Signal cancel for every id (idempotent for missing entries).
    pub fn signal_many(&self, ids: impl IntoIterator<Item = ConnectionId>) {
        for id in ids {
            let _ = self.signal(id);
        }
    }

    fn unregister(&self, id: ConnectionId) {
        self.inner.lock().expect("conn cancel registry").remove(&id);
    }
}
