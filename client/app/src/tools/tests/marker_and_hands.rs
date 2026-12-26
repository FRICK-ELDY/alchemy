//! Unit tests for connected Open Inspector deferred selection, marker-first / legacy
//! Common Tool identification, and XR per-hand `PerHandToolEquipState` isolation (s-936).

use std::sync::Arc;

use alchemy_protocol::edit_field_id as fid;
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, remap_subtree_with_fixed_map,
    subtree_prefab_from_edit_spawn_prefab, ComponentKind, CrdtOp, ExternalRefPolicy, OpTimestamp,
    PropValue, SceneStore, TRASH_ENTITY_ID,
};
use base64::Engine;
use glam::{Mat4, Quat, Vec3};

use super::materialize_dev_tool_into_scene;
use crate::context_radial::HandSide;
use crate::scene::SharedState;
use crate::spatial_lens::shared_slot::build_shared_scene_inspector_prefab;
use crate::spatial_lens::{
    FrameViewPair, InspectorAction, SpatialLensCommand, SpatialLensController,
};
use crate::tools::{
    build_dev_tool_prefab, build_flux_tool_prefab, compute_dev_tool_spawn_pose,
    find_live_common_tool_entity, identify_common_tool_entity, resolve_flux_pack_target,
    resolve_formula_root_for_entity, resolve_grabbed_common_tool, CommonToolContextAction,
    CommonToolKind, CommonToolSpec, DevToolTipSelectResult, FluxToolSelectResult,
    PerHandToolEquipState, ToolEquipOutcome, ToolEquipState, FLUX_TOOL_SLOT_NAME,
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
    {
        let mut world = shared.world.write();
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

fn materialize_flux_tool_into_scene(store: &mut SceneStore, entity_id: u32, cid_base: u64) {
    let Some(prefab) = build_flux_tool_prefab(Vec3::new(0.0, 1.2, -0.8), Quat::IDENTITY) else {
        panic!("expected valid FluxTool prefab");
    };
    let Some(subtree) = subtree_prefab_from_edit_spawn_prefab(&prefab) else {
        panic!("FluxTool prefab must pass fail-closed wire validation");
    };
    let entity_map = vec![(1u32, entity_id)];
    let component_map: Vec<(u64, u64)> = prefab
        .components
        .iter()
        .map(|c| (c.local_component_id, cid_base + c.local_component_id))
        .collect();
    let Some(plan) = remap_subtree_with_fixed_map(
        &subtree.prefab,
        None,
        &entity_map,
        &component_map,
        ExternalRefPolicy::Clear,
        OpTimestamp::new(200 + u64::from(entity_id), 1),
    ) else {
        panic!("FluxTool remap plan must succeed");
    };
    assert!(apply_duplicate_plan_sparse(store, &plan));
}

#[test]
fn flux_tool_prefab_marker_first_rename_resilient_and_fail_closed() {
    let mut store = SceneStore::new();
    materialize_flux_tool_into_scene(&mut store, 50, 9000);

    // Spec metadata sanity check.
    let spec: &CommonToolSpec = CommonToolKind::FluxTool.spec();
    assert_eq!(spec.kind, CommonToolKind::FluxTool);
    assert_eq!(spec.marker_component, ComponentKind::FluxTool);
    assert_eq!(spec.slot_name, FLUX_TOOL_SLOT_NAME);
    assert_eq!(CommonToolKind::FluxTool.display_name(), "Flux Tool");
    assert_eq!(
        CommonToolKind::FluxTool.context_actions(),
        &[
            CommonToolContextAction::OpenNodeBrowser,
            CommonToolContextAction::PackUnpack,
            CommonToolContextAction::SetPackingRoot,
            CommonToolContextAction::DeleteNode,
        ]
    );
    assert_eq!(
        identify_common_tool_entity(&store, 50),
        Some(CommonToolKind::FluxTool)
    );
    assert_eq!(
        find_live_common_tool_entity(&store, CommonToolKind::FluxTool),
        Some(50)
    );

    // Renaming the Slot does NOT break identification when ComponentKind::FluxTool is enabled.
    assert!(store
        .apply(CrdtOp::SetProperty {
            ts: OpTimestamp::new(400, 1),
            node: 50,
            prop_key: alchemy_protocol::edit_field_id::NODE_NAME,
            value: PropValue::Bytes(b"My Node Wand".to_vec()),
        })
        .is_success());
    assert_eq!(
        identify_common_tool_entity(&store, 50),
        Some(CommonToolKind::FluxTool)
    );

    // Disabling the marker fails closed (None).
    let Some(marker_cid) = store
        .entity_components(50)
        .find(|c| c.kind == ComponentKind::FluxTool)
        .map(|c| c.id)
    else {
        panic!("expected FluxTool marker component");
    };
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: OpTimestamp::new(401, 1),
            component_id: marker_cid,
            enabled: false,
        })
        .is_success());
    assert_eq!(identify_common_tool_entity(&store, 50), None);
    assert_eq!(
        find_live_common_tool_entity(&store, CommonToolKind::FluxTool),
        None
    );

    // Re-enabling restores identification, then detaching fails closed.
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: OpTimestamp::new(402, 1),
            component_id: marker_cid,
            enabled: true,
        })
        .is_success());
    assert_eq!(
        identify_common_tool_entity(&store, 50),
        Some(CommonToolKind::FluxTool)
    );
    assert!(store
        .apply(CrdtOp::DetachComponent {
            ts: OpTimestamp::new(403, 1),
            component_id: marker_cid,
        })
        .is_success());
    assert_eq!(identify_common_tool_entity(&store, 50), None);

    // A markerless entity merely named "FluxTool" fails closed (no legacy name fallback).
    assert!(store.seed_node(51, None));
    assert!(store
        .apply(CrdtOp::SetProperty {
            ts: OpTimestamp::new(404, 1),
            node: 51,
            prop_key: alchemy_protocol::edit_field_id::NODE_NAME,
            value: PropValue::Bytes(FLUX_TOOL_SLOT_NAME.as_bytes().to_vec()),
        })
        .is_success());
    assert_eq!(identify_common_tool_entity(&store, 51), None);
}

#[test]
fn flux_tool_switch_idempotent_self_hit_reset_and_dead_entity_pruning() {
    let mut store = SceneStore::new();
    // FormulaRoot 100 -> child FormulaNode 101, plus standalone entity 102.
    assert!(store.seed_node(100, None));
    assert!(store.seed_node(101, Some(100)));
    assert!(store.seed_node(102, None));
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(10, 1),
            component_id: 1000,
            owner: 100,
            kind: ComponentKind::FormulaRoot,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(11, 1),
            component_id: 1001,
            owner: 101,
            kind: ComponentKind::FormulaNode,
        })
        .is_success());
    materialize_dev_tool_into_scene(&mut store, 40, 7000);
    materialize_flux_tool_into_scene(&mut store, 60, 8000);

    let mut state = ToolEquipState::new();
    // Equip DevTool and select entity 102.
    assert_eq!(
        state.equip(CommonToolKind::DevTool, &store, true),
        ToolEquipOutcome::EquippedExisting {
            kind: CommonToolKind::DevTool,
            entity_id: 40,
        }
    );
    assert_eq!(
        state.select_tip_hit(Some(102)),
        DevToolTipSelectResult::Selected(102)
    );
    assert_eq!(state.inspector_target(), Some(102));

    // Switch DevTool -> FluxTool: clears DevTool selection and binds to FluxTool entity 60.
    assert_eq!(
        state.equip(CommonToolKind::FluxTool, &store, true),
        ToolEquipOutcome::EquippedExisting {
            kind: CommonToolKind::FluxTool,
            entity_id: 60,
        }
    );
    assert_eq!(state.inspector_target(), None);
    assert_eq!(state.tool_entity_id(), Some(60));

    // Self-hit on FluxTool entity 60 is ignored fail-closed.
    assert_eq!(
        state.select_flux_node(Some(60)),
        FluxToolSelectResult::IgnoredSelf
    );
    assert_eq!(state.flux_selected_node(), None);

    // Select child node 101 and resolve enclosing FormulaRoot 100.
    assert_eq!(
        state.select_flux_node(Some(101)),
        FluxToolSelectResult::Selected(101)
    );
    assert_eq!(resolve_formula_root_for_entity(&store, 101), Some(100));
    assert_eq!(resolve_flux_pack_target(&store, &state), Some(100));
    assert!(state.set_flux_packing_root(Some(100)));
    assert_eq!(state.flux_packing_root(), Some(100));

    // Re-equipping FluxTool is idempotent and preserves selected_node_id + packing_root_entity_id.
    assert_eq!(
        state.equip(CommonToolKind::FluxTool, &store, true),
        ToolEquipOutcome::AlreadyEquipped(CommonToolKind::FluxTool)
    );
    assert_eq!(state.flux_selected_node(), Some(101));
    assert_eq!(state.flux_packing_root(), Some(100));

    // Despawning node 101 prunes selected_node_id while keeping live packing_root_entity_id 100.
    assert!(store
        .apply(CrdtOp::MoveNode {
            ts: OpTimestamp::new(500, 1),
            node: 101,
            new_parent: Some(TRASH_ENTITY_ID),
        })
        .is_success());
    state.sync_from_scene(&store);
    assert_eq!(state.flux_selected_node(), None);
    assert_eq!(state.flux_packing_root(), Some(100));

    // Despawning FormulaRoot 100 prunes packing_root_entity_id as well.
    assert!(store
        .apply(CrdtOp::MoveNode {
            ts: OpTimestamp::new(501, 1),
            node: 100,
            new_parent: Some(TRASH_ENTITY_ID),
        })
        .is_success());
    state.sync_from_scene(&store);
    assert_eq!(state.flux_packing_root(), None);

    // Switching FluxTool -> DevTool clears FluxTool state; reset() clears all state.
    assert!(state.set_flux_packing_root(Some(102)));
    assert_eq!(
        state.equip(CommonToolKind::DevTool, &store, true),
        ToolEquipOutcome::EquippedExisting {
            kind: CommonToolKind::DevTool,
            entity_id: 40,
        }
    );
    assert_eq!(state.flux_packing_root(), None);
    assert!(!state.set_flux_packing_root(Some(102)));

    assert_eq!(
        state.equip(CommonToolKind::FluxTool, &store, true),
        ToolEquipOutcome::EquippedExisting {
            kind: CommonToolKind::FluxTool,
            entity_id: 60,
        }
    );
    let _ = state.select_flux_node(Some(102));
    assert!(state.set_flux_packing_root(Some(102)));
    state.reset();
    assert_eq!(state.equipped_kind(), None);
    assert_eq!(state.flux_selected_node(), None);
    assert_eq!(state.flux_packing_root(), None);

    // PerHandToolEquipState keeps Left=DevTool and Right=FluxTool strictly isolated.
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
    assert_eq!(
        hands
            .hand_mut(HandSide::Right)
            .equip_grabbed(CommonToolKind::FluxTool, 60, &store, false),
        ToolEquipOutcome::EquippedExisting {
            kind: CommonToolKind::FluxTool,
            entity_id: 60,
        }
    );
    assert_eq!(
        hands.hand_mut(HandSide::Right).select_flux_node(Some(60)),
        FluxToolSelectResult::IgnoredSelf
    );
    assert_eq!(
        hands.hand_mut(HandSide::Right).select_flux_node(Some(102)),
        FluxToolSelectResult::Selected(102)
    );
    assert!(hands
        .hand_mut(HandSide::Right)
        .set_flux_packing_root(Some(102)));
    assert_eq!(hands.hand(HandSide::Left).flux_selected_node(), None);
    assert_eq!(hands.hand(HandSide::Right).flux_packing_root(), Some(102));
    hands.reset_all();
    assert_eq!(hands.hand(HandSide::Left).equipped_kind(), None);
    assert_eq!(hands.hand(HandSide::Right).equipped_kind(), None);
    assert_eq!(hands.hand(HandSide::Right).flux_packing_root(), None);
}

#[test]
fn flux_tool_delete_and_pack_helpers_fail_closed_on_non_formula_node_and_locked_ancestors() {
    use alchemy_protocol::{edit_field_id, SCENE_FLAG_LOCKED};
    use alchemy_shared_sim::PropValue;

    let mut store = SceneStore::new();
    // Plain world entity (700) without FormulaNode, FormulaRoot (710), FormulaNode child (711).
    assert!(store.seed_node(700, None));
    assert!(store.seed_node(710, None));
    assert!(store.seed_node(711, Some(710)));
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(10, 0),
            component_id: 7100,
            owner: 710,
            kind: ComponentKind::FormulaRoot,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(11, 0),
            component_id: 7110,
            owner: 711,
            kind: ComponentKind::FormulaNode,
        })
        .is_success());

    let mut state = ToolEquipState::new();
    let _ = state.equip(CommonToolKind::FluxTool, &store, false);
    let _ = state.select_flux_node(Some(711));

    // Plain world entity is never deletable by FluxTool DeleteNode; unlocked FormulaNode is.
    assert!(!crate::tools::is_live_deletable_flux_node(&store, 700));
    assert!(!crate::tools::is_live_deletable_flux_node(&store, 710));
    assert!(crate::tools::is_live_deletable_flux_node(&store, 711));
    assert_eq!(
        crate::tools::resolve_flux_pack_target(&store, &state),
        Some(710)
    );

    // Locking the node itself blocks DeleteNode fail-closed while root remains packable.
    assert!(store
        .apply(CrdtOp::SetProperty {
            ts: OpTimestamp::new(20, 0),
            node: 711,
            prop_key: edit_field_id::FLAGS,
            value: PropValue::U32(SCENE_FLAG_LOCKED),
        })
        .is_success());
    assert!(!crate::tools::is_live_deletable_flux_node(&store, 711));
    assert_eq!(
        crate::tools::resolve_flux_pack_target(&store, &state),
        Some(710)
    );

    // Unlock node and lock parent FormulaRoot: both DeleteNode and PackUnpack fail-closed.
    assert!(store
        .apply(CrdtOp::SetProperty {
            ts: OpTimestamp::new(21, 0),
            node: 711,
            prop_key: edit_field_id::FLAGS,
            value: PropValue::U32(0),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetProperty {
            ts: OpTimestamp::new(22, 0),
            node: 710,
            prop_key: edit_field_id::FLAGS,
            value: PropValue::U32(SCENE_FLAG_LOCKED),
        })
        .is_success());
    assert!(!crate::tools::is_live_deletable_flux_node(&store, 711));
    assert_eq!(crate::tools::resolve_flux_pack_target(&store, &state), None);
}
