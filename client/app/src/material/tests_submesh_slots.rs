//! Multi-material submesh slot resolution tests for `MaterialTableCpu` (s-1103):
//! PBS / LilToon (Opaque & Transparent) / Dual-AST / fallback / deduplication / steady-frame skip.

use super::*;
use alchemy_protocol::{
    edit_field_id, encode_component_ref_list, liltoon_render_mode, shader_mode,
};
use alchemy_shared_sim::{
    ComponentKind, CrdtOp, LilToonRenderMode, OpTimestamp, PropValue, SceneStore, ShaderOp,
    ShaderValueType, SHADER_ROOT_SCHEMA_VERSION_V1,
};

#[test]
fn s1103_single_entity_multi_submesh_routes_pbs_toon_opaque_transparent_and_dual_ast() {
    let mut store = SceneStore::new();
    assert!(store.seed_node(10, None)); // renderer entity
    assert!(store.seed_node(20, None)); // material & shader holder entity

    // Material 100: PBS (metallic = 0.8)
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(1, 1),
        component_id: 100,
        owner: 20,
        kind: ComponentKind::Material,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(2, 1),
        component_id: 100,
        prop_key: edit_field_id::MATERIAL_METALLIC,
        value: PropValue::F32(0.8),
    });

    // Material 101: LilToonMaterial Opaque with outline
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(3, 1),
        component_id: 101,
        owner: 20,
        kind: ComponentKind::LilToonMaterial,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(4, 1),
        component_id: 101,
        prop_key: edit_field_id::LILTOON_RENDER_MODE,
        value: PropValue::U32(liltoon_render_mode::OPAQUE),
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(5, 1),
        component_id: 101,
        prop_key: edit_field_id::LILTOON_OUTLINE_WIDTH,
        value: PropValue::F32(0.02),
    });

    // Material 102: LilToonMaterial Transparent
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(6, 1),
        component_id: 102,
        owner: 20,
        kind: ComponentKind::LilToonMaterial,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(7, 1),
        component_id: 102,
        prop_key: edit_field_id::LILTOON_RENDER_MODE,
        value: PropValue::U32(liltoon_render_mode::TRANSPARENT),
    });

    // Dual-AST ShaderRoot 200 (ConstColor 201 -> SurfaceOut 202) + Material 103
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(8, 1),
        component_id: 200,
        owner: 20,
        kind: ComponentKind::ShaderRoot,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(9, 1),
        component_id: 200,
        prop_key: edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
        value: PropValue::U32(SHADER_ROOT_SCHEMA_VERSION_V1),
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(10, 1),
        component_id: 200,
        prop_key: edit_field_id::SHADER_ROOT_MODE,
        value: PropValue::U32(shader_mode::DUAL_AST),
    });
    store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(11, 1),
        node: 21,
        parent: Some(20),
    });
    store.apply_sparse(CrdtOp::SetProperty {
        ts: OpTimestamp::new(11, 2),
        node: 21,
        prop_key: edit_field_id::NODE_NAME,
        value: PropValue::Bytes(b"tint".to_vec()),
    });
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(11, 3),
        component_id: 201,
        owner: 21,
        kind: ComponentKind::ShaderNode,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(12, 1),
        component_id: 201,
        prop_key: edit_field_id::SHADER_NODE_OP,
        value: PropValue::U32(ShaderOp::ParamColor as u32),
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(13, 1),
        component_id: 201,
        prop_key: edit_field_id::SHADER_NODE_VALUE_TYPE,
        value: PropValue::U32(ShaderValueType::Color as u32),
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(14, 1),
        component_id: 201,
        prop_key: edit_field_id::SHADER_NODE_CONST_F32X4,
        value: PropValue::F32x4([0.2, 0.8, 0.4, 1.0]),
    });
    store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(15, 1),
        node: 22,
        parent: Some(20),
    });
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(15, 2),
        component_id: 202,
        owner: 22,
        kind: ComponentKind::ShaderNode,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(16, 1),
        component_id: 202,
        prop_key: edit_field_id::SHADER_NODE_OP,
        value: PropValue::U32(ShaderOp::SurfaceOut as u32),
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(17, 1),
        component_id: 202,
        prop_key: edit_field_id::SHADER_NODE_VALUE_TYPE,
        value: PropValue::U32(ShaderValueType::SurfaceOutput as u32),
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(18, 1),
        component_id: 202,
        prop_key: edit_field_id::SHADER_NODE_IN_A,
        value: PropValue::ComponentRef(201),
    });
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(19, 1),
        component_id: 103,
        owner: 20,
        kind: ComponentKind::Material,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(20, 1),
        component_id: 103,
        prop_key: edit_field_id::MATERIAL_SHADER_REF,
        value: PropValue::ComponentRef(200),
    });

    // Attach MeshRenderer 300 on entity 10 with 6 slots:
    // [0: PBS(100), 1: ToonOpaque(101), 2: ToonTransparent(102), 3: DualAST(103), 4: unset(0), 5: shared PBS(100)]
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(21, 1),
        component_id: 300,
        owner: 10,
        kind: ComponentKind::MeshRenderer,
    });
    let Some(slots_bytes) = encode_component_ref_list(&[100, 101, 102, 103, 0, 100]) else {
        panic!("valid 6-slot list must encode");
    };
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(22, 1),
        component_id: 300,
        prop_key: edit_field_id::MESH_RENDERER_MATERIALS,
        value: PropValue::Bytes(slots_bytes),
    });

    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));
    // Steady frame with unchanged inputs must be a no-op.
    assert!(!table.sync_from_scene(&store, None, None));
    assert_eq!(table.rebuild_count(), 1);

    // Slot 0: PBS with metallic 0.8
    let EntityMaterialSlot::Pbs(pbs0) = table.resolve_entity_slot(10, 0) else {
        panic!("slot 0 must resolve to PBS");
    };
    assert_ne!(pbs0, 0);
    assert!((table.pbs_slots()[pbs0 as usize].pbr_params[0] - 0.8).abs() < 1e-5);
    assert_eq!(table.resolve_entity_slot_dual_ast_material(10, 0), None);

    // Slot 1: LilToon Opaque with outline width 0.02
    let EntityMaterialSlot::Toon(toon1) = table.resolve_entity_slot(10, 1) else {
        panic!("slot 1 must resolve to Toon Opaque");
    };
    assert_ne!(toon1, 0);
    assert_eq!(
        table.resolve_entity_slot_toon_variant(10, 1).render_mode,
        LilToonRenderMode::Opaque
    );
    assert!((table.resolve_entity_slot_toon_outline_width(10, 1) - 0.02).abs() < 1e-5);

    // Slot 2: LilToon Transparent
    let EntityMaterialSlot::Toon(toon2) = table.resolve_entity_slot(10, 2) else {
        panic!("slot 2 must resolve to Toon Transparent");
    };
    assert_ne!(toon2, toon1);
    assert_eq!(
        table.resolve_entity_slot_toon_variant(10, 2).render_mode,
        LilToonRenderMode::Transparent
    );

    // Slot 3: Dual-AST material 103
    assert_eq!(
        table.resolve_entity_slot_dual_ast_material(10, 3),
        Some(103)
    );
    assert!(table.dual_ast_shaders().contains_key(&200));
    assert!(table.dual_ast_materials().contains_key(&103));

    // Slot 4 (unset 0) and out-of-range slot 12 fall back to primary slot (slot 0 PBS).
    assert_eq!(
        table.resolve_entity_slot(10, 4),
        EntityMaterialSlot::Pbs(pbs0)
    );
    assert_eq!(
        table.resolve_entity_slot(10, 12),
        EntityMaterialSlot::Pbs(pbs0)
    );

    // Slot 5 shares Material 100 -> deduplicated to the exact same PBS GPU slot.
    assert_eq!(
        table.resolve_entity_slot(10, 5),
        EntityMaterialSlot::Pbs(pbs0)
    );
}

#[test]
fn s1103_unresolved_mesh_renderer_falls_back_to_pbs_zero_in_render_layer() {
    let mut store = SceneStore::new();
    assert!(store.seed_node(10, None));
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(1, 1),
        component_id: 1,
        owner: 10,
        kind: ComponentKind::BoxMesh,
    });
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(2, 1),
        component_id: 2,
        owner: 10,
        kind: ComponentKind::MeshRenderer,
    });
    // Wrong-role ref (BoxMesh = 1) and unset (0) only, legacy 64 unset.
    let Some(bad) = encode_component_ref_list(&[0, 1]) else {
        panic!("must encode");
    };
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(3, 1),
        component_id: 2,
        prop_key: edit_field_id::MESH_RENDERER_MATERIALS,
        value: PropValue::Bytes(bad),
    });

    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(10), EntityMaterialSlot::Pbs(0));
    assert_eq!(table.resolve_entity_slot(10, 0), EntityMaterialSlot::Pbs(0));
    assert_eq!(table.resolve_entity_slot(10, 1), EntityMaterialSlot::Pbs(0));
    assert_eq!(table.resolve_entity_slot_dual_ast_material(10, 0), None);
}
