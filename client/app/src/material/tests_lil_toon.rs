//! `LilToonMaterial` 1st/2nd shadow, `AsUnlit`, lighting controls, Emission committed /
//! pending / draft scrub reflection, and `ShaderRoot` routing tests (s-1043).

use super::{EntityMaterialSlot, MaterialTableCpu};
use crate::spatial_lens::frame_view::InspectorDraft;
use alchemy_client_core::pending_edits::{PendingEditOp, PendingEditOverlay};
use alchemy_protocol::{edit_field_id, shader_mode};
use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

fn spawn_mesh_renderer_with_lil_toon() -> SceneStore {
    let mut store = SceneStore::new();
    let ts = OpTimestamp::new(1, 1);
    // Entity 1: draw target with MeshRenderer -> LilToonMaterial(3901) on Entity 2
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 1,
            parent: None,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 1,
            component_id: 100,
            kind: ComponentKind::MeshRenderer,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 100,
            prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
            value: PropValue::ComponentRef(3901),
            ts,
        })
        .is_success());

    // Entity 2: shared LilToonMaterial(3901)
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 2,
            parent: None,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 2,
            component_id: 3901,
            kind: ComponentKind::LilToonMaterial,
            ts,
        })
        .is_success());

    store
}

#[test]
fn lil_toon_committed_1st_2nd_shadow_as_unlit_and_emission_sync() {
    let mut store = spawn_mesh_renderer_with_lil_toon();
    let ts = OpTimestamp::new(2, 1);
    for (prop_key, value) in [
        (
            edit_field_id::LILTOON_BASE_COLOR,
            PropValue::F32x4([0.8, 0.9, 1.0, 1.0]),
        ),
        (
            edit_field_id::LILTOON_SHADOW_COLOR,
            PropValue::F32x4([0.4, 0.3, 0.5, 1.0]),
        ),
        (edit_field_id::LILTOON_SHADOW_STRENGTH, PropValue::F32(0.85)),
        (edit_field_id::LILTOON_SHADOW_BORDER, PropValue::F32(0.15)),
        (edit_field_id::LILTOON_SHADOW_BLUR, PropValue::F32(0.12)),
        (
            edit_field_id::LILTOON_SHADOW_2ND_COLOR,
            PropValue::F32x4([0.2, 0.15, 0.3, 1.0]),
        ),
        (
            edit_field_id::LILTOON_SHADOW_2ND_STRENGTH,
            PropValue::F32(0.7),
        ),
        (
            edit_field_id::LILTOON_SHADOW_2ND_BORDER,
            PropValue::F32(-0.35),
        ),
        (edit_field_id::LILTOON_SHADOW_2ND_BLUR, PropValue::F32(0.2)),
        (edit_field_id::LILTOON_AS_UNLIT, PropValue::F32(0.3)),
        (edit_field_id::LILTOON_AMBIENT_STRENGTH, PropValue::F32(0.6)),
        (edit_field_id::LILTOON_LIGHT_MIN_LIMIT, PropValue::F32(0.1)),
        (edit_field_id::LILTOON_LIGHT_MAX_LIMIT, PropValue::F32(2.5)),
        (
            edit_field_id::LILTOON_SHADOW_MAIN_STRENGTH,
            PropValue::F32(0.4),
        ),
        (
            edit_field_id::LILTOON_EMISSIVE_RGBA,
            PropValue::F32x4([0.25, 0.5, 1.0, 2.0]),
        ),
    ] {
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: 3901,
                prop_key,
                value,
                ts,
            })
            .is_success());
    }

    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));

    let EntityMaterialSlot::Toon(slot) = table.resolve_entity(1) else {
        panic!("expected Toon slot for LilToonMaterial");
    };
    let u = table.toon_slots()[slot as usize];
    assert_eq!(u.base_color_factor, [0.8, 0.9, 1.0, 1.0]);
    assert_eq!(u.shade_color, [0.4, 0.3, 0.5, 0.85]);
    assert!((u.toon_params[0] - 0.15).abs() < 1e-6);
    assert!((u.toon_params[1] - 0.12).abs() < 1e-6);
    assert_eq!(u.shade_2nd_color, [0.2, 0.15, 0.3, 0.7]);
    assert_eq!(u.shade_2nd_params, [-0.35, 0.2, 0.3, 0.6]);
    assert_eq!(u.lighting_params, [0.1, 2.5, 0.4, 1.0]);
    assert_eq!(u.main_uv_st, [1.0, 1.0, 0.0, 0.0]);
    assert_eq!(u.emissive_factor, [0.5, 1.0, 2.0, 0.0]);
}

#[test]
fn lil_toon_pending_and_draft_scrub_reflect_immediately_and_revert() {
    let store = spawn_mesh_renderer_with_lil_toon();
    let mut table = MaterialTableCpu::default();
    let mut pending = PendingEditOverlay::default();

    // Pending overlay updates 2nd shadow strength and AsUnlit immediately.
    pending.push(
        1,
        PendingEditOp::SetComponentField {
            entity_id: 2,
            component_id: 3901,
            field_id: edit_field_id::LILTOON_SHADOW_2ND_STRENGTH,
            value: PropValue::F32(0.9),
        },
    );
    pending.push(
        2,
        PendingEditOp::SetComponentField {
            entity_id: 2,
            component_id: 3901,
            field_id: edit_field_id::LILTOON_AS_UNLIT,
            value: PropValue::F32(0.65),
        },
    );
    assert!(table.sync_from_scene(&store, Some(&pending), None));
    let EntityMaterialSlot::Toon(slot) = table.resolve_entity(1) else {
        panic!("expected Toon slot");
    };
    let u = table.toon_slots()[slot as usize];
    assert!((u.shade_2nd_color[3] - 0.9).abs() < 1e-6);
    assert!((u.shade_2nd_params[2] - 0.65).abs() < 1e-6);

    // InspectorDraft::Scalar scrub overrides pending AsUnlit in real time.
    let scalar_draft = InspectorDraft::Scalar {
        entity_id: 2,
        component_id: Some(3901),
        field_id: edit_field_id::LILTOON_AS_UNLIT,
        sub_slot: 0,
        binding: 0,
        start_u: 0.0,
        base_value: 0.65,
        current_value: 1.0,
    };
    assert!(table.sync_from_scene(&store, Some(&pending), Some(&scalar_draft)));
    let EntityMaterialSlot::Toon(slot_d) = table.resolve_entity(1) else {
        panic!("expected Toon slot");
    };
    assert!((table.toon_slots()[slot_d as usize].shade_2nd_params[2] - 1.0).abs() < 1e-6);

    // InspectorDraft::F32x4Element scrub updates Emissive immediately.
    let vec_draft = InspectorDraft::F32x4Element {
        entity_id: 2,
        component_id: 3901,
        field_id: edit_field_id::LILTOON_EMISSIVE_RGBA,
        sub_slot: 1,
        binding: 0,
        start_u: 0.0,
        base_vec: [0.0, 0.0, 0.0, 0.0],
        current_vec: [0.1, 0.8, 0.2, 3.0],
    };
    assert!(table.sync_from_scene(&store, Some(&pending), Some(&vec_draft)));
    let EntityMaterialSlot::Toon(slot_e) = table.resolve_entity(1) else {
        panic!("expected Toon slot");
    };
    let em = table.toon_slots()[slot_e as usize].emissive_factor;
    assert!((em[0] - 0.3).abs() < 1e-5);
    assert!((em[1] - 2.4).abs() < 1e-5);
    assert!((em[2] - 0.6).abs() < 1e-5);

    // Clearing pending & draft reverts to default values.
    assert!(pending.remove(1));
    assert!(pending.remove(2));
    assert!(table.sync_from_scene(&store, Some(&pending), None));
    let EntityMaterialSlot::Toon(slot_r) = table.resolve_entity(1) else {
        panic!("expected Toon slot");
    };
    let reverted = table.toon_slots()[slot_r as usize];
    assert_eq!(reverted.shade_2nd_color[3], 0.0);
    assert_eq!(reverted.shade_2nd_params[2], 0.0);
    assert_eq!(reverted.emissive_factor, [0.0, 0.0, 0.0, 0.0]);
}

#[test]
fn lil_toon_shader_ref_and_legacy_direct_attach_compat() {
    let mut store = spawn_mesh_renderer_with_lil_toon();
    let ts = OpTimestamp::new(2, 1);

    // Entity 3: ShaderRoot(200) set to PBS mode.
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 3,
            parent: None,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 3,
            component_id: 200,
            kind: ComponentKind::ShaderRoot,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 3901,
            prop_key: edit_field_id::LILTOON_SHADER_REF,
            value: PropValue::ComponentRef(200),
            ts,
        })
        .is_success());

    // Entity 4: legacy direct-attached LilToonMaterial without MeshRenderer.
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 4,
            parent: None,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 4,
            component_id: 4001,
            kind: ComponentKind::LilToonMaterial,
            ts,
        })
        .is_success());

    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));
    // Entity 1 routes to PBS via explicit ShaderRoot(Mode=PBS).
    assert!(matches!(table.resolve_entity(1), EntityMaterialSlot::Pbs(s) if s != 0));
    // Entity 4 routes to Toon directly.
    assert!(matches!(table.resolve_entity(4), EntityMaterialSlot::Toon(s) if s != 0));

    // Switch ShaderRoot(200) to lilToon -> Entity 1 returns to Toon.
    let ts3 = OpTimestamp::new(3, 1);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 200,
            prop_key: edit_field_id::SHADER_ROOT_MODE,
            value: PropValue::U32(shader_mode::LIL_TOON),
            ts: ts3,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert!(matches!(table.resolve_entity(1), EntityMaterialSlot::Toon(s) if s != 0));
}

#[test]
fn lil_toon_volatile_emissive_override_and_invalid_shader_ref_fail_closed() {
    let mut store = spawn_mesh_renderer_with_lil_toon();
    let ts = OpTimestamp::new(2, 1);

    // Ring 2 volatile emissive override replaces emissive immediately, while non-finite is ignored.
    let mut table = MaterialTableCpu::default();
    let mut overrides = std::collections::HashMap::new();
    overrides.insert(3901u64, [2.5, 0.5, 4.0]);
    assert!(table.sync_from_scene_with_overrides(&store, None, None, Some((1, &overrides))));
    let EntityMaterialSlot::Toon(slot_v) = table.resolve_entity(1) else {
        panic!("expected Toon slot for volatile emissive override");
    };
    let em = table.toon_slots()[slot_v as usize].emissive_factor;
    assert!((em[0] - 2.5).abs() < 1e-5);
    assert!((em[1] - 0.5).abs() < 1e-5);
    assert!((em[2] - 4.0).abs() < 1e-5);

    overrides.insert(3901u64, [f32::NAN, 1.0, 2.0]);
    assert!(table.sync_from_scene_with_overrides(&store, None, None, Some((2, &overrides))));
    let EntityMaterialSlot::Toon(slot_nan) = table.resolve_entity(1) else {
        panic!("expected Toon slot after non-finite volatile override");
    };
    // Non-finite volatile override is ignored, falling back to committed default [0, 0, 0].
    let em_fallback = table.toon_slots()[slot_nan as usize].emissive_factor;
    assert_eq!(em_fallback[0], 0.0);
    assert_eq!(em_fallback[1], 0.0);
    assert_eq!(em_fallback[2], 0.0);

    // Invalid ShaderRef targets fail closed to the Toon pipeline:
    // (a) dangling ref (99999)
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 3901,
            prop_key: edit_field_id::LILTOON_SHADER_REF,
            value: PropValue::ComponentRef(99999),
            ts,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert!(matches!(table.resolve_entity(1), EntityMaterialSlot::Toon(s) if s != 0));

    // (b) wrong-role ref pointing to MeshRenderer (100)
    let ts2 = OpTimestamp::new(3, 1);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 3901,
            prop_key: edit_field_id::LILTOON_SHADER_REF,
            value: PropValue::ComponentRef(100),
            ts: ts2,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert!(matches!(table.resolve_entity(1), EntityMaterialSlot::Toon(s) if s != 0));

    // (c) ShaderRoot with unsupported schema_version (99) and Mode=PBS still fails closed to Toon
    let ts3 = OpTimestamp::new(4, 1);
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 5,
            parent: None,
            ts: ts3,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 5,
            component_id: 500,
            kind: ComponentKind::ShaderRoot,
            ts: ts3,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 500,
            prop_key: edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
            value: PropValue::U32(99),
            ts: ts3,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 3901,
            prop_key: edit_field_id::LILTOON_SHADER_REF,
            value: PropValue::ComponentRef(500),
            ts: ts3,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert!(matches!(table.resolve_entity(1), EntityMaterialSlot::Toon(s) if s != 0));
}
