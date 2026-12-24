//! `Material.ShaderRef` -> `ShaderRoot` routing and fail-closed fallback tests (s-1041).

use super::{EntityMaterialSlot, MaterialTableCpu};
use alchemy_protocol::{edit_field_id, shader_mode};
use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

fn spawn_with_material_and_shader_root() -> SceneStore {
    let mut store = SceneStore::new();
    let ts = OpTimestamp::new(1, 1);
    // Entity 1: draw target with MeshRenderer -> Material(101)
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
            value: PropValue::ComponentRef(101),
            ts,
        })
        .is_success());

    // Entity 2: shared Material(101) with legacy MATERIAL_SHADER = 1 (Toon)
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
            component_id: 101,
            kind: ComponentKind::Material,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 101,
            prop_key: edit_field_id::MATERIAL_SHADER,
            value: PropValue::U32(1),
            ts,
        })
        .is_success());

    // Entity 3: independent ShaderRoot(200) (default Mode = PBS)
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

    store
}

#[test]
fn shader_ref_routes_pbs_liltoon_dual_ast_and_tracks_mode_changes() {
    let mut store = spawn_with_material_and_shader_root();
    let mut table = MaterialTableCpu::default();

    // Unset MATERIAL_SHADER_REF (0) falls back to legacy MATERIAL_SHADER = 1 (Toon).
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Toon(1));

    // Bind MATERIAL_SHADER_REF = 200 (ShaderRoot with default Mode = PBS) -> overrides legacy Toon.
    let ts2 = OpTimestamp::new(2, 1);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 101,
            prop_key: edit_field_id::MATERIAL_SHADER_REF,
            value: PropValue::ComponentRef(200),
            ts: ts2,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Pbs(1));

    // Switch ShaderRoot.Mode -> lilToon (1) -> immediate Toon routing.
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
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Toon(1));

    // Switch ShaderRoot.Mode -> DualAST (2) -> safe PBS fallback when no valid SurfaceOut child graph is present.
    let ts4 = OpTimestamp::new(4, 1);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 200,
            prop_key: edit_field_id::SHADER_ROOT_MODE,
            value: PropValue::U32(shader_mode::DUAL_AST),
            ts: ts4,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Pbs(1));
}

#[test]
fn shader_ref_disabled_wrong_role_and_invalid_schema_fail_closed_to_legacy_shader() {
    let mut store = spawn_with_material_and_shader_root();
    let mut table = MaterialTableCpu::default();

    // Bind MATERIAL_SHADER_REF = 200 (PBS), overriding legacy MATERIAL_SHADER = 1 (Toon).
    let ts2 = OpTimestamp::new(2, 1);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 101,
            prop_key: edit_field_id::MATERIAL_SHADER_REF,
            value: PropValue::ComponentRef(200),
            ts: ts2,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Pbs(1));

    // 1) Disable ShaderRoot -> fail-closed fallback to legacy MATERIAL_SHADER = 1 (Toon).
    let ts3 = OpTimestamp::new(3, 1);
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            component_id: 200,
            enabled: false,
            ts: ts3,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Toon(1));

    // Re-enable ShaderRoot -> returns to PBS.
    let ts4 = OpTimestamp::new(4, 1);
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            component_id: 200,
            enabled: true,
            ts: ts4,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Pbs(1));

    // 2) Wrong role (pointing MATERIAL_SHADER_REF at Material(101) itself) -> fail-closed to legacy Toon.
    let ts5 = OpTimestamp::new(5, 1);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 101,
            prop_key: edit_field_id::MATERIAL_SHADER_REF,
            value: PropValue::ComponentRef(101),
            ts: ts5,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Toon(1));

    // 3) Re-point to ShaderRoot(200) with unsupported schema_version (99) -> fail-closed to legacy Toon.
    let ts6 = OpTimestamp::new(6, 1);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 101,
            prop_key: edit_field_id::MATERIAL_SHADER_REF,
            value: PropValue::ComponentRef(200),
            ts: ts6,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 200,
            prop_key: edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
            value: PropValue::U32(99),
            ts: ts6,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Toon(1));

    // 4) Restore valid schema_version, then set out-of-range Mode (99) -> fail-closed to legacy Toon.
    let ts7 = OpTimestamp::new(7, 1);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 200,
            prop_key: edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
            value: PropValue::U32(1),
            ts: ts7,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 200,
            prop_key: edit_field_id::SHADER_ROOT_MODE,
            value: PropValue::U32(99),
            ts: ts7,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Toon(1));

    // 5) Restore valid Mode (PBS), then trash ShaderRoot owner (entity 3) -> fail-closed to legacy Toon.
    let ts8 = OpTimestamp::new(8, 1);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 200,
            prop_key: edit_field_id::SHADER_ROOT_MODE,
            value: PropValue::U32(shader_mode::PBS),
            ts: ts8,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Pbs(1));

    let ts9 = OpTimestamp::new(9, 1);
    assert!(store
        .apply(CrdtOp::MoveNode {
            node: 3,
            new_parent: Some(alchemy_shared_sim::TRASH_ENTITY_ID),
            ts: ts9,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Toon(1));
}

#[test]
fn shader_ref_and_shader_root_mode_pending_overlay_updates_immediately() {
    use alchemy_client_core::pending_edits::{PendingEditOp, PendingEditOverlay};

    let store = spawn_with_material_and_shader_root();
    let mut table = MaterialTableCpu::default();

    // Baseline: unset MATERIAL_SHADER_REF falls back to legacy MATERIAL_SHADER = 1 (Toon).
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Toon(1));

    // Pending MATERIAL_SHADER_REF = 200 (default PBS) immediately switches to PBS.
    let mut pending = PendingEditOverlay::default();
    pending.push(
        1,
        PendingEditOp::SetComponentField {
            entity_id: 2,
            component_id: 101,
            field_id: edit_field_id::MATERIAL_SHADER_REF,
            value: PropValue::ComponentRef(200),
        },
    );
    assert!(table.sync_from_scene(&store, Some(&pending), None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Pbs(1));

    // Pending SHADER_ROOT_MODE = lilToon on ShaderRoot(200) immediately switches to Toon.
    pending.push(
        2,
        PendingEditOp::SetComponentField {
            entity_id: 3,
            component_id: 200,
            field_id: edit_field_id::SHADER_ROOT_MODE,
            value: PropValue::U32(shader_mode::LIL_TOON),
        },
    );
    assert!(table.sync_from_scene(&store, Some(&pending), None));
    assert_eq!(table.resolve_entity(1), EntityMaterialSlot::Toon(1));
}
