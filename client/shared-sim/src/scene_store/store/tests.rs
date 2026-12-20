use super::*;
use crate::scene_store::{
    ComponentKind, CrdtOp, EntityId, OpTimestamp, PropValue, SimPatch, MAX_LAMPORT_DRIFT,
    TRASH_ENTITY_ID,
};

fn ts(lamport: u64, actor: u64) -> OpTimestamp {
    OpTimestamp::new(lamport, actor)
}

fn spawn(store: &mut SceneStore, lamport: u64, node: EntityId, parent: Option<EntityId>) {
    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: ts(lamport, 1),
            node,
            parent,
        }),
        ApplyOutcome::Applied
    );
}

#[test]
fn move_rejects_cycle_kleppmann() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 2, Some(1));
    spawn(&mut store, 3, 3, Some(2));
    // 1 → 2 → 3; moving 1 under 3 would cycle.
    assert_eq!(
        store.apply(CrdtOp::MoveNode {
            ts: ts(4, 1),
            node: 1,
            new_parent: Some(3),
        }),
        ApplyOutcome::RejectedCycle
    );
    assert_eq!(store.parent(1), None);
    assert_eq!(store.parent(2), Some(1));
    assert_eq!(store.parent(3), Some(2));

    // Self-parent.
    assert_eq!(
        store.apply(CrdtOp::MoveNode {
            ts: ts(5, 1),
            node: 2,
            new_parent: Some(2),
        }),
        ApplyOutcome::RejectedCycle
    );
    assert_eq!(store.parent(2), Some(1));
}

#[test]
fn move_non_cycle_applies() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 2, Some(1));
    spawn(&mut store, 3, 3, Some(2));
    // Move 3 under 1 (valid).
    assert_eq!(
        store.apply(CrdtOp::MoveNode {
            ts: ts(4, 1),
            node: 3,
            new_parent: Some(1),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(store.parent(3), Some(1));
    // Detach to root.
    assert_eq!(
        store.apply(CrdtOp::MoveNode {
            ts: ts(5, 1),
            node: 3,
            new_parent: None,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(store.parent(3), None);
}

#[test]
fn property_lww_newer_wins_older_rejected() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 10, None);
    let key = 42u32;
    assert_eq!(
        store.apply(CrdtOp::SetProperty {
            ts: ts(2, 1),
            node: 10,
            prop_key: key,
            value: PropValue::U32(100),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(store.property(10, key), Some(&PropValue::U32(100)));

    // Older lamport → stale.
    assert_eq!(
        store.apply(CrdtOp::SetProperty {
            ts: ts(1, 99),
            node: 10,
            prop_key: key,
            value: PropValue::U32(999),
        }),
        ApplyOutcome::RejectedStale
    );
    assert_eq!(store.property(10, key), Some(&PropValue::U32(100)));

    // Same lamport, lower actor → stale; higher actor → win.
    assert_eq!(
        store.apply(CrdtOp::SetProperty {
            ts: ts(2, 0),
            node: 10,
            prop_key: key,
            value: PropValue::U32(1),
        }),
        ApplyOutcome::RejectedStale
    );
    assert_eq!(
        store.apply(CrdtOp::SetProperty {
            ts: ts(2, 2),
            node: 10,
            prop_key: key,
            value: PropValue::U32(200),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(store.property(10, key), Some(&PropValue::U32(200)));

    // Independent prop keys do not interfere.
    assert_eq!(
        store.apply(CrdtOp::SetProperty {
            ts: ts(1, 1),
            node: 10,
            prop_key: key + 1,
            value: PropValue::Bool(true),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(store.property(10, key + 1), Some(&PropValue::Bool(true)));
    assert_eq!(store.property(10, key), Some(&PropValue::U32(200)));
}

#[test]
fn parent_lww_rejects_stale_move() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 2, None);
    spawn(&mut store, 3, 3, Some(1));
    assert_eq!(
        store.apply(CrdtOp::MoveNode {
            ts: ts(10, 1),
            node: 3,
            new_parent: Some(2),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(store.parent(3), Some(2));
    assert_eq!(
        store.apply(CrdtOp::MoveNode {
            ts: ts(5, 1),
            node: 3,
            new_parent: Some(1),
        }),
        ApplyOutcome::RejectedStale
    );
    assert_eq!(store.parent(3), Some(2));
}

#[test]
fn lamport_drift_reject_blocks_lww_takeover() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, 1, None);
    assert_eq!(store.max_lamport(), 10);

    // Far-future clock is rejected (No-op); max does not ratchet.
    let far = OpTimestamp::new(u64::MAX, 1);
    assert_eq!(
        store.apply(CrdtOp::SetProperty {
            ts: far,
            node: 1,
            prop_key: 0,
            value: PropValue::U32(1),
        }),
        ApplyOutcome::RejectedClockDrift
    );
    assert_eq!(store.max_lamport(), 10);
    assert!(store.property(1, 0).is_none());

    // Edge of the allowed window still applies.
    let edge = 10 + MAX_LAMPORT_DRIFT;
    assert_eq!(
        store.apply(CrdtOp::SetProperty {
            ts: ts(edge, 1),
            node: 1,
            prop_key: 0,
            value: PropValue::U32(2),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(store.property(1, 0), Some(&PropValue::U32(2)));
    assert_eq!(store.max_lamport(), edge);

    // One past the new window → drift reject again.
    assert_eq!(
        store.apply(CrdtOp::SetProperty {
            ts: ts(edge + MAX_LAMPORT_DRIFT + 1, 1),
            node: 1,
            prop_key: 0,
            value: PropValue::U32(3),
        }),
        ApplyOutcome::RejectedClockDrift
    );
    assert_eq!(store.property(1, 0), Some(&PropValue::U32(2)));
}

#[test]
fn rejects_absent_sentinel_and_missing() {
    let mut store = SceneStore::new();
    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: ts(1, 1),
            node: u32::MAX,
            parent: None,
        }),
        ApplyOutcome::RejectedInvalidId
    );
    assert_eq!(
        store.apply(CrdtOp::SetProperty {
            ts: ts(1, 1),
            node: 99,
            prop_key: 0,
            value: PropValue::Bool(false),
        }),
        ApplyOutcome::RejectedMissing
    );
    spawn(&mut store, 1, 1, None);
    assert_eq!(
        store.apply(CrdtOp::MoveNode {
            ts: ts(2, 1),
            node: 1,
            new_parent: Some(99),
        }),
        ApplyOutcome::RejectedMissing
    );
}

#[test]
fn spawn_self_parent_rejects_cycle() {
    let mut store = SceneStore::new();
    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: ts(1, 1),
            node: 7,
            parent: Some(7),
        }),
        ApplyOutcome::RejectedCycle
    );
    assert!(!store.contains(7));
}

#[test]
fn live_respawn_is_parent_lww_keeps_props() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 2, None);
    spawn(&mut store, 3, 3, Some(1));
    assert_eq!(
        store.apply(CrdtOp::SetProperty {
            ts: ts(4, 1),
            node: 3,
            prop_key: 9,
            value: PropValue::U32(42),
        }),
        ApplyOutcome::Applied
    );

    // Equal ts → stale (not idempotent Applied).
    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: ts(3, 1),
            node: 3,
            parent: Some(2),
        }),
        ApplyOutcome::RejectedStale
    );
    assert_eq!(store.parent(3), Some(1));

    // Newer ts → AppliedAsReparent; props survive.
    let outcome = store.apply(CrdtOp::SpawnNode {
        ts: ts(5, 1),
        node: 3,
        parent: Some(2),
    });
    assert_eq!(outcome, ApplyOutcome::AppliedAsReparent);
    assert!(outcome.is_success());
    assert!(!ApplyOutcome::RejectedStale.is_success());
    assert_eq!(store.parent(3), Some(2));
    assert_eq!(store.property(3, 9), Some(&PropValue::U32(42)));
    assert_eq!(store.len(), 3);
}

#[test]
fn empty_store_first_lamport_bounded_by_drift() {
    let mut store = SceneStore::new();
    assert_eq!(store.max_lamport(), 0);
    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: ts(MAX_LAMPORT_DRIFT + 1, 1),
            node: 1,
            parent: None,
        }),
        ApplyOutcome::RejectedClockDrift
    );
    assert!(store.is_empty());
    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: ts(MAX_LAMPORT_DRIFT, 1),
            node: 1,
            parent: None,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(store.max_lamport(), MAX_LAMPORT_DRIFT);
}

#[test]
fn move_under_deeper_than_max_parent_hops_rejects_depth() {
    let mut store = SceneStore::new();
    // Chain 0 → 1 → … → MAX (MAX+1 nodes, MAX edges leaf→root).
    spawn(&mut store, 1, 0, None);
    for i in 1..=MAX_PARENT_HOPS as u32 {
        spawn(&mut store, u64::from(i) + 1, i, Some(i - 1));
    }
    let leaf = MAX_PARENT_HOPS as u32;
    let outsider = leaf + 1;
    spawn(&mut store, u64::from(outsider) + 1, outsider, None);
    // Walking leaf→… takes MAX_PARENT_HOPS hops without hitting root → depth.
    assert_eq!(
        store.apply(CrdtOp::MoveNode {
            ts: ts(u64::from(outsider) + 2, 1),
            node: outsider,
            new_parent: Some(leaf),
        }),
        ApplyOutcome::RejectedDepthExceeded
    );
    assert_eq!(store.parent(outsider), None);
}

#[test]
fn seed_node_allows_missing_parent_and_skips_patches() {
    let mut store = SceneStore::new();
    assert!(store.seed_node(2, Some(1))); // parent 1 not live yet
    assert!(store.contains(2));
    assert_eq!(store.parent(2), Some(1));
    assert!(store.pending_patches().is_empty());
    assert!(store.seed_node(1, None));
    assert_eq!(store.entity_ids().len(), 2);
    assert!(!store.seed_node(u32::MAX, None));
    assert!(!store.seed_node(3, Some(3)));
}

#[test]
fn seed_node_rejects_cycle_on_reseed_under_descendant() {
    let mut store = SceneStore::new();
    assert!(store.seed_node(1, None));
    assert!(store.seed_node(2, Some(1)));
    // Re-seed 1 under 2 would cycle.
    assert!(!store.seed_node(1, Some(2)));
    assert_eq!(store.parent(1), None);
}

#[test]
fn seed_node_rejects_fresh_insert_cycle_via_forward_ref_parent() {
    let mut store = SceneStore::new();
    // A → B while B not live yet (forward-ref).
    assert!(store.seed_node(1, Some(2)));
    // Fresh B under A would close 1↔2.
    assert!(!store.seed_node(2, Some(1)));
    assert!(!store.contains(2));
    assert_eq!(store.parent(1), Some(2));
}

#[test]
fn apply_sparse_mutates_without_enqueueing_patches() {
    let mut store = SceneStore::new();
    assert_eq!(
        store.apply_sparse(CrdtOp::SpawnNode {
            ts: ts(1, 1),
            node: 1,
            parent: None,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        store.apply_sparse(CrdtOp::SpawnNode {
            ts: ts(2, 1),
            node: 2,
            parent: Some(1),
        }),
        ApplyOutcome::Applied
    );
    assert!(store.pending_patches().is_empty());
    assert_eq!(
        store.apply_sparse(CrdtOp::MoveNode {
            ts: ts(3, 1),
            node: 2,
            new_parent: None,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(store.parent(2), None);
    assert!(store.pending_patches().is_empty());
}

#[test]
fn remove_node_clears_orphan_parents_and_enqueues_free_slot() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 2, Some(1));
    spawn(&mut store, 3, 3, Some(1));
    store.drain_patches();
    assert!(store.remove_node(1));
    assert!(!store.contains(1));
    assert_eq!(store.parent(2), None);
    assert_eq!(store.parent(3), None);
    assert_eq!(store.pending_patches(), &[SimPatch::FreeSlot { slot: 1 }]);
    assert!(!store.remove_node(1));
}

#[test]
fn remove_node_sparse_skips_free_slot_patch() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 2, Some(1));
    store.drain_patches();
    assert!(store.remove_node_sparse(1));
    assert!(!store.contains(1));
    assert_eq!(store.parent(2), None);
    assert!(store.pending_patches().is_empty());
}

#[test]
fn successful_spawn_and_move_enqueue_sim_patches_reject_does_not() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 2, Some(1));
    assert_eq!(
        store.pending_patches(),
        &[
            SimPatch::AllocateSlot {
                slot: 1,
                parent: None,
            },
            SimPatch::AllocateSlot {
                slot: 2,
                parent: Some(1),
            },
        ]
    );

    assert_eq!(
        store.apply(CrdtOp::MoveNode {
            ts: ts(3, 1),
            node: 2,
            new_parent: None,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        store.pending_patches().last(),
        Some(&SimPatch::SetParent {
            slot: 2,
            parent: None,
        })
    );

    // Re-attach 2 under 1, then try to cycle 1 under 2.
    assert_eq!(
        store.apply(CrdtOp::MoveNode {
            ts: ts(4, 1),
            node: 2,
            new_parent: Some(1),
        }),
        ApplyOutcome::Applied
    );
    let before = store.pending_patches().len();
    assert_eq!(
        store.apply(CrdtOp::MoveNode {
            ts: ts(5, 1),
            node: 1,
            new_parent: Some(2),
        }),
        ApplyOutcome::RejectedCycle
    );
    assert_eq!(store.pending_patches().len(), before);

    let drained = store.drain_patches();
    assert_eq!(drained.len(), before);
    assert!(store.pending_patches().is_empty());
}

#[test]
fn move_to_trash_sparse_reparents_children_and_marks_trashed() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 2, Some(1));
    spawn(&mut store, 3, 3, Some(2));
    store.drain_patches();
    let prev = store.move_to_trash_sparse(2, ts(10, 1)).expect("trash ok");
    assert_eq!(prev, Some(1));
    assert!(store.is_trashed(2));
    assert!(!store.is_live(2));
    assert!(store.contains(2));
    assert_eq!(store.parent(2), Some(TRASH_ENTITY_ID));
    // Child 退避 under grandparent.
    assert_eq!(store.parent(3), Some(1));
    assert!(store.is_live(3));
    assert!(store.pending_patches().is_empty());
}

#[test]
fn preflight_move_to_trash_sparse_rejects_without_mutate() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    assert_eq!(
        store.preflight_move_to_trash_sparse(99, ts(2, 1)),
        Err(ApplyOutcome::RejectedMissing)
    );
    assert!(store.is_live(1));
    assert_eq!(
        store.preflight_move_to_trash_sparse(1, ts(1, 1)),
        Err(ApplyOutcome::RejectedStale),
        "ts must beat parent_ts"
    );
    assert!(store.is_live(1), "failed preflight must not mutate");
    assert_eq!(store.preflight_move_to_trash_sparse(1, ts(2, 1)), Ok(None));
    assert!(store.is_live(1));
}

#[test]
fn move_node_to_trash_virtual_parent_without_sparse_row() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    assert_eq!(
        store.apply(CrdtOp::MoveNode {
            ts: ts(2, 1),
            node: 1,
            new_parent: Some(TRASH_ENTITY_ID),
        }),
        ApplyOutcome::Applied
    );
    assert!(store.is_trashed(1));
    // Patch parent filtered to None (no trash Arena slot).
    assert_eq!(
        store.pending_patches().last(),
        Some(&SimPatch::SetParent {
            slot: 1,
            parent: None,
        })
    );
}

#[test]
fn spawn_rejects_trash_entity_id() {
    let mut store = SceneStore::new();
    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: ts(1, 1),
            node: TRASH_ENTITY_ID,
            parent: None,
        }),
        ApplyOutcome::RejectedInvalidId
    );
    spawn(&mut store, 1, 1, None);
    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: ts(2, 1),
            node: 2,
            parent: Some(TRASH_ENTITY_ID),
        }),
        ApplyOutcome::RejectedInvalidId
    );
}

#[test]
fn move_rejects_trashed_node_as_parent() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 2, Some(1));
    spawn(&mut store, 3, 3, None);
    assert!(store
        .move_to_trash_sparse(2, ts(10, 1))
        .expect("trash")
        .is_some());
    assert_eq!(
        store.apply(CrdtOp::MoveNode {
            ts: ts(11, 1),
            node: 3,
            new_parent: Some(2),
        }),
        ApplyOutcome::RejectedMissing
    );
    assert_eq!(store.parent(3), None);
}

#[test]
fn move_to_trash_already_trashed_is_stale_not_ok_trash() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    assert_eq!(store.move_to_trash_sparse(1, ts(2, 1)), Ok(None));
    assert_eq!(
        store.move_to_trash_sparse(1, ts(3, 1)),
        Err(ApplyOutcome::RejectedStale)
    );
    assert!(store.is_trashed(1));
}

#[test]
fn seed_node_rejects_trashed_target_and_trashed_parent() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 2, None);
    assert_eq!(store.move_to_trash_sparse(1, ts(3, 1)), Ok(None));
    assert!(!store.seed_node(1, None), "silent un-trash forbidden");
    assert!(store.is_trashed(1));
    assert!(!store.seed_node(3, Some(1)), "trashed parent forbidden");
    assert!(!store.contains(3));
}

#[test]
fn spawn_rejects_trashed_parent() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    assert_eq!(store.move_to_trash_sparse(1, ts(2, 1)), Ok(None));
    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: ts(3, 1),
            node: 2,
            parent: Some(1),
        }),
        ApplyOutcome::RejectedMissing
    );
}

#[test]
fn move_to_trash_with_dangling_parent_evacuates_children_to_root() {
    // seed_node may leave parent == Some(missing); evacuate must not
    // partially apply then Err.
    let mut store = SceneStore::new();
    assert!(store.seed_node(10, Some(999))); // dangling parent
    assert!(store.seed_node(11, Some(10)));
    assert!(store.seed_node(12, Some(10)));
    let restore = store
        .move_to_trash_sparse(10, ts(5, 1))
        .expect("trash despite dangling parent");
    assert_eq!(restore, None);
    assert!(store.is_trashed(10));
    assert_eq!(store.parent(11), None);
    assert_eq!(store.parent(12), None);
}

#[test]
fn move_to_trash_stale_ts_leaves_children_untouched() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 2, Some(1));
    spawn(&mut store, 3, 3, Some(2));
    // ts=2 is stale vs node 2's parent_ts from spawn at lamport 2.
    assert_eq!(
        store.move_to_trash_sparse(2, ts(2, 1)),
        Err(ApplyOutcome::RejectedStale)
    );
    assert_eq!(store.parent(2), Some(1));
    assert_eq!(store.parent(3), Some(2));
    assert!(!store.is_trashed(2));
}

#[test]
fn multiple_same_kind_components_independent_lww() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 10, None);
    // Attach two Light components to the same entity.
    assert_eq!(
        store.apply(CrdtOp::AttachComponent {
            ts: ts(2, 1),
            component_id: 1001,
            owner: 10,
            kind: ComponentKind::Light,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        store.apply(CrdtOp::AttachComponent {
            ts: ts(3, 2),
            component_id: 1002,
            owner: 10,
            kind: ComponentKind::Light,
        }),
        ApplyOutcome::Applied
    );

    let lights: Vec<_> = store.entity_components(10).collect();
    assert_eq!(lights.len(), 2);
    assert_eq!(lights[0].id, 1001);
    assert_eq!(lights[1].id, 1002);

    // Independent property LWW on the same field_id (LIGHT_RANGE = 22).
    let range_key = alchemy_protocol::edit_field_id::LIGHT_RANGE;
    assert_eq!(
        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(4, 1),
            component_id: 1001,
            prop_key: range_key,
            value: PropValue::F32(12.0),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(4, 2),
            component_id: 1002,
            prop_key: range_key,
            value: PropValue::F32(25.0),
        }),
        ApplyOutcome::Applied
    );
    // Stale write to 1001 does not overwrite; 1002 is unaffected.
    assert_eq!(
        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(3, 9),
            component_id: 1001,
            prop_key: range_key,
            value: PropValue::F32(1.0),
        }),
        ApplyOutcome::RejectedStale
    );
    assert_eq!(
        store.component_property(1001, range_key),
        Some(&PropValue::F32(12.0))
    );
    assert_eq!(
        store.component_property(1002, range_key),
        Some(&PropValue::F32(25.0))
    );

    // Enabled toggle is also independent per component.
    assert_eq!(
        store.apply(CrdtOp::SetComponentEnabled {
            ts: ts(5, 1),
            component_id: 1001,
            enabled: false,
        }),
        ApplyOutcome::Applied
    );
    assert!(!store.component(1001).unwrap().enabled);
    assert!(store.component(1002).unwrap().enabled);
}

#[test]
fn detach_tombstone_and_fresh_attach_never_resurrect_old_props() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 10, None);
    let range_key = alchemy_protocol::edit_field_id::LIGHT_RANGE;

    assert_eq!(
        store.apply(CrdtOp::AttachComponent {
            ts: ts(2, 1),
            component_id: 2001,
            owner: 10,
            kind: ComponentKind::Light,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(10, 1),
            component_id: 2001,
            prop_key: range_key,
            value: PropValue::F32(99.0),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        store.apply(CrdtOp::DetachComponent {
            ts: ts(11, 1),
            component_id: 2001,
        }),
        ApplyOutcome::Applied
    );
    assert!(store.entity_components(10).next().is_none());
    assert!(store.component_property(2001, range_key).is_none());
    // Double Detach and re-Attach of the same detached ComponentId are rejected.
    assert_eq!(
        store.apply(CrdtOp::DetachComponent {
            ts: ts(12, 1),
            component_id: 2001,
        }),
        ApplyOutcome::RejectedMissing
    );
    assert_eq!(
        store.apply(CrdtOp::AttachComponent {
            ts: ts(12, 1),
            component_id: 2001,
            owner: 10,
            kind: ComponentKind::Light,
        }),
        ApplyOutcome::RejectedInvalidId
    );
    // Detached component rejects further property writes.
    assert_eq!(
        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(12, 1),
            component_id: 2001,
            prop_key: range_key,
            value: PropValue::F32(5.0),
        }),
        ApplyOutcome::RejectedMissing
    );

    // Fresh Attach with a new ComponentId starts clean even with lower ts than old prop.
    assert_eq!(
        store.apply(CrdtOp::AttachComponent {
            ts: ts(12, 1),
            component_id: 2002,
            owner: 10,
            kind: ComponentKind::Light,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(store.component_property(2002, range_key), None);
    assert_eq!(
        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(5, 1),
            component_id: 2002,
            prop_key: range_key,
            value: PropValue::F32(7.5),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        store.component_property(2002, range_key),
        Some(&PropValue::F32(7.5))
    );

    // GC reclaims only the detached tombstone.
    assert_eq!(store.gc_detached_components(), 1);
    assert!(store.component(2001).is_none());
    assert!(store.component(2002).is_some());
    assert_eq!(store.entity_component_ids(10), &[2002]);
}

#[test]
fn node_trash_keeps_components_and_hard_remove_reclaims_them() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 10, None);
    assert_eq!(
        store.apply(CrdtOp::AttachComponent {
            ts: ts(2, 1),
            component_id: 3001,
            owner: 10,
            kind: ComponentKind::Material,
        }),
        ApplyOutcome::Applied
    );

    // Logical delete (Trash) preserves components for Undo restore,
    // and blocks Detach / Enabled / Property writes while trashed.
    assert_eq!(store.move_to_trash_sparse(10, ts(3, 1)), Ok(None));
    assert!(store.is_trashed(10));
    assert!(store.component(3001).is_some());
    assert_eq!(store.entity_components(10).count(), 1);
    assert_eq!(
        store.apply(CrdtOp::DetachComponent {
            ts: ts(4, 1),
            component_id: 3001,
        }),
        ApplyOutcome::RejectedMissing
    );
    assert_eq!(
        store.apply(CrdtOp::SetComponentEnabled {
            ts: ts(4, 1),
            component_id: 3001,
            enabled: false,
        }),
        ApplyOutcome::RejectedMissing
    );

    // Hard remove reclaims all owned components.
    assert!(store.remove_node_sparse(10));
    assert!(store.component(3001).is_none());
    assert_eq!(store.component_count(), 0);
}

#[test]
fn component_ops_reject_zero_id_and_missing_or_trashed_owner() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, 10, None);
    assert_eq!(
        store.apply(CrdtOp::AttachComponent {
            ts: ts(2, 1),
            component_id: 0,
            owner: 10,
            kind: ComponentKind::Light,
        }),
        ApplyOutcome::RejectedInvalidId
    );
    assert_eq!(
        store.apply(CrdtOp::AttachComponent {
            ts: ts(2, 1),
            component_id: 1,
            owner: 999,
            kind: ComponentKind::Light,
        }),
        ApplyOutcome::RejectedMissing
    );
    assert_eq!(store.move_to_trash_sparse(10, ts(3, 1)), Ok(None));
    assert_eq!(
        store.apply(CrdtOp::AttachComponent {
            ts: ts(4, 1),
            component_id: 1,
            owner: 10,
            kind: ComponentKind::Light,
        }),
        ApplyOutcome::RejectedMissing
    );
}

#[test]
fn summary_bits_survive_partial_detach_and_clear_on_last_detach_in_sim_arena() {
    use crate::sim_arena::{SimArena, COMP_LIGHT};

    let mut store = SceneStore::new();
    spawn(&mut store, 1, 2, None);
    let mut arena = SimArena::with_slots(8);
    arena.apply_patches(&store.drain_patches());
    assert_eq!(arena.attached_bits(2), 0);
    assert_eq!(arena.enabled_bits(2), 0);

    // Attach first Light -> 0 -> 1 emits SetAttachedBits + SetEnabledBits.
    assert_eq!(
        store.apply(CrdtOp::AttachComponent {
            ts: ts(2, 1),
            component_id: 101,
            owner: 2,
            kind: ComponentKind::Light,
        }),
        ApplyOutcome::Applied
    );
    let p1 = store.drain_patches();
    assert_eq!(
        p1,
        vec![
            SimPatch::SetAttachedBits {
                slot: 2,
                add: COMP_LIGHT,
                remove: 0,
            },
            SimPatch::SetEnabledBits {
                slot: 2,
                add: COMP_LIGHT,
                remove: 0,
            },
        ]
    );
    arena.apply_patches(&p1);
    assert_eq!(arena.attached_bits(2), COMP_LIGHT);
    assert_eq!(arena.enabled_bits(2), COMP_LIGHT);

    // Attach second Light -> already 1 -> no redundant patch.
    assert_eq!(
        store.apply(CrdtOp::AttachComponent {
            ts: ts(3, 1),
            component_id: 102,
            owner: 2,
            kind: ComponentKind::Light,
        }),
        ApplyOutcome::Applied
    );
    assert!(store.drain_patches().is_empty());

    // Disable first Light -> second is still enabled -> enabled bit stays 1 (no patch).
    assert_eq!(
        store.apply(CrdtOp::SetComponentEnabled {
            ts: ts(4, 1),
            component_id: 101,
            enabled: false,
        }),
        ApplyOutcome::Applied
    );
    assert!(store.drain_patches().is_empty());
    assert_eq!(store.summary_enabled_bits(2), COMP_LIGHT);

    // Detach second (enabled) Light -> first is still attached (disabled) ->
    // attached bit stays 1, enabled bit drops 1 -> 0.
    assert_eq!(
        store.apply(CrdtOp::DetachComponent {
            ts: ts(5, 1),
            component_id: 102,
        }),
        ApplyOutcome::Applied
    );
    let p_mid = store.drain_patches();
    assert_eq!(
        p_mid,
        vec![SimPatch::SetEnabledBits {
            slot: 2,
            add: 0,
            remove: COMP_LIGHT,
        }]
    );
    arena.apply_patches(&p_mid);
    assert_eq!(arena.attached_bits(2), COMP_LIGHT);
    assert_eq!(arena.enabled_bits(2), 0);

    // Detach last Light -> attached bit drops 1 -> 0.
    assert_eq!(
        store.apply(CrdtOp::DetachComponent {
            ts: ts(6, 1),
            component_id: 101,
        }),
        ApplyOutcome::Applied
    );
    let p_end = store.drain_patches();
    assert_eq!(
        p_end,
        vec![SimPatch::SetAttachedBits {
            slot: 2,
            add: 0,
            remove: COMP_LIGHT,
        }]
    );
    arena.apply_patches(&p_end);
    assert_eq!(arena.attached_bits(2), 0);
    assert_eq!(arena.enabled_bits(2), 0);
}

#[test]
fn s16_children_index_stays_consistent_across_spawn_move_trash_restore_remove() {
    let mut store = SceneStore::new();
    assert!(store.seed_node(1, None));
    assert!(store.seed_node(2, Some(1)));
    assert!(store.seed_node(3, Some(1)));
    assert!(store.seed_node(4, Some(2)));
    assert_eq!(store.root_entity_ids(), &[1]);
    assert_eq!(store.children_of(Some(1)), &[2, 3]);
    assert_eq!(store.children_of(Some(2)), &[4]);
    assert_eq!(store.subtree_entity_ids(1), vec![1, 2, 3, 4]);

    // Move 4 under 3
    assert_eq!(
        store.apply_sparse(CrdtOp::MoveNode {
            ts: ts(10, 1),
            node: 4,
            new_parent: Some(3),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(store.children_of(Some(2)), &[] as &[u32]);
    assert_eq!(store.children_of(Some(3)), &[4]);

    // Move 3 to trash -> child 4 evacuates to 1
    assert_eq!(store.move_to_trash_sparse(3, ts(20, 1)), Ok(Some(1)));
    assert_eq!(store.children_of(Some(1)), &[2, 4]);
    assert_eq!(store.children_of(Some(3)), &[] as &[u32]);
    assert_eq!(store.children_of(Some(TRASH_ENTITY_ID)), &[3]);

    // Restore 3 under 1
    assert_eq!(
        store.restore_from_trash_sparse(3, Some(1), ts(30, 1)),
        ApplyOutcome::Applied
    );
    assert_eq!(store.children_of(Some(1)), &[2, 3, 4]);
    assert_eq!(store.children_of(Some(TRASH_ENTITY_ID)), &[] as &[u32]);

    // Remove 1 -> children 2, 3, 4 become world roots
    assert!(store.remove_node_sparse(1));
    assert_eq!(store.root_entity_ids(), &[2, 3, 4]);
    assert_eq!(store.children_of(Some(1)), &[] as &[u32]);
}

#[test]
fn s16_scale_5000_nodes_subtree_export_and_remove_within_budget() {
    let mut store = SceneStore::new();
    // 500 subtrees × 10 nodes each = 5,000 nodes
    let mut next_id = 1u32;
    let mut roots = Vec::with_capacity(500);
    for _ in 0..500 {
        let root = next_id;
        next_id += 1;
        roots.push(root);
        assert!(store.seed_node(root, None));
        let mut prev = root;
        for depth in 0..9 {
            let child = next_id;
            next_id += 1;
            let parent = if depth < 3 { root } else { prev };
            assert!(store.seed_node(child, Some(parent)));
            prev = child;
        }
    }
    assert_eq!(store.len(), 5_000);
    assert_eq!(store.root_entity_ids().len(), 500);

    let target_root = roots[250];
    let t0 = std::time::Instant::now();
    let sub = store.subtree_entity_ids(target_root);
    let prefab = crate::export_subtree_prefab(&store, target_root).expect("export subtree");
    let mut next_dup_eid = 6_000u32;
    let mut next_dup_cid = 100u64;
    let plan = crate::remap_subtree_prefab(
        &prefab,
        None,
        || {
            let id = next_dup_eid;
            next_dup_eid += 1;
            Some(id)
        },
        || {
            let id = next_dup_cid;
            next_dup_cid += 1;
            Some(id)
        },
        crate::ExternalRefPolicy::Keep,
        ts(100_000, 1),
    )
    .expect("remap subtree");
    let dup_applied = crate::apply_duplicate_plan_sparse(&mut store, &plan);
    assert!(dup_applied);
    let removed = store.remove_node_sparse(target_root);
    assert!(removed);
    let elapsed = t0.elapsed();

    assert_eq!(sub.len(), 10);
    assert_eq!(prefab.nodes.len(), 10);
    assert_eq!(store.len(), 5_009);
    // O(subtree) work on a 5,000-node store completes well within frame budget even in debug.
    assert!(
        elapsed < std::time::Duration::from_millis(200),
        "5,000-node subtree ops took {elapsed:?}"
    );
}
