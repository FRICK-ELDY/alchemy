//! Integration tests for `SpatialLens` dynamic Inspector UI generation, horizontal scrub/commit,
//! and `s-905` Texture2D reference binding for Dual-AST `Material` parameters (s-1050).

#![forbid(unsafe_code)]

use std::sync::Arc;

use alchemy_client_core::pending_edits::PendingEditOverlay;
use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    ComponentKind, CrdtOp, DynamicParamValue, MaterialDynamicParams, OpTimestamp, PropValue,
    SceneStore, ShaderMode, ShaderOp, ShaderValueType,
};

use super::super::binding::{
    dynamic_shader_param_binding, dynamic_shader_tex_binding, COMP_FIELD_SUB_CLEAR,
    COMP_FIELD_SUB_PRIMARY,
};
use super::super::frame_view::FrameViewPair;
use super::layout::build_lens_view;
use super::state::{
    is_inspector_scalar_binding, GrabbedRefPayload, HeldRefGrab, InspectorAction, SpatialLensState,
};
use crate::sync::epoch_view::EpochViewState;
use crate::system_ui::paint::AdaptedLayout;

fn build_dual_ast_inspector_scene() -> SceneStore {
    let mut store = SceneStore::new();
    let ts = OpTimestamp::new(1, 1);

    // Entity 1: Material (cid 100) referencing ShaderRoot (cid 200) on Entity 2.
    // Entity 3: Texture2D (cid 400) for s-905 texture binding test.
    for node in [1u32, 2, 3] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                node,
                parent: None,
                ts,
            })
            .is_success());
    }
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 1,
            component_id: 100,
            kind: ComponentKind::Material,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 2,
            component_id: 200,
            kind: ComponentKind::ShaderRoot,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 3,
            component_id: 400,
            kind: ComponentKind::Texture2D,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 100,
            prop_key: edit_field_id::MATERIAL_SHADER_REF,
            value: PropValue::ComponentRef(200),
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 200,
            prop_key: edit_field_id::SHADER_ROOT_MODE,
            value: PropValue::U32(ShaderMode::DualAst as u32),
            ts,
        })
        .is_success());

    // Child ShaderNodes under Entity 2:
    // - param `base_tint` (Color, param_idx 0)
    // - param `gain` (Float, param_idx 1, range [0.0, 2.0, 0.05, 0.0])
    // - param `uv_st` (Vec4, param_idx 2)
    // - tex `albedo_tex` (Texture2D, tex_idx 0)
    // - SurfaceOut
    let ts2 = OpTimestamp::new(2, 1);
    for (node, cid, name, op, vtype) in [
        (
            10u32,
            300u64,
            "base_tint",
            ShaderOp::ParamColor,
            ShaderValueType::Color,
        ),
        (
            11,
            301,
            "gain",
            ShaderOp::ParamFloat,
            ShaderValueType::Float,
        ),
        (12, 302, "uv_st", ShaderOp::ParamVec4, ShaderValueType::Vec4),
        (
            13,
            303,
            "albedo_tex",
            ShaderOp::ParamTexture,
            ShaderValueType::Texture2D,
        ),
        (
            14,
            304,
            "surface_out",
            ShaderOp::SurfaceOut,
            ShaderValueType::SurfaceOutput,
        ),
    ] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                node,
                parent: Some(2),
                ts: ts2,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetProperty {
                node,
                prop_key: edit_field_id::NODE_NAME,
                value: PropValue::Bytes(name.as_bytes().to_vec()),
                ts: ts2,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner: node,
                component_id: cid,
                kind: ComponentKind::ShaderNode,
                ts: ts2,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::SHADER_NODE_OP,
                value: PropValue::U32(op as u32),
                ts: ts2,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::SHADER_NODE_VALUE_TYPE,
                value: PropValue::U32(vtype as u32),
                ts: ts2,
            })
            .is_success());
    }
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 300,
            prop_key: edit_field_id::SHADER_NODE_CONST_F32X4,
            value: PropValue::F32x4([0.5, 0.5, 0.5, 1.0]),
            ts: ts2,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 301,
            prop_key: edit_field_id::SHADER_NODE_CONST_F32X4,
            value: PropValue::F32x4([0.5, 0.0, 0.0, 0.0]),
            ts: ts2,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 301,
            prop_key: edit_field_id::SHADER_NODE_PARAM_RANGE,
            value: PropValue::F32x4([0.0, 2.0, 0.05, 0.0]),
            ts: ts2,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 302,
            prop_key: edit_field_id::SHADER_NODE_CONST_F32X4,
            value: PropValue::F32x4([1.0, 1.0, 0.0, 0.0]),
            ts: ts2,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 304,
            prop_key: edit_field_id::SHADER_NODE_IN_A,
            value: PropValue::ComponentRef(300),
            ts: ts2,
        })
        .is_success());

    store
}

#[test]
fn inspector_generates_dynamic_shader_param_rows_and_commits_scrub_and_texture_ref() {
    let store = build_dual_ast_inspector_scene();
    let frame = FrameViewPair::new(None, Arc::new(store));
    let pending = PendingEditOverlay::default();
    let epoch = EpochViewState::new();

    let mut state = SpatialLensState {
        visible: true,
        selected_entity_id: Some(1),
        height_px: 960.0,
        ..SpatialLensState::default()
    };

    // 1) Packed Inspector layout contains bindings for Color, Float, Vec4, and Texture2D rows.
    let mut layout = AdaptedLayout::default();
    let _ = build_lens_view(&mut layout, &mut state, &frame, &pending, &epoch);
    let b_color_r = dynamic_shader_param_binding(0, 0, 0);
    let b_gain = dynamic_shader_param_binding(0, 1, 0);
    let b_uv_w = dynamic_shader_param_binding(0, 2, 3);
    let b_tex_primary = dynamic_shader_tex_binding(0, 0, COMP_FIELD_SUB_PRIMARY);
    let b_tex_clear = dynamic_shader_tex_binding(0, 0, COMP_FIELD_SUB_CLEAR);

    for (label, b) in [
        ("base_tint.R", b_color_r),
        ("gain", b_gain),
        ("uv_st.W", b_uv_w),
        ("albedo_tex.primary", b_tex_primary),
        ("albedo_tex.clear", b_tex_clear),
    ] {
        assert!(
            layout.paint.prims.iter().any(|p| p.key.0 == b),
            "expected dynamic shader param hit target for `{label}` (binding {b:#x})"
        );
    }
    assert!(is_inspector_scalar_binding(b_color_r));
    assert!(is_inspector_scalar_binding(b_gain));
    assert!(is_inspector_scalar_binding(b_uv_w));
    assert!(!is_inspector_scalar_binding(b_tex_primary));

    // 2) Scrub `gain` Float param and release -> commits encoded MATERIAL_DYNAMIC_PARAMS.
    let base_gain = state.scalar_value_for_binding(b_gain, &frame, &pending, &epoch);
    assert_eq!(base_gain, Some(0.5));
    assert!(state.apply_scalar_drag_for_binding(b_gain, &frame, &pending, 0.5, 0.0, 10.0));
    let Some(InspectorAction::SetComponentField {
        entity_id,
        component_id,
        field_id,
        value: PropValue::Bytes(packed_gain),
    }) = state.finish_scalar_drag(&epoch)
    else {
        panic!("expected SetComponentField(MATERIAL_DYNAMIC_PARAMS) on gain scrub release");
    };
    assert_eq!(entity_id, 1);
    assert_eq!(component_id, 100);
    assert_eq!(field_id, edit_field_id::MATERIAL_DYNAMIC_PARAMS);
    let Ok(decoded_gain) = MaterialDynamicParams::decode(&packed_gain) else {
        panic!("committed dynamic params bytes must decode");
    };
    assert_eq!(
        decoded_gain.get("gain"),
        Some(DynamicParamValue::Float(1.0))
    );

    // 3) s-905 Texture2D ComponentRef grab application:
    //    - Wrong role (Material cid 100) fails closed (None).
    //    - Valid Texture2D (cid 400) binds `albedo_tex => TextureRef(400)`.
    let wrong_held = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 1,
            component_id: 100,
            kind: ComponentKind::Material,
        },
        source_slot_entity_id: None,
    };
    assert_eq!(
        state.try_apply_held_ref_at_binding_with_pending(
            b_tex_primary,
            wrong_held,
            &frame,
            &pending
        ),
        None
    );

    let tex_held = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 3,
            component_id: 400,
            kind: ComponentKind::Texture2D,
        },
        source_slot_entity_id: None,
    };
    let Some(InspectorAction::SetComponentField {
        entity_id: tex_eid,
        component_id: tex_mat_cid,
        field_id: tex_fid,
        value: PropValue::Bytes(packed_tex),
    }) =
        state.try_apply_held_ref_at_binding_with_pending(b_tex_primary, tex_held, &frame, &pending)
    else {
        panic!("expected SetComponentField on valid Texture2D s-905 bind");
    };
    assert_eq!(tex_eid, 1);
    assert_eq!(tex_mat_cid, 100);
    assert_eq!(tex_fid, edit_field_id::MATERIAL_DYNAMIC_PARAMS);
    let Ok(decoded_tex) = MaterialDynamicParams::decode(&packed_tex) else {
        panic!("committed texture bind bytes must decode");
    };
    assert_eq!(
        decoded_tex.get("albedo_tex"),
        Some(DynamicParamValue::TextureRef(400))
    );

    // 4) Clear button removes `albedo_tex` override when default is 0.
    let (consumed, clear_action) =
        state.handle_click_with_held_ref(b_tex_clear, &frame, &pending, &epoch, None);
    assert!(consumed);
    let Some(InspectorAction::SetComponentField {
        field_id: clear_fid,
        value: PropValue::Bytes(cleared_bytes),
        ..
    }) = clear_action
    else {
        panic!("expected SetComponentField on Clear button click");
    };
    assert_eq!(clear_fid, edit_field_id::MATERIAL_DYNAMIC_PARAMS);
    assert!(cleared_bytes.is_empty());
}
