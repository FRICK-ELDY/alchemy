use std::sync::Mutex;

use alchemy_client_core::pending_edits::{PendingEditOp, PendingEditOverlay};
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{
    edit_field_id, edit_reject, encode_f32, encode_flags, EditCommit, EditOp, EditSetField,
};
use alchemy_shared_sim::{CrdtOp, OpTimestamp, PropValue, SceneStore, SceneStoreSnapshot};

use super::catchup::{edit_scene_rev_gap_from_prev, verify_catchup_response};
use super::commit_hooks::{create_commit_new_entity_id, parent_reparent_reject_should_retry};
use super::mirror::{apply_edit_commit_to_mirror, spawn_reject_status};

#[test]
fn s717_parent_reparent_retry_only_once_on_soft_lease_or_rate() {
    assert!(parent_reparent_reject_should_retry(
        false,
        edit_reject::SOFT_LEASE
    ));
    assert!(parent_reparent_reject_should_retry(
        false,
        edit_reject::RATE
    ));
    assert!(!parent_reparent_reject_should_retry(
        true,
        edit_reject::SOFT_LEASE
    ));
    assert!(!parent_reparent_reject_should_retry(
        true,
        edit_reject::RATE
    ));
    assert!(!parent_reparent_reject_should_retry(
        false,
        edit_reject::STALE_PRECONDITION
    ));
    assert!(!parent_reparent_reject_should_retry(
        false,
        edit_reject::APPLY
    ));
}

#[test]
fn scene_rev_gap_triggers_when_skipping() {
    assert!(edit_scene_rev_gap_from_prev(None, 2));
    assert!(!edit_scene_rev_gap_from_prev(None, 1));
    assert!(!edit_scene_rev_gap_from_prev(Some(5), 6));
    assert!(edit_scene_rev_gap_from_prev(Some(5), 7));
}

#[test]
fn watermark_max_is_monotonic() {
    let slot = Mutex::new(Some(3u64));
    let tip = 5u64;
    let mut g = slot.lock().unwrap();
    *g = Some(g.unwrap().max(tip));
    assert_eq!(*g, Some(5));
}

#[test]
fn spawn_reject_status_maps_403_409_world() {
    assert_eq!(
        spawn_reject_status(alchemy_protocol::edit_reject::AUTH),
        "spawn forbidden (403)"
    );
    assert_eq!(
        spawn_reject_status(alchemy_protocol::edit_reject::STALE_PRECONDITION),
        "spawn conflict — scene updated, try again"
    );
    assert_eq!(
        spawn_reject_status(alchemy_protocol::edit_reject::WORLD),
        "spawn rejected by world"
    );
}

#[test]
fn accept_commit_publishes_mirror_and_clears_pending() {
    let mut init = SceneStore::new();
    assert!(init.seed_node(10, None));
    let scene_store = SceneStoreSnapshot::new(init);
    let pending_edits = Mutex::new(PendingEditOverlay::default());
    pending_edits.lock().unwrap().push(
        77,
        PendingEditOp::SetNodeField {
            entity_id: 10,
            field_id: edit_field_id::MATERIAL_METALLIC,
            value: PropValue::F32(0.75),
        },
    );

    let before = scene_store.load();
    assert_eq!(before.property(10, edit_field_id::MATERIAL_METALLIC), None);

    let commit = EditCommit {
        op_id: 77,
        accepted: true,
        scene_rev: 1,
        ops: vec![EditOp {
            op: Some(Op::SetField(EditSetField {
                entity_id: 10,
                field_id: edit_field_id::MATERIAL_METALLIC,
                value: encode_f32(0.75).to_vec(),
                expected_value_hash: vec![],
                component_id: 0,
            })),
        }],
        ..Default::default()
    };
    apply_edit_commit_to_mirror(&scene_store, &pending_edits, &commit, true);

    // Previous Arc remains isolated; new Arc has the confirmed value.
    assert_eq!(before.property(10, edit_field_id::MATERIAL_METALLIC), None);
    let after = scene_store.load();
    assert_eq!(
        after.property(10, edit_field_id::MATERIAL_METALLIC),
        Some(&PropValue::F32(0.75))
    );
    assert!(pending_edits.lock().unwrap().is_empty());

    // Remote peer commit (op_id not in local pending_edits) also updates mirror.
    let remote_commit = EditCommit {
        op_id: 999,
        accepted: true,
        scene_rev: 2,
        ops: vec![EditOp {
            op: Some(Op::SetField(EditSetField {
                entity_id: 10,
                field_id: edit_field_id::FLAGS,
                value: encode_flags(5).to_vec(),
                expected_value_hash: vec![],
                component_id: 0,
            })),
        }],
        ..Default::default()
    };
    apply_edit_commit_to_mirror(&scene_store, &pending_edits, &remote_commit, true);
    assert_eq!(
        scene_store.load().property(10, edit_field_id::FLAGS),
        Some(&PropValue::U32(5))
    );

    // Stale/duplicate redelivery (is_new_rev = false) must not rewind newer mirror state.
    let stale_commit = EditCommit {
        op_id: 1000,
        accepted: true,
        scene_rev: 1,
        ops: vec![EditOp {
            op: Some(Op::SetField(EditSetField {
                entity_id: 10,
                field_id: edit_field_id::FLAGS,
                value: encode_flags(0).to_vec(),
                expected_value_hash: vec![],
                component_id: 0,
            })),
        }],
        ..Default::default()
    };
    apply_edit_commit_to_mirror(&scene_store, &pending_edits, &stale_commit, false);
    assert_eq!(
        scene_store.load().property(10, edit_field_id::FLAGS),
        Some(&PropValue::U32(5))
    );
}

#[test]
fn reject_commit_drops_pending_without_polluting_mirror() {
    let mut init = SceneStore::new();
    assert!(init.seed_node(10, None));
    let _ = init.apply_sparse(CrdtOp::SetProperty {
        ts: OpTimestamp::new(10, 0),
        node: 10,
        prop_key: edit_field_id::FLAGS,
        value: PropValue::U32(1),
    });
    let scene_store = SceneStoreSnapshot::new(init);
    let pending_edits = Mutex::new(PendingEditOverlay::default());
    pending_edits.lock().unwrap().push(
        88,
        PendingEditOp::SetNodeField {
            entity_id: 10,
            field_id: edit_field_id::FLAGS,
            value: PropValue::U32(99),
        },
    );

    let commit = EditCommit {
        op_id: 88,
        accepted: false,
        reject_reason: alchemy_protocol::edit_reject::SOFT_LEASE,
        scene_rev: 1,
        ..Default::default()
    };
    apply_edit_commit_to_mirror(&scene_store, &pending_edits, &commit, false);

    // Pending overlay is cleared (automatic rollback); confirmed mirror stays untouched.
    assert!(pending_edits.lock().unwrap().is_empty());
    let mirror = scene_store.load();
    assert_eq!(
        mirror.property(10, edit_field_id::FLAGS),
        Some(&PropValue::U32(1))
    );
}

#[test]
fn component_set_field_converges_independently_for_two_same_kind_lights_and_rolls_back_on_reject() {
    use alchemy_shared_sim::ComponentKind;

    let mut init = SceneStore::new();
    assert!(init.seed_node(10, None));
    assert!(init
        .apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(1, 0),
            component_id: 1001,
            owner: 10,
            kind: ComponentKind::Light,
        })
        .is_success());
    assert!(init
        .apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(2, 0),
            component_id: 1002,
            owner: 10,
            kind: ComponentKind::Light,
        })
        .is_success());
    let scene_store = SceneStoreSnapshot::new(init);
    let pending_edits = Mutex::new(PendingEditOverlay::default());

    // Pending edit on Light A (1001) only.
    pending_edits.lock().unwrap().push(
        501,
        PendingEditOp::SetComponentField {
            entity_id: 10,
            component_id: 1001,
            field_id: edit_field_id::LIGHT_RANGE,
            value: PropValue::F32(25.0),
        },
    );
    let commit_ok = EditCommit {
        op_id: 501,
        accepted: true,
        scene_rev: 1,
        ops: vec![EditOp {
            op: Some(Op::SetField(EditSetField {
                entity_id: 10,
                field_id: edit_field_id::LIGHT_RANGE,
                value: encode_f32(25.0).to_vec(),
                expected_value_hash: vec![],
                component_id: 1001,
            })),
        }],
        ..Default::default()
    };
    apply_edit_commit_to_mirror(&scene_store, &pending_edits, &commit_ok, true);

    let mirror = scene_store.load();
    assert_eq!(
        mirror.component_property(1001, edit_field_id::LIGHT_RANGE),
        Some(&PropValue::F32(25.0))
    );
    assert_eq!(
        mirror.component_property(1002, edit_field_id::LIGHT_RANGE),
        None
    );
    assert!(pending_edits.lock().unwrap().is_empty());

    // Reject on Light B (1002) clears pending overlay without mutating mirror.
    pending_edits.lock().unwrap().push(
        502,
        PendingEditOp::SetComponentField {
            entity_id: 10,
            component_id: 1002,
            field_id: edit_field_id::LIGHT_RANGE,
            value: PropValue::F32(40.0),
        },
    );
    let commit_rej = EditCommit {
        op_id: 502,
        accepted: false,
        reject_reason: alchemy_protocol::edit_reject::SOFT_LEASE,
        scene_rev: 1,
        ..Default::default()
    };
    apply_edit_commit_to_mirror(&scene_store, &pending_edits, &commit_rej, false);
    assert!(pending_edits.lock().unwrap().is_empty());
    assert_eq!(
        scene_store
            .load()
            .component_property(1002, edit_field_id::LIGHT_RANGE),
        None
    );
}

#[test]
fn accepted_duplicate_commit_replays_fixed_remap_in_client_mirror() {
    let scene_store = SceneStoreSnapshot::default();
    let pending_edits = Mutex::new(PendingEditOverlay::default());

    let mut init = SceneStore::new();
    assert!(init.seed_node(10, None));
    assert!(init.seed_node(11, Some(10)));
    assert!(init
        .apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(1, 0),
            component_id: 100,
            owner: 10,
            kind: alchemy_shared_sim::ComponentKind::Light,
        })
        .is_success());
    assert!(init
        .apply_sparse(CrdtOp::SetProperty {
            ts: OpTimestamp::new(2, 0),
            node: 10,
            prop_key: 9001,
            value: PropValue::EntityRef(11),
        })
        .is_success());
    assert!(init
        .apply_sparse(CrdtOp::SetProperty {
            ts: OpTimestamp::new(3, 0),
            node: 11,
            prop_key: 9002,
            value: PropValue::ComponentRef(100),
        })
        .is_success());
    scene_store.publish(init);

    let commit = EditCommit {
        op_id: 700,
        accepted: true,
        scene_rev: 5,
        ops: vec![EditOp {
            op: Some(Op::Duplicate(alchemy_protocol::EditDuplicate {
                source_entity_id: 10,
                offset_x: 0.6,
                offset_y: 0.0,
                offset_z: 0.0,
                new_root_entity_id: 20,
                entity_remap: vec![
                    alchemy_protocol::DuplicateEntityMapping {
                        old_entity_id: 10,
                        new_entity_id: 20,
                    },
                    alchemy_protocol::DuplicateEntityMapping {
                        old_entity_id: 11,
                        new_entity_id: 21,
                    },
                ],
                component_remap: vec![alchemy_protocol::DuplicateComponentMapping {
                    old_component_id: 100,
                    new_component_id: 200,
                }],
            })),
        }],
        ..Default::default()
    };

    apply_edit_commit_to_mirror(&scene_store, &pending_edits, &commit, true);
    let snap = scene_store.load();
    assert_eq!(snap.parent(21), Some(20));
    assert_eq!(snap.property(20, 9001), Some(&PropValue::EntityRef(21)));
    assert_eq!(snap.property(21, 9002), Some(&PropValue::ComponentRef(200)));
    assert_eq!(snap.property(10, 9001), Some(&PropValue::EntityRef(11)));
}

#[test]
fn s13_mirror_applies_create_node_despawn_restore_and_spawn_prefab() {
    let scene_store = SceneStoreSnapshot::default();
    let pending_edits = Mutex::new(PendingEditOverlay::default());

    // 1) CreateNode commits entity 50.
    let c1 = EditCommit {
        op_id: 1,
        accepted: true,
        scene_rev: 1,
        ops: vec![EditOp {
            op: Some(Op::CreateNode(alchemy_protocol::EditCreateNode {
                parent_entity_id: 0,
                name: "CreatedBox".into(),
                flags: alchemy_protocol::SCENE_FLAG_GRABBABLE,
                half_extent: 0.25,
                primitive_kind: alchemy_protocol::primitive_kind::BOX,
                new_entity_id: 50,
                ..Default::default()
            })),
        }],
        ..Default::default()
    };
    assert!(apply_edit_commit_to_mirror(
        &scene_store,
        &pending_edits,
        &c1,
        true
    ));
    assert!(scene_store.load().is_live(50));
    assert_eq!(
        scene_store.load().property(50, edit_field_id::NODE_NAME),
        Some(&PropValue::Bytes(b"CreatedBox".to_vec()))
    );

    // 2) Despawn moves 50 to Trash, then RestoreFromTrash brings 50 back live.
    let c2 = EditCommit {
        op_id: 2,
        accepted: true,
        scene_rev: 2,
        ops: vec![EditOp {
            op: Some(Op::Despawn(alchemy_protocol::EditDespawn { entity_id: 50 })),
        }],
        ..Default::default()
    };
    assert!(apply_edit_commit_to_mirror(
        &scene_store,
        &pending_edits,
        &c2,
        true
    ));
    assert!(!scene_store.load().is_live(50));

    let c3 = EditCommit {
        op_id: 3,
        accepted: true,
        scene_rev: 3,
        ops: vec![EditOp {
            op: Some(Op::RestoreFromTrash(
                alchemy_protocol::EditRestoreFromTrash {
                    entity_id: 50,
                    restore_parent_entity_id: 0,
                },
            )),
        }],
        ..Default::default()
    };
    assert!(apply_edit_commit_to_mirror(
        &scene_store,
        &pending_edits,
        &c3,
        true
    ));
    assert!(scene_store.load().is_live(50));

    // 3) SpawnPrefab mirrors remapped subtree with ExternalRefPolicy::Clear.
    let mut src = SceneStore::new();
    let ts = OpTimestamp::new(1, 1);
    assert!(src
        .apply_sparse(CrdtOp::SpawnNode {
            node: 10,
            parent: None,
            ts
        })
        .is_success());
    assert!(src
        .apply_sparse(CrdtOp::SetProperty {
            node: 10,
            prop_key: 9001,
            value: PropValue::EntityRef(999),
            ts,
        })
        .is_success());
    let doc = alchemy_shared_sim::export_subtree_prefab_document(&src, 10, |_| {
        Some(alchemy_shared_sim::PrefabNodeTrs::default())
    })
    .expect("export doc");
    let mut sp = doc.to_edit_spawn_prefab(50, [0.0, 0.0, 0.0], String::new());
    sp.new_root_entity_id = 60;
    sp.entity_remap = vec![alchemy_protocol::DuplicateEntityMapping {
        old_entity_id: 10,
        new_entity_id: 60,
    }];
    let c4 = EditCommit {
        op_id: 4,
        accepted: true,
        scene_rev: 4,
        ops: vec![EditOp {
            op: Some(Op::SpawnPrefab(sp)),
        }],
        ..Default::default()
    };
    assert!(apply_edit_commit_to_mirror(
        &scene_store,
        &pending_edits,
        &c4,
        true
    ));
    let snap = scene_store.load();
    assert_eq!(snap.parent(60), Some(50));
    assert_eq!(snap.property(60, 9001), Some(&PropValue::EntityRef(0)));
}

#[test]
fn s16_incremental_catchup_recovers_dropped_commits_and_matches_op_chain_hash() {
    use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes, sign_edit_commit};
    use alchemy_protocol::{
        edit_field_id, edit_op::Op, EditCatchupResponse, EditCreateNode, EditOp, EditSetField,
    };
    use alchemy_shared_sim::{fold_edit_ops_chain, PropValue};

    let host_key = generate_signing_key();
    let host_pub = public_key_bytes(&host_key);
    let scene_store = SceneStoreSnapshot::default();
    let pending_edits = Mutex::new(PendingEditOverlay::default());

    // Host generates 5 contiguous commits (rev 1..=5) with op_chain_hash folds.
    let host_epoch = 3u64;
    let mut host_hash = [0u8; 32];
    let mut commits = Vec::new();
    for rev in 1..=5u64 {
        let ops = if rev == 1 {
            vec![EditOp {
                op: Some(Op::CreateNode(EditCreateNode {
                    parent_entity_id: 0,
                    name: "BaseNode".into(),
                    flags: 0,
                    half_extent: 0.5,
                    primitive_kind: alchemy_protocol::primitive_kind::BOX,
                    new_entity_id: 77,
                    ..Default::default()
                })),
            }]
        } else {
            vec![EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id: 77,
                    field_id: edit_field_id::NODE_NAME,
                    value: format!("NodeRev{rev}").into_bytes(),
                    expected_value_hash: vec![],
                    component_id: 0,
                })),
            }]
        };
        host_hash = fold_edit_ops_chain(&host_hash, host_epoch, rev, &ops);
        let mut commit = EditCommit {
            scene_rev: rev,
            op_id: rev,
            author_session_pub: host_pub.to_vec(),
            accepted: true,
            reject_reason: 0,
            ops,
            host_sig: vec![],
            lease_holder_actor_id: 0,
            op_chain_hash: host_hash.to_vec(),
            host_epoch,
        };
        sign_edit_commit(&host_key, &mut commit);
        commits.push(commit);
    }

    // Client applies rev 1 normally, then drops rev 2, 3, 4.
    assert!(apply_edit_commit_to_mirror(
        &scene_store,
        &pending_edits,
        &commits[0],
        true
    ));
    let mut client_rev = 1u64;
    let mut client_hash = [0u8; 32];
    client_hash.copy_from_slice(&commits[0].op_chain_hash);

    // Fail-closed: tampered hash must be rejected without mutating local state.
    let mut bad_resp = EditCatchupResponse {
        commits: commits[1..].to_vec(),
        snapshot_required: false,
        latest_scene_rev: 5,
        latest_op_chain_hash: host_hash.to_vec(),
    };
    bad_resp.commits[1].op_chain_hash[0] ^= 0xFF;
    assert!(verify_catchup_response(client_rev, client_hash, 4, &host_pub, &bad_resp).is_none());

    // Fail-closed: empty or incomplete catchup (< min_target_rev) returns None.
    let empty_resp = EditCatchupResponse {
        commits: Vec::new(),
        snapshot_required: false,
        latest_scene_rev: 5,
        latest_op_chain_hash: host_hash.to_vec(),
    };
    assert!(verify_catchup_response(client_rev, client_hash, 4, &host_pub, &empty_resp).is_none());
    let partial_resp = EditCatchupResponse {
        commits: commits[1..3].to_vec(), // only rev 2, 3 (< min_target_rev 4)
        snapshot_required: false,
        latest_scene_rev: 3,
        latest_op_chain_hash: commits[2].op_chain_hash.clone(),
    };
    assert!(
        verify_catchup_response(client_rev, client_hash, 4, &host_pub, &partial_resp).is_none()
    );

    // Fail-closed: snapshot_required = true returns None.
    let snap_req = EditCatchupResponse {
        commits: Vec::new(),
        snapshot_required: true,
        latest_scene_rev: 5,
        latest_op_chain_hash: host_hash.to_vec(),
    };
    assert!(verify_catchup_response(client_rev, client_hash, 4, &host_pub, &snap_req).is_none());

    // Valid incremental catchup verifies & applies rev 2..=5 and matches host op_chain_hash.
    let ok_resp = EditCatchupResponse {
        commits: commits[1..].to_vec(),
        snapshot_required: false,
        latest_scene_rev: 5,
        latest_op_chain_hash: host_hash.to_vec(),
    };
    let (next_rev, next_hash) =
        verify_catchup_response(client_rev, client_hash, 4, &host_pub, &ok_resp)
            .expect("valid catchup response");
    for commit in &ok_resp.commits {
        assert!(apply_edit_commit_to_mirror(
            &scene_store,
            &pending_edits,
            commit,
            true
        ));
    }
    client_rev = next_rev;
    client_hash = next_hash;
    assert_eq!(client_rev, 5);
    assert_eq!(client_hash, host_hash);
    assert_eq!(
        scene_store.load().property(77, edit_field_id::NODE_NAME),
        Some(&PropValue::Bytes(b"NodeRev5".to_vec()))
    );
}

/// s-719 / s-736: Create Commit must expose host `new_entity_id` before the chain runs.
#[test]
fn s719_create_commit_new_entity_id_gates_procedural_box_follow_up() {
    use crate::spatial_lens::inspector_edit::ProceduralBoxMacroAwait;
    use alchemy_protocol::edit_op::Op;
    use alchemy_protocol::EditOp;

    let missing = EditCommit {
        op_id: 719,
        accepted: true,
        ops: vec![EditOp {
            op: Some(Op::CreateNode(alchemy_protocol::EditCreateNode {
                name: "box".into(),
                new_entity_id: 0,
                ..Default::default()
            })),
        }],
        ..Default::default()
    };
    assert_eq!(create_commit_new_entity_id(&missing), None);

    let ok = EditCommit {
        op_id: 719,
        accepted: true,
        ops: vec![EditOp {
            op: Some(Op::CreateNode(alchemy_protocol::EditCreateNode {
                name: "box".into(),
                new_entity_id: 42,
                ..Default::default()
            })),
        }],
        ..Default::default()
    };
    assert_eq!(create_commit_new_entity_id(&ok), Some(42));

    let mut pending = std::collections::HashMap::new();
    pending.insert(719u64, ProceduralBoxMacroAwait::BoxRoot);
    assert!(matches!(
        pending.remove(&ok.op_id),
        Some(ProceduralBoxMacroAwait::BoxRoot)
    ));
    assert!(!pending.contains_key(&ok.op_id));
    assert_eq!(
        crate::spatial_lens::inspector_edit::PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES.len(),
        6
    );
    assert_eq!(
        crate::spatial_lens::inspector_edit::PROCEDURAL_BOX_ATTACH_KINDS.len(),
        6
    );
}
