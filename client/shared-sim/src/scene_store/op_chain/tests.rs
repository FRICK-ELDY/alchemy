use super::*;
use crate::scene_store::OpTimestamp;

fn ts() -> OpTimestamp {
    OpTimestamp {
        lamport: 1,
        actor_id: 7,
    }
}

fn spawn(node: u32, parent: Option<u32>) -> CrdtOp {
    CrdtOp::SpawnNode {
        ts: ts(),
        node,
        parent,
    }
}

fn set_prop(node: u32, prop_key: u32, value: PropValue) -> CrdtOp {
    CrdtOp::SetProperty {
        ts: ts(),
        node,
        prop_key,
        value,
    }
}

fn hex32(h: &[u8; 32]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn digest_is_deterministic() {
    let op = spawn(10, None);
    assert_eq!(digest_crdt_op(&op), digest_crdt_op(&op));
}

#[test]
fn digest_into_matches_digest() {
    let op = spawn(10, Some(1));
    let mut buf = Vec::new();
    assert_eq!(digest_crdt_op_into(&op, &mut buf), digest_crdt_op(&op));
    // Reuse buffer.
    let again = digest_crdt_op_into(&op, &mut buf);
    assert_eq!(again, digest_crdt_op(&op));
}

#[test]
fn different_ops_diverge() {
    let a = spawn(10, None);
    let b = spawn(11, None);
    assert_ne!(digest_crdt_op(&a), digest_crdt_op(&b));
}

#[test]
fn fold_chain_from_zero_is_deterministic() {
    let zero = [0u8; 32];
    let op1 = spawn(1, None);
    let op2 = CrdtOp::MoveNode {
        ts: OpTimestamp {
            lamport: 2,
            actor_id: 7,
        },
        node: 1,
        new_parent: Some(2),
    };
    let h1 = fold_op_chain(&zero, 5, 1, &op1);
    let h2 = fold_op_chain(&h1, 5, 2, &op2);
    let h1b = fold_op_chain(&zero, 5, 1, &op1);
    let h2b = fold_op_chain(&h1b, 5, 2, &op2);
    assert_eq!(h1, h1b);
    assert_eq!(h2, h2b);
    assert_ne!(h1, zero);
    assert_ne!(h2, h1);
}

#[test]
fn different_room_seq_diverges() {
    let zero = [0u8; 32];
    let op = spawn(1, None);
    let a = fold_op_chain(&zero, 1, 1, &op);
    let b = fold_op_chain(&zero, 1, 2, &op);
    assert_ne!(a, b);
}

#[test]
fn sequenced_op_holds_folded_tip() {
    let zero = [0u8; 32];
    let op = spawn(3, Some(1));
    let tip = fold_op_chain(&zero, 9, 4, &op);
    let seq = SequencedOp {
        host_epoch: 9,
        room_seq: 4,
        op_chain_hash: tip,
        op,
    };
    assert_eq!(seq.op_chain_hash, tip);
    assert_eq!(seq.room_seq, 4);
}

#[test]
fn set_property_all_prop_value_variants_deterministic() {
    let variants = [
        PropValue::Bool(true),
        PropValue::U32(0xDEAD_BEEF),
        PropValue::F32(1.5),
        PropValue::F32(f32::from_bits(0x7FC0_0000)), // quiet NaN bit pattern
        PropValue::F32x3([1.0, -2.0, 3.5]),
        PropValue::F32x4([0.0, 1.0, 2.0, 3.0]),
        PropValue::Bytes(vec![]),
        PropValue::Bytes(vec![0, 1, 2, 255]),
        PropValue::Bytes(vec![7; 64]),
        PropValue::Blake3([0xAB; 32]),
    ];
    for (i, value) in variants.into_iter().enumerate() {
        let op = set_prop(9, i as u32, value);
        let a = digest_crdt_op(&op);
        let b = digest_crdt_op(&op);
        assert_eq!(a, b, "variant {i}");
    }
    // Distinct payloads diverge.
    let a = digest_crdt_op(&set_prop(1, 0, PropValue::Bytes(vec![1])));
    let b = digest_crdt_op(&set_prop(1, 0, PropValue::Bytes(vec![1, 0])));
    assert_ne!(a, b);
    let nan_a = digest_crdt_op(&set_prop(1, 0, PropValue::F32(f32::from_bits(0x7FC0_0000))));
    let nan_b = digest_crdt_op(&set_prop(1, 0, PropValue::F32(f32::from_bits(0x7FC0_0001))));
    assert_ne!(nan_a, nan_b, "NaN bit patterns must hash by bits");
}

/// Golden digests for op_chain v1 (wire-fix regression before PROTOCOL_PIN).
#[test]
fn golden_v1_digests() {
    let spawn_op = spawn(10, None);
    assert_eq!(
        hex32(&digest_crdt_op(&spawn_op)),
        "d24fd679168eb0e1f3b30ee0d1be4d2486cb9b134f42bff9b3de66ac81fac27f"
    );

    let set_u32 = set_prop(9, 3, PropValue::U32(42));
    assert_eq!(
        hex32(&digest_crdt_op(&set_u32)),
        "2d66381f1e668151fd9db65c95e3d9da98cca0583dfe76d10f1448f6d19e9e92"
    );

    let zero = [0u8; 32];
    assert_eq!(
        hex32(&fold_op_chain(&zero, 1, 1, &spawn_op)),
        "a5d3f908ac3c541a865dd2a14a22f10af61481d273730957fae9bf0310c5dcf0"
    );

    let mut buf = Vec::new();
    assert_eq!(
        fold_op_chain_into(&zero, 1, 1, &spawn_op, &mut buf),
        fold_op_chain(&zero, 1, 1, &spawn_op)
    );
}

#[test]
fn component_ops_digest_deterministic_and_distinct() {
    use crate::scene_store::ComponentKind;

    let attach_mat = CrdtOp::AttachComponent {
        ts: ts(),
        component_id: 100,
        owner: 10,
        kind: ComponentKind::Material,
    };
    let attach_light = CrdtOp::AttachComponent {
        ts: ts(),
        component_id: 100,
        owner: 10,
        kind: ComponentKind::Light,
    };
    let detach = CrdtOp::DetachComponent {
        ts: ts(),
        component_id: 100,
    };
    let enable_true = CrdtOp::SetComponentEnabled {
        ts: ts(),
        component_id: 100,
        enabled: true,
    };
    let enable_false = CrdtOp::SetComponentEnabled {
        ts: ts(),
        component_id: 100,
        enabled: false,
    };
    let set_prop_a = CrdtOp::SetComponentProperty {
        ts: ts(),
        component_id: 100,
        prop_key: 11,
        value: PropValue::F32(0.5),
    };
    let set_prop_b = CrdtOp::SetComponentProperty {
        ts: ts(),
        component_id: 100,
        prop_key: 11,
        value: PropValue::F32(0.75),
    };

    assert_eq!(digest_crdt_op(&attach_mat), digest_crdt_op(&attach_mat));
    assert_ne!(digest_crdt_op(&attach_mat), digest_crdt_op(&attach_light));
    assert_ne!(digest_crdt_op(&attach_mat), digest_crdt_op(&detach));
    assert_ne!(digest_crdt_op(&enable_true), digest_crdt_op(&enable_false));
    assert_ne!(digest_crdt_op(&detach), digest_crdt_op(&enable_false));
    assert_ne!(digest_crdt_op(&set_prop_a), digest_crdt_op(&set_prop_b));
    assert_ne!(digest_crdt_op(&set_prop_a), digest_crdt_op(&detach));
}

#[test]
fn entity_and_component_ref_prop_digests_are_distinct_from_u32() {
    let u32_op = CrdtOp::SetProperty {
        ts: ts(),
        node: 10,
        prop_key: 9001,
        value: PropValue::U32(42),
    };
    let eref_op = CrdtOp::SetProperty {
        ts: ts(),
        node: 10,
        prop_key: 9001,
        value: PropValue::EntityRef(42),
    };
    let cref_op = CrdtOp::SetProperty {
        ts: ts(),
        node: 10,
        prop_key: 9001,
        value: PropValue::ComponentRef(42),
    };
    assert_ne!(digest_crdt_op(&u32_op), digest_crdt_op(&eref_op));
    assert_ne!(digest_crdt_op(&eref_op), digest_crdt_op(&cref_op));
    assert_ne!(digest_crdt_op(&u32_op), digest_crdt_op(&cref_op));
}
