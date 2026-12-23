//! Unit tests for Common Tools core (`CommonToolKind`, `CommonToolSpec`, `ToolEquipState`)
//! and Dev Tool yellow-cone prefab projection / tip-selection behavior (s-701 / s-933 / s-936).

mod marker_and_hands;

use alchemy_protocol::edit_field_id as fid;
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, entity_collider_asset_view, entity_component_grabbable,
    entity_projected_draw_mesh, remap_subtree_with_fixed_map,
    subtree_prefab_from_edit_spawn_prefab, ColliderAssetView, ComponentKind, CrdtOp,
    ExternalRefPolicy, MeshAssetView, OpTimestamp, PropValue, SceneStore, TRASH_ENTITY_ID,
};
use glam::{Quat, Vec3};

use super::{
    build_dev_tool_prefab, compute_dev_tool_spawn_pose, find_live_common_tool_entity,
    identify_common_tool_entity, CommonToolContextAction, CommonToolKind, CommonToolSpec,
    DevToolTipSelectResult, ToolEquipOutcome, ToolEquipState, DEV_TOOL_COLOR_YELLOW,
    DEV_TOOL_CONE_HEIGHT_M, DEV_TOOL_CONE_RADIUS_M, DEV_TOOL_EMISSIVE_YELLOW, DEV_TOOL_SLOT_NAME,
    TOOL_SPAWN_PENDING_TIMEOUT,
};

pub(super) fn materialize_dev_tool_into_scene(store: &mut SceneStore, eid: u32, cid_base: u64) {
    let (pos, rot) = compute_dev_tool_spawn_pose(Vec3::new(0.0, 1.6, 0.0), Vec3::NEG_Z);
    let Some(prefab) = build_dev_tool_prefab(pos, rot) else {
        panic!("expected valid DevTool prefab");
    };
    let Some(doc) = subtree_prefab_from_edit_spawn_prefab(&prefab) else {
        panic!("DevTool prefab must pass fail-closed wire validation");
    };
    let entity_map: Vec<(u32, u32)> = prefab
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.local_entity_id, eid + i as u32))
        .collect();
    let component_map: Vec<(u64, u64)> = prefab
        .components
        .iter()
        .enumerate()
        .map(|(i, c)| (c.local_component_id, cid_base + i as u64))
        .collect();
    let Some(plan) = remap_subtree_with_fixed_map(
        &doc.prefab,
        Some(None),
        &entity_map,
        &component_map,
        ExternalRefPolicy::Clear,
        OpTimestamp::new(1, 1),
    ) else {
        panic!("remap_subtree_with_fixed_map must succeed");
    };
    assert!(apply_duplicate_plan_sparse(store, &plan));
}

#[test]
fn common_tool_spec_and_entity_identification_match_dev_tool_prefab() {
    let spec: &CommonToolSpec = CommonToolKind::DevTool.spec();
    assert_eq!(spec.kind, CommonToolKind::DevTool);
    assert_eq!(spec.slot_name, DEV_TOOL_SLOT_NAME);
    assert_eq!(spec.display_name, "Dev Tool");
    assert_eq!(CommonToolKind::DevTool.display_name(), "Dev Tool");
    assert_eq!(spec.color_rgba, DEV_TOOL_COLOR_YELLOW);
    assert_eq!(spec.emissive_rgba, DEV_TOOL_EMISSIVE_YELLOW);
    assert_eq!(
        CommonToolKind::DevTool.context_actions(),
        &[
            CommonToolContextAction::NewEntity,
            CommonToolContextAction::OpenInspector,
            CommonToolContextAction::GizmoMode,
        ]
    );

    let mut store = SceneStore::default();
    assert!(store.seed_node(10, None));
    materialize_dev_tool_into_scene(&mut store, 80, 1000);
    materialize_dev_tool_into_scene(&mut store, 40, 2000);

    assert_eq!(identify_common_tool_entity(&store, 10), None);
    assert_eq!(
        identify_common_tool_entity(&store, 80),
        Some(CommonToolKind::DevTool)
    );
    assert_eq!(
        identify_common_tool_entity(&store, 40),
        Some(CommonToolKind::DevTool)
    );
    // Deterministic lowest-ID selection across multiple live tool entities.
    assert_eq!(
        find_live_common_tool_entity(&store, CommonToolKind::DevTool),
        Some(40)
    );

    // Despawning the lower-ID tool makes identification fail-closed and falls back to 80.
    assert!(store
        .apply(CrdtOp::MoveNode {
            ts: OpTimestamp::new(50, 0),
            node: 40,
            new_parent: Some(TRASH_ENTITY_ID),
        })
        .is_success());
    assert_eq!(identify_common_tool_entity(&store, 40), None);
    assert_eq!(
        find_live_common_tool_entity(&store, CommonToolKind::DevTool),
        Some(80)
    );

    // Disabling the DevTool marker component invalidates entity identification fail-closed
    // without falling back to legacy NODE_NAME matching (s-936).
    let marker_cid = store
        .entity_components(80)
        .find(|c| c.kind == ComponentKind::DevTool)
        .map(|c| c.id);
    let Some(marker_cid) = marker_cid else {
        panic!("expected DevTool marker component on DevTool entity");
    };
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: OpTimestamp::new(51, 0),
            component_id: marker_cid,
            enabled: false,
        })
        .is_success());
    assert_eq!(identify_common_tool_entity(&store, 80), None);
    assert_eq!(
        find_live_common_tool_entity(&store, CommonToolKind::DevTool),
        None
    );
}

#[test]
fn tool_equip_state_equip_is_idempotent_and_unequip_is_noop_when_unequipped() {
    let mut store = SceneStore::default();
    assert!(store.seed_node(10, None));
    materialize_dev_tool_into_scene(&mut store, 50, 1000);

    let mut state = ToolEquipState::new();
    assert_eq!(state.equipped_kind(), None);
    assert!(!state.is_equipped_kind(CommonToolKind::DevTool));
    assert_eq!(state.unequip(), None);

    assert_eq!(
        state.equip(CommonToolKind::DevTool, &store, true),
        ToolEquipOutcome::EquippedExisting {
            kind: CommonToolKind::DevTool,
            entity_id: 50,
        }
    );
    assert_eq!(state.equipped_kind(), Some(CommonToolKind::DevTool));
    assert!(state.is_equipped_kind(CommonToolKind::DevTool));
    assert_eq!(state.tool_entity_id(), Some(50));

    assert_eq!(
        state.select_tip_hit(Some(10)),
        DevToolTipSelectResult::Selected(10)
    );
    assert_eq!(state.inspector_target(), Some(10));

    // Re-equipping the same tool is idempotent: stays equipped and keeps selection.
    assert_eq!(
        state.equip(CommonToolKind::DevTool, &store, true),
        ToolEquipOutcome::AlreadyEquipped(CommonToolKind::DevTool)
    );
    assert_eq!(state.equipped_kind(), Some(CommonToolKind::DevTool));
    assert_eq!(state.tool_entity_id(), Some(50));
    assert_eq!(state.inspector_target(), Some(10));

    // Unequip clears equipped kind, bound tool entity, and Dev Tool selection.
    assert_eq!(state.unequip(), Some(CommonToolKind::DevTool));
    assert_eq!(state.equipped_kind(), None);
    assert!(!state.is_equipped_kind(CommonToolKind::DevTool));
    assert_eq!(state.tool_entity_id(), None);
    assert_eq!(state.inspector_target(), None);

    // Second unequip is a no-op.
    assert_eq!(state.unequip(), None);
}

#[test]
fn dev_tool_prefab_projects_yellow_cone_mesh_collider_and_grabbable() {
    let mut store = SceneStore::default();
    materialize_dev_tool_into_scene(&mut store, 50, 1000);

    assert_eq!(
        find_live_common_tool_entity(&store, CommonToolKind::DevTool),
        Some(50)
    );
    assert!(entity_component_grabbable(&store, 50));

    match entity_projected_draw_mesh(&store, 50) {
        Some(MeshAssetView::Cone {
            radius,
            height,
            sides,
        }) => {
            assert!((radius - DEV_TOOL_CONE_RADIUS_M).abs() < 1e-6);
            assert!((height - DEV_TOOL_CONE_HEIGHT_M).abs() < 1e-6);
            assert_eq!(sides, 24);
        }
        other => panic!("expected Cone MeshAssetView, got {other:?}"),
    }

    match entity_collider_asset_view(&store, 50) {
        Some(ColliderAssetView::Cone {
            radius,
            height,
            offset,
        }) => {
            assert!((radius - DEV_TOOL_CONE_RADIUS_M).abs() < 1e-6);
            assert!((height - DEV_TOOL_CONE_HEIGHT_M).abs() < 1e-6);
            assert_eq!(offset, [0.0, 0.0, 0.0]);
        }
        other => panic!("expected Cone ColliderAssetView, got {other:?}"),
    }

    assert_eq!(
        store.property(50, fid::NODE_NAME),
        Some(&PropValue::Bytes(DEV_TOOL_SLOT_NAME.as_bytes().to_vec()))
    );
    assert_eq!(
        store.property(50, fid::COLOR_RGBA),
        Some(&PropValue::F32x4(DEV_TOOL_COLOR_YELLOW))
    );
}

#[test]
fn dev_tool_prefab_rejects_non_finite_or_degenerate_pose() {
    assert!(build_dev_tool_prefab(Vec3::new(f32::NAN, 0.0, 0.0), Quat::IDENTITY).is_none());
    assert!(build_dev_tool_prefab(Vec3::ZERO, Quat::from_xyzw(0.0, 0.0, 0.0, 0.0)).is_none());
    assert!(
        build_dev_tool_prefab(Vec3::ZERO, Quat::from_xyzw(f32::INFINITY, 0.0, 0.0, 1.0)).is_none()
    );
}

#[test]
fn dev_tool_spawn_pose_points_cone_apex_along_forward() {
    for fwd in [Vec3::NEG_Z, Vec3::X, Vec3::Y, Vec3::NEG_Y] {
        let (_pos, rot) = compute_dev_tool_spawn_pose(Vec3::ZERO, fwd);
        let tip_dir = (rot * Vec3::Y).normalize();
        assert!(
            tip_dir.dot(fwd.normalize()) > 0.999,
            "expected cone +Y to align with {fwd:?}, got {tip_dir:?}"
        );
    }
}

#[test]
fn dev_tool_equip_tip_select_and_root_fallback_state_machine() {
    let mut store = SceneStore::default();
    assert!(store.seed_node(10, None));
    assert!(store.seed_node(20, None));

    let mut state = ToolEquipState::new();
    assert!(!state.is_equipped_kind(CommonToolKind::DevTool));
    assert_eq!(state.inspector_target(), None);

    // Tip select while unequipped is ignored.
    assert_eq!(
        state.select_tip_hit(Some(10)),
        DevToolTipSelectResult::NotEquipped
    );

    // Equip in Live session without existing DevTool requests a spawn.
    assert_eq!(
        state.equip(CommonToolKind::DevTool, &store, true),
        ToolEquipOutcome::EquippedNeedsSpawn(CommonToolKind::DevTool)
    );
    assert!(state.is_equipped_kind(CommonToolKind::DevTool));
    assert_eq!(state.inspector_target(), None);

    // Once SceneStore receives the spawned DevTool, sync binds it automatically.
    materialize_dev_tool_into_scene(&mut store, 50, 2000);
    state.sync_from_scene(&store);
    assert_eq!(state.tool_entity_id(), Some(50));

    // Tip hit on DevTool itself is ignored; tip hit on target entity selects it.
    assert_eq!(
        state.select_tip_hit(Some(50)),
        DevToolTipSelectResult::IgnoredSelf
    );
    assert_eq!(
        state.select_tip_hit(Some(10)),
        DevToolTipSelectResult::Selected(10)
    );
    assert_eq!(state.inspector_target(), Some(10));

    // Empty-space click clears selection back to Root fallback.
    assert_eq!(
        state.select_tip_hit(None),
        DevToolTipSelectResult::ClearedToRoot
    );
    assert_eq!(state.inspector_target(), None);

    // Select another entity, then despawn it -> sync falls back to Root.
    assert_eq!(
        state.select_tip_hit(Some(20)),
        DevToolTipSelectResult::Selected(20)
    );
    assert!(store
        .apply(CrdtOp::MoveNode {
            ts: OpTimestamp::new(99, 0),
            node: 20,
            new_parent: Some(TRASH_ENTITY_ID),
        })
        .is_success());
    state.sync_from_scene(&store);
    assert_eq!(state.inspector_target(), None);

    // Despawning the bound DevTool entity clears tool_entity_id during sync.
    assert!(store
        .apply(CrdtOp::MoveNode {
            ts: OpTimestamp::new(100, 0),
            node: 50,
            new_parent: Some(TRASH_ENTITY_ID),
        })
        .is_success());
    state.sync_from_scene(&store);
    assert_eq!(state.tool_entity_id(), None);

    // Materialize a fresh DevTool, unequip, then re-equip -> reuses existing live entity.
    materialize_dev_tool_into_scene(&mut store, 60, 3000);
    assert_eq!(state.unequip(), Some(CommonToolKind::DevTool));
    assert!(!state.is_equipped_kind(CommonToolKind::DevTool));
    assert_eq!(
        state.equip(CommonToolKind::DevTool, &store, true),
        ToolEquipOutcome::EquippedExisting {
            kind: CommonToolKind::DevTool,
            entity_id: 60,
        }
    );
    assert_eq!(state.tool_entity_id(), Some(60));

    // Disabling the DevTool marker component on the bound DevTool clears tool_entity_id during sync.
    let marker_cid = store
        .entity_components(60)
        .find(|c| c.kind == ComponentKind::DevTool)
        .map(|c| c.id);
    let Some(marker_cid) = marker_cid else {
        panic!("expected DevTool marker component on bound DevTool entity 60");
    };
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: OpTimestamp::new(101, 0),
            component_id: marker_cid,
            enabled: false,
        })
        .is_success());
    state.sync_from_scene(&store);
    assert_eq!(state.tool_entity_id(), None);
}

#[test]
fn dev_tool_open_inspector_opens_spatial_lens_for_selected_target_and_root_fallback() {
    use std::sync::Arc;

    use glam::Mat4;

    use crate::scene::SharedState;
    use crate::spatial_lens::{FrameViewPair, SpatialLensController};
    use crate::world_hit::Ray;

    let mut store = SceneStore::default();
    assert!(store.seed_node(10, None));
    assert!(store.seed_node(20, None));
    let shared = SharedState::new_for_test();
    let frame = FrameViewPair::new(None, Arc::new(store));

    let mut tools = ToolEquipState::new();
    let _ = tools.equip(CommonToolKind::DevTool, &frame.scene, false);
    assert_eq!(
        tools.select_tip_hit(Some(10)),
        DevToolTipSelectResult::Selected(10)
    );

    let mut lens = SpatialLensController::new();
    let ray = Ray {
        origin: Vec3::new(0.0, 1.6, 0.0),
        dir: Vec3::NEG_Z,
    };
    let (visible, cmds) = lens.open_for_target(
        tools.inspector_target(),
        ray.origin,
        ray.dir,
        Some(ray),
        1.4,
        Mat4::IDENTITY,
        &shared,
        &frame,
    );
    assert!(visible);
    assert!(cmds.is_empty());
    assert!(lens.is_visible());
    assert_eq!(lens.state.selected_entity_id, Some(10));

    // Empty space selection -> Root fallback retargets open Lens without closing it.
    assert_eq!(
        tools.select_tip_hit(None),
        DevToolTipSelectResult::ClearedToRoot
    );
    let (visible_after, _) = lens.open_for_target(
        tools.inspector_target(),
        ray.origin,
        ray.dir,
        Some(ray),
        1.4,
        Mat4::IDENTITY,
        &shared,
        &frame,
    );
    assert!(visible_after);
    assert!(lens.is_visible());
    assert_eq!(lens.state.selected_entity_id, None);
}

#[test]
fn dev_tool_spawn_pending_expires_and_resets_on_empty_scene() {
    use std::time::Instant;

    let mut store = SceneStore::default();
    assert!(store.seed_node(10, None));
    let t0 = Instant::now();
    let mut state = ToolEquipState::new();

    assert_eq!(
        state.equip_at(CommonToolKind::DevTool, &store, true, t0),
        ToolEquipOutcome::EquippedNeedsSpawn(CommonToolKind::DevTool)
    );
    // Unequip and re-equip before timeout -> does not spam a duplicate spawn.
    assert_eq!(state.unequip(), Some(CommonToolKind::DevTool));
    assert_eq!(
        state.equip_at(CommonToolKind::DevTool, &store, true, t0),
        ToolEquipOutcome::EquippedLocal(CommonToolKind::DevTool)
    );

    // Local publish failure clearing spawn_pending allows immediate retry on next equip.
    state.clear_spawn_pending();
    assert_eq!(state.unequip(), Some(CommonToolKind::DevTool));
    assert_eq!(
        state.equip_at(CommonToolKind::DevTool, &store, true, t0),
        ToolEquipOutcome::EquippedNeedsSpawn(CommonToolKind::DevTool)
    );

    // After timeout expires, re-equipping retries spawn.
    let t_expired = t0 + TOOL_SPAWN_PENDING_TIMEOUT;
    assert_eq!(state.unequip(), Some(CommonToolKind::DevTool));
    assert_eq!(
        state.equip_at(CommonToolKind::DevTool, &store, true, t_expired),
        ToolEquipOutcome::EquippedNeedsSpawn(CommonToolKind::DevTool)
    );

    // Leaving room (empty SceneStore) clears spawn_pending immediately.
    let empty = SceneStore::default();
    state.sync_from_scene_at(&empty, t_expired);
    assert_eq!(state.unequip(), Some(CommonToolKind::DevTool));
    assert_eq!(
        state.equip_at(CommonToolKind::DevTool, &store, true, t_expired),
        ToolEquipOutcome::EquippedNeedsSpawn(CommonToolKind::DevTool)
    );
}

#[test]
fn flux_tool_ref_spawn_mode_defaults_to_source_and_updates_when_equipped() {
    use alchemy_shared_sim::dual_ast::FormulaRefSpawnMode;

    let store = SceneStore::default();
    let mut state = ToolEquipState::new();
    assert_eq!(state.flux_ref_spawn_mode(), FormulaRefSpawnMode::Source);
    assert!(!state.set_flux_ref_spawn_mode(FormulaRefSpawnMode::Drive));

    assert_eq!(
        state.equip(CommonToolKind::FluxTool, &store, false),
        ToolEquipOutcome::EquippedLocal(CommonToolKind::FluxTool)
    );
    assert_eq!(state.flux_ref_spawn_mode(), FormulaRefSpawnMode::Source);
    assert!(state.set_flux_ref_spawn_mode(FormulaRefSpawnMode::Drive));
    assert_eq!(state.flux_ref_spawn_mode(), FormulaRefSpawnMode::Drive);
    assert!(state.set_flux_ref_spawn_mode(FormulaRefSpawnMode::Write));
    assert_eq!(state.flux_ref_spawn_mode(), FormulaRefSpawnMode::Write);
    assert_eq!(
        state.cycle_flux_ref_spawn_mode(),
        Some(FormulaRefSpawnMode::Source)
    );
    assert_eq!(
        state.cycle_flux_ref_spawn_mode(),
        Some(FormulaRefSpawnMode::Drive)
    );
    assert_eq!(
        state.cycle_flux_ref_spawn_mode(),
        Some(FormulaRefSpawnMode::Write)
    );

    // Unequipping falls back to Source and rejects mutation.
    assert_eq!(state.unequip(), Some(CommonToolKind::FluxTool));
    assert_eq!(state.flux_ref_spawn_mode(), FormulaRefSpawnMode::Source);
    assert!(!state.set_flux_ref_spawn_mode(FormulaRefSpawnMode::Drive));
    assert_eq!(state.cycle_flux_ref_spawn_mode(), None);
}
