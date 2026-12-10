//! Lock-free `ArcSwap<SceneStore>` publication boundary (S2).
//!
//! Mirrors [`crate::EpochSnapshotPair`]:
//! - Readers call [`SceneStoreSnapshot::load`] once per frame with zero lock contention.
//! - Writers serialize through an internal mutex, clone-on-write, mutate, and
//!   atomically publish the new generation via `ArcSwap::store`.

#![forbid(unsafe_code)]

use std::sync::{Arc, Mutex};

use arc_swap::ArcSwap;

use super::{ApplyOutcome, CrdtOp, RoomSnapshot, SceneStore};

/// Lock-free read-only replica of [`SceneStore`] (single-writer publish).
#[derive(Debug)]
pub struct SceneStoreSnapshot {
    published: ArcSwap<SceneStore>,
    write_lock: Mutex<()>,
}

impl Default for SceneStoreSnapshot {
    fn default() -> Self {
        Self::new(SceneStore::new())
    }
}

impl SceneStoreSnapshot {
    /// Create a snapshot initialized with `initial`.
    pub fn new(initial: SceneStore) -> Self {
        Self {
            published: ArcSwap::from_pointee(initial),
            write_lock: Mutex::new(()),
        }
    }

    /// Lock-free load of the latest published generation (call once per frame).
    #[inline]
    pub fn load(&self) -> Arc<SceneStore> {
        self.published.load_full()
    }

    /// Atomically replace the published store with `store`.
    pub fn publish(&self, store: SceneStore) {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.published.store(Arc::new(store));
    }

    /// Clone-on-write update: serializes writers, mutates a cloned [`SceneStore`],
    /// and atomically publishes the new generation.
    pub fn update<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&mut SceneStore) -> R,
    {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = (**self.published.load()).clone();
        let res = f(&mut next);
        self.published.store(Arc::new(next));
        res
    }

    /// Clone-on-write update that publishes a new generation only when `f` returns `true`.
    pub fn update_if_changed<F>(&self, f: F) -> bool
    where
        F: FnOnce(&mut SceneStore) -> bool,
    {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = (**self.published.load()).clone();
        let changed = f(&mut next);
        if changed {
            self.published.store(Arc::new(next));
        }
        changed
    }

    /// Apply one [`CrdtOp`] sparsely; publishes a new generation only on success.
    pub fn apply_sparse(&self, op: CrdtOp) -> ApplyOutcome {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = (**self.published.load()).clone();
        let outcome = next.apply_sparse(op);
        if outcome.is_success() {
            self.published.store(Arc::new(next));
        }
        outcome
    }

    /// Apply a batch of [`CrdtOp`]s in a single clone-on-write generation.
    ///
    /// Publishes a new `Arc<SceneStore>` only when at least one op succeeds.
    /// Returns the number of ops that succeeded.
    pub fn apply_sparse_batch<F>(&self, build_ops: F) -> usize
    where
        F: FnOnce(&SceneStore) -> Vec<CrdtOp>,
    {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let current = self.published.load();
        let ops = build_ops(&current);
        if ops.is_empty() {
            return 0;
        }
        let mut next = (**current).clone();
        let mut applied = 0usize;
        for op in ops {
            if next.apply_sparse(op).is_success() {
                applied += 1;
            }
        }
        if applied > 0 {
            self.published.store(Arc::new(next));
        }
        applied
    }

    /// Replace the published store from a [`RoomSnapshot`] (Late Join / gap resync).
    pub fn replace_from_room_snapshot(&self, snapshot: &RoomSnapshot) {
        let rebuilt = snapshot.to_scene_store();
        self.publish(rebuilt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_store::{ComponentKind, OpTimestamp, PropValue};

    fn ts(lamport: u64) -> OpTimestamp {
        OpTimestamp::new(lamport, 1)
    }

    #[test]
    fn load_is_isolated_from_subsequent_publish() {
        let snap = SceneStoreSnapshot::default();
        let gen0 = snap.load();
        assert!(gen0.is_empty());

        let outcome = snap.apply_sparse(CrdtOp::SpawnNode {
            ts: ts(1),
            node: 10,
            parent: None,
        });
        assert_eq!(outcome, ApplyOutcome::Applied);

        // Previous Arc remains frozen at gen0.
        assert!(gen0.is_empty());
        let gen1 = snap.load();
        assert!(gen1.is_live(10));
    }

    #[test]
    fn rejected_op_does_not_publish_new_arc() {
        let snap = SceneStoreSnapshot::default();
        let before = snap.load();
        let outcome = snap.apply_sparse(CrdtOp::SetProperty {
            ts: ts(1),
            node: 999,
            prop_key: 1,
            value: PropValue::U32(7),
        });
        assert_eq!(outcome, ApplyOutcome::RejectedMissing);
        let after = snap.load();
        assert!(Arc::ptr_eq(&before, &after));
    }

    #[test]
    fn replace_from_room_snapshot_converges_host_and_client() {
        let mut host = SceneStore::new();
        assert!(host.seed_node(1, None));
        assert!(host.seed_node(2, Some(1)));
        assert_eq!(
            host.apply_sparse(CrdtOp::SetProperty {
                ts: ts(10),
                node: 2,
                prop_key: alchemy_protocol::edit_field_id::FLAGS,
                value: PropValue::U32(3),
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            host.apply_sparse(CrdtOp::AttachComponent {
                ts: ts(11),
                component_id: 500,
                owner: 2,
                kind: ComponentKind::Light,
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            host.apply_sparse(CrdtOp::SetComponentProperty {
                ts: ts(12),
                component_id: 500,
                prop_key: alchemy_protocol::edit_field_id::LIGHT_RANGE,
                value: PropValue::F32(18.0),
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            host.apply_sparse(CrdtOp::SetComponentEnabled {
                ts: ts(13),
                component_id: 500,
                enabled: false,
            }),
            ApplyOutcome::Applied
        );

        let room_snap = RoomSnapshot::from_scene_store(&host, 2, 42, [0xAB; 32]);
        let client_mirror = SceneStoreSnapshot::default();
        client_mirror.replace_from_room_snapshot(&room_snap);

        let client = client_mirror.load();
        assert_eq!(client.parent(1), None);
        assert_eq!(client.parent(2), Some(1));
        assert_eq!(
            client.property(2, alchemy_protocol::edit_field_id::FLAGS),
            Some(&PropValue::U32(3))
        );
        let comp = client.component(500).expect("restored light component");
        assert_eq!(comp.owner, 2);
        assert_eq!(comp.kind, ComponentKind::Light);
        assert!(!comp.enabled);
        assert_eq!(
            comp.property(alchemy_protocol::edit_field_id::LIGHT_RANGE),
            Some(&PropValue::F32(18.0))
        );

        // Re-exporting from client produces an identical RoomSnapshot.
        let client_snap = RoomSnapshot::from_scene_store(&client, 2, 42, [0xAB; 32]);
        assert_eq!(client_snap, room_snap);
    }
}
