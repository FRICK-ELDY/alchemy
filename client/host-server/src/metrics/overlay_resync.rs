//! Per-host tracker for overlay-despawn resync abandon → later-install reconcile (P2-4).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Per-host tracker for overlay-despawn resync abandon → later-install reconcile (P2-4).
///
/// Guarantees: abandon records `(entity_id, shared_revision_at_abandon)` and increments a
/// process counter; reconcile runs only after the shared view moves past that revision, then
/// removes the entry and increments another; outstanding gauge is this host's map size.
/// HostLoop and the HTTP resync worker share one [`Arc`].
/// Non-guarantees: per-entity labels; persistence across host restart.
#[derive(Debug, Default)]
pub struct OverlayResyncTracker {
    abandoned_total: AtomicU64,
    reconciled_total: AtomicU64,
    /// entity_id → shared `revision` observed at abandon (reconcile waits for a newer rev).
    outstanding: Mutex<HashMap<u32, u64>>,
}

impl OverlayResyncTracker {
    pub fn new_shared() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Record a bounded-resync abandon. Idempotent for the same id (counter bumps once;
    /// keeps the earliest shared revision so a later re-abandon cannot hide progress).
    pub fn note_abandon(&self, entity_id: u32, shared_revision: u64) {
        let inserted = self
            .outstanding
            .lock()
            .map(|mut g| match g.entry(entity_id) {
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(shared_revision);
                    true
                }
                std::collections::hash_map::Entry::Occupied(mut o) => {
                    let prev = *o.get();
                    if shared_revision < prev {
                        o.insert(shared_revision);
                    }
                    false
                }
            })
            .unwrap_or(false);
        if inserted {
            self.abandoned_total.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Clear one abandoned id after a later install / shared-view settle. Returns whether
    /// it was outstanding.
    pub fn note_reconcile(&self, entity_id: u32) -> bool {
        let removed = self
            .outstanding
            .lock()
            .map(|mut g| g.remove(&entity_id).is_some())
            .unwrap_or(false);
        if removed {
            self.reconciled_total.fetch_add(1, Ordering::Relaxed);
        }
        removed
    }

    /// Snapshot of `(entity_id, shared_revision_at_abandon)` still waiting.
    pub fn outstanding_entries(&self) -> Vec<(u32, u64)> {
        self.outstanding
            .lock()
            .map(|g| g.iter().map(|(&id, &rev)| (id, rev)).collect())
            .unwrap_or_default()
    }

    /// Snapshot of ids still waiting for a later install to converge.
    pub fn outstanding_ids(&self) -> Vec<u32> {
        self.outstanding_entries()
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    pub fn outstanding_len(&self) -> u64 {
        self.outstanding.lock().map(|g| g.len() as u64).unwrap_or(0)
    }

    pub fn abandoned_total(&self) -> u64 {
        self.abandoned_total.load(Ordering::Relaxed)
    }

    pub fn reconciled_total(&self) -> u64 {
        self.reconciled_total.load(Ordering::Relaxed)
    }
}
