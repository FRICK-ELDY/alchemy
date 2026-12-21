//! Unit tests for connected Open Inspector deferred selection, marker-first / legacy
//! Common Tool identification, and XR per-hand `PerHandToolEquipState` isolation (s-936).

use std::sync::Arc;

use alchemy_protocol::edit_field_id as fid;
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, remap_subtree_with_fixed_map,
    subtree_prefab_from_edit_spawn_prefab, ComponentKind, CrdtOp, ExternalRefPolicy, OpTimestamp,
    PropValue, SceneStore,
};
use base64::Engine;
use glam::{Mat4, Vec3};

use super::materialize_dev_tool_into_scene;
use crate::context_radial::HandSide;
use crate::scene::SharedState;
use crate::spatial_lens::shared_slot::build_shared_scene_inspector_prefab;
use crate::spatial_lens::{
    FrameViewPair, InspectorAction, SpatialLensCommand, SpatialLensController,
};
use crate::tools::{
    build_dev_tool_prefab, compute_dev_tool_spawn_pose, find_live_common_tool_entity,
    identify_common_tool_entity, resolve_grabbed_common_tool, CommonToolKind,
    DevToolTipSelectResult, PerHandToolEquipState, ToolEquipOutcome,
};
use crate::world_hit::Ray;

#[test]
fn dev_tool_open_inspector_connected_applies_deferred_selection_after_external_ref_clear_remap() {
    // Include entity ID 1 (matches prefab LOCAL_EID_ROOT) to prove no self-reference collision.
    let mut store = SceneStore::default();
    assert!(store.seed_node(1, None));
    assert!(store.seed_node(10, None));
    let frame_before = FrameViewPair::new(None, Arc::new(store.clone()));

    let shared = SharedState::new_for_test();
    if let Ok(mut w) = shared.wire_cap.lock() {
        *w = Some(Arc::from("test-cap"));
    }
    shared.commit_room_aead([0xAB; 32], 1);
    if let Ok(mut s) = shared.intent_session.lock() {
        *s = Some(crate::sync::intent_session::IntentSession::new());
    }
    if let Ok(mut auth) = shared.auth.lock() {
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"sub":"alice","role":"host"}"#);
        let jwt = format!("eyJhbGciOiJSUzI1NiJ9.{payload}.sig");
        auth.apply_room(jwt.clone(), "alice".to_string(), 300, false);
        auth.set_host_room_token(Some(jwt));
        auth.set_room_owner_sub(Some("alice".to_string()));
    }

    let mut lens = SpatialLensController::new();
    let ray = Ray {
        origin: Vec3::new(0.0, 1.6, 0.0),
        dir: Vec3::NEG_Z,
    };
    let (visible, cmds) = lens.open_for_target(
        Some(1),
        ray.origin,
        ray.dir,
        Some(ray),
        1.4,
        Mat4::IDENTITY,
        &shared,
        &frame_before,
    );
    assert!(visible);
    let Some(SpatialLensCommand::SpawnSharedInspector {
        pos,
        rot,
        width_m,
        height_m,
        res_x,
        res_y,
    }) = cmds.into_iter().next()
    else {
        panic!("expected SpawnSharedInspector command");
    };

    // Materialize the spawned SceneInspector via host-identical ExternalRefPolicy::Clear remap.
    let Some(prefab) =
        build_shared_scene_inspector_prefab(pos, rot, width_m, height_m, res_x, res_y)
    else {
        panic!("expected valid SceneInspector prefab");
    };
    let Some(doc) = subtree_prefab_from_edit_spawn_prefab(&prefab) else {
        panic!("SceneInspector prefab must pass wire validation");
    };
    let entity_map: Vec<(u32, u32)> = prefab
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.local_entity_id, 200 + i as u32))
        .collect();
    let component_map: Vec<(u64, u64)> = prefab
        .components
        .iter()
        .enumerate()
        .map(|(i, c)| (c.local_component_id, 5000 + i as u64))
        .collect();
    let Some(plan) = remap_subtree_with_fixed_map(
        &doc.prefab,
        Some(None),
        &entity_map,
        &component_map,
        ExternalRefPolicy::Clear,
        OpTimestamp::new(10, 1),
    ) else {
        panic!("remap_subtree_with_fixed_map must succeed");
    };
    assert!(apply_duplicate_plan_sparse(&mut store, &plan));
    assert!(store.is_live(200));
    if let Ok(mut world) = shared.world.lock() {
        world.entities.insert(
            200,
            crate::scene::EntityPose {
                x: pos.x,
                y: pos.y,
                z: pos.z,
                qx: rot.x,
                qy: rot.y,
                qz: rot.z,
                qw: rot.w,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
                ..Default::default()
            },
        );
    }
    let frame_after = FrameViewPair::new(None, Arc::new(store));

    // Once the spawned Slot binds, sync emits SetComponentField(SCENE_INSPECTOR_SELECTED_ENTITY = 1).
    let bind_cmd = lens.sync_shared_slot_from_scene(&shared, &frame_after, Mat4::IDENTITY);
    assert_eq!(lens.state.selected_entity_id, Some(1));
    match bind_cmd {
        Some(SpatialLensCommand::Action(InspectorAction::SetComponentField {
            entity_id,
            field_id,
            value: PropValue::EntityRef(target),
            ..
        })) => {
            assert_eq!(entity_id, 200);
            assert_eq!(field_id, fid::SCENE_INSPECTOR_SELECTED_ENTITY);
            assert_eq!(target, 1);
        }
        other => panic!("expected deferred SetComponentField(EntityRef(1)), got {other:?}"),
    }
}

#[test]
fn dev_tool_marker_survives_rename_and_legacy_markerless_prefab_remains_compatible() {
    let mut store = SceneStore::default();
    materialize_dev_tool_into_scene(&mut store, 70, 5000);

    // Renaming the Slot does NOT break identification when ComponentKind::DevTool is enabled.
    assert!(store
        .apply(CrdtOp::SetProperty {
            ts: OpTimestamp::new(10, 0),
            node: 70,
            prop_key: fid::NODE_NAME,
            value: PropValue::Bytes(b"RenamedMyTool".to_vec()),
        })
        .is_success());
    assert_eq!(
        identify_common_tool_entity(&store, 70),
        Some(CommonToolKind::DevTool)
    );
    assert_eq!(
        resolve_grabbed_common_tool(&store, Some(70)),
        Some(CommonToolKind::DevTool)
    );
    assert_eq!(
        find_live_common_tool_entity(&store, CommonToolKind::DevTool),
        Some(70)
    );

    // Legacy markerless DevTool prefab (NODE_NAME == "DevTool" + ConeMesh + ConeCollider +
    // MeshRenderer, without ComponentKind::DevTool) remains backward compatible.
    let (pos, rot) = compute_dev_tool_spawn_pose(Vec3::new(0.0, 1.6, 0.0), Vec3::NEG_Z);
    let Some(mut legacy_prefab) = build_dev_tool_prefab(pos, rot) else {
        panic!("expected valid DevTool prefab");
    };
    legacy_prefab
        .components
        .retain(|c| c.component_kind != ComponentKind::DevTool.as_u16() as u32);
    let Some(doc) = subtree_prefab_from_edit_spawn_prefab(&legacy_prefab) else {
        panic!("legacy markerless DevTool prefab must pass wire validation");
    };
    let entity_map: Vec<(u32, u32)> = legacy_prefab
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.local_entity_id, 30 + i as u32))
        .collect();
    let component_map: Vec<(u64, u64)> = legacy_prefab
        .components
        .iter()
        .enumerate()
        .map(|(i, c)| (c.local_component_id, 6000 + i as u64))
        .collect();
    let Some(plan) = remap_subtree_with_fixed_map(
        &doc.prefab,
        Some(None),
        &entity_map,
        &component_map,
        ExternalRefPolicy::Clear,
        OpTimestamp::new(11, 1),
    ) else {
        panic!("remap_subtree_with_fixed_map must succeed");
    };
    assert!(apply_duplicate_plan_sparse(&mut store, &plan));
    assert_eq!(
        identify_common_tool_entity(&store, 30),
        Some(CommonToolKind::DevTool)
    );
    // Lowest-ID lookup considers both marker-backed (70) and legacy (30) entities.
    assert_eq!(
        find_live_common_tool_entity(&store, CommonToolKind::DevTool),
        Some(30)
    );

    // Disabling ConeCollider on the legacy markerless prefab invalidates it fail-closed.
    let legacy_collider = store
        .entity_components(30)
        .find(|c| c.kind == ComponentKind::ConeCollider)
        .map(|c| c.id);
    let Some(legacy_collider) = legacy_collider else {
        panic!("expected ConeCollider on legacy DevTool entity 30");
    };
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: OpTimestamp::new(12, 0),
            component_id: legacy_collider,
            enabled: false,
        })
        .is_success());
    assert_eq!(identify_common_tool_entity(&store, 30), None);
    assert_eq!(
        find_live_common_tool_entity(&store, CommonToolKind::DevTool),
        Some(70)
    );
}

#[test]
fn per_hand_tool_equip_state_isolates_left_and_right_hands_and_resets_both() {
    let mut store = SceneStore::default();
    assert!(store.seed_node(10, None));
    assert!(store.seed_node(20, None));
    materialize_dev_tool_into_scene(&mut store, 40, 7000);
    materialize_dev_tool_into_scene(&mut store, 80, 8000);

    let mut hands = PerHandToolEquipState::new();
    assert_eq!(
        hands
            .hand_mut(HandSide::Left)
            .equip_grabbed(CommonToolKind::DevTool, 40, &store, false),
        ToolEquipOutcome::EquippedExisting {
            kind: CommonToolKind::DevTool,
            entity_id: 40,
        }
    );
    assert_eq!(hands.hand(HandSide::Right).equipped_kind(), None);

    assert_eq!(
        hands
            .hand_mut(HandSide::Right)
            .equip_grabbed(CommonToolKind::DevTool, 80, &store, false),
        ToolEquipOutcome::EquippedExisting {
            kind: CommonToolKind::DevTool,
            entity_id: 80,
        }
    );

    // Self-hit exclusion is bound per hand's grabbed tool entity (40 vs 80).
    assert_eq!(
        hands.hand_mut(HandSide::Left).select_tip_hit(Some(40)),
        DevToolTipSelectResult::IgnoredSelf
    );
    assert_eq!(
        hands.hand_mut(HandSide::Left).select_tip_hit(Some(10)),
        DevToolTipSelectResult::Selected(10)
    );
    assert_eq!(
        hands.hand_mut(HandSide::Right).select_tip_hit(Some(80)),
        DevToolTipSelectResult::IgnoredSelf
    );
    assert_eq!(
        hands.hand_mut(HandSide::Right).select_tip_hit(Some(20)),
        DevToolTipSelectResult::Selected(20)
    );
    assert_eq!(hands.hand(HandSide::Left).inspector_target(), Some(10));
    assert_eq!(hands.hand(HandSide::Right).inspector_target(), Some(20));

    // Unequipping Left leaves Right intact.
    assert_eq!(
        hands.hand_mut(HandSide::Left).unequip(),
        Some(CommonToolKind::DevTool)
    );
    assert_eq!(hands.hand(HandSide::Left).equipped_kind(), None);
    assert_eq!(hands.hand(HandSide::Left).inspector_target(), None);
    assert_eq!(
        hands.hand(HandSide::Right).equipped_kind(),
        Some(CommonToolKind::DevTool)
    );
    assert_eq!(hands.hand(HandSide::Right).inspector_target(), Some(20));

    // Reset clears both hands completely.
    hands.reset_all();
    assert_eq!(hands.hand(HandSide::Left).equipped_kind(), None);
    assert_eq!(hands.hand(HandSide::Right).equipped_kind(), None);
    assert_eq!(hands.hand(HandSide::Right).inspector_target(), None);
}
