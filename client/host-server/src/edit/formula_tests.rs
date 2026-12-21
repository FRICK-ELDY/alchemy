//! Host edit quarantine tests for `FormulaRoot` / `FormulaNode` Attach, SetField
//! fail-closed validation, and RoomSnapshot / Save record roundtrip (s-909).

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{
    edit_field_id, edit_reject, encode_bool_u8, encode_color_rgba, encode_component_ref,
    encode_entity_ref, encode_flags, EditAttachComponent, EditOp, EditProposal, EditSetField,
};
use alchemy_shared_sim::{
    ComponentKind, FormulaFieldChannel, FormulaGraph, FormulaOp, FormulaValueType, PropValue,
    ALL_COMPONENT_SPECS, FORMULA_NODE_CONST_MAX, FORMULA_NODE_FIELD_ID_MAX,
};

use super::{apply_attach_component, apply_set_field};
use crate::live_edit::{new_shared_live_edit, SharedLiveEdit};

fn test_live_edit_with_formula_hierarchy() -> SharedLiveEdit {
    let live = new_shared_live_edit();
    {
        let Ok(mut led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], String::new()));
        assert!(led.note_spawn_with_parent(11, 10, 0, [1.0; 4], String::new()));
    }
    live
}

fn make_proposal(seq: u64, ops: Vec<Op>) -> EditProposal {
    EditProposal {
        room_id: "r-s909".into(),
        op_id: seq,
        control_seq: seq,
        ops: ops.into_iter().map(|op| EditOp { op: Some(op) }).collect(),
        ..Default::default()
    }
}

#[test]
fn formula_attach_set_field_fail_closed_and_room_snapshot_roundtrip() -> anyhow::Result<()> {
    let live = test_live_edit_with_formula_hierarchy();

    // 1) Attach FormulaRoot(31) to entity 10 and FormulaNode(32) to child 11.
    for (seq, eid, cid, kind) in [
        (1u64, 10u32, 100u64, ComponentKind::FormulaRoot as u32),
        (2, 11, 101, ComponentKind::FormulaNode as u32),
    ] {
        let attach = EditAttachComponent {
            entity_id: eid,
            component_id: cid,
            component_kind: kind,
        };
        let (commit, ready) = apply_attach_component(
            &make_proposal(seq, vec![Op::AttachComponent(attach)]),
            attach,
            &live,
            1,
        )?;
        assert!(ready.is_none());
        assert_eq!(commit.map(|c| c.reject_reason), Some(edit_reject::NONE));
    }

    // Unknown ComponentKind (one past the highest registered kind) fails closed with PAYLOAD.
    let unknown_kind = ALL_COMPONENT_SPECS
        .iter()
        .map(|s| u32::from(s.kind.as_u16()))
        .max()
        .unwrap_or(0)
        + 1;
    let bad_attach = EditAttachComponent {
        entity_id: 10,
        component_id: 102,
        component_kind: unknown_kind,
    };
    let (rej, _) = apply_attach_component(
        &make_proposal(3, vec![Op::AttachComponent(bad_attach)]),
        bad_attach,
        &live,
        1,
    )?;
    assert_eq!(rej.map(|c| c.reject_reason), Some(edit_reject::PAYLOAD));

    // 2) Valid SetField calls across FormulaRoot and FormulaNode fields.
    let valid_sets: Vec<(u32, u64, u32, Vec<u8>)> = vec![
        (
            10,
            100,
            edit_field_id::FORMULA_ROOT_UNPACKED,
            encode_bool_u8(true).to_vec(),
        ),
        (
            10,
            100,
            edit_field_id::FORMULA_ROOT_ENABLED,
            encode_bool_u8(true).to_vec(),
        ),
        (
            10,
            100,
            edit_field_id::FORMULA_ROOT_SCHEMA_VERSION,
            encode_flags(1).to_vec(),
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_OP,
            encode_flags(FormulaOp::Lerp as u32).to_vec(),
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_VALUE_TYPE,
            encode_flags(FormulaValueType::Vec3 as u32).to_vec(),
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_IN_A,
            encode_component_ref(501).to_vec(),
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_IN_B,
            encode_component_ref(502).to_vec(),
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_IN_C,
            encode_component_ref(503).to_vec(),
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_IMPULSE_IN,
            encode_component_ref(504).to_vec(),
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
            encode_entity_ref(10).to_vec(),
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID,
            encode_flags(edit_field_id::SLIDER_VALUE).to_vec(),
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_TARGET_ENTITY,
            encode_entity_ref(11).to_vec(),
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
            encode_component_ref(600).to_vec(),
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
            encode_flags(edit_field_id::LIGHT_COLOR_RGBA).to_vec(),
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_FIELD_CHANNEL,
            encode_flags(FormulaFieldChannel::W as u32).to_vec(),
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_CONST_F32X4,
            encode_color_rgba([1.0, 2.0, 3.0, 4.0]).to_vec(),
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_CONST_U32,
            encode_flags(77).to_vec(),
        ),
    ];
    let mut seq = 10u64;
    for (eid, cid, fid, val) in valid_sets {
        seq += 1;
        let f = EditSetField {
            entity_id: eid,
            component_id: cid,
            field_id: fid,
            value: val,
            expected_value_hash: vec![],
        };
        let (commit, ready) = apply_set_field(
            &make_proposal(seq, vec![Op::SetField(f.clone())]),
            f,
            &live,
            1,
        )?;
        assert!(ready.is_none());
        assert_eq!(
            commit.map(|c| c.reject_reason),
            Some(edit_reject::NONE),
            "expected field_id={fid} to succeed"
        );
    }

    // 3) Fail-closed rejections: out-of-range, non-finite, unknown enum, wrong component band, node-level.
    let bad_payload_cases: Vec<(u32, u64, u32, Vec<u8>, u32)> = vec![
        // Unknown schema_version (2) -> PAYLOAD
        (
            10,
            100,
            edit_field_id::FORMULA_ROOT_SCHEMA_VERSION,
            encode_flags(2).to_vec(),
            edit_reject::PAYLOAD,
        ),
        // Unknown FormulaOp -> PAYLOAD
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_OP,
            encode_flags(999).to_vec(),
            edit_reject::PAYLOAD,
        ),
        // Unknown FormulaValueType -> PAYLOAD
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_VALUE_TYPE,
            encode_flags(99).to_vec(),
            edit_reject::PAYLOAD,
        ),
        // Unknown FormulaFieldChannel -> PAYLOAD
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_FIELD_CHANNEL,
            encode_flags(5).to_vec(),
            edit_reject::PAYLOAD,
        ),
        // Source/Target field ID above FORMULA_NODE_FIELD_ID_MAX -> PAYLOAD
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID,
            encode_flags(FORMULA_NODE_FIELD_ID_MAX + 1).to_vec(),
            edit_reject::PAYLOAD,
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
            encode_flags(FORMULA_NODE_FIELD_ID_MAX + 1).to_vec(),
            edit_reject::PAYLOAD,
        ),
        // Non-finite / out-of-range Const F32x4 -> PAYLOAD
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_CONST_F32X4,
            encode_color_rgba([f32::NAN, 0.0, 0.0, 0.0]).to_vec(),
            edit_reject::PAYLOAD,
        ),
        (
            11,
            101,
            edit_field_id::FORMULA_NODE_CONST_F32X4,
            encode_color_rgba([FORMULA_NODE_CONST_MAX + 10.0, 0.0, 0.0, 0.0]).to_vec(),
            edit_reject::PAYLOAD,
        ),
        // Cross-component field mismatch (FormulaNode field on FormulaRoot) -> OP_UNSUPPORTED
        (
            10,
            100,
            edit_field_id::FORMULA_NODE_OP,
            encode_flags(0).to_vec(),
            edit_reject::OP_UNSUPPORTED,
        ),
        // Node-level SetField (component_id == 0) for Formula band -> OP_UNSUPPORTED
        (
            10,
            0,
            edit_field_id::FORMULA_ROOT_UNPACKED,
            encode_bool_u8(false).to_vec(),
            edit_reject::OP_UNSUPPORTED,
        ),
    ];
    for (eid, cid, fid, val, expected_reject) in bad_payload_cases {
        seq += 1;
        let f = EditSetField {
            entity_id: eid,
            component_id: cid,
            field_id: fid,
            value: val,
            expected_value_hash: vec![],
        };
        let (rej, ready) = apply_set_field(
            &make_proposal(seq, vec![Op::SetField(f.clone())]),
            f,
            &live,
            1,
        )?;
        assert!(ready.is_none());
        assert_eq!(
            rej.map(|c| c.reject_reason),
            Some(expected_reject),
            "field_id={fid} cid={cid} must reject with {expected_reject}"
        );
    }

    // 4) RoomSnapshot and Save component records roundtrip.
    let (snap, exported_records) = {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        (led.room_snapshot(), led.export_component_records())
    };
    let restored_store = snap.to_scene_store();
    let graph = FormulaGraph::from_scene_store(&restored_store);
    assert_eq!(graph.roots.len(), 1);
    assert!(graph.roots[0].unpacked);
    assert_eq!(graph.nodes.len(), 1);
    assert_eq!(graph.nodes[0].op, FormulaOp::Lerp);
    assert_eq!(graph.nodes[0].value_type, FormulaValueType::Vec3);
    assert_eq!(graph.nodes[0].field_channel, FormulaFieldChannel::W);
    assert_eq!(graph.nodes[0].in_a, 501);
    assert_eq!(graph.nodes[0].in_b, 502);
    assert_eq!(graph.nodes[0].in_c, 503);

    // Seed into a fresh LiveEditLedger from exported Save records and verify roundtrip.
    let fresh = test_live_edit_with_formula_hierarchy();
    {
        let Ok(mut led) = fresh.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        led.seed_components(&exported_records);
        assert_eq!(
            led.component_property_of(101, edit_field_id::FORMULA_NODE_CONST_U32),
            Some(&PropValue::U32(77))
        );
        assert_eq!(
            led.component_property_of(100, edit_field_id::FORMULA_ROOT_UNPACKED),
            Some(&PropValue::Bool(true))
        );
    }

    Ok(())
}
