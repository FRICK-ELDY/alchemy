//! Unit tests for summoned-avatar wear access gating, atomic `EditBatch` construction,
//! and post-commit preview cleanup (s-1154).

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{
    decode_entity_ref, edit_field_id as fid, edit_reject, EditCommit, AVATAR_SCHEMA_VERSION_V1,
};
use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

use crate::scene::SharedState;
use crate::sync::intent_session::IntentSession;

use super::access::{
    evaluate_avatar_wear_access, resolve_avatar_root_entity, AvatarWearAccess,
    AVATAR_WEAR_DENIED_NON_OWNER,
};
use super::publish::{
    build_avatar_wear_batch_ops, resolve_avatar_wear_commit_action, AvatarWearBuildError,
    PendingAvatarWearCleanup,
};

const HEX_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEX_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn seed_avatar_root(
    store: &mut SceneStore,
    eid: u32,
    cid: u64,
    owner_sub: &str,
    blake3_hex: &str,
    ts_base: u64,
) {
    let mut ts = ts_base;
    let mut next_ts = || {
        ts += 1;
        OpTimestamp::new(ts, 1)
    };
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: next_ts(),
        node: eid,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: next_ts(),
        component_id: cid,
        owner: eid,
        kind: ComponentKind::AvatarRoot,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: next_ts(),
        component_id: cid,
        prop_key: fid::AVATAR_OWNER_SUB,
        value: PropValue::Bytes(owner_sub.as_bytes().to_vec()),
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: next_ts(),
        component_id: cid,
        prop_key: fid::AVATAR_ASSET_URI,
        value: PropValue::Bytes(format!("alch:///blob/{blake3_hex}").into_bytes()),
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: next_ts(),
        component_id: cid,
        prop_key: fid::AVATAR_SCHEMA_VERSION,
        value: PropValue::U32(AVATAR_SCHEMA_VERSION_V1),
    });
}

fn seed_user_root(store: &mut SceneStore, user_root: u32, ts: u64) {
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(ts, 1),
        node: user_root,
        parent: None,
    });
}

#[test]
fn resolve_avatar_root_walks_child_to_ancestor_and_rejects_non_avatar() {
    let mut store = SceneStore::new();
    seed_avatar_root(&mut store, 500, 5001, "alice", HEX_A, 10);
    // Child collider node under AvatarRoot.
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(30, 1),
        node: 501,
        parent: Some(500),
    });
    // Plain unrelated entity.
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(31, 1),
        node: 600,
        parent: None,
    });

    assert_eq!(resolve_avatar_root_entity(&store, 500), Some(500));
    assert_eq!(resolve_avatar_root_entity(&store, 501), Some(500));
    assert_eq!(resolve_avatar_root_entity(&store, 600), None);
    assert_eq!(resolve_avatar_root_entity(&store, 0), None);
}

#[test]
fn evaluate_avatar_wear_access_enforces_owner_only_and_missing_target() {
    let mut store = SceneStore::new();
    seed_user_root(&mut store, 100, 1);
    seed_avatar_root(&mut store, 500, 5001, "alice", HEX_A, 10);

    // Owner with live edit session + user_root -> Allowed.
    assert_eq!(
        evaluate_avatar_wear_access(&store, 500, Some("alice"), true, true, 100),
        AvatarWearAccess::Allowed
    );

    // Non-owner always receives explicit owner-only denial (even if offline/view-only).
    assert_eq!(
        evaluate_avatar_wear_access(&store, 500, Some("bob"), true, true, 100),
        AvatarWearAccess::Denied(AVATAR_WEAR_DENIED_NON_OWNER)
    );
    assert_eq!(
        evaluate_avatar_wear_access(&store, 500, Some("bob"), false, false, 0),
        AvatarWearAccess::Denied(AVATAR_WEAR_DENIED_NON_OWNER)
    );

    // Unauthenticated caller -> Denied.
    assert!(matches!(
        evaluate_avatar_wear_access(&store, 500, None, true, true, 100),
        AvatarWearAccess::Denied(_)
    ));

    // Owner in view-only room -> Denied.
    assert!(matches!(
        evaluate_avatar_wear_access(&store, 500, Some("alice"), true, false, 100),
        AvatarWearAccess::Denied(_)
    ));

    // Target disappears mid-interaction -> TargetMissing.
    let _ = store.move_to_trash_sparse(500, OpTimestamp::new(100, 1));
    assert_eq!(
        evaluate_avatar_wear_access(&store, 500, Some("alice"), true, true, 100),
        AvatarWearAccess::TargetMissing
    );
}

#[test]
fn build_avatar_wear_batch_ops_attaches_on_first_wear_and_reuses_existing_wearer() {
    let mut store = SceneStore::new();
    seed_user_root(&mut store, 100, 1);
    seed_avatar_root(&mut store, 500, 5001, "alice", HEX_A, 10);
    seed_avatar_root(&mut store, 501, 5002, "alice", HEX_B, 30);

    // Non-owner fails closed before building any ops.
    assert_eq!(
        build_avatar_wear_batch_ops(&store, 100, 500, "bob", || 9000),
        Err(AvatarWearBuildError::NotOwner)
    );

    // First wear: attaches AvatarWearer (9000) + SOURCE_NODE=0 + ASSET_URI=HEX_A.
    let ops = match build_avatar_wear_batch_ops(&store, 100, 500, "alice", || 9000) {
        Ok(ops) => ops,
        Err(err) => panic!("expected Ok wear batch, got {err}"),
    };
    assert_eq!(ops.len(), 3);
    assert!(matches!(
        ops[0].op,
        Some(Op::AttachComponent(ref a))
            if a.entity_id == 100
                && a.component_id == 9000
                && a.component_kind == ComponentKind::AvatarWearer.as_u16() as u32
    ));
    assert!(matches!(
        ops[1].op,
        Some(Op::SetField(ref f))
            if f.component_id == 9000
                && f.field_id == fid::AVATAR_WEARER_SOURCE_NODE
                && decode_entity_ref(&f.value) == Some(0)
    ));
    assert!(matches!(
        ops[2].op,
        Some(Op::SetField(ref f))
            if f.component_id == 9000
                && f.field_id == fid::AVATAR_WEARER_ASSET_URI
                && f.value == format!("alch:///blob/{HEX_A}").into_bytes()
    ));

    // Attach existing disabled AvatarWearer (9000) on user_root -> re-enables + swaps to HEX_B.
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(60, 1),
        component_id: 9000,
        owner: 100,
        kind: ComponentKind::AvatarWearer,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentEnabled {
        ts: OpTimestamp::new(61, 1),
        component_id: 9000,
        enabled: false,
    });
    let swap_ops = match build_avatar_wear_batch_ops(&store, 100, 501, "alice", || 9999) {
        Ok(ops) => ops,
        Err(err) => panic!("expected Ok swap batch, got {err}"),
    };
    assert_eq!(swap_ops.len(), 3);
    assert!(matches!(
        swap_ops[0].op,
        Some(Op::SetComponentEnabled(ref e)) if e.component_id == 9000 && e.enabled
    ));
    assert!(matches!(
        swap_ops[2].op,
        Some(Op::SetField(ref f))
            if f.component_id == 9000
                && f.value == format!("alch:///blob/{HEX_B}").into_bytes()
    ));
}

#[test]
fn resolve_avatar_wear_commit_despawns_only_on_local_accept_and_preserves_on_reject() {
    let shared = SharedState::new_for_test();
    let intent = IntentSession::new();
    let local_pub = intent.session_pub().to_vec();
    if let Ok(mut gate) = shared.intent_session.lock() {
        *gate = Some(intent);
    }
    shared.scene_store.update_if_changed(|store| {
        seed_avatar_root(store, 500, 5001, "alice", HEX_A, 10);
        seed_avatar_root(store, 501, 5002, "alice", HEX_B, 30);
        true
    });

    if let Ok(mut pending) = shared.avatar_wear.pending_ops.lock() {
        pending.insert(
            11,
            PendingAvatarWearCleanup {
                target_avatar_entity_id: 500,
                persist_payload: None,
                despawn_on_reject: false,
            },
        );
        pending.insert(
            12,
            PendingAvatarWearCleanup {
                target_avatar_entity_id: 501,
                persist_payload: None,
                despawn_on_reject: false,
            },
        );
        pending.insert(
            13,
            PendingAvatarWearCleanup {
                target_avatar_entity_id: 500,
                persist_payload: None,
                despawn_on_reject: true,
            },
        );
    }

    // Foreign peer commit with same op_id=11 must NOT consume local pending entry.
    let foreign_commit = EditCommit {
        op_id: 11,
        accepted: true,
        author_session_pub: vec![0x99; 32],
        ..Default::default()
    };
    assert_eq!(
        resolve_avatar_wear_commit_action(&shared, &foreign_commit),
        None
    );

    // Local reject for op_id=11 preserves preview entity (returns None) and records status.
    let reject_commit = EditCommit {
        op_id: 11,
        accepted: false,
        reject_reason: edit_reject::AUTH,
        author_session_pub: local_pub.clone(),
        ..Default::default()
    };
    assert_eq!(
        resolve_avatar_wear_commit_action(&shared, &reject_commit),
        None
    );
    assert_eq!(
        shared.avatar_wear.take_status().as_deref(),
        Some("Wear rejected: not avatar owner")
    );
    assert!(shared.scene_store.load().is_live(500));

    // Auto-restore temporary spawn (despawn_on_reject=true) must STILL despawn on local reject
    // to prevent leaving an orphan AvatarRoot at the origin (s-1155).
    let restore_reject_commit = EditCommit {
        op_id: 13,
        accepted: false,
        reject_reason: edit_reject::AUTH,
        author_session_pub: local_pub.clone(),
        ..Default::default()
    };
    assert_eq!(
        resolve_avatar_wear_commit_action(&shared, &restore_reject_commit),
        Some(500)
    );

    // Local accept for op_id=12 returns target preview entity 501 for no-undo Despawn.
    let accept_commit = EditCommit {
        op_id: 12,
        accepted: true,
        author_session_pub: local_pub,
        ..Default::default()
    };
    assert_eq!(
        resolve_avatar_wear_commit_action(&shared, &accept_commit),
        Some(501)
    );
    assert_eq!(
        shared.avatar_wear.take_status().as_deref(),
        Some("Avatar equipped")
    );
    // Undo stack stays completely untouched (non-pollution guarantee).
    let (can_undo, can_redo) = shared
        .undo_stack
        .lock()
        .map(|s| (s.can_undo(), s.can_redo()))
        .unwrap_or((true, true));
    assert!(!can_undo && !can_redo);
}
