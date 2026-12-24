//! `ShaderRoot` & `MATERIAL_SHADER_REF` Attach / SetField / `RoomSnapshot` roundtrip
//! and fail-closed quarantine tests (s-1041).

use super::*;
use crate::live_edit::new_shared_live_edit;
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes, sign_edit_proposal};
use alchemy_protocol::{
    edit_field_id, edit_reject, encode_bool_u8, encode_component_ref, shader_mode,
    EditAttachComponent, EditOp, EditProposal, EditSetField,
};
use alchemy_shared_sim::{
    shader_asset_view, ComponentKind, DynamicParamValue, MaterialDynamicParams, RoomSnapshot,
    ShaderAssetView, ShaderMode, SHADER_ROOT_SCHEMA_VERSION_V1,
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
fn shader_root_and_material_shader_ref_attach_set_field_and_snapshot_roundtrip() {
    let live = new_shared_live_edit();
    {
        let Ok(mut led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    }
    let actor = actor_id_from_sub("alice");

    // 1) Attach ShaderRoot (discriminant 36) to entity 1 and Material (discriminant 1) to entity 2.
    let attach_shader = EditAttachComponent {
        entity_id: 1,
        component_id: 3601,
        component_kind: ComponentKind::ShaderRoot.as_u16() as u32,
    };
    let p1 = make_proposal(1, Op::AttachComponent(attach_shader));
    let Ok((Some(c1), None)) = apply_attach_component(&p1, attach_shader, &live, actor) else {
        panic!("expected immediate commit for ShaderRoot AttachComponent");
    };
    assert!(c1.accepted, "ShaderRoot AttachComponent must be accepted");

    let attach_mat = EditAttachComponent {
        entity_id: 2,
        component_id: 3602,
        component_kind: ComponentKind::Material.as_u16() as u32,
    };
    let p2 = make_proposal(2, Op::AttachComponent(attach_mat));
    let Ok((Some(c2), None)) = apply_attach_component(&p2, attach_mat, &live, actor) else {
        panic!("expected immediate commit for Material AttachComponent");
    };
    assert!(c2.accepted, "Material AttachComponent must be accepted");

    // 2) Reject out-of-range SHADER_ROOT_MODE (3) and invalid SHADER_ROOT_SCHEMA_VERSION (0, 2) with PAYLOAD.
    for (op_id, field_id, bad_val) in [
        (3u64, edit_field_id::SHADER_ROOT_MODE, 3u32),
        (4, edit_field_id::SHADER_ROOT_SCHEMA_VERSION, 0u32),
        (5, edit_field_id::SHADER_ROOT_SCHEMA_VERSION, 2u32),
    ] {
        let sf_bad = EditSetField {
            entity_id: 1,
            component_id: 3601,
            field_id,
            value: bad_val.to_le_bytes().to_vec(),
            expected_value_hash: vec![],
        };
        let p_bad = make_proposal(op_id, Op::SetField(sf_bad.clone()));
        let Ok((Some(c_bad), None)) = apply_set_field(&p_bad, sf_bad, &live, actor) else {
            panic!("expected commit reply for invalid ShaderRoot field");
        };
        assert!(!c_bad.accepted);
        assert_eq!(c_bad.reject_reason, edit_reject::PAYLOAD);
    }

    // Reject malformed MATERIAL_SHADER_REF (non-8-byte payload) with PAYLOAD.
    let sf_bad_ref = EditSetField {
        entity_id: 2,
        component_id: 3602,
        field_id: edit_field_id::MATERIAL_SHADER_REF,
        value: vec![1, 2, 3, 4],
        expected_value_hash: vec![],
    };
    let p_bad_ref = make_proposal(6, Op::SetField(sf_bad_ref.clone()));
    let Ok((Some(c_bad_ref), None)) = apply_set_field(&p_bad_ref, sf_bad_ref, &live, actor) else {
        panic!("expected commit reply for malformed MATERIAL_SHADER_REF");
    };
    assert!(!c_bad_ref.accepted);
    assert_eq!(c_bad_ref.reject_reason, edit_reject::PAYLOAD);

    // 3) Set valid ShaderRoot fields (Mode = lilToon, Unpacked = true, SchemaVersion = 1).
    for (op_id, field_id, value) in [
        (
            7u64,
            edit_field_id::SHADER_ROOT_MODE,
            shader_mode::LIL_TOON.to_le_bytes().to_vec(),
        ),
        (
            8,
            edit_field_id::SHADER_ROOT_UNPACKED,
            encode_bool_u8(true).to_vec(),
        ),
        (
            9,
            edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
            SHADER_ROOT_SCHEMA_VERSION_V1.to_le_bytes().to_vec(),
        ),
    ] {
        let sf = EditSetField {
            entity_id: 1,
            component_id: 3601,
            field_id,
            value,
            expected_value_hash: vec![],
        };
        let p = make_proposal(op_id, Op::SetField(sf.clone()));
        let Ok((Some(c), None)) = apply_set_field(&p, sf, &live, actor) else {
            panic!("expected commit reply for valid ShaderRoot field");
        };
        assert!(c.accepted);
    }

    // 4) Bind Material.ShaderRef = 3601.
    let sf_ref = EditSetField {
        entity_id: 2,
        component_id: 3602,
        field_id: edit_field_id::MATERIAL_SHADER_REF,
        value: encode_component_ref(3601).to_vec(),
        expected_value_hash: vec![],
    };
    let p_ref = make_proposal(10, Op::SetField(sf_ref.clone()));
    let Ok((Some(c_ref), None)) = apply_set_field(&p_ref, sf_ref, &live, actor) else {
        panic!("expected commit reply for valid MATERIAL_SHADER_REF");
    };
    assert!(c_ref.accepted);

    // 5) RoomSnapshot wire roundtrip preserves ShaderRoot and MATERIAL_SHADER_REF.
    let proto = {
        let Ok(led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        RoomSnapshot::from_scene_store(led.store(), led.tip, 1, [0u8; 32]).to_proto()
    };
    let restored_store = RoomSnapshot::from_proto(&proto).to_scene_store();
    assert_eq!(
        shader_asset_view(&restored_store, 3601),
        Some(ShaderAssetView {
            mode: ShaderMode::LilToon,
            unpacked: true,
            schema_version: SHADER_ROOT_SCHEMA_VERSION_V1,
        })
    );
    assert_eq!(
        restored_store.component_property(3602, edit_field_id::MATERIAL_SHADER_REF),
        Some(&PropValue::ComponentRef(3601))
    );
}

#[test]
fn shader_root_and_material_shader_ref_require_edit_scene_capability() {
    use alchemy_protocol::sim_capability::{EDIT_SCENE, OPERATE_INSPECTOR};

    let live = new_shared_live_edit();
    let Ok(mut led) = live.lock() else {
        panic!("ledger lock poisoned");
    };
    assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led
        .apply_attach_component(1, 3601, ComponentKind::ShaderRoot)
        .is_success());
    assert!(led
        .apply_attach_component(2, 3602, ComponentKind::Material)
        .is_success());

    let ops = [
        OpKind::AttachComponent(EditAttachComponent {
            entity_id: 1,
            component_id: 3603,
            component_kind: ComponentKind::ShaderRoot.as_u16() as u32,
        }),
        OpKind::SetField(EditSetField {
            entity_id: 1,
            component_id: 3601,
            field_id: edit_field_id::SHADER_ROOT_MODE,
            value: shader_mode::LIL_TOON.to_le_bytes().to_vec(),
            expected_value_hash: vec![],
        }),
        OpKind::SetField(EditSetField {
            entity_id: 2,
            component_id: 3602,
            field_id: edit_field_id::MATERIAL_SHADER_REF,
            value: encode_component_ref(3601).to_vec(),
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

#[test]
fn material_dynamic_params_set_field_validation_and_snapshot_roundtrip() {
    let live = new_shared_live_edit();
    {
        let Ok(mut led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led
            .apply_attach_component(1, 3601, ComponentKind::Material)
            .is_success());
        assert!(led
            .apply_attach_component(1, 3602, ComponentKind::ShaderRoot)
            .is_success());
    }
    let actor = actor_id_from_sub("alice");

    // 1) Reject malformed binary pack and oversized payload with PAYLOAD.
    for (op_id, bad_bytes) in [
        (100u64, b"NOT_ADPM".to_vec()),
        (
            101,
            vec![0u8; alchemy_protocol::MAX_MATERIAL_DYNAMIC_PARAMS_BYTES + 1],
        ),
    ] {
        let sf = EditSetField {
            entity_id: 1,
            component_id: 3601,
            field_id: edit_field_id::MATERIAL_DYNAMIC_PARAMS,
            value: bad_bytes,
            expected_value_hash: vec![],
        };
        let p = make_proposal(op_id, Op::SetField(sf.clone()));
        let Ok((Some(c), None)) = apply_set_field(&p, sf, &live, actor) else {
            panic!("expected commit reply for invalid MATERIAL_DYNAMIC_PARAMS");
        };
        assert!(!c.accepted);
        assert_eq!(c.reject_reason, edit_reject::PAYLOAD);
    }

    // 2) Reject applying MATERIAL_DYNAMIC_PARAMS to non-Material component (ShaderRoot) with OP_UNSUPPORTED.
    let sf_wrong_kind = EditSetField {
        entity_id: 1,
        component_id: 3602,
        field_id: edit_field_id::MATERIAL_DYNAMIC_PARAMS,
        value: vec![],
        expected_value_hash: vec![],
    };
    let p_wrong = make_proposal(102, Op::SetField(sf_wrong_kind.clone()));
    let Ok((Some(c_wrong), None)) = apply_set_field(&p_wrong, sf_wrong_kind, &live, actor) else {
        panic!("expected commit reply for wrong component kind");
    };
    assert!(!c_wrong.accepted);
    assert_eq!(c_wrong.reject_reason, edit_reject::OP_UNSUPPORTED);

    // 3) Accept canonical pack and preserve across RoomSnapshot roundtrip.
    let mut params = MaterialDynamicParams::new();
    assert!(params
        .set("roughness", DynamicParamValue::Float(0.25))
        .is_ok());
    assert!(params
        .set("tint", DynamicParamValue::Color([0.9, 0.2, 0.1, 1.0]))
        .is_ok());
    assert!(params
        .set("albedo_tex", DynamicParamValue::TextureRef(9001))
        .is_ok());
    let Ok(encoded) = params.encode() else {
        panic!("encoding valid MaterialDynamicParams must succeed");
    };
    let sf_ok = EditSetField {
        entity_id: 1,
        component_id: 3601,
        field_id: edit_field_id::MATERIAL_DYNAMIC_PARAMS,
        value: encoded.clone(),
        expected_value_hash: vec![],
    };
    let p_ok = make_proposal(103, Op::SetField(sf_ok.clone()));
    let Ok((Some(c_ok), None)) = apply_set_field(&p_ok, sf_ok, &live, actor) else {
        panic!("expected commit reply for valid MATERIAL_DYNAMIC_PARAMS");
    };
    assert!(c_ok.accepted);

    let proto = {
        let Ok(led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        RoomSnapshot::from_scene_store(led.store(), led.tip, 1, [0u8; 32]).to_proto()
    };
    let restored = RoomSnapshot::from_proto(&proto).to_scene_store();
    assert_eq!(
        restored.component_property(3601, edit_field_id::MATERIAL_DYNAMIC_PARAMS),
        Some(&PropValue::Bytes(encoded))
    );
}
