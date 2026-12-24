//! `ShaderNode` Attach / SetField / `RoomSnapshot` roundtrip, fail-closed payload
//! quarantine, and `EDIT_SCENE` capability tests (s-1047).

use super::*;
use crate::live_edit::new_shared_live_edit;
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes, sign_edit_proposal};
use alchemy_protocol::{
    edit_field_id, edit_reject, encode_color_rgba, encode_component_ref, encode_flags,
    EditAttachComponent, EditOp, EditProposal, EditSetField,
};
use alchemy_shared_sim::{
    ComponentKind, RoomSnapshot, ShaderGraph, ShaderOp, ShaderValueType, SHADER_NODE_CONST_MAX,
};

fn make_proposal(op_id: u64, op: Op) -> EditProposal {
    let key = generate_signing_key();
    let mut p = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: op_id,
        base_scene_rev: 0,
        op_id,
        ops: vec![EditOp { op: Some(op) }],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut p);
    p
}

#[test]
fn shader_node_attach_set_field_quarantine_and_snapshot_roundtrip() {
    let live = new_shared_live_edit();
    {
        let Ok(mut led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], String::new()));
        assert!(led.note_spawn_with_parent(11, 10, 0, [1.0; 4], String::new()));
        assert!(led.note_spawn_with_parent(12, 10, 0, [1.0; 4], String::new()));
    }
    let actor = actor_id_from_sub("alice");

    // Set NODE_NAME on child Slots via SetField (single identifier convention).
    for (op_id, eid, name) in [(90u64, 11u32, "base_color"), (91, 12, "out")] {
        let sf = EditSetField {
            entity_id: eid,
            component_id: 0,
            field_id: edit_field_id::NODE_NAME,
            value: name.as_bytes().to_vec(),
            expected_value_hash: vec![],
        };
        let p = make_proposal(op_id, Op::SetField(sf.clone()));
        let Ok((None, Some(_ready))) = apply_set_field(&p, sf, &live, actor) else {
            panic!("expected ready edit for NODE_NAME on {eid}");
        };
    }

    // 1) Attach ShaderRoot (36) to 10 and ShaderNode (37) to children 11 and 12.
    for (op_id, eid, cid, kind) in [
        (1u64, 10u32, 3601u64, ComponentKind::ShaderRoot),
        (2, 11, 3701, ComponentKind::ShaderNode),
        (3, 12, 3702, ComponentKind::ShaderNode),
    ] {
        let attach = EditAttachComponent {
            entity_id: eid,
            component_id: cid,
            component_kind: kind.as_u16() as u32,
        };
        let p = make_proposal(op_id, Op::AttachComponent(attach));
        let Ok((Some(c), None)) = apply_attach_component(&p, attach, &live, actor) else {
            panic!("expected immediate commit for AttachComponent {cid}");
        };
        assert!(c.accepted, "AttachComponent {cid} must be accepted");
    }

    // 2) Reject invalid ShaderNode payloads fail-closed.
    type BadFieldCase = (u64, u32, u64, u32, Vec<u8>, u32);
    let bad_cases: &[BadFieldCase] = &[
        (
            4,
            11,
            3701,
            edit_field_id::SHADER_NODE_OP,
            encode_flags(ShaderOp::LABELS.len() as u32).to_vec(),
            edit_reject::PAYLOAD,
        ),
        (
            5,
            11,
            3701,
            edit_field_id::SHADER_NODE_VALUE_TYPE,
            encode_flags(ShaderValueType::LABELS.len() as u32).to_vec(),
            edit_reject::PAYLOAD,
        ),
        (
            6,
            11,
            3701,
            edit_field_id::SHADER_NODE_CONST_F32X4,
            encode_color_rgba([SHADER_NODE_CONST_MAX + 5.0, 0.0, 0.0, 0.0]).to_vec(),
            edit_reject::PAYLOAD,
        ),
        (
            7,
            11,
            3701,
            edit_field_id::SHADER_NODE_PARAM_RANGE,
            encode_color_rgba([5.0, 1.0, 0.0, 0.0]).to_vec(),
            edit_reject::PAYLOAD,
        ),
        // Cross-component mismatch: ShaderNode field on ShaderRoot -> OP_UNSUPPORTED
        (
            8,
            10,
            3601,
            edit_field_id::SHADER_NODE_OP,
            encode_flags(ShaderOp::Const as u32).to_vec(),
            edit_reject::OP_UNSUPPORTED,
        ),
    ];
    for (op_id, eid, cid, field_id, value, expected_reason) in bad_cases {
        let sf = EditSetField {
            entity_id: *eid,
            component_id: *cid,
            field_id: *field_id,
            value: value.clone(),
            expected_value_hash: vec![],
        };
        let p = make_proposal(*op_id, Op::SetField(sf.clone()));
        let Ok((Some(c), None)) = apply_set_field(&p, sf, &live, actor) else {
            panic!("expected commit reply for bad op {op_id}");
        };
        assert!(!c.accepted, "bad op {op_id} must be rejected");
        assert_eq!(c.reject_reason, *expected_reason);
    }

    // 3) Valid SetField calls: ParamColor "base_color" -> SurfaceOut "out".
    let valid_ops: &[(u64, u32, u64, u32, Vec<u8>)] = &[
        (
            10,
            11,
            3701,
            edit_field_id::SHADER_NODE_OP,
            encode_flags(ShaderOp::ParamColor as u32).to_vec(),
        ),
        (
            11,
            11,
            3701,
            edit_field_id::SHADER_NODE_VALUE_TYPE,
            encode_flags(ShaderValueType::Color as u32).to_vec(),
        ),
        (
            12,
            11,
            3701,
            edit_field_id::SHADER_NODE_CONST_F32X4,
            encode_color_rgba([0.9, 0.3, 0.2, 1.0]).to_vec(),
        ),
        (
            13,
            11,
            3701,
            edit_field_id::SHADER_NODE_PARAM_RANGE,
            encode_color_rgba([0.0, 1.0, 0.01, 0.0]).to_vec(),
        ),
        (
            14,
            11,
            3701,
            edit_field_id::SHADER_NODE_PARAM_U32,
            encode_flags(0).to_vec(),
        ),
        (
            15,
            11,
            3701,
            edit_field_id::SHADER_NODE_TEXTURE_REF,
            encode_component_ref(0).to_vec(),
        ),
        (
            16,
            12,
            3702,
            edit_field_id::SHADER_NODE_OP,
            encode_flags(ShaderOp::SurfaceOut as u32).to_vec(),
        ),
        (
            17,
            12,
            3702,
            edit_field_id::SHADER_NODE_VALUE_TYPE,
            encode_flags(ShaderValueType::SurfaceOutput as u32).to_vec(),
        ),
        (
            18,
            12,
            3702,
            edit_field_id::SHADER_NODE_IN_A,
            encode_component_ref(3701).to_vec(),
        ),
    ];
    for (op_id, eid, cid, field_id, value) in valid_ops {
        let sf = EditSetField {
            entity_id: *eid,
            component_id: *cid,
            field_id: *field_id,
            value: value.clone(),
            expected_value_hash: vec![],
        };
        let p = make_proposal(*op_id, Op::SetField(sf.clone()));
        let Ok((Some(c), None)) = apply_set_field(&p, sf, &live, actor) else {
            panic!("expected commit reply for valid op {op_id}");
        };
        assert!(c.accepted, "valid op {op_id} must be accepted");
    }

    // 4) RoomSnapshot wire roundtrip preserves ShaderRoot + ShaderNode DAG and ParamSchema.
    let proto = {
        let Ok(led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        RoomSnapshot::from_scene_store(led.store(), led.tip, 1, [0u8; 32]).to_proto()
    };
    let restored = RoomSnapshot::from_proto(&proto).to_scene_store();
    let Some(graph) = ShaderGraph::from_scene_store(&restored, 3601) else {
        panic!("expected restored ShaderGraph");
    };
    assert!(graph.is_valid(), "unexpected errors: {:?}", graph.errors);
    assert_eq!(graph.nodes.len(), 2);
    assert_eq!(graph.param_schema.params.len(), 1);
    assert_eq!(graph.param_schema.params[0].name, "base_color");
    assert_eq!(
        graph.param_schema.params[0].default_value,
        [0.9, 0.3, 0.2, 1.0]
    );
}

#[test]
fn shader_node_requires_edit_scene_capability() {
    use alchemy_protocol::sim_capability::{EDIT_SCENE, OPERATE_INSPECTOR};

    let live = new_shared_live_edit();
    let Ok(mut led) = live.lock() else {
        panic!("ledger lock poisoned");
    };
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "MyShader".into()));
    assert!(led.note_spawn_with_parent(11, 10, 0, [1.0; 4], "p".into()));
    assert!(led
        .apply_attach_component(10, 3601, ComponentKind::ShaderRoot)
        .is_success());
    assert!(led
        .apply_attach_component(11, 3701, ComponentKind::ShaderNode)
        .is_success());

    let ops = [
        OpKind::AttachComponent(EditAttachComponent {
            entity_id: 11,
            component_id: 3702,
            component_kind: ComponentKind::ShaderNode.as_u16() as u32,
        }),
        OpKind::SetField(EditSetField {
            entity_id: 11,
            component_id: 3701,
            field_id: edit_field_id::SHADER_NODE_OP,
            value: encode_flags(ShaderOp::ParamFloat as u32).to_vec(),
            expected_value_hash: vec![],
        }),
        OpKind::SetField(EditSetField {
            entity_id: 11,
            component_id: 3701,
            field_id: edit_field_id::SHADER_NODE_IN_A,
            value: encode_component_ref(3701).to_vec(),
            expected_value_hash: vec![],
        }),
    ];

    for (idx, op) in ops.iter().enumerate() {
        assert!(
            !acl::edit_caps_allow_op_locked(0, op, &led),
            "empty capability must be denied for op #{idx}"
        );
        assert!(
            !acl::edit_caps_allow_op_locked(OPERATE_INSPECTOR, op, &led),
            "OPERATE_INSPECTOR alone must be denied for op #{idx}"
        );
        assert!(
            acl::edit_caps_allow_op_locked(EDIT_SCENE, op, &led),
            "EDIT_SCENE must be allowed for op #{idx}"
        );
    }
}
