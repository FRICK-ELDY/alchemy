//! Unit tests for the deterministic edit lane (`super`).

use super::*;
use crate::live_edit::new_shared_live_edit;
use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes, sign_edit_proposal};
use alchemy_protocol::{edit_op::Op, EditDespawn, EditOp, EditSpawn};

#[test]
fn spawn_world_reject_reason_maps_403_409() {
    assert_eq!(
        spawn_world_reject_reason(&anyhow!(
            "overlay append failed status=403 body=spawn_ticket_invalid"
        )),
        edit_reject::AUTH
    );
    assert_eq!(
        spawn_world_reject_reason(&anyhow!("overlay append failed status=409 body=other")),
        edit_reject::STALE_PRECONDITION
    );
    assert_eq!(
        spawn_world_reject_reason(&anyhow!("scene_writer_forbidden")),
        edit_reject::AUTH
    );
    assert_eq!(
        spawn_world_reject_reason(&anyhow!("scene append CAS exhausted after 3 attempts")),
        edit_reject::STALE_PRECONDITION
    );
    assert_eq!(
        spawn_world_reject_reason(&anyhow!(
            "overlay append request failed: connection refused"
        )),
        edit_reject::WORLD
    );
}

#[test]
fn reject_commit_preserves_op_id() {
    let mut p = EditProposal {
        session_pub: public_key_bytes(&generate_signing_key()),
        control_seq: 1,
        base_scene_rev: 0,
        op_id: 99,
        ops: vec![EditOp {
            op: Some(Op::Despawn(EditDespawn { entity_id: 3 })),
        }],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&generate_signing_key(), &mut p);
    let c = reject_commit(&p, edit_reject::OPS_COUNT, 5);
    assert!(!c.accepted);
    assert_eq!(c.op_id, 99);
    assert_eq!(c.scene_rev, 5);
    assert_eq!(c.reject_reason, edit_reject::OPS_COUNT);
}

#[test]
fn accept_commit_uses_live_tip() {
    let key = generate_signing_key();
    let mut p = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 1,
        base_scene_rev: 10,
        op_id: 1,
        ops: vec![],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut p);
    let c = accept_commit(&p, 42);
    assert!(c.accepted);
    assert_eq!(c.scene_rev, 42);
}

#[test]
fn concurrent_reparent_same_child_one_wins() {
    let live = new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    }
    let key = generate_signing_key();
    let mut p1 = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 1,
        base_scene_rev: 0,
        op_id: 1,
        ops: vec![EditOp {
            op: Some(Op::Reparent(EditReparent {
                child_entity_id: 10,
                expected_parent_entity_id: 1,
                new_parent_entity_id: 2,
            })),
        }],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut p1);
    let r = EditReparent {
        child_entity_id: 10,
        expected_parent_entity_id: 1,
        new_parent_entity_id: 2,
    };
    let actor = actor_id_from_sub("alice");
    let (c1, ready) = apply_reparent(&p1, r, &live, actor).unwrap();
    assert!(c1.is_none(), "live accept Commit waits for barrier");
    assert!(ready.is_some());
    {
        let led = live.lock().unwrap();
        assert_eq!(led.tip, 0);
        assert_eq!(led.parent_of(10), 2);
    }

    let mut p2 = p1.clone();
    p2.op_id = 2;
    p2.ops = vec![EditOp {
        op: Some(Op::Reparent(EditReparent {
            child_entity_id: 10,
            expected_parent_entity_id: 1,
            new_parent_entity_id: 0,
        })),
    }];
    sign_edit_proposal(&key, &mut p2);
    let (c2, ready2) = apply_reparent(
        &p2,
        EditReparent {
            child_entity_id: 10,
            expected_parent_entity_id: 1,
            new_parent_entity_id: 0,
        },
        &live,
        actor,
    )
    .unwrap();
    let c2 = c2.expect("stale reject Commit");
    assert!(!c2.accepted);
    assert_eq!(c2.reject_reason, edit_reject::STALE_PRECONDITION);
    assert!(ready2.is_none());
}

#[test]
fn non_overlapping_set_fields_both_commit() {
    use alchemy_protocol::{encode_flags, hash_flags};
    let live = new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(11, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    }
    let key = generate_signing_key();
    let mk = |entity: u32, op_id: u64| {
        let mut p = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: op_id,
            base_scene_rev: 0,
            op_id,
            ops: vec![EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id: entity,
                    field_id: alchemy_protocol::edit_field_id::FLAGS,
                    value: encode_flags(1).to_vec(),
                    expected_value_hash: hash_flags(0).to_vec(),
                    component_id: 0,
                })),
            }],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut p);
        p
    };
    let p1 = mk(10, 1);
    let f1 = match p1.ops[0].op.as_ref().unwrap() {
        Op::SetField(f) => f.clone(),
        _ => unreachable!(),
    };
    let actor = actor_id_from_sub("alice");
    let (c1, r1) = apply_set_field(&p1, f1, &live, actor).unwrap();
    assert!(c1.is_none());
    assert!(r1.is_some());
    let p2 = mk(11, 2);
    let f2 = match p2.ops[0].op.as_ref().unwrap() {
        Op::SetField(f) => f.clone(),
        _ => unreachable!(),
    };
    let (c2, r2) = apply_set_field(&p2, f2, &live, actor).unwrap();
    assert!(c2.is_none());
    assert!(r2.is_some());
    let led = live.lock().unwrap();
    assert_eq!(led.tip, 0);
    assert_eq!(led.flags_of(10), Some(1));
    assert_eq!(led.flags_of(11), Some(1));
}

#[test]
fn soft_lease_conflict_rejects_other_actor_reparent() {
    let live = new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    }
    let key = generate_signing_key();
    let mut p1 = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 1,
        base_scene_rev: 0,
        op_id: 1,
        ops: vec![EditOp {
            op: Some(Op::Reparent(EditReparent {
                child_entity_id: 10,
                expected_parent_entity_id: 1,
                new_parent_entity_id: 2,
            })),
        }],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut p1);
    let r = EditReparent {
        child_entity_id: 10,
        expected_parent_entity_id: 1,
        new_parent_entity_id: 2,
    };
    let alice = actor_id_from_sub("alice");
    let bob = actor_id_from_sub("bob");
    let (c1, ready) = apply_reparent(&p1, r, &live, alice).unwrap();
    assert!(c1.is_none());
    let ready = match ready.expect("SoftLease-gated Ready") {
        ReadyEdit::Live(r) => r,
        _ => panic!("expected live Ready"),
    };
    // DoD: Reparent Ready fixes acquiring actor (not table re-lookup · x00f3).
    assert_eq!(ready.lease_holder_actor_id(), alice);
    {
        let mut led = live.lock().unwrap();
        led.clear_soft_lease_for_test(10);
        assert!(led.soft_lease_of(10).is_none());
        assert_eq!(
            ready.lease_holder_actor_id(),
            alice,
            "Reparent Ready holder survives same-tick SoftLease clear"
        );
        // Restore lease so the conflict reject below still exercises SoftLease.
        assert!(led.try_acquire_soft_lease(10, alice).is_ok());
    }

    let mut p2 = p1.clone();
    p2.op_id = 2;
    // Parent already moved; use expected=2 so SoftLease is the reject reason.
    p2.ops = vec![EditOp {
        op: Some(Op::Reparent(EditReparent {
            child_entity_id: 10,
            expected_parent_entity_id: 2,
            new_parent_entity_id: 0,
        })),
    }];
    sign_edit_proposal(&key, &mut p2);
    let (c2, ready2) = apply_reparent(
        &p2,
        EditReparent {
            child_entity_id: 10,
            expected_parent_entity_id: 2,
            new_parent_entity_id: 0,
        },
        &live,
        bob,
    )
    .unwrap();
    let c2 = c2.expect("SoftLease reject Commit");
    assert!(!c2.accepted);
    assert_eq!(c2.reject_reason, edit_reject::SOFT_LEASE);
    assert_eq!(
        c2.lease_holder_actor_id, alice,
        "x00f3 holder on SoftLease reject"
    );
    assert!(ready2.is_none());
    let led = live.lock().unwrap();
    assert_eq!(led.parent_of(10), 2, "parent unchanged on SoftLease reject");
}

#[test]
fn soft_lease_conflict_rejects_other_actor_set_field() {
    use alchemy_protocol::{encode_flags, hash_flags};
    let live = new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    }
    let key = generate_signing_key();
    let alice = actor_id_from_sub("alice");
    let bob = actor_id_from_sub("bob");
    let mut p1 = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 1,
        base_scene_rev: 0,
        op_id: 1,
        ops: vec![EditOp {
            op: Some(Op::SetField(EditSetField {
                entity_id: 10,
                field_id: alchemy_protocol::edit_field_id::FLAGS,
                value: encode_flags(1).to_vec(),
                expected_value_hash: hash_flags(0).to_vec(),
                component_id: 0,
            })),
        }],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut p1);
    let f1 = match p1.ops[0].op.as_ref().unwrap() {
        Op::SetField(f) => f.clone(),
        _ => unreachable!(),
    };
    let (c1, ready) = apply_set_field(&p1, f1, &live, alice).unwrap();
    assert!(c1.is_none());
    let ready = match ready.expect("SoftLease-gated Ready") {
        ReadyEdit::Live(r) => r,
        _ => panic!("expected live Ready"),
    };
    // DoD: SetField Ready also fixes acquiring actor (not table re-lookup · x00f3).
    assert_eq!(ready.lease_holder_actor_id(), alice);
    {
        let mut led = live.lock().unwrap();
        led.clear_soft_lease_for_test(10);
        assert!(led.soft_lease_of(10).is_none());
        assert_eq!(
            ready.lease_holder_actor_id(),
            alice,
            "SetField Ready holder survives same-tick SoftLease clear"
        );
        assert!(led.try_acquire_soft_lease(10, alice).is_ok());
    }

    let mut p2 = p1.clone();
    p2.op_id = 2;
    p2.ops = vec![EditOp {
        op: Some(Op::SetField(EditSetField {
            entity_id: 10,
            field_id: alchemy_protocol::edit_field_id::FLAGS,
            value: encode_flags(2).to_vec(),
            expected_value_hash: hash_flags(1).to_vec(),
            component_id: 0,
        })),
    }];
    sign_edit_proposal(&key, &mut p2);
    let f2 = match p2.ops[0].op.as_ref().unwrap() {
        Op::SetField(f) => f.clone(),
        _ => unreachable!(),
    };
    let (c2, ready2) = apply_set_field(&p2, f2, &live, bob).unwrap();
    let c2 = c2.expect("SoftLease reject Commit");
    assert!(!c2.accepted);
    assert_eq!(c2.reject_reason, edit_reject::SOFT_LEASE);
    assert_eq!(
        c2.lease_holder_actor_id, alice,
        "x00f3 holder on SoftLease reject"
    );
    assert!(ready2.is_none());
    let led = live.lock().unwrap();
    assert_eq!(
        led.flags_of(10),
        Some(1),
        "flags unchanged on SoftLease reject"
    );
}

#[test]
fn soft_lease_not_refreshed_on_payload_reject() {
    use alchemy_protocol::hash_flags;
    let live = new_shared_live_edit();
    let alice = actor_id_from_sub("alice");
    let expires = {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.try_acquire_soft_lease(10, alice).is_ok());
        led.soft_lease_of(10).unwrap().lease_expires_tick
    };
    let key = generate_signing_key();
    let mut p = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 1,
        base_scene_rev: 0,
        op_id: 1,
        ops: vec![EditOp {
            op: Some(Op::SetField(EditSetField {
                entity_id: 10,
                field_id: alchemy_protocol::edit_field_id::FLAGS,
                value: vec![0xff], // invalid flags encoding
                expected_value_hash: hash_flags(0).to_vec(),
                component_id: 0,
            })),
        }],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut p);
    let f = match p.ops[0].op.as_ref().unwrap() {
        Op::SetField(f) => f.clone(),
        _ => unreachable!(),
    };
    let (c, ready) = apply_set_field(&p, f, &live, alice).unwrap();
    let c = c.expect("PAYLOAD reject");
    assert!(!c.accepted);
    assert_eq!(c.reject_reason, edit_reject::PAYLOAD);
    assert!(ready.is_none());
    let led = live.lock().unwrap();
    assert_eq!(
        led.soft_lease_of(10).unwrap().lease_expires_tick,
        expires,
        "invalid PAYLOAD must not refresh SoftLease TTL"
    );
    assert_eq!(led.flags_of(10), Some(0));
}

#[test]
fn spawn_payload_ok_rejects_bad_blake3_and_scale() {
    let good = EditSpawn {
        blake3: "ab".repeat(32),
        x: 0.0,
        y: 0.0,
        z: 0.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        spawn_ticket: "test.spawn.ticket".into(),
    };
    assert!(spawn_payload_ok(&good));
    let mut short = good.clone();
    short.blake3 = "abcd".into();
    assert!(!spawn_payload_ok(&short));
    let mut bad_scale = good;
    bad_scale.sx = 0.0;
    assert!(!spawn_payload_ok(&bad_scale));
}

fn pos_field(entity_id: u32, field_id: u32, value: f64, expected: f64) -> EditSetField {
    EditSetField {
        entity_id,
        field_id,
        value: alchemy_protocol::encode_f64(value).to_vec(),
        expected_value_hash: alchemy_protocol::hash_f64(expected).to_vec(),
        component_id: 0,
    }
}

#[test]
fn pos_batch_two_axes_one_soft_lease_ready() {
    let live = new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    }
    let key = generate_signing_key();
    let alice = actor_id_from_sub("alice");
    let mut p = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 1,
        base_scene_rev: 0,
        op_id: 1,
        ops: vec![
            EditOp {
                op: Some(Op::SetField(pos_field(
                    10,
                    alchemy_protocol::edit_field_id::POS_X,
                    1.5,
                    0.0,
                ))),
            },
            EditOp {
                op: Some(Op::SetField(pos_field(
                    10,
                    alchemy_protocol::edit_field_id::POS_Y,
                    2.5,
                    0.0,
                ))),
            },
        ],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut p);
    assert!(matches!(
        classify_ops(&p).unwrap(),
        OpKind::SetFieldsPos(ref f) if f.len() == 2
    ));
    let fields = match classify_ops(&p).unwrap() {
        OpKind::SetFieldsPos(f) => f,
        _ => unreachable!(),
    };
    let (c, ready) = apply_set_fields_pos(&p, fields, &live, alice).unwrap();
    assert!(c.is_none());
    let ready = match ready.expect("POS batch Ready") {
        ReadyEdit::Live(r) => r,
        _ => panic!("expected live Ready"),
    };
    match &ready {
        ReadyLiveEdit::SetField {
            ops, prev_values, ..
        } => {
            assert_eq!(ops.len(), 2);
            assert_eq!(prev_values.len(), 2);
            assert!(prev_values.iter().all(|v| v.is_none()));
        }
        _ => panic!("expected SetField"),
    }
    assert_eq!(ready.lease_holder_actor_id(), alice);
    let led = live.lock().unwrap();
    assert_eq!(
        led.soft_lease_of(10).map(|l| l.holder_actor_id),
        Some(alice),
        "one SoftLease for multi-axis POS"
    );
}

#[test]
fn pos_batch_rejects_duplicate_axis_and_mixed_ops() {
    let key = generate_signing_key();
    let mut dup = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 1,
        base_scene_rev: 0,
        op_id: 1,
        ops: vec![
            EditOp {
                op: Some(Op::SetField(pos_field(
                    10,
                    alchemy_protocol::edit_field_id::POS_X,
                    1.0,
                    0.0,
                ))),
            },
            EditOp {
                op: Some(Op::SetField(pos_field(
                    10,
                    alchemy_protocol::edit_field_id::POS_X,
                    2.0,
                    0.0,
                ))),
            },
        ],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut dup);
    assert_eq!(classify_ops(&dup).err(), Some(edit_reject::OPS_COUNT));

    let mut mixed = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 2,
        base_scene_rev: 0,
        op_id: 2,
        ops: vec![
            EditOp {
                op: Some(Op::SetField(pos_field(
                    10,
                    alchemy_protocol::edit_field_id::POS_X,
                    1.0,
                    0.0,
                ))),
            },
            EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id: 10,
                    field_id: alchemy_protocol::edit_field_id::FLAGS,
                    value: alchemy_protocol::encode_flags(1).to_vec(),
                    expected_value_hash: alchemy_protocol::hash_flags(0).to_vec(),
                    component_id: 0,
                })),
            },
        ],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut mixed);
    assert!(matches!(classify_ops(&mixed), Ok(OpKind::Batch(ref v)) if v.len() == 2));

    let mut other_entity = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 3,
        base_scene_rev: 0,
        op_id: 3,
        ops: vec![
            EditOp {
                op: Some(Op::SetField(pos_field(
                    10,
                    alchemy_protocol::edit_field_id::POS_X,
                    1.0,
                    0.0,
                ))),
            },
            EditOp {
                op: Some(Op::SetField(pos_field(
                    11,
                    alchemy_protocol::edit_field_id::POS_Y,
                    2.0,
                    0.0,
                ))),
            },
        ],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut other_entity);
    assert!(matches!(classify_ops(&other_entity), Ok(OpKind::Batch(ref v)) if v.len() == 2));

    // Duplicate (entity, component, field) inside a batch is still rejected fail-closed.
    let mut dup_batch = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 4,
        base_scene_rev: 0,
        op_id: 4,
        ops: vec![
            EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id: 10,
                    field_id: alchemy_protocol::edit_field_id::FLAGS,
                    value: alchemy_protocol::encode_flags(1).to_vec(),
                    expected_value_hash: vec![],
                    component_id: 0,
                })),
            },
            EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id: 10,
                    field_id: alchemy_protocol::edit_field_id::FLAGS,
                    value: alchemy_protocol::encode_flags(0).to_vec(),
                    expected_value_hash: vec![],
                    component_id: 0,
                })),
            },
        ],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut dup_batch);
    assert_eq!(classify_ops(&dup_batch).err(), Some(edit_reject::OPS_COUNT));

    // Disallowed op (Save) inside a batch is rejected fail-closed.
    let mut with_save = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 5,
        base_scene_rev: 0,
        op_id: 5,
        ops: vec![
            EditOp {
                op: Some(Op::Despawn(EditDespawn { entity_id: 10 })),
            },
            EditOp {
                op: Some(Op::Save(alchemy_protocol::EditSave {})),
            },
        ],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut with_save);
    assert_eq!(classify_ops(&with_save).err(), Some(edit_reject::OPS_COUNT));
}

#[test]
fn material_and_light_set_field_apply_and_validate() {
    use alchemy_protocol::{
        edit_field_id, encode_f32, encode_flags, hash_f32, hash_flags, EditSetField,
    };
    let key = generate_signing_key();
    let live = crate::live_edit::new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    }
    let mk_proposal = |op_id: u64, op: EditSetField| {
        let mut p = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: op_id,
            base_scene_rev: 0,
            op_id,
            ops: vec![EditOp {
                op: Some(Op::SetField(op)),
            }],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut p);
        p
    };

    // 1) LWW mode (empty expected_value_hash): apply MATERIAL_METALLIC unset -> 0.85.
    let p_metal = mk_proposal(
        1,
        EditSetField {
            entity_id: 10,
            field_id: edit_field_id::MATERIAL_METALLIC,
            value: encode_f32(0.85).to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        },
    );
    let (rej, ready) = apply_set_field(
        &p_metal,
        match &p_metal.ops[0].op {
            Some(Op::SetField(f)) => f.clone(),
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    assert!(rej.is_none());
    assert!(ready.is_some());
    {
        let led = live.lock().unwrap();
        assert_eq!(
            led.property_of(10, edit_field_id::MATERIAL_METALLIC),
            Some(&alchemy_shared_sim::scene_store::PropValue::F32(0.85))
        );
    }

    // 2) CAS mode on already-set field: wrong 32B hash rejects STALE_PRECONDITION;
    //    matching hash_f32(0.85) updates to 0.25.
    let p_cas_stale = mk_proposal(
        2,
        EditSetField {
            entity_id: 10,
            field_id: edit_field_id::MATERIAL_METALLIC,
            value: encode_f32(0.25).to_vec(),
            expected_value_hash: UNSET_FIELD_HASH.to_vec(),
            component_id: 0,
        },
    );
    let (rej, ready) = apply_set_field(
        &p_cas_stale,
        match &p_cas_stale.ops[0].op {
            Some(Op::SetField(f)) => f.clone(),
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    assert_eq!(rej.unwrap().reject_reason, edit_reject::STALE_PRECONDITION);
    assert!(ready.is_none());

    let p_cas_ok = mk_proposal(
        3,
        EditSetField {
            entity_id: 10,
            field_id: edit_field_id::MATERIAL_METALLIC,
            value: encode_f32(0.25).to_vec(),
            expected_value_hash: hash_f32(0.85).to_vec(),
            component_id: 0,
        },
    );
    let (rej, ready) = apply_set_field(
        &p_cas_ok,
        match &p_cas_ok.ops[0].op {
            Some(Op::SetField(f)) => f.clone(),
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    assert!(rej.is_none());
    assert!(ready.is_some());

    // 3) CAS mode on unset field: UNSET_FIELD_HASH succeeds; implicit default hash fails.
    let p_unset_default_hash = mk_proposal(
        4,
        EditSetField {
            entity_id: 10,
            field_id: edit_field_id::MATERIAL_SHADER,
            value: encode_flags(1).to_vec(),
            expected_value_hash: hash_flags(0).to_vec(),
            component_id: 0,
        },
    );
    let (rej, ready) = apply_set_field(
        &p_unset_default_hash,
        match &p_unset_default_hash.ops[0].op {
            Some(Op::SetField(f)) => f.clone(),
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    assert_eq!(rej.unwrap().reject_reason, edit_reject::STALE_PRECONDITION);
    assert!(ready.is_none());

    let p_unset_sentinel = mk_proposal(
        5,
        EditSetField {
            entity_id: 10,
            field_id: edit_field_id::MATERIAL_SHADER,
            value: encode_flags(1).to_vec(),
            expected_value_hash: UNSET_FIELD_HASH.to_vec(),
            component_id: 0,
        },
    );
    let (rej, ready) = apply_set_field(
        &p_unset_sentinel,
        match &p_unset_sentinel.ops[0].op {
            Some(Op::SetField(f)) => f.clone(),
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    assert!(rej.is_none());
    assert!(ready.is_some());

    // 4) Non-empty, non-32B expected_value_hash rejects fail-closed with PAYLOAD.
    let p_bad_hash_len = mk_proposal(
        6,
        EditSetField {
            entity_id: 10,
            field_id: edit_field_id::MATERIAL_SHADER,
            value: encode_flags(0).to_vec(),
            expected_value_hash: vec![0xAA; 16],
            component_id: 0,
        },
    );
    let (rej, ready) = apply_set_field(
        &p_bad_hash_len,
        match &p_bad_hash_len.ops[0].op {
            Some(Op::SetField(f)) => f.clone(),
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    assert_eq!(rej.unwrap().reject_reason, edit_reject::PAYLOAD);
    assert!(ready.is_none());

    // 5) Reject out-of-range MATERIAL_SHADER (> 1) with PAYLOAD.
    let p_bad_shader = mk_proposal(
        7,
        EditSetField {
            entity_id: 10,
            field_id: edit_field_id::MATERIAL_SHADER,
            value: encode_flags(99).to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        },
    );
    let (rej, ready) = apply_set_field(
        &p_bad_shader,
        match &p_bad_shader.ops[0].op {
            Some(Op::SetField(f)) => f.clone(),
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    assert_eq!(rej.unwrap().reject_reason, edit_reject::PAYLOAD);
    assert!(ready.is_none());

    // 6) Reject non-positive LIGHT_RANGE (<= 0.0) with PAYLOAD.
    let p_bad_range = mk_proposal(
        8,
        EditSetField {
            entity_id: 10,
            field_id: edit_field_id::LIGHT_RANGE,
            value: encode_f32(0.0).to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        },
    );
    let (rej, ready) = apply_set_field(
        &p_bad_range,
        match &p_bad_range.ops[0].op {
            Some(Op::SetField(f)) => f.clone(),
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    assert_eq!(rej.unwrap().reject_reason, edit_reject::PAYLOAD);
    assert!(ready.is_none());

    // 7) Reject out-of-range MATERIAL_ROUGHNESS (< 0.04) with PAYLOAD (no silent clamp).
    let p_bad_rough = mk_proposal(
        9,
        EditSetField {
            entity_id: 10,
            field_id: edit_field_id::MATERIAL_ROUGHNESS,
            value: encode_f32(0.0).to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        },
    );
    let (rej, ready) = apply_set_field(
        &p_bad_rough,
        match &p_bad_rough.ops[0].op {
            Some(Op::SetField(f)) => f.clone(),
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    assert_eq!(rej.unwrap().reject_reason, edit_reject::PAYLOAD);
    assert!(ready.is_none());

    // 8) Rollback of an unset field's first optimistic write restores unset state.
    let p_first_range = mk_proposal(
        10,
        EditSetField {
            entity_id: 10,
            field_id: edit_field_id::LIGHT_RANGE,
            value: encode_f32(15.0).to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        },
    );
    let (rej, ready) = apply_set_field(
        &p_first_range,
        match &p_first_range.ops[0].op {
            Some(Op::SetField(f)) => f.clone(),
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    assert!(rej.is_none());
    let Some(ReadyEdit::Live(ready_live)) = ready else {
        panic!("expected ReadyEdit::Live");
    };
    {
        let mut led = live.lock().unwrap();
        assert_eq!(
            led.property_of(10, edit_field_id::LIGHT_RANGE),
            Some(&alchemy_shared_sim::scene_store::PropValue::F32(15.0))
        );
        assert!(led.rollback_mirrors(&ready_live));
        assert_eq!(led.property_of(10, edit_field_id::LIGHT_RANGE), None);
    }
}

#[test]
fn attach_set_enabled_detach_component_wire_roundtrip() {
    let live = crate::live_edit::new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], String::new()));
    }

    // 1. Attach Light component 5001 to entity 10.
    let attach = EditAttachComponent {
        entity_id: 10,
        component_id: 5001,
        component_kind: u32::from(alchemy_shared_sim::ComponentKind::Light.as_u16()),
    };
    let p_attach = EditProposal {
        session_pub: vec![1; 32],
        control_seq: 1,
        base_scene_rev: 0,
        op_id: 100,
        ops: vec![EditOp {
            op: Some(Op::AttachComponent(attach)),
        }],
        sig: vec![],
        room_id: "r".into(),
    };
    let (c_attach, ready) = apply_attach_component(&p_attach, attach, &live, 7).unwrap();
    assert!(ready.is_none());
    let c_attach = c_attach.expect("commit");
    assert!(c_attach.accepted);
    assert_eq!(c_attach.scene_rev, 1);
    assert_eq!(live.lock().unwrap().component_owner(5001), Some(10));

    // 2. Disable component 5001.
    let disable = EditSetComponentEnabled {
        component_id: 5001,
        enabled: false,
    };
    let p_disable = EditProposal {
        session_pub: vec![1; 32],
        control_seq: 2,
        base_scene_rev: 1,
        op_id: 101,
        ops: vec![EditOp {
            op: Some(Op::SetComponentEnabled(disable)),
        }],
        sig: vec![],
        room_id: "r".into(),
    };
    let (c_dis, _) = apply_set_component_enabled(&p_disable, disable, &live, 7).unwrap();
    let c_dis = c_dis.expect("commit");
    assert!(c_dis.accepted);
    assert_eq!(c_dis.scene_rev, 2);

    // 3. Detach component 5001 -> second detach rejects NOT_FOUND.
    let detach = EditDetachComponent { component_id: 5001 };
    let p_detach = EditProposal {
        session_pub: vec![1; 32],
        control_seq: 3,
        base_scene_rev: 2,
        op_id: 102,
        ops: vec![EditOp {
            op: Some(Op::DetachComponent(detach)),
        }],
        sig: vec![],
        room_id: "r".into(),
    };
    let (c_det, _) = apply_detach_component(&p_detach, detach, &live, 7).unwrap();
    let c_det = c_det.expect("commit");
    assert!(c_det.accepted);
    assert_eq!(c_det.scene_rev, 3);
    assert_eq!(live.lock().unwrap().component_owner(5001), None);

    let (c_det2, _) = apply_detach_component(&p_detach, detach, &live, 7).unwrap();
    let c_det2 = c_det2.expect("commit");
    assert!(!c_det2.accepted);
    assert_eq!(c_det2.reject_reason, edit_reject::NOT_FOUND);
}

#[test]
fn two_same_kind_lights_set_field_independently_with_cas_and_lease() {
    use alchemy_protocol::{edit_field_id, encode_f32, hash_f32};
    use alchemy_shared_sim::{ComponentKind, PropValue};

    let live = new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], String::new()));
        assert!(led
            .apply_attach_component(10, 1001, ComponentKind::Light)
            .is_success());
        assert!(led
            .apply_attach_component(10, 1002, ComponentKind::Light)
            .is_success());
    }

    let mk_set = |op_id: u64, f: EditSetField| EditProposal {
        session_pub: vec![1; 32],
        control_seq: op_id,
        base_scene_rev: 0,
        op_id,
        ops: vec![EditOp {
            op: Some(Op::SetField(f)),
        }],
        sig: vec![],
        room_id: "r".into(),
    };

    // 1) LWW update LIGHT_RANGE on Light A (1001) only; Light B (1002) stays untouched.
    let f_a = EditSetField {
        entity_id: 10,
        field_id: edit_field_id::LIGHT_RANGE,
        value: encode_f32(25.0).to_vec(),
        expected_value_hash: vec![],
        component_id: 1001,
    };
    let p_a = mk_set(1, f_a.clone());
    let (c_a, ready) = apply_set_field(&p_a, f_a, &live, 7).unwrap();
    assert!(ready.is_none());
    let c_a = c_a.expect("commit");
    assert!(c_a.accepted);
    assert_eq!(c_a.scene_rev, 1);
    assert_eq!(c_a.lease_holder_actor_id, 7);
    {
        let led = live.lock().unwrap();
        assert_eq!(
            led.component_property_of(1001, edit_field_id::LIGHT_RANGE),
            Some(&PropValue::F32(25.0))
        );
        assert_eq!(
            led.component_property_of(1002, edit_field_id::LIGHT_RANGE),
            None
        );
    }

    // 2) 32B CAS mode on Light A: stale hash rejects; matching hash updates.
    let f_stale = EditSetField {
        entity_id: 10,
        field_id: edit_field_id::LIGHT_RANGE,
        value: encode_f32(30.0).to_vec(),
        expected_value_hash: UNSET_FIELD_HASH.to_vec(),
        component_id: 1001,
    };
    let p_stale = mk_set(2, f_stale.clone());
    let (c_stale, _) = apply_set_field(&p_stale, f_stale, &live, 7).unwrap();
    assert_eq!(
        c_stale.unwrap().reject_reason,
        edit_reject::STALE_PRECONDITION
    );

    let f_cas_ok = EditSetField {
        entity_id: 10,
        field_id: edit_field_id::LIGHT_RANGE,
        value: encode_f32(30.0).to_vec(),
        expected_value_hash: hash_f32(25.0).to_vec(),
        component_id: 1001,
    };
    let p_cas_ok = mk_set(3, f_cas_ok.clone());
    let (c_cas_ok, _) = apply_set_field(&p_cas_ok, f_cas_ok, &live, 7).unwrap();
    assert!(c_cas_ok.unwrap().accepted);

    // 3) SoftLease conflict from another actor on same owner entity rejects SOFT_LEASE.
    let f_other = EditSetField {
        entity_id: 10,
        field_id: edit_field_id::LIGHT_RANGE,
        value: encode_f32(12.0).to_vec(),
        expected_value_hash: vec![],
        component_id: 1002,
    };
    let p_other = mk_set(4, f_other.clone());
    let (c_other, _) = apply_set_field(&p_other, f_other, &live, 99).unwrap();
    let c_other = c_other.unwrap();
    assert!(!c_other.accepted);
    assert_eq!(c_other.reject_reason, edit_reject::SOFT_LEASE);
    assert_eq!(c_other.lease_holder_actor_id, 7);

    // 4) Mismatched entity_id rejects fail-closed PAYLOAD; POS_X on component rejects OP_UNSUPPORTED.
    let f_bad_owner = EditSetField {
        entity_id: 999,
        field_id: edit_field_id::LIGHT_RANGE,
        value: encode_f32(12.0).to_vec(),
        expected_value_hash: vec![],
        component_id: 1001,
    };
    let p_bad_owner = mk_set(5, f_bad_owner.clone());
    let (c_bad_owner, _) = apply_set_field(&p_bad_owner, f_bad_owner, &live, 7).unwrap();
    assert_eq!(c_bad_owner.unwrap().reject_reason, edit_reject::PAYLOAD);

    let f_pos = EditSetField {
        entity_id: 10,
        field_id: edit_field_id::POS_X,
        value: alchemy_protocol::encode_f64(1.0).to_vec(),
        expected_value_hash: vec![],
        component_id: 1001,
    };
    let p_pos = mk_set(6, f_pos.clone());
    let (c_pos, _) = apply_set_field(&p_pos, f_pos, &live, 7).unwrap();
    assert_eq!(c_pos.unwrap().reject_reason, edit_reject::OP_UNSUPPORTED);

    // 5) entity_id == 0 rejects PAYLOAD; wrong ComponentKind field (Material field on Light) rejects OP_UNSUPPORTED.
    let f_zero_entity = EditSetField {
        entity_id: 0,
        field_id: edit_field_id::LIGHT_RANGE,
        value: encode_f32(12.0).to_vec(),
        expected_value_hash: vec![],
        component_id: 1001,
    };
    let p_zero_entity = mk_set(7, f_zero_entity.clone());
    let (c_zero, _) = apply_set_field(&p_zero_entity, f_zero_entity, &live, 7).unwrap();
    assert_eq!(c_zero.unwrap().reject_reason, edit_reject::PAYLOAD);

    let f_wrong_kind = EditSetField {
        entity_id: 10,
        field_id: edit_field_id::MATERIAL_ROUGHNESS,
        value: encode_f32(0.5).to_vec(),
        expected_value_hash: vec![],
        component_id: 1001,
    };
    let p_wrong_kind = mk_set(8, f_wrong_kind.clone());
    let (c_wrong_kind, _) = apply_set_field(&p_wrong_kind, f_wrong_kind, &live, 7).unwrap();
    assert_eq!(
        c_wrong_kind.unwrap().reject_reason,
        edit_reject::OP_UNSUPPORTED
    );
}

#[test]
fn rbac_and_protection_lock_gate_co_editor_vs_view_only_guest() {
    use alchemy_protocol::{edit_field_id, encode_flags, SCENE_FLAG_LOCKED};

    // Protection lock check on entity 10 (unlocked) vs entity 20 (SCENE_FLAG_LOCKED).
    let live = crate::live_edit::new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], String::new()));
        assert!(led.note_spawn_with_parent(20, 0, SCENE_FLAG_LOCKED, [1.0; 4], String::new()));
    }
    let op_unlocked = OpKind::SetField(EditSetField {
        entity_id: 10,
        field_id: edit_field_id::FLAGS,
        value: encode_flags(1).to_vec(),
        expected_value_hash: vec![],
        component_id: 0,
    });
    assert!(!op_blocked_by_protection_lock(&op_unlocked, &live).unwrap());

    let op_locked = OpKind::SetField(EditSetField {
        entity_id: 20,
        field_id: edit_field_id::FLAGS,
        value: encode_flags(0).to_vec(),
        expected_value_hash: vec![],
        component_id: 0,
    });
    assert!(op_blocked_by_protection_lock(&op_locked, &live).unwrap());

    // Co-Editor cannot set SCENE_FLAG_LOCKED on an unlocked entity or trigger canonical Save.
    let op_try_lock = OpKind::SetField(EditSetField {
        entity_id: 10,
        field_id: edit_field_id::FLAGS,
        value: encode_flags(SCENE_FLAG_LOCKED).to_vec(),
        expected_value_hash: vec![],
        component_id: 0,
    });
    assert!(op_blocked_by_protection_lock(&op_try_lock, &live).unwrap());
    assert!(op_blocked_by_protection_lock(&OpKind::Save, &live).unwrap());

    // S11: Duplicate of a locked entity or an unlocked child under a locked parent is blocked for Co-Editor.
    let dup_locked = OpKind::Duplicate(EditDuplicate {
        source_entity_id: 20,
        offset_x: 0.5,
        offset_y: 0.0,
        offset_z: 0.0,
        new_root_entity_id: 0,
        entity_remap: vec![],
        component_remap: vec![],
    });
    assert!(op_blocked_by_protection_lock(&dup_locked, &live).unwrap());

    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(21, 20, 0, [1.0; 4], String::new()));
    }
    let dup_child_under_locked_parent = OpKind::Duplicate(EditDuplicate {
        source_entity_id: 21,
        offset_x: 0.5,
        offset_y: 0.0,
        offset_z: 0.0,
        new_root_entity_id: 0,
        entity_remap: vec![],
        component_remap: vec![],
    });
    assert!(op_blocked_by_protection_lock(&dup_child_under_locked_parent, &live).unwrap());
}

#[test]
fn duplicate_subtree_allocates_remap_and_rolls_back_cleanly() {
    use alchemy_protocol::edit_field_id;

    let live = crate::live_edit::new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], String::new()));
        assert!(led.note_spawn_with_parent(11, 10, 0, [1.0; 4], String::new()));
        assert!(led
            .apply_attach_component(10, 100, alchemy_shared_sim::ComponentKind::Light)
            .is_success());
        assert!(led
            .apply_set_component_field(100, edit_field_id::LIGHT_RANGE, PropValue::F32(14.0),)
            .is_success());
        assert!(led
            .apply_set_field(10, 9001, PropValue::EntityRef(11))
            .is_success());
        assert!(led
            .apply_set_field(11, 9002, PropValue::ComponentRef(100))
            .is_success());
    }

    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: None,
        locomotion: None,
        entry_meta: Default::default(),
    }));

    let dup_op = EditDuplicate {
        source_entity_id: 10,
        offset_x: 0.6,
        offset_y: 0.0,
        offset_z: 0.0,
        new_root_entity_id: 0,
        entity_remap: vec![],
        component_remap: vec![],
    };
    let proposal = EditProposal {
        room_id: "r1".to_string(),
        op_id: 42,
        base_scene_rev: 0,
        session_pub: vec![1u8; 32],
        control_seq: 1,
        ops: vec![EditOp {
            op: Some(Op::Duplicate(dup_op.clone())),
        }],
        sig: vec![],
    };

    let (commit_opt, ready_opt) =
        apply_duplicate(&proposal, dup_op, &shared_scene, &live, 7).expect("apply_duplicate");
    assert!(commit_opt.is_none(), "duplicate waits for tick barrier");
    let Some(ReadyEdit::Live(ready)) = ready_opt else {
        panic!("expected ReadyEdit::Live");
    };
    let ReadyLiveEdit::Duplicate {
        proposal: commit_prop,
        plan,
        ..
    } = &ready
    else {
        panic!("expected ReadyLiveEdit::Duplicate");
    };
    assert_eq!(plan.remap.entity_map.len(), 2);
    assert_eq!(plan.remap.component_map.len(), 1);
    let new_root = plan.remap.root_entity_id;
    let new_child = plan.remap.entity_map[1].1;
    let new_comp = plan.remap.component_map[0].1;
    assert_ne!(new_root, 10);
    assert_ne!(new_child, 11);
    assert_ne!(new_comp, 100);

    // Commit proposal carries host-assigned remap tables.
    match commit_prop.ops[0].op.as_ref() {
        Some(Op::Duplicate(d)) => {
            assert_eq!(d.new_root_entity_id, new_root);
            assert_eq!(d.entity_remap.len(), 2);
            assert_eq!(d.component_remap.len(), 1);
        }
        other => panic!("unexpected commit op: {other:?}"),
    }

    // Remapped internal refs in ledger point to new IDs; source untouched.
    {
        let mut led = live.lock().unwrap();
        assert_eq!(led.parent_of(new_child), new_root);
        assert_eq!(
            led.property_of(new_root, 9001),
            Some(&PropValue::EntityRef(new_child))
        );
        assert_eq!(
            led.property_of(new_child, 9002),
            Some(&PropValue::ComponentRef(new_comp))
        );
        assert_eq!(led.property_of(10, 9001), Some(&PropValue::EntityRef(11)));
        // Save patches must exclude session-local duplicate entities & their components.
        let scene_for_save = RoomScene {
            revision: 1,
            entries: vec![
                alchemy_protocol::SceneEntry {
                    entity_id: 10,
                    half_extent: 0.25,
                    flags: alchemy_protocol::SCENE_FLAG_GRABBABLE,
                    ..Default::default()
                },
                alchemy_protocol::SceneEntry {
                    entity_id: 11,
                    parent_entity_id: 10,
                    half_extent: 0.15,
                    ..Default::default()
                },
            ],
            components: vec![],
            owner_sub: None,
            locomotion: None,
            entry_meta: Default::default(),
        };
        let mut live_poses = std::collections::HashMap::new();
        live_poses.insert(
            new_root,
            alchemy_protocol::Entity {
                id: new_root,
                x: 4.5,
                y: 1.25,
                z: -2.0,
                qx: 0.0,
                qy: 0.0,
                qz: 0.0,
                qw: 1.0,
                sx: 1.5,
                sy: 1.5,
                sz: 1.5,
                ..Default::default()
            },
        );
        let patches = save_patches_from_ledger(&led, &scene_for_save, &live_poses);
        // S12: session duplicates fold into Save `duplicates` in parent-before-child order,
        // along with their live poses, half_extents, provenance source_entity_id, and components.
        assert_eq!(patches.duplicates.len(), 2);
        assert_eq!(patches.duplicates[0].entry.entity_id, new_root);
        assert_eq!(patches.duplicates[0].source_entity_id, 10);
        assert_eq!(patches.duplicates[0].entry.parent_entity_id, 0);
        assert!((patches.duplicates[0].entry.x - 4.5).abs() < 1e-6);
        assert!((patches.duplicates[0].entry.sx - 1.5).abs() < 1e-6);
        assert!((patches.duplicates[0].entry.half_extent - 0.25).abs() < 1e-6);
        assert_eq!(patches.duplicates[1].entry.entity_id, new_child);
        assert_eq!(patches.duplicates[1].source_entity_id, 11);
        assert_eq!(patches.duplicates[1].entry.parent_entity_id, new_root);
        assert!((patches.duplicates[1].entry.half_extent - 0.15).abs() < 1e-6);
        assert!(patches
            .parents
            .iter()
            .all(|p| p.entity_id != new_root && p.entity_id != new_child));
        assert!(patches
            .fields
            .iter()
            .all(|f| f.entity_id != new_root && f.entity_id != new_child));
        let comps = patches
            .components
            .as_ref()
            .expect("duplicated components persisted");
        assert!(comps
            .iter()
            .any(|c| c.component_id == new_comp && c.owner_entity_id == new_root));
        // Rollback removes duplicated entities, detaches components, and clears SoftLease.
        assert!(led.rollback_mirrors(&ready));
        assert!(!led.contains_entity(new_root));
        assert!(!led.contains_entity(new_child));
        assert!(led.soft_lease_of(new_root).is_none());
        assert!(led.contains_entity(10));
        assert!(led.contains_entity(11));
    }

    // Subtree descendant SoftLease held by another actor rejects Duplicate with SOFT_LEASE.
    {
        let mut led = live.lock().unwrap();
        assert!(led.try_acquire_soft_lease(11, 99).is_ok());
    }
    let dup_leased_child = EditDuplicate {
        source_entity_id: 10,
        offset_x: 0.6,
        offset_y: 0.0,
        offset_z: 0.0,
        new_root_entity_id: 0,
        entity_remap: vec![],
        component_remap: vec![],
    };
    let (lease_rej, lease_ready_none) =
        apply_duplicate(&proposal, dup_leased_child, &shared_scene, &live, 7)
            .expect("leased child");
    assert!(lease_ready_none.is_none());
    let lease_rej = lease_rej.unwrap();
    assert_eq!(lease_rej.reject_reason, edit_reject::SOFT_LEASE);
    assert_eq!(lease_rej.lease_holder_actor_id, 99);

    // Reject client-supplied remap fields (fail-closed PAYLOAD).
    let forged = EditDuplicate {
        source_entity_id: 10,
        offset_x: 0.6,
        offset_y: 0.0,
        offset_z: 0.0,
        new_root_entity_id: 999,
        entity_remap: vec![],
        component_remap: vec![],
    };
    let (rej, ready_none) =
        apply_duplicate(&proposal, forged, &shared_scene, &live, 7).expect("forged");
    assert!(ready_none.is_none());
    assert_eq!(rej.unwrap().reject_reason, edit_reject::PAYLOAD);
}

#[test]
fn create_node_and_restore_from_trash_roundtrip_conflict_and_gc() {
    let key = generate_signing_key();
    let live = crate::live_edit::new_shared_live_edit();
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: None,
        locomotion: None,
        entry_meta: Default::default(),
    }));
    let mk_prop = |seq: u64, op: Op| {
        let mut p = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: seq,
            base_scene_rev: 0,
            op_id: seq,
            ops: vec![EditOp { op: Some(op) }],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut p);
        p
    };

    // 1) Create Empty root node.
    let create_empty = EditCreateNode {
        parent_entity_id: 0,
        name: "GroupA".into(),
        flags: 0,
        x: 1.0,
        y: 2.0,
        z: 3.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        half_extent: 0.0,
        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
        new_entity_id: 0,
    };
    let prop1 = mk_prop(1, Op::CreateNode(create_empty.clone()));
    let (imm1, ready1) =
        apply_create_node(&prop1, create_empty, &shared_scene, &live, 7).expect("create empty");
    assert!(imm1.is_none());
    let root_id = match ready1 {
        Some(ReadyEdit::Live(ReadyLiveEdit::CreateNode { entity_id, .. })) => entity_id,
        _ => panic!("expected ReadyLiveEdit::CreateNode"),
    };
    assert!(live.lock().unwrap().contains_entity(root_id));

    // 2) Create Box child under GroupA.
    let create_box = EditCreateNode {
        parent_entity_id: root_id,
        name: "BoxChild".into(),
        flags: alchemy_protocol::SCENE_FLAG_GRABBABLE,
        x: 0.0,
        y: 1.0,
        z: 0.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        half_extent: 0.25,
        primitive_kind: alchemy_protocol::primitive_kind::BOX,
        new_entity_id: 0,
    };
    let prop2 = mk_prop(2, Op::CreateNode(create_box.clone()));
    let (_, ready2) =
        apply_create_node(&prop2, create_box, &shared_scene, &live, 7).expect("create box");
    let child_id = match ready2 {
        Some(ReadyEdit::Live(ReadyLiveEdit::CreateNode { entity_id, .. })) => entity_id,
        _ => panic!("expected ReadyLiveEdit::CreateNode"),
    };
    assert_eq!(live.lock().unwrap().parent_of(child_id), root_id);

    // 3) Despawn child -> Trash, then RestoreFromTrash back to root_id.
    {
        let mut led = live.lock().unwrap();
        assert!(matches!(
            led.note_live_despawn(child_id),
            crate::live_edit::NoteLiveDespawn::Trashed { .. }
        ));
        assert!(!led.contains_entity(child_id));
        assert!(led.is_trashed(child_id));
    }
    let restore_op = EditRestoreFromTrash {
        entity_id: child_id,
        restore_parent_entity_id: root_id,
    };
    let prop3 = mk_prop(3, Op::RestoreFromTrash(restore_op));
    let (imm3, ready3) = apply_restore_from_trash(&prop3, restore_op, &live, 7).expect("restore");
    assert!(imm3.is_none());
    assert!(matches!(
        ready3,
        Some(ReadyEdit::Live(ReadyLiveEdit::RestoreFromTrash {
            entity_id,
            restore_parent,
            ..
        })) if entity_id == child_id && restore_parent == root_id
    ));
    assert!(live.lock().unwrap().contains_entity(child_id));
    assert_eq!(live.lock().unwrap().parent_of(child_id), root_id);

    // 4) Restoring again when already live: peer actor hits SOFT_LEASE, same actor hits NOT_FOUND.
    let prop4 = mk_prop(4, Op::RestoreFromTrash(restore_op));
    let (imm4, ready4) =
        apply_restore_from_trash(&prop4, restore_op, &live, 8).expect("peer conflict restore");
    assert!(ready4.is_none());
    assert_eq!(imm4.unwrap().reject_reason, edit_reject::SOFT_LEASE);

    let (imm4b, ready4b) =
        apply_restore_from_trash(&prop4, restore_op, &live, 7).expect("dup restore");
    assert!(ready4b.is_none());
    assert_eq!(
        imm4b.unwrap().reject_reason,
        edit_reject::STALE_PRECONDITION
    );

    // 5) Despawn again and expire Trash TTL -> RestoreFromTrash rejected after GC.
    {
        let mut led = live.lock().unwrap();
        assert!(matches!(
            led.note_live_despawn(child_id),
            crate::live_edit::NoteLiveDespawn::Trashed { .. }
        ));
        let mut evicted = Vec::new();
        for _ in 0..=(alchemy_shared_sim::TRASH_TTL_TICKS + 2) {
            evicted.extend(led.advance_lease_tick());
        }
        assert!(evicted.contains(&child_id));
    }
    let prop5 = mk_prop(5, Op::RestoreFromTrash(restore_op));
    let (imm5, ready5) =
        apply_restore_from_trash(&prop5, restore_op, &live, 7).expect("post-gc restore");
    assert!(ready5.is_none());
    assert_eq!(imm5.unwrap().reject_reason, edit_reject::NOT_FOUND);
}

#[test]
fn spawn_prefab_clears_external_refs_and_requires_ticket_for_mesh() {
    let key = generate_signing_key();
    let live = crate::live_edit::new_shared_live_edit();
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: None,
        locomotion: None,
        entry_meta: Default::default(),
    }));
    let pop_key = generate_signing_key();
    let http_auth = SharedHostHttpAuth::new("host".into(), pop_key.clone(), "sub".into());

    let mut src = alchemy_shared_sim::SceneStore::new();
    let ts = alchemy_shared_sim::OpTimestamp::new(1, 1);
    assert!(src
        .apply(alchemy_shared_sim::CrdtOp::SpawnNode {
            node: 10,
            parent: None,
            ts,
        })
        .is_success());
    assert!(src
        .apply(alchemy_shared_sim::CrdtOp::SpawnNode {
            node: 11,
            parent: Some(10),
            ts,
        })
        .is_success());
    assert!(src
        .apply(alchemy_shared_sim::CrdtOp::SetProperty {
            node: 10,
            prop_key: alchemy_protocol::edit_field_id::NODE_NAME,
            value: alchemy_shared_sim::PropValue::Bytes(b"Rig".to_vec()),
            ts,
        })
        .is_success());
    assert!(src
        .apply(alchemy_shared_sim::CrdtOp::SetProperty {
            node: 11,
            prop_key: alchemy_protocol::edit_field_id::PRIMITIVE_KIND,
            value: alchemy_shared_sim::PropValue::U32(alchemy_protocol::primitive_kind::BOX),
            ts,
        })
        .is_success());
    assert!(src
        .apply(alchemy_shared_sim::CrdtOp::SetProperty {
            node: 11,
            prop_key: 9001,
            value: alchemy_shared_sim::PropValue::EntityRef(999),
            ts,
        })
        .is_success());
    assert!(src
        .apply(alchemy_shared_sim::CrdtOp::AttachComponent {
            owner: 10,
            component_id: 50,
            kind: alchemy_shared_sim::ComponentKind::Light,
            ts,
        })
        .is_success());
    let poses = std::collections::HashMap::from([
        (10u32, alchemy_shared_sim::PrefabNodeTrs::default()),
        (
            11u32,
            alchemy_shared_sim::PrefabNodeTrs {
                translation: [0.0, 1.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
            },
        ),
    ]);
    let doc = alchemy_shared_sim::export_subtree_prefab_document(&src, 10, |eid| {
        poses.get(&eid).copied()
    })
    .expect("export doc");
    let spawn_proto = doc.to_edit_spawn_prefab(0, [2.0, 0.0, 0.0], String::new());
    let mut prop = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 1,
        base_scene_rev: 0,
        op_id: 1,
        ops: vec![EditOp {
            op: Some(Op::SpawnPrefab(spawn_proto.clone())),
        }],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut prop);

    let (imm, ready) = apply_spawn_prefab(
        &prop,
        spawn_proto,
        "local",
        "http://127.0.0.1:9",
        "tok",
        &pop_key,
        &http_auth,
        &shared_scene,
        &live,
        7,
    )
    .expect("spawn non-mesh prefab");
    assert!(imm.is_none());
    let plan = match ready {
        Some(ReadyEdit::Live(ReadyLiveEdit::SpawnPrefab { plan, .. })) => plan,
        _ => panic!("expected ReadyLiveEdit::SpawnPrefab"),
    };
    assert_eq!(plan.remap.entity_map.len(), 2);
    let new_child = plan
        .remap
        .entity_map
        .iter()
        .find(|&&(o, _)| o == 11)
        .map(|&(_, n)| n)
        .expect("mapped child");
    {
        let led = live.lock().unwrap();
        assert!(led.contains_entity(plan.remap.root_entity_id));
        assert_eq!(led.parent_of(new_child), plan.remap.root_entity_id);
        assert_eq!(
            led.property_of(new_child, 9001),
            Some(&alchemy_shared_sim::PropValue::EntityRef(0))
        );
    }

    // Mesh prefab without spawn_ticket must fail-closed with PAYLOAD.
    let mut mesh_proto = doc.to_edit_spawn_prefab(0, [0.0, 0.0, 0.0], String::new());
    mesh_proto.nodes[1].blake3 = "a".repeat(64);
    let (mesh_rej, mesh_ready) = apply_spawn_prefab(
        &prop,
        mesh_proto,
        "local",
        "http://127.0.0.1:9",
        "tok",
        &pop_key,
        &http_auth,
        &shared_scene,
        &live,
        7,
    )
    .expect("mesh prefab missing ticket");
    assert!(mesh_ready.is_none());
    assert_eq!(mesh_rej.unwrap().reject_reason, edit_reject::PAYLOAD);

    // Out-of-range HALF_EXTENT and control-char NODE_NAME must fail-closed at decode/validation.
    let mut bad_he = doc.to_edit_spawn_prefab(0, [0.0, 0.0, 0.0], String::new());
    bad_he.nodes[1]
        .props
        .push(alchemy_shared_sim::prop_value_to_spawn_proto(
            alchemy_protocol::edit_field_id::HALF_EXTENT,
            &PropValue::F32(50.0),
        ));
    assert!(alchemy_shared_sim::subtree_prefab_from_edit_spawn_prefab(&bad_he).is_none());

    let mut bad_name = doc.to_edit_spawn_prefab(0, [0.0, 0.0, 0.0], String::new());
    bad_name.nodes[0]
        .props
        .push(alchemy_shared_sim::prop_value_to_spawn_proto(
            alchemy_protocol::edit_field_id::NODE_NAME,
            &PropValue::Bytes(b"bad\x00name".to_vec()),
        ));
    assert!(alchemy_shared_sim::subtree_prefab_from_edit_spawn_prefab(&bad_name).is_none());

    // s-1104: Session-created nodes emit `created_nodes` patches with their components
    // (no bogus `parents`/`fields` diffs, and every component owner is in `created_nodes`).
    let save_scene = RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: None,
        locomotion: None,
        entry_meta: Default::default(),
    };
    let patches = {
        let led = live.lock().unwrap();
        save_patches_from_ledger(&led, &save_scene, &std::collections::HashMap::new())
    };
    assert!(patches.parents.is_empty());
    assert!(patches.fields.is_empty());
    assert!(!patches.created_nodes.is_empty());
    let created_ids: std::collections::HashSet<u32> = patches
        .created_nodes
        .iter()
        .map(|c| c.entry.entity_id)
        .collect();
    if let Some(ref comps) = patches.components {
        assert!(comps
            .iter()
            .all(|c| created_ids.contains(&c.owner_entity_id)));
    }
}

#[test]
fn batch_transaction_atomic_apply_and_rollback_on_failure() {
    let key = generate_signing_key();
    let live = crate::live_edit::new_shared_live_edit();
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: None,
        locomotion: None,
        entry_meta: Default::default(),
    }));
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], String::new()));
        assert!(led.note_spawn_with_parent(11, 0, 0, [1.0; 4], String::new()));
    }

    let comp_id = 777;
    let ops_ok = vec![
        BatchSubOp::AttachComponent(alchemy_protocol::EditAttachComponent {
            entity_id: 10,
            component_id: comp_id,
            component_kind: alchemy_shared_sim::ComponentKind::Light.as_u16() as u32,
        }),
        BatchSubOp::SetComponentEnabled(alchemy_protocol::EditSetComponentEnabled {
            component_id: comp_id,
            enabled: false,
        }),
        BatchSubOp::SetField(EditSetField {
            entity_id: 10,
            field_id: alchemy_protocol::edit_field_id::LIGHT_RANGE,
            value: alchemy_protocol::encode_f32(12.5).to_vec(),
            expected_value_hash: vec![],
            component_id: comp_id,
        }),
    ];
    let prop1 = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 1,
        base_scene_rev: 0,
        op_id: 1,
        ops: vec![],
        sig: vec![],
        room_id: "local".into(),
    };
    let (imm1, ready1) = apply_batch(&prop1, ops_ok, &shared_scene, &live, 7, "", false)
        .expect("atomic sparse batch");
    assert!(ready1.is_none());
    let c1 = imm1.expect("immediate commit");
    assert!(c1.accepted);
    assert_eq!(c1.scene_rev, 1);
    {
        let led = live.lock().unwrap();
        assert_eq!(led.tip, 1);
        assert_eq!(led.component_owner(comp_id), Some(10));
        assert_eq!(
            led.component_property_of(comp_id, alchemy_protocol::edit_field_id::LIGHT_RANGE),
            Some(&alchemy_shared_sim::PropValue::F32(12.5))
        );
    }

    let ops_fail = vec![
        BatchSubOp::SetField(EditSetField {
            entity_id: 10,
            field_id: alchemy_protocol::edit_field_id::NODE_NAME,
            value: alchemy_protocol::encode_node_name("ShouldRollback").unwrap(),
            expected_value_hash: vec![],
            component_id: 0,
        }),
        BatchSubOp::Despawn(99999),
    ];
    let (imm2, ready2) =
        apply_batch(&prop1, ops_fail, &shared_scene, &live, 7, "", false).expect("failing batch");
    assert!(ready2.is_none());
    let c2 = imm2.expect("reject commit");
    assert!(!c2.accepted);
    assert_eq!(c2.reject_reason, edit_reject::NOT_FOUND);
    {
        let led = live.lock().unwrap();
        assert_eq!(led.tip, 1);
        assert!(led
            .property_of(10, alchemy_protocol::edit_field_id::NODE_NAME)
            .is_none());
    }
}

#[test]
fn s14_grab_soft_lease_rejects_peer_edits_on_self_and_descendants_and_releases_on_drop() {
    let key_b = generate_signing_key();
    let live = crate::live_edit::new_shared_live_edit();
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: None,
        locomotion: None,
        entry_meta: Default::default(),
    }));
    let actor_a: u64 = 101;
    let actor_b: u64 = 202;
    let parent_id: u32 = 20;
    let child_id: u32 = 21;
    let grandchild_id: u32 = 22;
    let other_root: u32 = 23;
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(parent_id, 0, 0, [1.0; 4], "Parent".into()));
        assert!(led.note_spawn_with_parent(child_id, parent_id, 0, [1.0; 4], "Child".into()));
        assert!(led.note_spawn_with_parent(grandchild_id, child_id, 0, [1.0; 4], "Grand".into()));
        assert!(led.note_spawn_with_parent(other_root, 0, 0, [1.0; 4], "Other".into()));
        // Peer A starts grabbing `parent_id` → acquires Grab SoftLease on parent_id.
        assert!(led.grab_lease_allows(parent_id, actor_a));
        assert!(led.refresh_grab_lease(parent_id, actor_a).is_ok());
        // Parent/child simultaneous grab arbitration:
        // Peer B cannot grab parent, child, or grandchild while A holds parent.
        assert!(!led.grab_lease_allows(parent_id, actor_b));
        assert!(!led.grab_lease_allows(child_id, actor_b));
        assert!(!led.grab_lease_allows(grandchild_id, actor_b));
        // Unrelated root remains grabbable by Peer B.
        assert!(led.grab_lease_allows(other_root, actor_b));
    }

    let prop_b = EditProposal {
        session_pub: public_key_bytes(&key_b),
        control_seq: 1,
        base_scene_rev: 0,
        op_id: 1,
        ops: vec![],
        sig: vec![],
        room_id: "local".into(),
    };

    // 1) Peer B SetField on grabbed parent AND descendant grandchild -> SOFT_LEASE (holder = actor_a).
    for target in [parent_id, child_id, grandchild_id] {
        let sf = EditSetField {
            entity_id: target,
            field_id: alchemy_protocol::edit_field_id::NODE_NAME,
            value: alchemy_protocol::encode_node_name("Hijack").unwrap(),
            expected_value_hash: vec![],
            component_id: 0,
        };
        let (imm, ready) = apply_set_field(&prop_b, sf, &live, actor_b).unwrap();
        assert!(ready.is_none());
        let c = imm.expect("reject commit");
        assert!(!c.accepted);
        assert_eq!(c.reject_reason, edit_reject::SOFT_LEASE);
        assert_eq!(c.lease_holder_actor_id, actor_a);
    }

    // 2) Peer B Reparent child away or reparent other_root under grabbed parent -> SOFT_LEASE.
    let (imm_rep1, _) = apply_reparent(
        &prop_b,
        alchemy_protocol::EditReparent {
            child_entity_id: child_id,
            new_parent_entity_id: 0,
            expected_parent_entity_id: parent_id,
        },
        &live,
        actor_b,
    )
    .unwrap();
    let c_rep1 = imm_rep1.expect("reparent reject");
    assert!(!c_rep1.accepted);
    assert_eq!(c_rep1.reject_reason, edit_reject::SOFT_LEASE);
    assert_eq!(c_rep1.lease_holder_actor_id, actor_a);

    let (imm_rep2, _) = apply_reparent(
        &prop_b,
        alchemy_protocol::EditReparent {
            child_entity_id: other_root,
            new_parent_entity_id: child_id,
            expected_parent_entity_id: 0,
        },
        &live,
        actor_b,
    )
    .unwrap();
    let c_rep2 = imm_rep2.expect("reparent under grabbed subtree reject");
    assert!(!c_rep2.accepted);
    assert_eq!(c_rep2.reject_reason, edit_reject::SOFT_LEASE);
    assert_eq!(c_rep2.lease_holder_actor_id, actor_a);

    // 3) Peer B Despawn on grabbed parent or descendant -> SOFT_LEASE.
    let (imm_desp, _) = apply_despawn(
        &prop_b,
        child_id,
        "local",
        "http://127.0.0.1:4000",
        "",
        &key_b,
        &shared_scene,
        &live,
        actor_b,
    )
    .unwrap();
    let c_desp = imm_desp.expect("despawn reject");
    assert!(!c_desp.accepted);
    assert_eq!(c_desp.reject_reason, edit_reject::SOFT_LEASE);
    assert_eq!(c_desp.lease_holder_actor_id, actor_a);

    // 4) Peer B Batch containing a descendant SetField or Despawn -> SOFT_LEASE.
    let (imm_batch, _) = apply_batch(
        &prop_b,
        vec![BatchSubOp::Despawn(parent_id)],
        &shared_scene,
        &live,
        actor_b,
        "",
        false,
    )
    .unwrap();
    let c_batch = imm_batch.expect("batch reject");
    assert!(!c_batch.accepted);
    assert_eq!(c_batch.reject_reason, edit_reject::SOFT_LEASE);
    assert_eq!(c_batch.lease_holder_actor_id, actor_a);

    // 5) Peer A releases Grab -> SoftLease cleared immediately; Peer B can edit & grab.
    {
        let mut led = live.lock().unwrap();
        led.release_grab_lease(parent_id, actor_a);
        assert!(led.grab_lease_allows(parent_id, actor_b));
        assert!(led.grab_lease_allows(child_id, actor_b));
    }
    let sf_ok = EditSetField {
        entity_id: grandchild_id,
        field_id: alchemy_protocol::edit_field_id::NODE_NAME,
        value: alchemy_protocol::encode_node_name("EditedByB").unwrap(),
        expected_value_hash: vec![],
        component_id: 0,
    };
    let (imm_ok, ready_ok) = apply_set_field(&prop_b, sf_ok, &live, actor_b).unwrap();
    assert!(imm_ok.is_none());
    assert!(ready_ok.is_some());

    // 6) Reverse parent/child arbitration: while Peer B holds an Inspector SoftLease on
    //    grandchild_id, Peer A cannot Grab parent_id (subtree contains B's active lease)
    //    and Peer A cannot Despawn parent_id.
    {
        let led = live.lock().unwrap();
        assert!(!led.grab_lease_allows(parent_id, actor_a));
        assert!(!led.grab_lease_allows(grandchild_id, actor_a));
    }
    let (imm_desp_a, _) = apply_despawn(
        &prop_b,
        parent_id,
        "local",
        "http://127.0.0.1:4000",
        "",
        &key_b,
        &shared_scene,
        &live,
        actor_a,
    )
    .unwrap();
    let c_desp_a = imm_desp_a.expect("despawn parent with leased child reject");
    assert!(!c_desp_a.accepted);
    assert_eq!(c_desp_a.reject_reason, edit_reject::SOFT_LEASE);
    assert_eq!(c_desp_a.lease_holder_actor_id, actor_b);

    // 7) Batch with Reparent followed by SOFT_LEASE conflict on child preserves the
    //    pre-rollback lease_holder_actor_id (no stale 0 after rollback).
    let (imm_batch_reparent, _) = apply_batch(
        &prop_b,
        vec![
            BatchSubOp::Reparent(alchemy_protocol::EditReparent {
                child_entity_id: grandchild_id,
                expected_parent_entity_id: child_id,
                new_parent_entity_id: parent_id,
            }),
            BatchSubOp::Despawn(parent_id),
        ],
        &shared_scene,
        &live,
        actor_a,
        "",
        false,
    )
    .unwrap();
    let c_rep = imm_batch_reparent.expect("batch reparent + lease conflict reject");
    assert!(!c_rep.accepted);
    assert_eq!(c_rep.reject_reason, edit_reject::SOFT_LEASE);
    assert_eq!(c_rep.lease_holder_actor_id, actor_b);
    // Hierarchy rolled back cleanly.
    assert_eq!(live.lock().unwrap().parent_of(grandchild_id), child_id);

    // 8) While Peer B holds a SoftLease on grandchild_id, Peer A cannot Transform-edit
    //    parent_id via single SetField OR Batch (moving parent would drag Peer B's subtree).
    let sf_parent_pos = EditSetField {
        entity_id: parent_id,
        field_id: alchemy_protocol::edit_field_id::POS_X,
        value: alchemy_protocol::encode_f64(5.0).to_vec(),
        expected_value_hash: vec![],
        component_id: 0,
    };
    let (imm_sf_a, _) = apply_set_field(&prop_b, sf_parent_pos.clone(), &live, actor_a).unwrap();
    let c_sf_a = imm_sf_a.expect("parent transform SetField blocked by child lease");
    assert!(!c_sf_a.accepted);
    assert_eq!(c_sf_a.reject_reason, edit_reject::SOFT_LEASE);
    assert_eq!(c_sf_a.lease_holder_actor_id, actor_b);

    let (imm_batch_pos, _) = apply_batch(
        &prop_b,
        vec![BatchSubOp::SetField(sf_parent_pos)],
        &shared_scene,
        &live,
        actor_a,
        "",
        false,
    )
    .unwrap();
    let c_bp = imm_batch_pos.expect("parent batch transform blocked by child lease");
    assert!(!c_bp.accepted);
    assert_eq!(c_bp.reject_reason, edit_reject::SOFT_LEASE);
    assert_eq!(c_bp.lease_holder_actor_id, actor_b);
}

#[test]
fn two_peers_100_attach_component_proposals_zero_collisions_and_reuse_rejected_s19() {
    let live = crate::live_edit::new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0; 4], "node_a".into()));
        assert!(led.note_spawn_with_parent(2, 0, 0, [1.0; 4], "node_b".into()));
    }
    let actor_a = 1001u64;
    let actor_b = 2002u64;
    let make_prop = |op_id: u64| EditProposal {
        session_pub: vec![],
        control_seq: op_id,
        base_scene_rev: 0,
        op_id,
        ops: vec![],
        sig: vec![],
        room_id: "local".into(),
    };

    let mut peer_a_ids = Vec::with_capacity(100);
    for seq in 1..=100u32 {
        let cid_a = alchemy_shared_sim::make_peer_component_id(actor_a, seq);
        let cid_b = alchemy_shared_sim::make_peer_component_id(actor_b, seq);
        assert_ne!(cid_a, cid_b);
        peer_a_ids.push(cid_a);

        let prop_a = make_prop(seq as u64);
        let attach_a = EditAttachComponent {
            entity_id: 1,
            component_id: cid_a,
            component_kind: alchemy_shared_sim::ComponentKind::Light.as_u16() as u32,
        };
        let (commit_a, _) = apply_attach_component(&prop_a, attach_a, &live, actor_a).unwrap();
        assert!(commit_a.expect("commit a").accepted, "peer A seq={seq}");

        let prop_b = make_prop(1000 + seq as u64);
        let attach_b = EditAttachComponent {
            entity_id: 2,
            component_id: cid_b,
            component_kind: alchemy_shared_sim::ComponentKind::Light.as_u16() as u32,
        };
        let (commit_b, _) = apply_attach_component(&prop_b, attach_b, &live, actor_b).unwrap();
        assert!(commit_b.expect("commit b").accepted, "peer B seq={seq}");
    }

    // Reuse of an existing ComponentId must be fail-closed rejected.
    let reused_id = peer_a_ids[0];
    let (commit_dup, _) = apply_attach_component(
        &make_prop(9001),
        EditAttachComponent {
            entity_id: 1,
            component_id: reused_id,
            component_kind: alchemy_shared_sim::ComponentKind::Light.as_u16() as u32,
        },
        &live,
        actor_a,
    )
    .unwrap();
    assert!(!commit_dup.expect("dup rejected").accepted);

    // Detach then attempt to reuse the detached ComponentId: must be fail-closed rejected.
    let (commit_detach, _) = apply_detach_component(
        &make_prop(9002),
        alchemy_protocol::EditDetachComponent {
            component_id: reused_id,
        },
        &live,
        actor_a,
    )
    .unwrap();
    assert!(commit_detach.expect("detach accepted").accepted);

    let (commit_reuse, _) = apply_attach_component(
        &make_prop(9003),
        EditAttachComponent {
            entity_id: 1,
            component_id: reused_id,
            component_kind: alchemy_shared_sim::ComponentKind::Light.as_u16() as u32,
        },
        &live,
        actor_a,
    )
    .unwrap();
    assert!(!commit_reuse.expect("detached reuse rejected").accepted);
}

#[test]
fn subtree_partial_acl_allows_own_zone_and_blocks_foreign_zone_s22() {
    let live = crate::live_edit::new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        // Zone A (root 10, child 11) owned by "co_editor_a"
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "ZoneA".into()));
        assert!(led.note_spawn_with_parent(11, 10, 0, [1.0; 4], "ZoneA_Child".into()));
        assert!(led
            .store_mut()
            .apply_sparse(alchemy_shared_sim::CrdtOp::SetProperty {
                ts: alchemy_shared_sim::OpTimestamp::new(1, 1),
                node: 10,
                prop_key: alchemy_protocol::edit_field_id::EDIT_SCOPE_OWNER_SUB,
                value: alchemy_shared_sim::PropValue::Bytes(b"co_editor_a".to_vec()),
            })
            .is_success());

        // Zone B (root 20, child 21) owned by "co_editor_b"
        assert!(led.note_spawn_with_parent(20, 0, 0, [1.0; 4], "ZoneB".into()));
        assert!(led.note_spawn_with_parent(21, 20, 0, [1.0; 4], "ZoneB_Child".into()));
        assert!(led
            .store_mut()
            .apply_sparse(alchemy_shared_sim::CrdtOp::SetProperty {
                ts: alchemy_shared_sim::OpTimestamp::new(2, 1),
                node: 20,
                prop_key: alchemy_protocol::edit_field_id::EDIT_SCOPE_OWNER_SUB,
                value: alchemy_shared_sim::PropValue::Bytes(b"co_editor_b".to_vec()),
            })
            .is_success());
    }

    let edit_zone_a_child = OpKind::SetField(EditSetField {
        entity_id: 11,
        field_id: alchemy_protocol::edit_field_id::POS_X,
        value: alchemy_protocol::encode_f64(1.0).to_vec(),
        expected_value_hash: vec![],
        component_id: 0,
    });
    let edit_zone_b_child = OpKind::SetField(EditSetField {
        entity_id: 21,
        field_id: alchemy_protocol::edit_field_id::POS_X,
        value: alchemy_protocol::encode_f64(2.0).to_vec(),
        expected_value_hash: vec![],
        component_id: 0,
    });
    let hijack_scope = OpKind::SetField(EditSetField {
        entity_id: 10,
        field_id: alchemy_protocol::edit_field_id::EDIT_SCOPE_OWNER_SUB,
        value: b"co_editor_a".to_vec(),
        expected_value_hash: vec![],
        component_id: 0,
    });

    // Co-Editor A can edit Zone A child, but is fail-closed blocked on Zone B child and scope hijack.
    assert!(!op_blocked_by_subtree_acl(&edit_zone_a_child, &live, "co_editor_a").unwrap());
    assert!(op_blocked_by_subtree_acl(&edit_zone_b_child, &live, "co_editor_a").unwrap());
    assert!(op_blocked_by_subtree_acl(&hijack_scope, &live, "co_editor_a").unwrap());

    // Host / world owner overrides all zones.
    let led = live.lock().unwrap();
    assert!(subtree_acl_allows(led.store(), 11, "host_owner", true));
    assert!(subtree_acl_allows(led.store(), 21, "host_owner", true));
}

#[test]
fn s772_host_quarantine_accepts_sphere_components_and_rejects_invalid_radius_or_segments() {
    use alchemy_protocol::{
        edit_field_id, encode_f32, encode_flags, EditAttachComponent, EditSetField,
    };
    use alchemy_shared_sim::{ComponentKind, PropValue};

    let key = generate_signing_key();
    let live = crate::live_edit::new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    }

    let mk_attach = |op_id: u64, component_id: u64, kind: u32| {
        let mut p = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: op_id,
            base_scene_rev: 0,
            op_id,
            ops: vec![EditOp {
                op: Some(Op::AttachComponent(EditAttachComponent {
                    entity_id: 10,
                    component_id,
                    component_kind: kind,
                })),
            }],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut p);
        p
    };
    let mk_set = |op_id: u64, component_id: u64, field_id: u32, value: Vec<u8>| {
        let mut p = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: op_id,
            base_scene_rev: 0,
            op_id,
            ops: vec![EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id: 10,
                    field_id,
                    value,
                    expected_value_hash: vec![],
                    component_id,
                })),
            }],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut p);
        p
    };

    // 1) Attach SphereMesh (9) and SphereCollider (10) -> accepted; unknown kind (11) -> rejected.
    let p_sm = mk_attach(1, 501, ComponentKind::SphereMesh.as_u16() as u32);
    let (commit, ready) = apply_attach_component(
        &p_sm,
        match &p_sm.ops[0].op {
            Some(Op::AttachComponent(a)) => *a,
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    assert!(commit.expect("attach commit").accepted);
    assert!(ready.is_none());

    let p_sc = mk_attach(2, 502, ComponentKind::SphereCollider.as_u16() as u32);
    let (commit, ready) = apply_attach_component(
        &p_sc,
        match &p_sc.ops[0].op {
            Some(Op::AttachComponent(a)) => *a,
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    assert!(commit.expect("attach commit").accepted);
    assert!(ready.is_none());

    let p_bad_kind = mk_attach(3, 503, 99);
    let (commit, ready) = apply_attach_component(
        &p_bad_kind,
        match &p_bad_kind.ops[0].op {
            Some(Op::AttachComponent(a)) => *a,
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    let bad_commit = commit.expect("reject commit for unknown kind 99");
    assert!(
        !bad_commit.accepted,
        "unknown ComponentKind 99 must be rejected"
    );
    assert_eq!(
        bad_commit.reject_reason,
        alchemy_protocol::edit_reject::PAYLOAD
    );
    assert!(ready.is_none());

    let p_quad = mk_attach(10, 504, ComponentKind::QuadMesh.as_u16() as u32);
    let (commit, ready) = apply_attach_component(
        &p_quad,
        match &p_quad.ops[0].op {
            Some(Op::AttachComponent(a)) => *a,
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    assert!(commit.expect("QuadMesh attach commit").accepted);
    assert!(ready.is_none());

    // Valid QuadMesh Width (1800) and Depth (1801) -> accepted.
    for (op_id, fid, val) in [
        (11, edit_field_id::QUAD_MESH_WIDTH, 40.0f32),
        (12, edit_field_id::QUAD_MESH_DEPTH, 25.0f32),
    ] {
        let p = mk_set(op_id, 504, fid, encode_f32(val).to_vec());
        let (commit, _) = apply_set_field(
            &p,
            match &p.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        assert!(commit.expect("QuadMesh valid SetField").accepted);
    }

    // Invalid QuadMesh Width/Depth (0.0, negative, NaN) -> PAYLOAD reject.
    for (idx, bad) in [0.0f32, -1.0, f32::NAN].into_iter().enumerate() {
        let p = mk_set(
            20 + idx as u64,
            504,
            edit_field_id::QUAD_MESH_WIDTH,
            encode_f32(bad).to_vec(),
        );
        let (commit, _) = apply_set_field(
            &p,
            match &p.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        let c = commit.expect("QuadMesh invalid payload commit");
        assert!(!c.accepted);
        assert_eq!(c.reject_reason, alchemy_protocol::edit_reject::PAYLOAD);
    }

    // Cross-kind (QuadMesh field on SphereCollider 502) and node-direct (component_id == 0) -> OP_UNSUPPORTED.
    for (op_id, target_cid) in [(30u64, 502u64), (31u64, 0u64)] {
        let p = mk_set(
            op_id,
            target_cid,
            edit_field_id::QUAD_MESH_WIDTH,
            encode_f32(10.0).to_vec(),
        );
        let (commit, _) = apply_set_field(
            &p,
            match &p.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        let c = commit.expect("QuadMesh mismatched target commit");
        assert!(!c.accepted);
        assert_eq!(
            c.reject_reason,
            alchemy_protocol::edit_reject::OP_UNSUPPORTED
        );
    }

    // 2) Valid SphereMesh Radius (900), Segments (901), and SphereCollider Radius (1000) -> accepted.
    for (op_id, cid, fid, bytes) in [
        (
            4,
            501u64,
            edit_field_id::SPHERE_MESH_RADIUS,
            encode_f32(1.5).to_vec(),
        ),
        (
            5,
            501,
            edit_field_id::SPHERE_MESH_SEGMENTS,
            encode_flags(2).to_vec(),
        ),
        (
            6,
            502,
            edit_field_id::SPHERE_COLLIDER_RADIUS,
            encode_f32(1.25).to_vec(),
        ),
    ] {
        let p = mk_set(op_id, cid, fid, bytes);
        let (commit, ready) = apply_set_field(
            &p,
            match &p.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        let commit = commit.expect("component SetField must return commit");
        assert!(commit.accepted, "valid field {fid} must commit");
        assert!(ready.is_none());
    }

    // 2b) Cross-kind field write (SphereMesh field 900 targeting SphereCollider 502) -> OP_UNSUPPORTED.
    {
        let p_cross = mk_set(
            7,
            502,
            edit_field_id::SPHERE_MESH_RADIUS,
            encode_f32(1.0).to_vec(),
        );
        let (commit, ready) = apply_set_field(
            &p_cross,
            match &p_cross.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        let cross = commit.expect("cross-kind write must return reject commit");
        assert!(!cross.accepted);
        assert_eq!(
            cross.reject_reason,
            alchemy_protocol::edit_reject::OP_UNSUPPORTED
        );
        assert!(ready.is_none());
    }

    {
        let led = live.lock().unwrap();
        assert_eq!(
            led.store()
                .component_property(501, edit_field_id::SPHERE_MESH_RADIUS),
            Some(&PropValue::F32(1.5))
        );
        assert_eq!(
            led.store()
                .component_property(501, edit_field_id::SPHERE_MESH_SEGMENTS),
            Some(&PropValue::U32(2))
        );
        assert_eq!(
            led.store()
                .component_property(502, edit_field_id::SPHERE_COLLIDER_RADIUS),
            Some(&PropValue::F32(1.25))
        );
    }

    // 3) Invalid payloads (NaN / Inf / <= 0 radius, out-of-range segments, bad byte length) -> fail-closed reject.
    let bad_cases = [
        (
            10,
            501u64,
            edit_field_id::SPHERE_MESH_RADIUS,
            encode_f32(0.0).to_vec(),
        ),
        (
            11,
            501,
            edit_field_id::SPHERE_MESH_RADIUS,
            encode_f32(-0.25).to_vec(),
        ),
        (
            12,
            501,
            edit_field_id::SPHERE_MESH_RADIUS,
            encode_f32(f32::NAN).to_vec(),
        ),
        (
            13,
            501,
            edit_field_id::SPHERE_MESH_RADIUS,
            encode_f32(f32::INFINITY).to_vec(),
        ),
        (
            14,
            501,
            edit_field_id::SPHERE_MESH_SEGMENTS,
            encode_flags(3).to_vec(),
        ),
        (
            15,
            501,
            edit_field_id::SPHERE_MESH_SEGMENTS,
            encode_flags(u32::MAX).to_vec(),
        ),
        (
            16,
            502,
            edit_field_id::SPHERE_COLLIDER_RADIUS,
            encode_f32(0.0).to_vec(),
        ),
        (
            17,
            502,
            edit_field_id::SPHERE_COLLIDER_RADIUS,
            encode_f32(-1.0).to_vec(),
        ),
        (
            18,
            502,
            edit_field_id::SPHERE_COLLIDER_RADIUS,
            encode_f32(f32::NAN).to_vec(),
        ),
        (19, 502, edit_field_id::SPHERE_COLLIDER_RADIUS, vec![0u8; 2]),
    ];
    for (op_id, cid, fid, bytes) in bad_cases {
        let p = mk_set(op_id, cid, fid, bytes);
        let (rej, ready) = apply_set_field(
            &p,
            match &p.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        let bad_set = rej.expect("invalid payload must return reject commit");
        assert!(
            !bad_set.accepted,
            "invalid payload for field {fid} (op {op_id}) must be rejected"
        );
        assert_eq!(
            bad_set.reject_reason,
            alchemy_protocol::edit_reject::PAYLOAD
        );
        assert!(ready.is_none());
    }

    // 4) Node-level write (`component_id == 0`) targeting post-s-769 component-band fields
    //    (900 / 901 / 1000) must fail closed with OP_UNSUPPORTED on both single SetField and EditBatch.
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: None,
        locomotion: None,
        entry_meta: Default::default(),
    }));
    for (op_id, fid, bytes) in [
        (
            30,
            edit_field_id::SPHERE_MESH_RADIUS,
            encode_f32(0.75).to_vec(),
        ),
        (
            31,
            edit_field_id::SPHERE_MESH_SEGMENTS,
            encode_flags(1).to_vec(),
        ),
        (
            32,
            edit_field_id::SPHERE_COLLIDER_RADIUS,
            encode_f32(0.75).to_vec(),
        ),
    ] {
        let p_node = mk_set(op_id, 0, fid, bytes.clone());
        let (commit, ready) = apply_set_field(
            &p_node,
            match &p_node.ops[0].op {
                Some(Op::SetField(f)) => f.clone(),
                _ => unreachable!(),
            },
            &live,
            1,
        )
        .unwrap();
        let node_rej = commit.expect("node-level component-band write must be rejected");
        assert!(!node_rej.accepted);
        assert_eq!(
            node_rej.reject_reason,
            alchemy_protocol::edit_reject::OP_UNSUPPORTED
        );
        assert!(ready.is_none());

        let batch_prop = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: op_id + 100,
            base_scene_rev: 0,
            op_id: op_id + 100,
            ops: vec![],
            sig: vec![],
            room_id: "local".into(),
        };
        let (batch_commit, batch_ready) = apply_batch(
            &batch_prop,
            vec![BatchSubOp::SetField(EditSetField {
                entity_id: 10,
                field_id: fid,
                value: bytes,
                expected_value_hash: vec![],
                component_id: 0,
            })],
            &shared_scene,
            &live,
            1,
            "",
            false,
        )
        .unwrap();
        let batch_rej =
            batch_commit.expect("batch node-level component-band write must be rejected");
        assert!(!batch_rej.accepted);
        assert_eq!(
            batch_rej.reject_reason,
            alchemy_protocol::edit_reject::OP_UNSUPPORTED
        );
        assert!(batch_ready.is_none());
    }
    {
        let led = live.lock().unwrap();
        assert_eq!(led.property_of(10, edit_field_id::SPHERE_MESH_RADIUS), None);
        assert_eq!(
            led.property_of(10, edit_field_id::SPHERE_MESH_SEGMENTS),
            None
        );
        assert_eq!(
            led.property_of(10, edit_field_id::SPHERE_COLLIDER_RADIUS),
            None
        );
    }
}

#[test]
fn s773_scene_flag_locked_acl_intact_on_component_entities_and_subtrees() {
    use alchemy_protocol::{
        edit_field_id, encode_f32, encode_flags, EditAttachComponent, EditDetachComponent,
        EditDuplicate, EditSetComponentEnabled, EditSetField, SCENE_FLAG_GRABBABLE,
        SCENE_FLAG_LOCKED,
    };
    use alchemy_shared_sim::ComponentKind;

    let live = crate::live_edit::new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        // Locked component root (100) + unlocked child (101) under locked root.
        assert!(led.note_spawn_with_parent(
            100,
            0,
            SCENE_FLAG_LOCKED | SCENE_FLAG_GRABBABLE,
            [1.0; 4],
            String::new(),
        ));
        assert!(led.note_spawn_with_parent(101, 100, 0, [1.0; 4], String::new()));
        assert!(led
            .apply_attach_component(100, 801, ComponentKind::SphereMesh)
            .is_success());
        assert!(led
            .apply_attach_component(100, 802, ComponentKind::SphereCollider)
            .is_success());
        assert!(led.subtree_has_locked(100));
    }

    // Co-Editor component edits on a SCENE_FLAG_LOCKED entity remain blocked.
    let ops = [
        OpKind::AttachComponent(EditAttachComponent {
            entity_id: 100,
            component_id: 803,
            component_kind: ComponentKind::Grabbable.as_u16() as u32,
        }),
        OpKind::SetField(EditSetField {
            entity_id: 100,
            field_id: edit_field_id::SPHERE_MESH_RADIUS,
            value: encode_f32(1.5).to_vec(),
            expected_value_hash: vec![],
            component_id: 801,
        }),
        OpKind::SetComponentEnabled(EditSetComponentEnabled {
            component_id: 802,
            enabled: false,
        }),
        OpKind::DetachComponent(EditDetachComponent { component_id: 802 }),
        OpKind::Duplicate(EditDuplicate {
            source_entity_id: 100,
            offset_x: 0.5,
            offset_y: 0.0,
            offset_z: 0.0,
            new_root_entity_id: 0,
            entity_remap: vec![],
            component_remap: vec![],
        }),
        // Even toggling only SCENE_FLAG_GRABBABLE via FLAGS on a locked node stays blocked for Co-Editor.
        OpKind::SetField(EditSetField {
            entity_id: 100,
            field_id: edit_field_id::FLAGS,
            value: encode_flags(SCENE_FLAG_LOCKED).to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        }),
    ];
    for (idx, op) in ops.iter().enumerate() {
        assert!(
            op_blocked_by_protection_lock(op, &live).unwrap(),
            "op {idx} must be blocked by SCENE_FLAG_LOCKED protection lock"
        );
    }

    // Child under a locked parent is also blocked from Duplicate.
    let dup_child = OpKind::Duplicate(EditDuplicate {
        source_entity_id: 101,
        offset_x: 0.5,
        offset_y: 0.0,
        offset_z: 0.0,
        new_root_entity_id: 0,
        entity_remap: vec![],
        component_remap: vec![],
    });
    assert!(op_blocked_by_protection_lock(&dup_child, &live).unwrap());
}

#[test]
fn s787_host_quarantine_accepts_rigid_body_and_rejects_invalid_motion_or_mass() {
    use alchemy_protocol::{
        edit_field_id, encode_f32, encode_flags, EditAttachComponent, EditSetField,
    };
    use alchemy_shared_sim::{ComponentKind, RigidBodyMotionType, RigidBodyView};

    let key = generate_signing_key();
    let live = crate::live_edit::new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    }

    let mk_attach = |op_id: u64, component_id: u64, kind: u32| {
        let mut p = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: op_id,
            base_scene_rev: 0,
            op_id,
            ops: vec![EditOp {
                op: Some(Op::AttachComponent(EditAttachComponent {
                    entity_id: 10,
                    component_id,
                    component_kind: kind,
                })),
            }],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut p);
        p
    };
    let mk_set = |op_id: u64, component_id: u64, field_id: u32, value: Vec<u8>| {
        let mut p = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: op_id,
            base_scene_rev: 0,
            op_id,
            ops: vec![EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id: 10,
                    field_id,
                    value,
                    expected_value_hash: vec![],
                    component_id,
                })),
            }],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut p);
        p
    };

    // 1) Attach RigidBody (17) -> accepted.
    let p_attach = mk_attach(1, 601, ComponentKind::RigidBody.as_u16() as u32);
    let (commit, ready) = apply_attach_component(
        &p_attach,
        match &p_attach.ops[0].op {
            Some(Op::AttachComponent(a)) => *a,
            _ => unreachable!(),
        },
        &live,
        1,
    )
    .unwrap();
    assert!(commit.expect("attach RigidBody commit").accepted);
    assert!(ready.is_none());

    // 2) Valid MotionType (0..=2), positive finite Mass, GravityScale [-10, 10], LinearDamping [0, 1] -> accepted.
    for (op_id, fid, bytes) in [
        (
            2,
            edit_field_id::RIGID_BODY_MOTION_TYPE,
            encode_flags(1).to_vec(),
        ),
        (3, edit_field_id::RIGID_BODY_MASS, encode_f32(3.5).to_vec()),
        (
            4,
            edit_field_id::RIGID_BODY_GRAVITY_SCALE,
            encode_f32(-10.0).to_vec(),
        ),
        (
            5,
            edit_field_id::RIGID_BODY_GRAVITY_SCALE,
            encode_f32(10.0).to_vec(),
        ),
        (
            6,
            edit_field_id::RIGID_BODY_GRAVITY_SCALE,
            encode_f32(-1.25).to_vec(),
        ),
        (
            7,
            edit_field_id::RIGID_BODY_LINEAR_DAMPING,
            encode_f32(0.0).to_vec(),
        ),
        (
            8,
            edit_field_id::RIGID_BODY_LINEAR_DAMPING,
            encode_f32(1.0).to_vec(),
        ),
        (
            9,
            edit_field_id::RIGID_BODY_LINEAR_DAMPING,
            encode_f32(0.45).to_vec(),
        ),
    ] {
        let p = mk_set(op_id, 601, fid, bytes);
        let sf = match &p.ops[0].op {
            Some(Op::SetField(s)) => s.clone(),
            _ => unreachable!(),
        };
        let (commit, _) = apply_set_field(&p, sf, &live, 1).unwrap();
        assert!(
            commit.expect("valid RigidBody field").accepted,
            "valid field {fid} must be accepted"
        );
    }

    // 3) Invalid MotionType / Mass / GravityScale / LinearDamping -> rejected fail-closed.
    for (op_id, fid, bytes) in [
        (
            10,
            edit_field_id::RIGID_BODY_MOTION_TYPE,
            encode_flags(3).to_vec(),
        ),
        (
            11,
            edit_field_id::RIGID_BODY_MOTION_TYPE,
            encode_flags(u32::MAX).to_vec(),
        ),
        (12, edit_field_id::RIGID_BODY_MOTION_TYPE, vec![0, 1]),
        (13, edit_field_id::RIGID_BODY_MASS, encode_f32(0.0).to_vec()),
        (
            14,
            edit_field_id::RIGID_BODY_MASS,
            encode_f32(-2.0).to_vec(),
        ),
        (
            15,
            edit_field_id::RIGID_BODY_MASS,
            encode_f32(f32::NAN).to_vec(),
        ),
        (
            16,
            edit_field_id::RIGID_BODY_MASS,
            encode_f32(f32::INFINITY).to_vec(),
        ),
        (
            17,
            edit_field_id::RIGID_BODY_GRAVITY_SCALE,
            encode_f32(-10.1).to_vec(),
        ),
        (
            18,
            edit_field_id::RIGID_BODY_GRAVITY_SCALE,
            encode_f32(10.1).to_vec(),
        ),
        (
            19,
            edit_field_id::RIGID_BODY_GRAVITY_SCALE,
            encode_f32(f32::NAN).to_vec(),
        ),
        (
            20,
            edit_field_id::RIGID_BODY_GRAVITY_SCALE,
            encode_f32(f32::INFINITY).to_vec(),
        ),
        (
            21,
            edit_field_id::RIGID_BODY_GRAVITY_SCALE,
            encode_f32(f32::NEG_INFINITY).to_vec(),
        ),
        (22, edit_field_id::RIGID_BODY_GRAVITY_SCALE, vec![0, 1, 2]),
        (
            23,
            edit_field_id::RIGID_BODY_LINEAR_DAMPING,
            encode_f32(-0.01).to_vec(),
        ),
        (
            24,
            edit_field_id::RIGID_BODY_LINEAR_DAMPING,
            encode_f32(1.01).to_vec(),
        ),
        (
            25,
            edit_field_id::RIGID_BODY_LINEAR_DAMPING,
            encode_f32(f32::NAN).to_vec(),
        ),
        (
            26,
            edit_field_id::RIGID_BODY_LINEAR_DAMPING,
            encode_f32(f32::INFINITY).to_vec(),
        ),
        (27, edit_field_id::RIGID_BODY_LINEAR_DAMPING, vec![0, 1]),
    ] {
        let p = mk_set(op_id, 601, fid, bytes);
        let sf = match &p.ops[0].op {
            Some(Op::SetField(s)) => s.clone(),
            _ => unreachable!(),
        };
        let (commit, _) = apply_set_field(&p, sf, &live, 1).unwrap();
        let c = commit.expect("reject commit for invalid RigidBody field");
        assert!(
            !c.accepted,
            "invalid RigidBody field {fid} (op {op_id}) must be rejected"
        );
        assert_eq!(c.reject_reason, alchemy_protocol::edit_reject::PAYLOAD);
    }

    // 4) component_id == 0 for GravityScale / LinearDamping -> rejected fail-closed.
    for (op_id, fid, bytes) in [
        (
            28,
            edit_field_id::RIGID_BODY_GRAVITY_SCALE,
            encode_f32(0.0).to_vec(),
        ),
        (
            29,
            edit_field_id::RIGID_BODY_LINEAR_DAMPING,
            encode_f32(0.5).to_vec(),
        ),
    ] {
        let p = mk_set(op_id, 0, fid, bytes);
        let sf = match &p.ops[0].op {
            Some(Op::SetField(s)) => s.clone(),
            _ => unreachable!(),
        };
        let (commit, _) = apply_set_field(&p, sf, &live, 1).unwrap();
        let c = commit.expect("reject commit for missing component_id");
        assert!(!c.accepted, "component_id=0 for {fid} must be rejected");
        assert_eq!(
            c.reject_reason,
            alchemy_protocol::edit_reject::OP_UNSUPPORTED
        );
    }

    // Stored component still holds the last valid values.
    let g = live.lock().unwrap();
    assert_eq!(
        alchemy_shared_sim::entity_rigid_body_view(g.store(), 10),
        Some(RigidBodyView {
            motion_type: RigidBodyMotionType::Kinematic,
            mass: 3.5,
            gravity_scale: -1.25,
            linear_damping: 0.45,
        })
    );
}

#[test]
fn s814_static_mesh_quarantine_and_ownership_laundering_guard() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::ComponentKind;

    let key = SigningKey::from_bytes(&[84u8; 32]);
    let room_hex = "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";
    let foreign_hex = "2222222222222222222222222222222222222222222222222222222222222222";

    let live = crate::live_edit::new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], room_hex.to_string(),));
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    }

    let mk_attach = |op_id: u64, cid: u64, kind: u32| {
        let mut p = EditProposal {
            room_id: "r".into(),
            session_pub: public_key_bytes(&key),
            control_seq: op_id,
            base_scene_rev: 0,
            op_id,
            ops: vec![EditOp {
                op: Some(Op::AttachComponent(EditAttachComponent {
                    entity_id: 10,
                    component_id: cid,
                    component_kind: kind,
                })),
            }],
            sig: vec![],
        };
        sign_edit_proposal(&key, &mut p);
        p
    };
    let mk_set = |op_id: u64, cid: u64, fid: u32, val: &[u8]| {
        let mut p = EditProposal {
            room_id: "r".into(),
            session_pub: public_key_bytes(&key),
            control_seq: op_id,
            base_scene_rev: 0,
            op_id,
            ops: vec![EditOp {
                op: Some(Op::SetField(EditSetField {
                    entity_id: 10,
                    component_id: cid,
                    field_id: fid,
                    expected_value_hash: vec![],
                    value: val.to_vec(),
                })),
            }],
            sig: vec![],
        };
        sign_edit_proposal(&key, &mut p);
        p
    };

    // 1) Attach StaticMesh (kind = 19) + Material (kind = 1) for cross-kind check.
    let p_sm = mk_attach(1, 701, ComponentKind::StaticMesh.as_u16() as u32);
    let ac = match &p_sm.ops[0].op {
        Some(Op::AttachComponent(a)) => *a,
        _ => unreachable!(),
    };
    let (commit, _) = apply_attach_component(&p_sm, ac, &live, 1).unwrap();
    assert!(commit.unwrap().accepted, "Attach StaticMesh must succeed");

    let p_mat = mk_attach(2, 702, ComponentKind::Material.as_u16() as u32);
    let ac_mat = match &p_mat.ops[0].op {
        Some(Op::AttachComponent(a)) => *a,
        _ => unreachable!(),
    };
    let (commit, _) = apply_attach_component(&p_mat, ac_mat, &live, 1).unwrap();
    assert!(commit.unwrap().accepted);

    // 2) Valid URI referencing room-known blake3 (mixed case) -> accepted & canonicalized.
    let valid_uri = format!(
        "alch://Assets.Example.ORG/blob/{}",
        room_hex.to_ascii_uppercase()
    );
    let p_ok = mk_set(
        3,
        701,
        edit_field_id::STATIC_MESH_ASSET_URI,
        valid_uri.as_bytes(),
    );
    let sf = match &p_ok.ops[0].op {
        Some(Op::SetField(s)) => s.clone(),
        _ => unreachable!(),
    };
    let (commit, _) = apply_set_field(&p_ok, sf, &live, 1).unwrap();
    let ok_commit = commit.expect("commit for valid StaticMesh URI");
    assert!(ok_commit.accepted);
    let expected_canon = format!("alch://assets.example.org/blob/{room_hex}");
    match ok_commit.ops[0].op.as_ref() {
        Some(Op::SetField(sf)) => assert_eq!(
            sf.value,
            expected_canon.as_bytes(),
            "broadcast EditCommit must carry canonical lowercase URI"
        ),
        other => panic!("expected SetField in EditCommit, got {other:?}"),
    }
    {
        let g = live.lock().unwrap();
        let stored = alchemy_shared_sim::static_mesh_asset_uri(g.store(), 701);
        assert_eq!(stored, Some(expected_canon.as_str()));
    }

    // 3) Empty string clears StaticMesh URI -> accepted.
    let p_clear = mk_set(4, 701, edit_field_id::STATIC_MESH_ASSET_URI, b"");
    let sf = match &p_clear.ops[0].op {
        Some(Op::SetField(s)) => s.clone(),
        _ => unreachable!(),
    };
    let (commit, _) = apply_set_field(&p_clear, sf, &live, 1).unwrap();
    assert!(commit.unwrap().accepted);
    {
        let g = live.lock().unwrap();
        assert_eq!(
            alchemy_shared_sim::static_mesh_asset_uri(g.store(), 701),
            None
        );
    }

    // 4) Foreign blake3 not present in the room -> rejected fail-closed with AUTH (ownership laundering guard).
    let foreign_uri = format!("alch:///blob/{foreign_hex}");
    let p_foreign = mk_set(
        5,
        701,
        edit_field_id::STATIC_MESH_ASSET_URI,
        foreign_uri.as_bytes(),
    );
    let sf = match &p_foreign.ops[0].op {
        Some(Op::SetField(s)) => s.clone(),
        _ => unreachable!(),
    };
    let (commit, _) = apply_set_field(&p_foreign, sf, &live, 1).unwrap();
    let c = commit.expect("reject commit for foreign blake3");
    assert!(!c.accepted);
    assert_eq!(c.reject_reason, alchemy_protocol::edit_reject::AUTH);

    // 5) Malformed / private-authority URIs -> rejected with PAYLOAD.
    for (seq, bad) in [
        (6u64, format!("https://assets.example.org/blob/{room_hex}")),
        (7, format!("alch://localhost/blob/{room_hex}")),
        (8, format!("alch://127.0.0.1/blob/{room_hex}")),
        (9, format!("alch://assets.example.org:4004/blob/{room_hex}")),
        (10, "alch:///blob/not-a-hex".to_string()),
    ] {
        let p_bad = mk_set(
            seq,
            701,
            edit_field_id::STATIC_MESH_ASSET_URI,
            bad.as_bytes(),
        );
        let sf = match &p_bad.ops[0].op {
            Some(Op::SetField(s)) => s.clone(),
            _ => unreachable!(),
        };
        let (commit, _) = apply_set_field(&p_bad, sf, &live, 1).unwrap();
        let c = commit.expect("reject commit for invalid URI");
        assert!(!c.accepted, "invalid URI `{bad}` must be rejected");
        assert_eq!(c.reject_reason, alchemy_protocol::edit_reject::PAYLOAD);
    }

    // 6) Cross-kind (Material component) & component_id == 0 -> OP_UNSUPPORTED.
    let rel_uri = format!("alch:///blob/{room_hex}");
    for (seq, cid) in [(11u64, 702u64), (12, 0)] {
        let p_unsup = mk_set(
            seq,
            cid,
            edit_field_id::STATIC_MESH_ASSET_URI,
            rel_uri.as_bytes(),
        );
        let sf = match &p_unsup.ops[0].op {
            Some(Op::SetField(s)) => s.clone(),
            _ => unreachable!(),
        };
        let (commit, _) = apply_set_field(&p_unsup, sf, &live, 1).unwrap();
        let c = commit.expect("reject commit for unsupported target");
        assert!(!c.accepted);
        assert_eq!(
            c.reject_reason,
            alchemy_protocol::edit_reject::OP_UNSUPPORTED
        );
    }

    // 7) Legacy SetField(BLAKE3) on node must also enforce room provenance (anti-laundering).
    let p_legacy_foreign = mk_set(13, 0, edit_field_id::BLAKE3, foreign_hex.as_bytes());
    let sf = match &p_legacy_foreign.ops[0].op {
        Some(Op::SetField(s)) => s.clone(),
        _ => unreachable!(),
    };
    let (commit, ready) = apply_set_field(&p_legacy_foreign, sf, &live, 1).unwrap();
    assert!(ready.is_none());
    let c = commit.expect("reject commit for unapproved legacy BLAKE3");
    assert!(!c.accepted);
    assert_eq!(c.reject_reason, alchemy_protocol::edit_reject::AUTH);

    // Room-known blake3 succeeds via ReadyEdit::Live on legacy BLAKE3.
    let p_legacy_ok = mk_set(14, 0, edit_field_id::BLAKE3, room_hex.as_bytes());
    let sf = match &p_legacy_ok.ops[0].op {
        Some(Op::SetField(s)) => s.clone(),
        _ => unreachable!(),
    };
    let (commit, ready) = apply_set_field(&p_legacy_ok, sf, &live, 1).unwrap();
    assert!(commit.is_none());
    assert!(
        matches!(ready, Some(ReadyEdit::Live(_))),
        "room-known legacy BLAKE3 must produce ReadyEdit::Live"
    );

    // Empty bytes on legacy BLAKE3 are rejected as PAYLOAD by decode_blake3_hex_prop (64-hex only).
    let p_legacy_empty = mk_set(15, 0, edit_field_id::BLAKE3, b"");
    let sf = match &p_legacy_empty.ops[0].op {
        Some(Op::SetField(s)) => s.clone(),
        _ => unreachable!(),
    };
    let (commit, ready) = apply_set_field(&p_legacy_empty, sf, &live, 1).unwrap();
    assert!(ready.is_none());
    let c = commit.expect("reject commit for empty legacy BLAKE3");
    assert!(!c.accepted);
    assert_eq!(c.reject_reason, alchemy_protocol::edit_reject::PAYLOAD);
}

#[test]
fn static_mesh_batch_and_spawn_prefab_provenance_and_canonicalization() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::ComponentKind;

    let room_hex = "c".repeat(64);
    let foreign_hex = "d".repeat(64);

    let key = generate_signing_key();
    let pop_key = generate_signing_key();
    let http_auth = SharedHostHttpAuth::new("host".into(), pop_key.clone(), "sub".into());
    let live = crate::live_edit::new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(200, 0, 0, [1.0, 1.0, 1.0, 1.0], room_hex.clone(),));
        assert!(led.note_spawn_with_parent(201, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led
            .apply_attach_component(201, 801, ComponentKind::StaticMesh)
            .is_success());
    }
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: None,
        locomotion: None,
        entry_meta: Default::default(),
    }));

    // 1) Batch attempting SetField(BLAKE3, foreign) + SetField(STATIC_MESH_ASSET_URI, foreign)
    //    must be rejected with AUTH (no same-batch ownership laundering).
    let ops_launder = vec![
        BatchSubOp::SetField(EditSetField {
            entity_id: 201,
            field_id: edit_field_id::BLAKE3,
            value: foreign_hex.as_bytes().to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        }),
        BatchSubOp::SetField(EditSetField {
            entity_id: 201,
            field_id: edit_field_id::STATIC_MESH_ASSET_URI,
            value: format!("alch:///blob/{foreign_hex}").into_bytes(),
            expected_value_hash: vec![],
            component_id: 801,
        }),
    ];
    let prop_launder = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 1,
        base_scene_rev: 0,
        op_id: 1,
        ops: vec![],
        sig: vec![],
        room_id: "local".into(),
    };
    let (rej, ready) = apply_batch(
        &prop_launder,
        ops_launder,
        &shared_scene,
        &live,
        1,
        "",
        false,
    )
    .unwrap();
    assert!(ready.is_none());
    let rej = rej.expect("batch laundering must reject");
    assert!(!rej.accepted);
    assert_eq!(rej.reject_reason, alchemy_protocol::edit_reject::AUTH);

    // 2) Batch with approved room hash in mixed-case StaticMesh URI succeeds & canonicalizes EditCommit.
    let mixed_uri = format!(
        "alch://Assets.Example.ORG/blob/{}",
        room_hex.to_ascii_uppercase()
    );
    let expected_canon = format!("alch://assets.example.org/blob/{room_hex}");
    let ops_ok = vec![BatchSubOp::SetField(EditSetField {
        entity_id: 201,
        field_id: edit_field_id::STATIC_MESH_ASSET_URI,
        value: mixed_uri.as_bytes().to_vec(),
        expected_value_hash: vec![],
        component_id: 801,
    })];
    let prop_ok = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 2,
        base_scene_rev: 0,
        op_id: 2,
        ops: vec![],
        sig: vec![],
        room_id: "local".into(),
    };
    let (imm_ok, _) = apply_batch(&prop_ok, ops_ok, &shared_scene, &live, 1, "", false).unwrap();
    let ok_commit = imm_ok.expect("valid StaticMesh batch must commit");
    assert!(ok_commit.accepted);
    match ok_commit.ops[0].op.as_ref() {
        Some(Op::SetField(sf)) => assert_eq!(sf.value, expected_canon.as_bytes()),
        other => panic!("expected SetField in batch EditCommit, got {other:?}"),
    }

    // Helper to build a valid EditSpawnPrefab carrying a StaticMesh component with `uri`.
    let mk_spawn = |uri: &str| {
        let mut src = alchemy_shared_sim::SceneStore::new();
        let ts = alchemy_shared_sim::OpTimestamp::new(1, 1);
        assert!(src
            .apply(alchemy_shared_sim::CrdtOp::SpawnNode {
                node: 10,
                parent: None,
                ts,
            })
            .is_success());
        assert!(src
            .apply(alchemy_shared_sim::CrdtOp::AttachComponent {
                owner: 10,
                component_id: 100,
                kind: ComponentKind::StaticMesh,
                ts,
            })
            .is_success());
        assert!(src
            .apply(alchemy_shared_sim::CrdtOp::SetComponentProperty {
                component_id: 100,
                prop_key: edit_field_id::STATIC_MESH_ASSET_URI,
                value: alchemy_shared_sim::PropValue::Bytes(uri.as_bytes().to_vec()),
                ts,
            })
            .is_success());
        let poses = std::collections::HashMap::from([(
            10u32,
            alchemy_shared_sim::PrefabNodeTrs::default(),
        )]);
        let doc = alchemy_shared_sim::export_subtree_prefab_document(&src, 10, |eid| {
            poses.get(&eid).copied()
        })
        .expect("export StaticMesh prefab doc");
        doc.to_edit_spawn_prefab(0, [0.0, 1.0, 0.0], String::new())
    };

    // 3) SpawnPrefab with unapproved StaticMesh URI (no ticket, not in room) -> AUTH.
    let foreign_spawn = mk_spawn(&format!("alch:///blob/{foreign_hex}"));
    let mut prop_sp_bad = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 3,
        base_scene_rev: 1,
        op_id: 3,
        ops: vec![EditOp {
            op: Some(Op::SpawnPrefab(foreign_spawn.clone())),
        }],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut prop_sp_bad);
    let (rej_sp, ready_sp) = apply_spawn_prefab(
        &prop_sp_bad,
        foreign_spawn,
        "local",
        "http://127.0.0.1:9",
        "tok",
        &pop_key,
        &http_auth,
        &shared_scene,
        &live,
        1,
    )
    .unwrap();
    assert!(ready_sp.is_none());
    let rej_sp = rej_sp.expect("unticketed foreign StaticMesh prefab must reject");
    assert!(!rej_sp.accepted);
    assert_eq!(rej_sp.reject_reason, alchemy_protocol::edit_reject::AUTH);

    // 4) SpawnPrefab with room-known mixed-case StaticMesh URI succeeds and canonicalizes
    //    both SceneStore and broadcast EditCommit payload.
    let ok_spawn = mk_spawn(&mixed_uri);
    let mut prop_sp_ok = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 4,
        base_scene_rev: 1,
        op_id: 4,
        ops: vec![EditOp {
            op: Some(Op::SpawnPrefab(ok_spawn.clone())),
        }],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut prop_sp_ok);
    let (imm_sp, ready_sp) = apply_spawn_prefab(
        &prop_sp_ok,
        ok_spawn,
        "local",
        "http://127.0.0.1:9",
        "tok",
        &pop_key,
        &http_auth,
        &shared_scene,
        &live,
        1,
    )
    .unwrap();
    assert!(imm_sp.is_none());
    let (commit_proposal, new_cid) = match ready_sp {
        Some(ReadyEdit::Live(ReadyLiveEdit::SpawnPrefab { proposal, plan, .. })) => {
            let cid = plan.remap.component_map[0].1;
            (proposal, cid)
        }
        _ => panic!("expected ReadyLiveEdit::SpawnPrefab"),
    };
    match commit_proposal.ops[0].op.as_ref() {
        Some(Op::SpawnPrefab(sp)) => {
            let bytes = match sp.components[0].props[0].value.as_ref() {
                Some(alchemy_protocol::prefab_spawn_prop::Value::BytesVal(b)) => b.as_slice(),
                other => panic!("expected BytesVal in SpawnPrefab prop, got {other:?}"),
            };
            assert_eq!(
                bytes,
                expected_canon.as_bytes(),
                "SpawnPrefab broadcast proposal must carry canonical lowercase URI"
            );
        }
        other => panic!("expected SpawnPrefab in commit_proposal, got {other:?}"),
    }
    {
        let g = live.lock().unwrap();
        assert_eq!(
            alchemy_shared_sim::static_mesh_asset_uri(g.store(), new_cid),
            Some(expected_canon.as_str())
        );
    }
}

#[test]
fn s888_context_radial_acl_coeditor_spawn_and_privileged_plan_a_via_process_proposal() -> Result<()>
{
    use crate::control_rate::SharedControlRate;
    use crate::session::SessionTable;
    use alchemy_protocol::prefab_spawn_prop::Value as PropVal;
    use alchemy_protocol::{
        edit_field_id, encode_f64, EditSpawnPrefab, Message, PrefabSpawnComponent, PrefabSpawnNode,
        PrefabSpawnProp,
    };
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp};
    use std::sync::atomic::AtomicBool;

    let host_key = generate_signing_key();
    let co_a_key = generate_signing_key();
    let co_b_key = generate_signing_key();

    let sessions = Arc::new(Mutex::new(SessionTable::default()));
    {
        use crate::session::PendingBind;
        use alchemy_protocol::sim_capability::intent_caps_for_role;
        use alchemy_protocol::InputEvent;
        let Ok(mut table) = sessions.lock() else {
            panic!("SessionTable poisoned");
        };
        for (key, sub, role) in [
            (&host_key, "host_owner", "host"),
            (&co_a_key, "co_editor_a", "guest"),
            (&co_b_key, "co_editor_b", "guest"),
        ] {
            let ev = InputEvent {
                session_pub: public_key_bytes(key),
                intent_seq: 1,
                ..Default::default()
            };
            table.commit_bind(
                &ev,
                PendingBind {
                    sub: sub.into(),
                    jti: format!("jti-{sub}"),
                    caps: intent_caps_for_role(role),
                    role: role.into(),
                },
            );
        }
        table.grant_co_editor("co_editor_a");
        table.grant_co_editor("co_editor_b");
    }

    let pop_key = generate_signing_key();
    let http_auth = SharedHostHttpAuth::new("tok".into(), pop_key, "host_owner".into());
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        owner_sub: Some("host_owner".into()),
        locomotion: Default::default(),
        components: vec![],
        entry_meta: Default::default(),
    }));
    let live = new_shared_live_edit();
    {
        let Ok(mut led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        // Regular S22 zone owned by co_editor_a (NO ContextRadialRoot).
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "RegularZone".into()));
        assert!(led
            .store_mut()
            .apply_sparse(CrdtOp::SetProperty {
                ts: OpTimestamp::new(1, 1),
                node: 10,
                prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
                value: PropValue::Bytes(b"co_editor_a".to_vec()),
            })
            .is_success());
        // Existing unrelated entity for SetField attach-after-spawn rejection check.
        assert!(led.note_spawn_with_parent(20, 0, 0, [1.0; 4], "PlainEntity".into()));
    }

    let control_rate = SharedControlRate::new_shared();
    let force_reseal = Arc::new(AtomicBool::new(false));
    let snapshot_cache = Arc::new(Mutex::new(alchemy_protocol::RenderFrame::default()));

    let run = |rate: &Arc<Mutex<SharedControlRate>>,
               key: &SigningKey,
               seq: u64,
               op: Op|
     -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
        let mut p = EditProposal {
            session_pub: public_key_bytes(key),
            control_seq: seq,
            base_scene_rev: 0,
            op_id: seq,
            ops: vec![EditOp { op: Some(op) }],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(key, &mut p);
        process_proposal(
            &p.encode_to_vec(),
            "local",
            "http://127.0.0.1:9",
            &sessions,
            &http_auth,
            &shared_scene,
            &live,
            rate,
            &force_reseal,
            &snapshot_cache,
        )
    };

    let mk_radial_prefab = |owner_sub: &str, with_marker: bool, child_scope: bool| {
        let mut root_props = vec![PrefabSpawnProp {
            prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
            value: Some(PropVal::BytesVal(owner_sub.as_bytes().to_vec())),
        }];
        let mut child_props = vec![];
        if child_scope {
            root_props.clear();
            child_props.push(PrefabSpawnProp {
                prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
                value: Some(PropVal::BytesVal(owner_sub.as_bytes().to_vec())),
            });
        }
        let mut components = vec![PrefabSpawnComponent {
            local_component_id: 1,
            owner_local_id: 1,
            component_kind: ComponentKind::Canvas.as_u16() as u32,
            enabled: true,
            props: vec![],
        }];
        if with_marker {
            components.push(PrefabSpawnComponent {
                local_component_id: 2,
                owner_local_id: 1,
                component_kind: ComponentKind::ContextRadialRoot.as_u16() as u32,
                enabled: true,
                props: vec![],
            });
        }
        EditSpawnPrefab {
            parent_entity_id: 0,
            root_local_entity_id: 1,
            offset_x: 0.0,
            offset_y: 0.0,
            offset_z: 0.0,
            nodes: vec![
                PrefabSpawnNode {
                    local_entity_id: 1,
                    parent_local_id: 0,
                    blake3: String::new(),
                    x: 0.0,
                    y: 1.5,
                    z: -0.5,
                    qx: 0.0,
                    qy: 0.0,
                    qz: 0.0,
                    qw: 1.0,
                    sx: 1.0,
                    sy: 1.0,
                    sz: 1.0,
                    props: root_props,
                },
                PrefabSpawnNode {
                    local_entity_id: 2,
                    parent_local_id: 1,
                    blake3: String::new(),
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    qx: 0.0,
                    qy: 0.0,
                    qz: 0.0,
                    qw: 1.0,
                    sx: 1.0,
                    sy: 1.0,
                    sz: 1.0,
                    props: child_props,
                },
            ],
            components,
            spawn_ticket: String::new(),
            new_root_entity_id: 0,
            entity_remap: vec![],
            component_remap: vec![],
        }
    };

    // 1) CoEditor A spawns their own ContextRadialRoot prefab -> accepted (ReadyLiveEdit::SpawnPrefab).
    let (imm, ready) = run(
        &control_rate,
        &co_a_key,
        1,
        Op::SpawnPrefab(mk_radial_prefab("co_editor_a", true, false)),
    )?;
    assert!(imm.is_none());
    let (radial_root_eid, radial_child_eid) = match ready {
        Some(ReadyEdit::Live(ReadyLiveEdit::SpawnPrefab { plan, .. })) => {
            let root = plan.remap.root_entity_id;
            let child = plan
                .remap
                .entity_map
                .iter()
                .find_map(|&(old, new)| (old == 2).then_some(new))
                .ok_or_else(|| anyhow!("missing child entity remap"))?;
            (root, child)
        }
        _ => panic!("expected ReadyLiveEdit::SpawnPrefab"),
    };

    // 2) CoEditor A cannot attach EDIT_SCOPE_OWNER_SUB via SetField on an existing entity -> AUTH.
    let (rej, ready) = run(
        &control_rate,
        &co_a_key,
        2,
        Op::SetField(EditSetField {
            entity_id: 20,
            field_id: edit_field_id::EDIT_SCOPE_OWNER_SUB,
            value: b"co_editor_a".to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        }),
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 3) CoEditor A cannot SpawnPrefab with another user's sub -> AUTH.
    let (rej, ready) = run(
        &control_rate,
        &co_a_key,
        3,
        Op::SpawnPrefab(mk_radial_prefab("co_editor_b", true, false)),
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 4) CoEditor A cannot SpawnPrefab with own sub WITHOUT ContextRadialRoot -> AUTH.
    let (rej, ready) = run(
        &control_rate,
        &co_a_key,
        4,
        Op::SpawnPrefab(mk_radial_prefab("co_editor_a", false, false)),
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 5) CoEditor A cannot set EDIT_SCOPE_OWNER_SUB on a non-root child Slot -> AUTH.
    let (rej, ready) = run(
        &control_rate,
        &co_a_key,
        5,
        Op::SpawnPrefab(mk_radial_prefab("co_editor_a", true, true)),
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // Fresh rate window for Privileged + CoEditor B checks below.
    let control_rate = SharedControlRate::new_shared();

    // 6) Privileged (Host/world owner) is fail-closed BLOCKED from operating on CoEditor A's
    //    ContextRadialRoot subtree (SetField / AttachComponent / Reparent) -> AUTH.
    let (rej, ready) = run(
        &control_rate,
        &host_key,
        1,
        Op::SetField(EditSetField {
            entity_id: radial_child_eid,
            field_id: edit_field_id::NODE_NAME,
            value: b"tampered".to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        }),
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    let (rej, ready) = run(
        &control_rate,
        &host_key,
        2,
        Op::AttachComponent(EditAttachComponent {
            entity_id: radial_child_eid,
            component_id: 9001,
            component_kind: ComponentKind::Button.as_u16() as u32,
        }),
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    let (rej, ready) = run(
        &control_rate,
        &host_key,
        3,
        Op::Reparent(EditReparent {
            child_entity_id: radial_child_eid,
            new_parent_entity_id: 0,
            expected_parent_entity_id: radial_root_eid,
        }),
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 7) Regular S22 zone (without ContextRadialRoot) STILL allows Privileged override.
    let (imm, ready) = run(
        &control_rate,
        &host_key,
        4,
        Op::SetField(EditSetField {
            entity_id: 10,
            field_id: edit_field_id::POS_X,
            value: encode_f64(2.5).to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        }),
    )?;
    assert!(imm.is_none());
    assert!(matches!(ready, Some(ReadyEdit::Live(_))));

    // 8) CoEditor B is blocked from both operating AND despawning CoEditor A's ContextRadialRoot.
    let (rej, ready) = run(
        &control_rate,
        &co_b_key,
        1,
        Op::Despawn(EditDespawn {
            entity_id: radial_root_eid,
        }),
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 9) Privileged IS permitted to Despawn another user's ContextRadialRoot (moderation / ghost cleanup).
    //    SoftLease is still enforced (never weakened); once the owner's SoftLease expires/releases,
    //    Privileged Despawn passes ACL and queues ReadyEdit::Despawn.
    {
        let Ok(mut led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        assert!(!op_blocked_by_context_radial_acl_locked(
            &OpKind::Despawn(radial_root_eid),
            &led,
            "host_owner",
            true
        ));
        led.release_own_soft_lease(radial_root_eid, actor_id_from_sub("co_editor_a"));
    }
    let (imm, ready) = run(
        &control_rate,
        &host_key,
        5,
        Op::Despawn(EditDespawn {
            entity_id: radial_root_eid,
        }),
    )?;
    assert!(imm.is_none());
    assert!(matches!(ready, Some(ReadyEdit::Despawn { .. })));

    Ok(())
}

#[test]
fn s888_context_radial_marker_immutability_and_spawn_prefab_bypass_rejected() -> Result<()> {
    use crate::control_rate::SharedControlRate;
    use crate::room_token::SharedHostHttpAuth;
    use crate::session::{PendingBind, SessionTable};
    use alchemy_protocol::sim_capability::intent_caps_for_role;
    use alchemy_protocol::{
        edit_field_id, edit_reject, prefab_spawn_prop, EditAttachComponent, EditDetachComponent,
        EditSetComponentEnabled, EditSpawnPrefab, InputEvent, Message, PrefabSpawnComponent,
        PrefabSpawnNode, PrefabSpawnProp,
    };
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue};
    use std::sync::atomic::AtomicBool;
    use std::sync::RwLock;

    let host_key = generate_signing_key();
    let co_a_key = generate_signing_key();
    let sessions = Arc::new(Mutex::new(SessionTable::default()));
    {
        let Ok(mut table) = sessions.lock() else {
            panic!("SessionTable poisoned");
        };
        for (key, sub, role) in [
            (&host_key, "host_owner", "host"),
            (&co_a_key, "co_editor_a", "guest"),
        ] {
            let ev = InputEvent {
                session_pub: public_key_bytes(key),
                intent_seq: 1,
                ..Default::default()
            };
            table.commit_bind(
                &ev,
                PendingBind {
                    sub: sub.into(),
                    jti: format!("jti-{sub}"),
                    caps: intent_caps_for_role(role),
                    role: role.into(),
                },
            );
        }
        table.grant_co_editor("co_editor_a");
    }

    let pop_key = generate_signing_key();
    let http_auth = SharedHostHttpAuth::new("tok".into(), pop_key, "host_owner".into());
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        owner_sub: Some("host_owner".into()),
        locomotion: Default::default(),
        components: vec![],
        entry_meta: Default::default(),
    }));
    let live = new_shared_live_edit();
    {
        let Ok(mut led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        // Entity 10: regular S22 zone owned by co_editor_a.
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "RegularZone".into()));
        assert!(led
            .store_mut()
            .apply_sparse(CrdtOp::SetProperty {
                ts: OpTimestamp::new(1, 1),
                node: 10,
                prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
                value: PropValue::Bytes(b"co_editor_a".to_vec()),
            })
            .is_success());
        // Entity 20: ContextRadialRoot owned by co_editor_a with component id 500.
        assert!(led.note_spawn_with_parent(20, 0, 0, [1.0; 4], "RadialRoot".into()));
        assert!(led
            .store_mut()
            .apply_sparse(CrdtOp::SetProperty {
                ts: OpTimestamp::new(3, 1),
                node: 20,
                prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
                value: PropValue::Bytes(b"co_editor_a".to_vec()),
            })
            .is_success());
        assert!(led
            .store_mut()
            .apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(4, 1),
                component_id: 500,
                owner: 20,
                kind: ComponentKind::ContextRadialRoot,
            })
            .is_success());
    }

    let control_rate = SharedControlRate::new_shared();
    let force_reseal = Arc::new(AtomicBool::new(false));
    let snapshot_cache = Arc::new(Mutex::new(alchemy_protocol::RenderFrame::default()));
    let run =
        |key: &SigningKey, seq: u64, op: Op| -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
            let mut p = EditProposal {
                session_pub: public_key_bytes(key),
                control_seq: seq,
                base_scene_rev: 0,
                op_id: seq,
                ops: vec![EditOp { op: Some(op) }],
                sig: vec![],
                room_id: "local".into(),
            };
            sign_edit_proposal(key, &mut p);
            process_proposal(
                &p.encode_to_vec(),
                "local",
                "http://127.0.0.1:9",
                &sessions,
                &http_auth,
                &shared_scene,
                &live,
                &control_rate,
                &force_reseal,
                &snapshot_cache,
            )
        };

    // 1) CoEditor CANNOT attach ContextRadialRoot onto an existing S22 zone or regular entity.
    let (rej, ready) = run(
        &co_a_key,
        1,
        Op::AttachComponent(EditAttachComponent {
            entity_id: 10,
            component_id: 9100,
            component_kind: ComponentKind::ContextRadialRoot.as_u16() as u32,
        }),
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 2) Even the owner CANNOT DetachComponent or SetComponentEnabled(false) on ContextRadialRoot
    //    (prevents stripping the marker to mint a regular S22 zone).
    let (rej, ready) = run(
        &co_a_key,
        2,
        Op::DetachComponent(EditDetachComponent { component_id: 500 }),
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    let (rej, ready) = run(
        &co_a_key,
        3,
        Op::SetComponentEnabled(EditSetComponentEnabled {
            component_id: 500,
            enabled: false,
        }),
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 3) SpawnPrefab with ContextRadialRoot but WITHOUT EDIT_SCOPE_OWNER_SUB is rejected
    //    for both CoEditor and Privileged (prevents owner-less zombie ContextRadialRoot).
    let marker_without_owner = EditSpawnPrefab {
        parent_entity_id: 0,
        root_local_entity_id: 1,
        offset_x: 0.0,
        offset_y: 0.0,
        offset_z: 0.0,
        nodes: vec![PrefabSpawnNode {
            local_entity_id: 1,
            parent_local_id: 0,
            blake3: String::new(),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            props: vec![],
        }],
        components: vec![PrefabSpawnComponent {
            local_component_id: 1,
            owner_local_id: 1,
            component_kind: ComponentKind::ContextRadialRoot.as_u16() as u32,
            enabled: true,
            props: vec![],
        }],
        spawn_ticket: String::new(),
        new_root_entity_id: 0,
        entity_remap: vec![],
        component_remap: vec![],
    };
    let (rej, ready) = run(&co_a_key, 4, Op::SpawnPrefab(marker_without_owner.clone()))?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    let (rej, ready) = run(&host_key, 1, Op::SpawnPrefab(marker_without_owner))?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 4) SpawnPrefab with ContextRadialRoot attached on a child node is rejected.
    let marker_on_child = EditSpawnPrefab {
        parent_entity_id: 0,
        root_local_entity_id: 1,
        offset_x: 0.0,
        offset_y: 0.0,
        offset_z: 0.0,
        nodes: vec![
            PrefabSpawnNode {
                local_entity_id: 1,
                parent_local_id: 0,
                blake3: String::new(),
                x: 0.0,
                y: 0.0,
                z: 0.0,
                qx: 0.0,
                qy: 0.0,
                qz: 0.0,
                qw: 1.0,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
                props: vec![PrefabSpawnProp {
                    prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
                    value: Some(prefab_spawn_prop::Value::BytesVal(b"co_editor_a".to_vec())),
                }],
            },
            PrefabSpawnNode {
                local_entity_id: 2,
                parent_local_id: 1,
                blake3: String::new(),
                x: 0.0,
                y: 0.0,
                z: 0.0,
                qx: 0.0,
                qy: 0.0,
                qz: 0.0,
                qw: 1.0,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
                props: vec![],
            },
        ],
        components: vec![PrefabSpawnComponent {
            local_component_id: 1,
            owner_local_id: 2,
            component_kind: ComponentKind::ContextRadialRoot.as_u16() as u32,
            enabled: true,
            props: vec![],
        }],
        spawn_ticket: String::new(),
        new_root_entity_id: 0,
        entity_remap: vec![],
        component_remap: vec![],
    };
    let (rej, ready) = run(&co_a_key, 5, Op::SpawnPrefab(marker_on_child))?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    Ok(())
}

#[test]
fn s888_context_radial_reparent_hijack_and_batch_bypass_rejected() -> Result<()> {
    use crate::control_rate::SharedControlRate;
    use crate::room_token::SharedHostHttpAuth;
    use crate::session::{PendingBind, SessionTable};
    use alchemy_protocol::sim_capability::intent_caps_for_role;
    use alchemy_protocol::{
        edit_field_id, edit_reject, prefab_spawn_prop, EditAttachComponent, EditDetachComponent,
        EditReparent, EditRestoreFromTrash, EditSpawnPrefab, InputEvent, Message,
        PrefabSpawnComponent, PrefabSpawnNode, PrefabSpawnProp,
    };
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue};
    use std::sync::atomic::AtomicBool;
    use std::sync::RwLock;

    let host_key = generate_signing_key();
    let co_a_key = generate_signing_key();
    let sessions = Arc::new(Mutex::new(SessionTable::default()));
    {
        let Ok(mut table) = sessions.lock() else {
            panic!("SessionTable poisoned");
        };
        for (key, sub, role) in [
            (&host_key, "host_owner", "host"),
            (&co_a_key, "co_editor_a", "guest"),
        ] {
            let ev = InputEvent {
                session_pub: public_key_bytes(key),
                intent_seq: 1,
                ..Default::default()
            };
            table.commit_bind(
                &ev,
                PendingBind {
                    sub: sub.into(),
                    jti: format!("jti-{sub}"),
                    caps: intent_caps_for_role(role),
                    role: role.into(),
                },
            );
        }
        table.grant_co_editor("co_editor_a");
    }

    let pop_key = generate_signing_key();
    let http_auth = SharedHostHttpAuth::new("tok".into(), pop_key, "host_owner".into());
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        owner_sub: Some("host_owner".into()),
        locomotion: Default::default(),
        components: vec![],
        entry_meta: Default::default(),
    }));
    let live = new_shared_live_edit();
    {
        let Ok(mut led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        // Entity 10: shared world entity (unlocked, no EDIT_SCOPE_OWNER_SUB).
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "WorldBox".into()));
        // Entity 20: co_editor_a's ContextRadialRoot with marker component id 500.
        assert!(led.note_spawn_with_parent(20, 0, 0, [1.0; 4], "RadialRoot".into()));
        assert!(led
            .store_mut()
            .apply_sparse(CrdtOp::SetProperty {
                ts: OpTimestamp::new(1, 1),
                node: 20,
                prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
                value: PropValue::Bytes(b"co_editor_a".to_vec()),
            })
            .is_success());
        assert!(led
            .store_mut()
            .apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(2, 1),
                component_id: 500,
                owner: 20,
                kind: ComponentKind::ContextRadialRoot,
            })
            .is_success());
        // Entity 30: trashed entity for RestoreFromTrash hijack attempt.
        assert!(led.note_spawn_with_parent(30, 0, 0, [1.0; 4], "TrashedBox".into()));
        assert!(led
            .store_mut()
            .apply_sparse(CrdtOp::MoveNode {
                ts: OpTimestamp::new(100, 1),
                node: 30,
                new_parent: Some(alchemy_shared_sim::TRASH_ENTITY_ID),
            })
            .is_success());
    }

    let control_rate = SharedControlRate::new_shared();
    let force_reseal = Arc::new(AtomicBool::new(false));
    let snapshot_cache = Arc::new(Mutex::new(alchemy_protocol::RenderFrame::default()));
    let run_ops = |key: &SigningKey,
                   seq: u64,
                   ops: Vec<Op>|
     -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
        let mut p = EditProposal {
            session_pub: public_key_bytes(key),
            control_seq: seq,
            base_scene_rev: 0,
            op_id: seq,
            ops: ops.into_iter().map(|op| EditOp { op: Some(op) }).collect(),
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(key, &mut p);
        process_proposal(
            &p.encode_to_vec(),
            "local",
            "http://127.0.0.1:9",
            &sessions,
            &http_auth,
            &shared_scene,
            &live,
            &control_rate,
            &force_reseal,
            &snapshot_cache,
        )
    };

    // 1) Even the radial's owner CANNOT pull an external world entity under their ContextRadialRoot via Reparent.
    let (rej, ready) = run_ops(
        &co_a_key,
        1,
        vec![Op::Reparent(EditReparent {
            child_entity_id: 10,
            new_parent_entity_id: 20,
            expected_parent_entity_id: 0,
        })],
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 2) Even the radial's owner CANNOT RestoreFromTrash into their ContextRadialRoot subtree.
    let (rej, ready) = run_ops(
        &co_a_key,
        2,
        vec![Op::RestoreFromTrash(EditRestoreFromTrash {
            entity_id: 30,
            restore_parent_entity_id: 20,
        })],
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 3) Batch containing AttachComponent(ContextRadialRoot) is rejected.
    let (rej, ready) = run_ops(
        &co_a_key,
        3,
        vec![
            Op::AttachComponent(EditAttachComponent {
                entity_id: 10,
                component_id: 9200,
                component_kind: ComponentKind::ContextRadialRoot.as_u16() as u32,
            }),
            Op::AttachComponent(EditAttachComponent {
                entity_id: 10,
                component_id: 9201,
                component_kind: ComponentKind::Button.as_u16() as u32,
            }),
        ],
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 4) Batch containing DetachComponent(ContextRadialRoot) is rejected.
    let (rej, ready) = run_ops(
        &co_a_key,
        4,
        vec![
            Op::DetachComponent(EditDetachComponent { component_id: 500 }),
            Op::AttachComponent(EditAttachComponent {
                entity_id: 10,
                component_id: 9202,
                component_kind: ComponentKind::Button.as_u16() as u32,
            }),
        ],
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 5) Batch containing external Reparent into ContextRadialRoot is rejected.
    let (rej, ready) = run_ops(
        &co_a_key,
        5,
        vec![
            Op::Reparent(EditReparent {
                child_entity_id: 10,
                new_parent_entity_id: 20,
                expected_parent_entity_id: 0,
            }),
            Op::AttachComponent(EditAttachComponent {
                entity_id: 10,
                component_id: 9203,
                component_kind: ComponentKind::Button.as_u16() as u32,
            }),
        ],
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 6) Even Privileged CANNOT spawn a ContextRadialRoot under another user's sub.
    let spoofed_radial = EditSpawnPrefab {
        parent_entity_id: 0,
        root_local_entity_id: 1,
        offset_x: 0.0,
        offset_y: 0.0,
        offset_z: 0.0,
        nodes: vec![PrefabSpawnNode {
            local_entity_id: 1,
            parent_local_id: 0,
            blake3: String::new(),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            props: vec![PrefabSpawnProp {
                prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
                value: Some(prefab_spawn_prop::Value::BytesVal(b"co_editor_a".to_vec())),
            }],
        }],
        components: vec![PrefabSpawnComponent {
            local_component_id: 1,
            owner_local_id: 1,
            component_kind: ComponentKind::ContextRadialRoot.as_u16() as u32,
            enabled: true,
            props: vec![],
        }],
        spawn_ticket: String::new(),
        new_root_entity_id: 0,
        entity_remap: vec![],
        component_remap: vec![],
    };
    let (rej, ready) = run_ops(&host_key, 1, vec![Op::SpawnPrefab(spoofed_radial)])?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    Ok(())
}

#[test]
fn s888_context_radial_batch_create_reparent_and_privileged_owner_rewrite_rejected() -> Result<()> {
    use crate::control_rate::SharedControlRate;
    use crate::room_token::SharedHostHttpAuth;
    use crate::session::{PendingBind, SessionTable};
    use alchemy_protocol::sim_capability::intent_caps_for_role;
    use alchemy_protocol::{edit_field_id, edit_reject, EditReparent, InputEvent, Message};
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue};
    use std::sync::atomic::AtomicBool;
    use std::sync::RwLock;

    let host_key = generate_signing_key();
    let co_a_key = generate_signing_key();
    let sessions = Arc::new(Mutex::new(SessionTable::default()));
    {
        let Ok(mut table) = sessions.lock() else {
            panic!("SessionTable poisoned");
        };
        for (key, sub, role) in [
            (&host_key, "host_owner", "host"),
            (&co_a_key, "co_editor_a", "guest"),
        ] {
            let ev = InputEvent {
                session_pub: public_key_bytes(key),
                intent_seq: 1,
                ..Default::default()
            };
            table.commit_bind(
                &ev,
                PendingBind {
                    sub: sub.into(),
                    jti: format!("jti-{sub}"),
                    caps: intent_caps_for_role(role),
                    role: role.into(),
                },
            );
        }
        table.grant_co_editor("co_editor_a");
    }

    let pop_key = generate_signing_key();
    let http_auth = SharedHostHttpAuth::new("tok".into(), pop_key, "host_owner".into());
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        owner_sub: Some("host_owner".into()),
        locomotion: Default::default(),
        components: vec![],
        entry_meta: Default::default(),
    }));
    let live = new_shared_live_edit();
    {
        let Ok(mut led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        // Entity 10: shared world entity (unlocked, no EDIT_SCOPE_OWNER_SUB).
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "WorldBox".into()));
        // Entity 20: co_editor_a's ContextRadialRoot (marker id 500).
        assert!(led.note_spawn_with_parent(20, 0, 0, [1.0; 4], "RadialRoot".into()));
        assert!(led
            .store_mut()
            .apply_sparse(CrdtOp::SetProperty {
                ts: OpTimestamp::new(1, 1),
                node: 20,
                prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
                value: PropValue::Bytes(b"co_editor_a".to_vec()),
            })
            .is_success());
        assert!(led
            .store_mut()
            .apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(2, 1),
                component_id: 500,
                owner: 20,
                kind: ComponentKind::ContextRadialRoot,
            })
            .is_success());
        // Entity 40: host_owner's ContextRadialRoot (marker id 501) + child Entity 41.
        assert!(led.note_spawn_with_parent(40, 0, 0, [1.0; 4], "HostRadialRoot".into()));
        assert!(led
            .store_mut()
            .apply_sparse(CrdtOp::SetProperty {
                ts: OpTimestamp::new(3, 1),
                node: 40,
                prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
                value: PropValue::Bytes(b"host_owner".to_vec()),
            })
            .is_success());
        assert!(led
            .store_mut()
            .apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(4, 1),
                component_id: 501,
                owner: 40,
                kind: ComponentKind::ContextRadialRoot,
            })
            .is_success());
        assert!(led.note_spawn_with_parent(41, 40, 0, [1.0; 4], "HostRadialChild".into()));
    }

    let control_rate = SharedControlRate::new_shared();
    let force_reseal = Arc::new(AtomicBool::new(false));
    let snapshot_cache = Arc::new(Mutex::new(alchemy_protocol::RenderFrame::default()));
    let run_ops = |key: &SigningKey,
                   seq: u64,
                   ops: Vec<Op>|
     -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
        let mut p = EditProposal {
            session_pub: public_key_bytes(key),
            control_seq: seq,
            base_scene_rev: 0,
            op_id: seq,
            ops: ops.into_iter().map(|op| EditOp { op: Some(op) }).collect(),
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(key, &mut p);
        process_proposal(
            &p.encode_to_vec(),
            "local",
            "http://127.0.0.1:9",
            &sessions,
            &http_auth,
            &shared_scene,
            &live,
            &control_rate,
            &force_reseal,
            &snapshot_cache,
        )
    };

    // 1) Batch([CreateNode(parent = own_radial_root), Reparent(child = external, new_parent = predicted_next_eid)])
    //    must be rejected for both CoEditor and Privileged (no predicted-ID pull-in bypass).
    let make_create_node = |parent_entity_id: u32| alchemy_protocol::EditCreateNode {
        parent_entity_id,
        name: "Pivot".into(),
        x: 0.0,
        y: 0.0,
        z: 0.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        flags: 0,
        half_extent: 0.0,
        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
        new_entity_id: 0,
    };
    let (rej, ready) = run_ops(
        &co_a_key,
        1,
        vec![
            Op::CreateNode(make_create_node(20)),
            Op::Reparent(EditReparent {
                child_entity_id: 10,
                new_parent_entity_id: 42,
                expected_parent_entity_id: 0,
            }),
        ],
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    let (rej, ready) = run_ops(
        &host_key,
        1,
        vec![
            Op::CreateNode(make_create_node(40)),
            Op::Reparent(EditReparent {
                child_entity_id: 10,
                new_parent_entity_id: 42,
                expected_parent_entity_id: 0,
            }),
        ],
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 2) Direct apply_batch defense-in-depth also blocks CreateNode -> Reparent pull-in
    //    and rolls back the newly created node atomically.
    let direct_prop = EditProposal {
        session_pub: public_key_bytes(&co_a_key),
        control_seq: 99,
        base_scene_rev: 0,
        op_id: 99,
        ops: vec![],
        sig: vec![],
        room_id: "local".into(),
    };
    let (rej, ready) = apply_batch(
        &direct_prop,
        vec![
            BatchSubOp::CreateNode(make_create_node(20)),
            BatchSubOp::Reparent(EditReparent {
                child_entity_id: 10,
                new_parent_entity_id: 42,
                expected_parent_entity_id: 0,
            }),
        ],
        &shared_scene,
        &live,
        1,
        "co_editor_a",
        false,
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));
    {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        assert_eq!(led.parent_of(10), 0);
        assert!(!led.contains_entity(42));
    }

    // 3) Privileged CANNOT mutate EDIT_SCOPE_OWNER_SUB on its own ContextRadialRoot
    //    or any descendant (single SetField or Batch).
    let (rej, ready) = run_ops(
        &host_key,
        2,
        vec![Op::SetField(EditSetField {
            entity_id: 40,
            field_id: edit_field_id::EDIT_SCOPE_OWNER_SUB,
            value: b"co_editor_a".to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        })],
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    let (rej, ready) = run_ops(
        &host_key,
        3,
        vec![Op::SetField(EditSetField {
            entity_id: 41,
            field_id: edit_field_id::EDIT_SCOPE_OWNER_SUB,
            value: vec![],
            expected_value_hash: vec![],
            component_id: 0,
        })],
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    let (rej, ready) = run_ops(
        &host_key,
        4,
        vec![
            Op::SetField(EditSetField {
                entity_id: 40,
                field_id: edit_field_id::EDIT_SCOPE_OWNER_SUB,
                value: vec![],
                expected_value_hash: vec![],
                component_id: 0,
            }),
            Op::SetField(EditSetField {
                entity_id: 41,
                field_id: edit_field_id::NODE_NAME,
                value: alchemy_protocol::encode_node_name("Renamed")
                    .ok_or_else(|| anyhow!("encode_node_name failed"))?,
                expected_value_hash: vec![],
                component_id: 0,
            }),
        ],
    )?;
    assert!(ready.is_none());
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::AUTH));

    // 4) On a regular non-radial entity (10), Privileged is NOT blocked by ContextRadialRoot ACL
    //    (passes the ACL gate; rejected downstream only as OP_UNSUPPORTED because EDIT_SCOPE_OWNER_SUB
    //    is not in NODE_FIELD_SPECS).
    let (rej, ready) = run_ops(
        &host_key,
        5,
        vec![Op::SetField(EditSetField {
            entity_id: 10,
            field_id: edit_field_id::EDIT_SCOPE_OWNER_SUB,
            value: b"co_editor_a".to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        })],
    )?;
    assert!(ready.is_none());
    assert_eq!(
        rej.map(|c| c.reject_reason),
        Some(edit_reject::OP_UNSUPPORTED)
    );

    Ok(())
}

#[test]
fn s884_rejects_direct_edit_set_field_on_canvas_driven_box_collider() -> Result<()> {
    use alchemy_protocol::{
        edit_field_id, edit_reject, encode_component_ref, encode_f32x3, EditSetField,
    };
    use alchemy_shared_sim::{ComponentKind, PropValue};

    let live = new_shared_live_edit();
    {
        let Ok(mut led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Panel".into()));
        assert!(led
            .apply_attach_component(10, 101, ComponentKind::Canvas)
            .is_success());
        assert!(led
            .apply_attach_component(10, 102, ComponentKind::BoxCollider)
            .is_success());
    }

    let make_prop = |op_id: u64, ops: Vec<Op>| EditProposal {
        room_id: "r1".into(),
        op_id,
        control_seq: op_id,
        ops: ops.into_iter().map(|op| EditOp { op: Some(op) }).collect(),
        ..Default::default()
    };

    // 1) Bind Canvas(101).Collider -> BoxCollider(102) via EditSetField.
    let bind_f = EditSetField {
        entity_id: 10,
        field_id: edit_field_id::UI_CANVAS_COLLIDER,
        value: encode_component_ref(102).to_vec(),
        expected_value_hash: vec![],
        component_id: 101,
    };
    let (commit, ready) = apply_set_field(
        &make_prop(1, vec![Op::SetField(bind_f.clone())]),
        bind_f,
        &live,
        1,
    )?;
    assert!(ready.is_none());
    assert_eq!(commit.map(|c| c.reject_reason), Some(edit_reject::NONE));

    // 2) Direct EditSetField on driven BoxCollider(102) Size and Offset fails closed with OP_UNSUPPORTED.
    for (seq, field_id, val) in [
        (2, edit_field_id::BOX_COLLIDER_SIZE, [0.9_f32, 0.9, 0.9]),
        (3, edit_field_id::BOX_COLLIDER_OFFSET, [0.2_f32, 0.1, 0.0]),
    ] {
        let f = EditSetField {
            entity_id: 10,
            field_id,
            value: encode_f32x3(val).to_vec(),
            expected_value_hash: vec![],
            component_id: 102,
        };
        let (rej, ready) =
            apply_set_field(&make_prop(seq, vec![Op::SetField(f.clone())]), f, &live, 1)?;
        assert!(ready.is_none());
        assert_eq!(
            rej.map(|c| c.reject_reason),
            Some(edit_reject::OP_UNSUPPORTED)
        );
    }

    // 3) Batch containing EditSetField on driven BoxCollider Offset also fails closed and rolls back.
    let shared_scene = Arc::new(std::sync::RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        owner_sub: Some("host_owner".into()),
        locomotion: Default::default(),
        components: vec![],
        entry_meta: Default::default(),
    }));
    let batch_items = vec![
        BatchSubOp::SetField(EditSetField {
            entity_id: 10,
            field_id: edit_field_id::UI_CANVAS_WIDTH_M,
            value: alchemy_protocol::encode_f32(1.8).to_vec(),
            expected_value_hash: vec![],
            component_id: 101,
        }),
        BatchSubOp::SetField(EditSetField {
            entity_id: 10,
            field_id: edit_field_id::BOX_COLLIDER_OFFSET,
            value: encode_f32x3([0.5, 0.0, 0.0]).to_vec(),
            expected_value_hash: vec![],
            component_id: 102,
        }),
    ];
    let (rej, ready) = apply_batch(
        &make_prop(4, vec![]),
        batch_items,
        &shared_scene,
        &live,
        1,
        "host_owner",
        true,
    )?;
    assert!(ready.is_none());
    assert_eq!(
        rej.map(|c| c.reject_reason),
        Some(edit_reject::OP_UNSUPPORTED)
    );
    {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        assert_eq!(
            led.component_property_of(101, edit_field_id::UI_CANVAS_WIDTH_M),
            None,
            "failed batch must roll back earlier sub-ops"
        );
    }

    // 4) Unbind Canvas(101).Collider = 0 -> direct BoxCollider Size/Offset edits succeed again.
    let clear_f = EditSetField {
        entity_id: 10,
        field_id: edit_field_id::UI_CANVAS_COLLIDER,
        value: encode_component_ref(0).to_vec(),
        expected_value_hash: vec![],
        component_id: 101,
    };
    let (commit, _) = apply_set_field(
        &make_prop(5, vec![Op::SetField(clear_f.clone())]),
        clear_f,
        &live,
        1,
    )?;
    assert_eq!(commit.map(|c| c.reject_reason), Some(edit_reject::NONE));

    let size_f = EditSetField {
        entity_id: 10,
        field_id: edit_field_id::BOX_COLLIDER_SIZE,
        value: encode_f32x3([0.75, 0.5, 0.25]).to_vec(),
        expected_value_hash: vec![],
        component_id: 102,
    };
    let (commit, _) = apply_set_field(
        &make_prop(6, vec![Op::SetField(size_f.clone())]),
        size_f,
        &live,
        1,
    )?;
    assert_eq!(commit.map(|c| c.reject_reason), Some(edit_reject::NONE));
    {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        assert_eq!(
            led.component_property_of(102, edit_field_id::BOX_COLLIDER_SIZE),
            Some(&PropValue::F32x3([0.75, 0.5, 0.25]))
        );
    }

    Ok(())
}
