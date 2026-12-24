//! `LilToonMaterial` Attach / SetField / `RoomSnapshot` roundtrip and fail-closed
//! quarantine tests (s-1043).

use super::*;
use crate::live_edit::new_shared_live_edit;
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes, sign_edit_proposal};
use alchemy_protocol::{
    edit_field_id, edit_reject, encode_color_rgba, encode_component_ref, encode_f32,
    EditAttachComponent, EditOp, EditProposal, EditSetField,
};
use alchemy_shared_sim::{
    lil_toon_material_view, ComponentKind, RoomSnapshot, LILTOON_DEFAULT_SHADOW_COLOR,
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
fn lil_toon_attach_set_field_quarantine_and_snapshot_roundtrip() {
    let live = new_shared_live_edit();
    {
        let Ok(mut led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    }
    let actor = actor_id_from_sub("alice");

    // 1) Attach LilToonMaterial (discriminant 39) to entity 1.
    let attach = EditAttachComponent {
        entity_id: 1,
        component_id: 3901,
        component_kind: ComponentKind::LilToonMaterial.as_u16() as u32,
    };
    let p1 = make_proposal(1, Op::AttachComponent(attach));
    let Ok((Some(c1), None)) = apply_attach_component(&p1, attach, &live, actor) else {
        panic!("expected immediate commit for LilToonMaterial AttachComponent");
    };
    assert!(c1.accepted, "LilToonMaterial AttachComponent must succeed");

    // 2) Reject out-of-range / non-finite fields with PAYLOAD.
    for (op_id, field_id, value) in [
        (
            2u64,
            edit_field_id::LILTOON_SHADOW_BLUR,
            encode_f32(0.0).to_vec(),
        ),
        (
            3,
            edit_field_id::LILTOON_SHADOW_2ND_STRENGTH,
            encode_f32(1.5).to_vec(),
        ),
        (
            4,
            edit_field_id::LILTOON_AS_UNLIT,
            encode_f32(f32::NAN).to_vec(),
        ),
        (
            5,
            edit_field_id::LILTOON_LIGHT_MAX_LIMIT,
            encode_f32(10.5).to_vec(),
        ),
        (
            6,
            edit_field_id::LILTOON_BASE_COLOR,
            encode_color_rgba([-0.1, 1.0, 1.0, 1.0]).to_vec(),
        ),
        (
            7,
            edit_field_id::LILTOON_NORMAL_SCALE,
            encode_f32(2.5).to_vec(),
        ),
        (
            8,
            edit_field_id::LILTOON_MAIN_UV_SCALE_OFFSET,
            encode_color_rgba([1001.0, 1.0, 0.0, 0.0]).to_vec(),
        ),
        (
            9,
            edit_field_id::LILTOON_BASE_COLOR_TEX,
            vec![1, 2, 3], // invalid ComponentRef length (must be 8 bytes)
        ),
        (
            90,
            edit_field_id::LILTOON_MATCAP_BLEND_MODE,
            3u32.to_le_bytes().to_vec(), // unknown MatCap blend mode
        ),
        (
            91,
            edit_field_id::LILTOON_RIM_POWER,
            encode_f32(0.1).to_vec(), // below MIN_RIM_POWER (0.5)
        ),
        (
            92,
            edit_field_id::LILTOON_SPECULAR_STRENGTH,
            encode_f32(5.0).to_vec(), // above MAX_SPECULAR_STRENGTH (4.0)
        ),
        (
            93,
            edit_field_id::LILTOON_RENDER_MODE,
            3u32.to_le_bytes().to_vec(), // unknown render mode
        ),
        (
            94,
            edit_field_id::LILTOON_CULL_MODE,
            3u32.to_le_bytes().to_vec(), // unknown cull mode
        ),
        (
            95,
            edit_field_id::LILTOON_ALPHA_CUTOFF,
            encode_f32(1.25).to_vec(), // above 1.0
        ),
        (
            96,
            edit_field_id::LILTOON_OUTLINE_WIDTH,
            encode_f32(0.5).to_vec(), // above MAX_OUTLINE_WIDTH (0.25)
        ),
    ] {
        let sf = EditSetField {
            entity_id: 1,
            component_id: 3901,
            field_id,
            value,
            expected_value_hash: vec![],
        };
        let p = make_proposal(op_id, Op::SetField(sf.clone()));
        let Ok((Some(c), None)) = apply_set_field(&p, sf, &live, actor) else {
            panic!("expected commit reply for invalid LilToonMaterial field");
        };
        assert!(!c.accepted);
        assert_eq!(c.reject_reason, edit_reject::PAYLOAD);
    }

    // 3) Reject wrong-kind field (MATERIAL_METALLIC on LilToonMaterial) with OP_UNSUPPORTED.
    let sf_wrong = EditSetField {
        entity_id: 1,
        component_id: 3901,
        field_id: edit_field_id::MATERIAL_METALLIC,
        value: encode_f32(0.5).to_vec(),
        expected_value_hash: vec![],
    };
    let p_wrong = make_proposal(10, Op::SetField(sf_wrong.clone()));
    let Ok((Some(c_wrong), None)) = apply_set_field(&p_wrong, sf_wrong, &live, actor) else {
        panic!("expected commit reply for wrong-kind field");
    };
    assert!(!c_wrong.accepted);
    assert_eq!(c_wrong.reject_reason, edit_reject::OP_UNSUPPORTED);

    // 4) Accept valid 1st/2nd shadow, AsUnlit, lighting controls, Emissive, and s-1044 texture slots.
    for (op_id, field_id, value) in [
        (
            11u64,
            edit_field_id::LILTOON_SHADOW_2ND_STRENGTH,
            encode_f32(0.75).to_vec(),
        ),
        (
            12,
            edit_field_id::LILTOON_AS_UNLIT,
            encode_f32(0.25).to_vec(),
        ),
        (
            13,
            edit_field_id::LILTOON_EMISSIVE_RGBA,
            encode_color_rgba([0.4, 0.2, 0.8, 2.0]).to_vec(),
        ),
        (
            14,
            edit_field_id::LILTOON_BASE_COLOR_TEX,
            encode_component_ref(501).to_vec(),
        ),
        (
            15,
            edit_field_id::LILTOON_NORMAL_TEX,
            encode_component_ref(502).to_vec(),
        ),
        (
            16,
            edit_field_id::LILTOON_NORMAL_SCALE,
            encode_f32(1.25).to_vec(),
        ),
        (
            17,
            edit_field_id::LILTOON_MAIN_UV_SCALE_OFFSET,
            encode_color_rgba([2.0, 2.0, 0.5, -0.25]).to_vec(),
        ),
        (
            18,
            edit_field_id::LILTOON_RIM_DIR_MASK,
            encode_f32(0.75).to_vec(),
        ),
        (
            19,
            edit_field_id::LILTOON_MATCAP_TEX,
            encode_component_ref(506).to_vec(),
        ),
        (
            20,
            edit_field_id::LILTOON_MATCAP_BLEND_MODE,
            alchemy_protocol::matcap_blend_mode::SCREEN
                .to_le_bytes()
                .to_vec(),
        ),
        (
            21,
            edit_field_id::LILTOON_SPECULAR_STRENGTH,
            encode_f32(1.5).to_vec(),
        ),
        (
            22,
            edit_field_id::LILTOON_RENDER_MODE,
            alchemy_protocol::liltoon_render_mode::TRANSPARENT
                .to_le_bytes()
                .to_vec(),
        ),
        (
            23,
            edit_field_id::LILTOON_CULL_MODE,
            alchemy_protocol::liltoon_cull_mode::OFF
                .to_le_bytes()
                .to_vec(),
        ),
        (
            24,
            edit_field_id::LILTOON_ALPHA_CUTOFF,
            encode_f32(0.35).to_vec(),
        ),
        (
            25,
            edit_field_id::LILTOON_OUTLINE_COLOR,
            encode_color_rgba([0.2, 0.1, 0.3, 1.0]).to_vec(),
        ),
        (
            26,
            edit_field_id::LILTOON_OUTLINE_WIDTH,
            encode_f32(0.02).to_vec(),
        ),
        (
            27,
            edit_field_id::LILTOON_OUTLINE_DISTANCE_SCALE,
            encode_f32(0.6).to_vec(),
        ),
        (
            28,
            edit_field_id::LILTOON_OUTLINE_BASE_COLOR_MIX,
            encode_f32(0.5).to_vec(),
        ),
        (
            29,
            edit_field_id::LILTOON_OUTLINE_WIDTH_MASK_TEX,
            encode_component_ref(507).to_vec(),
        ),
    ] {
        let sf = EditSetField {
            entity_id: 1,
            component_id: 3901,
            field_id,
            value,
            expected_value_hash: vec![],
        };
        let p = make_proposal(op_id, Op::SetField(sf.clone()));
        let Ok((Some(c), None)) = apply_set_field(&p, sf, &live, actor) else {
            panic!("expected commit reply for valid LilToonMaterial field");
        };
        assert!(c.accepted);
    }

    // 5) RoomSnapshot wire roundtrip preserves LilToonMaterial and its fields.
    let proto = {
        let Ok(led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        RoomSnapshot::from_scene_store(led.store(), led.tip, 1, [0u8; 32]).to_proto()
    };
    let restored = RoomSnapshot::from_proto(&proto).to_scene_store();
    let Some(view) = lil_toon_material_view(&restored, 3901) else {
        panic!("expected restored LilToonMaterialView");
    };
    assert_eq!(view.shadow_color, LILTOON_DEFAULT_SHADOW_COLOR);
    assert!((view.shadow_2nd_strength - 0.75).abs() < 1e-6);
    assert!((view.as_unlit - 0.25).abs() < 1e-6);
    assert_eq!(view.emissive_rgba, [0.4, 0.2, 0.8, 2.0]);
    assert_eq!(view.base_color_tex, 501);
    assert_eq!(view.normal_tex, 502);
    assert!((view.normal_scale - 1.25).abs() < 1e-6);
    assert_eq!(view.main_uv_scale_offset, [2.0, 2.0, 0.5, -0.25]);
    assert!((view.rim_dir_mask - 0.75).abs() < 1e-6);
    assert_eq!(view.matcap_tex, 506);
    assert_eq!(
        view.matcap_blend_mode,
        alchemy_shared_sim::MatCapBlendMode::Screen
    );
    assert!((view.specular_strength - 1.5).abs() < 1e-6);
    assert_eq!(
        view.render_mode,
        alchemy_shared_sim::LilToonRenderMode::Transparent
    );
    assert_eq!(view.cull_mode, alchemy_shared_sim::LilToonCullMode::Off);
    assert!((view.alpha_cutoff - 0.35).abs() < 1e-6);
    assert_eq!(view.outline_color, [0.2, 0.1, 0.3, 1.0]);
    assert!((view.outline_width - 0.02).abs() < 1e-6);
    assert!((view.outline_distance_scale - 0.6).abs() < 1e-6);
    assert!((view.outline_base_color_mix - 0.5).abs() < 1e-6);
    assert_eq!(view.outline_width_mask_tex, 507);
}

#[test]
fn lil_toon_ops_require_edit_scene_capability() {
    use alchemy_protocol::sim_capability::{EDIT_SCENE, OPERATE_INSPECTOR};

    let live = new_shared_live_edit();
    let Ok(mut led) = live.lock() else {
        panic!("ledger lock poisoned");
    };
    assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led
        .apply_attach_component(1, 3901, ComponentKind::LilToonMaterial)
        .is_success());

    let ops = [
        OpKind::AttachComponent(EditAttachComponent {
            entity_id: 1,
            component_id: 3902,
            component_kind: ComponentKind::LilToonMaterial.as_u16() as u32,
        }),
        OpKind::SetField(EditSetField {
            entity_id: 1,
            component_id: 3901,
            field_id: edit_field_id::LILTOON_AS_UNLIT,
            value: encode_f32(0.5).to_vec(),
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
