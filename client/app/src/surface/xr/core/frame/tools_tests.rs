//! Unit tests for XR per-hand Common Tools equip parity, Context Radial actions,
//! primary-trigger tip selection → Open Inspector, and non-live / room-leave cleanup (s-936).

use std::sync::Arc;

use alchemy_client_core::gizmo::GizmoMode;
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, remap_subtree_with_fixed_map,
    subtree_prefab_from_edit_spawn_prefab, CrdtOp, ExternalRefPolicy, OpTimestamp, SceneStore,
    TRASH_ENTITY_ID,
};
use glam::{Mat4, Quat, Vec3};

use super::super::grab_scale::{build_held_grab_state, HeldGrabState};
use super::super::XrFrameCore;
use crate::context_radial::{self, ContextItemId, HandSide};
use crate::scene::{EntityPose, SharedState};
use crate::spatial_lens::{InspectorAction, SpatialLensCommand};
use crate::tools::{build_dev_tool_prefab, compute_dev_tool_spawn_pose, CommonToolKind};
use crate::world_hit::{BoxHit, Ray};

fn materialize_dev_tool(store: &mut SceneStore, eid: u32, cid_base: u64) {
    let (pos, rot) = compute_dev_tool_spawn_pose(Vec3::new(0.0, 1.6, 0.0), Vec3::NEG_Z);
    let Some(prefab) = build_dev_tool_prefab(pos, rot) else {
        panic!("expected valid DevTool prefab");
    };
    let Some(doc) = subtree_prefab_from_edit_spawn_prefab(&prefab) else {
        panic!("DevTool prefab must pass wire validation");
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

fn make_hit_pair(hand: HandSide, entity_id: u32) -> (BoxHit, HeldGrabState) {
    let hit = BoxHit { entity_id, t: 1.5 };
    let ray = Ray {
        origin: Vec3::new(0.0, 1.5, 0.0),
        dir: Vec3::NEG_Z,
    };
    let pose = EntityPose {
        x: 0.0,
        y: 1.5,
        z: -1.5,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        ..Default::default()
    };
    (hit, build_held_grab_state(hit, hand, ray, Some(pose)))
}

#[test]
fn xr_per_hand_equip_unequip_and_tip_select_are_independent() {
    let shared = SharedState::new_for_test();
    let mut store = SceneStore::default();
    assert!(store.seed_node(10, None));
    assert!(store.seed_node(20, None));
    materialize_dev_tool(&mut store, 40, 1000);
    materialize_dev_tool(&mut store, 80, 2000);
    shared.scene_store.publish(store);

    let mut core = XrFrameCore::new_for_test(&shared);
    let scene = shared.scene_store.load();

    // Right hand grabs DevTool 80.
    let (_, right_grab) = make_hit_pair(HandSide::Right, 80);
    core.held_grab = Some(right_grab);

    // Opening Context Radial with Left hand must NOT offer Equip for Right hand's grabbed tool.
    core.context_radial.open = true;
    core.context_radial.owner = Some(HandSide::Left);
    let left_input = core.build_xr_context_items_input(
        &scene,
        &shared,
        Some(true),
        Some(true),
        false,
        false,
        false,
    );
    assert_eq!(left_input.equipped_tool, None);
    assert_eq!(left_input.grabbed_tool, None);
    let left_items = context_radial::build_items_with_history(left_input);
    assert!(!left_items
        .iter()
        .any(|it| it.id == ContextItemId::ToolEquip));

    // Opening Context Radial with Right hand offers Equip for DevTool 80.
    core.context_radial.owner = Some(HandSide::Right);
    let right_input = core.build_xr_context_items_input(
        &scene,
        &shared,
        Some(true),
        Some(true),
        false,
        false,
        false,
    );
    assert_eq!(right_input.equipped_tool, None);
    assert_eq!(right_input.grabbed_tool, Some(CommonToolKind::DevTool));
    let right_items = context_radial::build_items_with_history(right_input);
    assert!(right_items
        .iter()
        .any(|it| it.id == ContextItemId::ToolEquip));

    // Equipping on Right hand binds entity 80, clears Grab + same-frame Grab Intent,
    // and leaves Left hand unequipped.
    if let Ok(mut intent) = shared.intent.lock() {
        intent.grab_entity_id = 80;
    }
    core.handle_xr_tool_equip(&scene, &shared);
    assert!(core.held_grab.is_none());
    let intent_grab = shared
        .intent
        .lock()
        .map(|i| i.grab_entity_id)
        .unwrap_or(u32::MAX);
    assert_eq!(intent_grab, 0);
    assert_eq!(
        core.hand_tools(HandSide::Right).equipped_kind(),
        Some(CommonToolKind::DevTool)
    );
    assert_eq!(core.hand_tools(HandSide::Right).tool_entity_id(), Some(80));
    assert_eq!(core.hand_tools(HandSide::Left).equipped_kind(), None);

    // Equipping DevTool 40 on Left hand leaves Right hand bound to 80.
    let (_, left_grab) = make_hit_pair(HandSide::Left, 40);
    core.held_grab = Some(left_grab);
    core.context_radial.owner = Some(HandSide::Left);
    core.handle_xr_tool_equip(&scene, &shared);
    assert_eq!(core.hand_tools(HandSide::Left).tool_entity_id(), Some(40));
    assert_eq!(core.hand_tools(HandSide::Right).tool_entity_id(), Some(80));

    // Close Context Radial and perform independent tip selection per hand.
    core.context_radial.close();
    let hits = [
        Some(make_hit_pair(HandSide::Left, 10)),
        Some(make_hit_pair(HandSide::Right, 20)),
    ];
    // Left trigger rising edge selects 10 on Left only.
    core.step_xr_tool_tip_select(
        [0.9, 0.0],
        false,
        Some(HandSide::Left),
        None,
        None,
        &hits,
        false,
        false,
        false,
        false,
        None,
        false,
        Mat4::IDENTITY,
        &shared,
    );
    assert_eq!(core.hand_tools(HandSide::Left).inspector_target(), Some(10));
    assert_eq!(core.hand_tools(HandSide::Right).inspector_target(), None);

    // Right trigger rising edge selects 20 on Right without disturbing Left's selection.
    core.step_xr_tool_tip_select(
        [0.9, 0.9],
        false,
        Some(HandSide::Right),
        None,
        None,
        &hits,
        false,
        false,
        false,
        false,
        None,
        false,
        Mat4::IDENTITY,
        &shared,
    );
    assert_eq!(core.hand_tools(HandSide::Left).inspector_target(), Some(10));
    assert_eq!(
        core.hand_tools(HandSide::Right).inspector_target(),
        Some(20)
    );

    // Self-hit on Right's own DevTool entity 80 is ignored (keeps selection 20).
    core.step_xr_tool_tip_select(
        [0.0, 0.0],
        false,
        Some(HandSide::Right),
        None,
        None,
        &hits,
        false,
        false,
        false,
        false,
        None,
        false,
        Mat4::IDENTITY,
        &shared,
    );
    let self_hits = [None, Some(make_hit_pair(HandSide::Right, 80))];
    core.step_xr_tool_tip_select(
        [0.0, 0.9],
        false,
        Some(HandSide::Right),
        None,
        None,
        &self_hits,
        false,
        false,
        false,
        false,
        None,
        false,
        Mat4::IDENTITY,
        &shared,
    );
    assert_eq!(
        core.hand_tools(HandSide::Right).inspector_target(),
        Some(20)
    );

    // Unequipping Left does not affect Right.
    core.context_radial.open = true;
    core.context_radial.owner = Some(HandSide::Left);
    core.handle_xr_tool_unequip();
    assert_eq!(core.hand_tools(HandSide::Left).equipped_kind(), None);
    assert_eq!(core.hand_tools(HandSide::Left).inspector_target(), None);
    assert_eq!(
        core.hand_tools(HandSide::Right).equipped_kind(),
        Some(CommonToolKind::DevTool)
    );
    assert_eq!(
        core.hand_tools(HandSide::Right).inspector_target(),
        Some(20)
    );
}

#[test]
fn xr_context_radial_dev_tool_actions_gizmo_new_entity_and_open_inspector() {
    let shared = SharedState::new_for_test();
    let mut store = SceneStore::default();
    assert!(store.seed_node(10, None));
    materialize_dev_tool(&mut store, 50, 3000);
    shared.scene_store.publish(store);

    let mut core = XrFrameCore::new_for_test(&shared);
    let scene = shared.scene_store.load();
    let _ = core.hand_tools_mut(HandSide::Right).equip_grabbed(
        CommonToolKind::DevTool,
        50,
        &scene,
        false,
    );

    // Context Radial for Right hand exposes Unequip + New Entity + Open Inspector + GizmoMode.
    core.context_radial.open = true;
    core.context_radial.owner = Some(HandSide::Right);
    let input = core.build_xr_context_items_input(&scene, &shared, None, None, false, false, false);
    assert_eq!(input.equipped_tool, Some(CommonToolKind::DevTool));
    let items = context_radial::build_items_with_history(input);
    assert!(items.iter().any(|it| it.id == ContextItemId::ToolUnequip));
    assert!(items.iter().any(|it| it.id == ContextItemId::CreateEntity));
    assert!(items.iter().any(|it| it.id == ContextItemId::Inspector));
    assert!(items.iter().any(|it| it.id == ContextItemId::GizmoMode));

    // GizmoMode cycles Translate -> Rotate -> Scale -> Translate.
    assert_eq!(core.lens.state.gizmo_mode, GizmoMode::Translate);
    core.handle_xr_gizmo_mode();
    assert_eq!(core.lens.state.gizmo_mode, GizmoMode::Rotate);
    core.handle_xr_gizmo_mode();
    assert_eq!(core.lens.state.gizmo_mode, GizmoMode::Scale);
    core.handle_xr_gizmo_mode();
    assert_eq!(core.lens.state.gizmo_mode, GizmoMode::Translate);

    // CreateEntity is fail-closed when not in a Live room.
    core.handle_xr_create_entity(&shared);
    let queued_offline = shared
        .spatial_lens_commands
        .lock()
        .map(|q| q.len())
        .unwrap_or(99);
    assert_eq!(queued_offline, 0);

    // When Live + editable (default offline test AuthGate has no ViewOnly restriction once live),
    // CreateEntity enqueues root Empty CreateNode.
    core.ui.state.room.worlds_in_room = true;
    core.ui.state.room.in_session_peer = true;
    core.ui.state.room.inventory_live_peer = true;
    core.handle_xr_create_entity(&shared);
    let queued = match shared.spatial_lens_commands.lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => panic!("spatial_lens_commands lock poisoned"),
    };
    assert_eq!(queued.len(), 1);
    match &queued[0] {
        SpatialLensCommand::Action(InspectorAction::CreateNode {
            parent_entity_id,
            name,
            primitive_kind,
            ..
        }) => {
            assert_eq!(*parent_entity_id, 0);
            assert_eq!(name, "Empty");
            assert_eq!(*primitive_kind, alchemy_protocol::primitive_kind::EMPTY);
        }
        other => panic!("expected CreateNode Empty command, got {other:?}"),
    }

    // Tip-select entity 10 with Right hand → Open Inspector targets entity 10.
    core.context_radial.close();
    let hits = [None, Some(make_hit_pair(HandSide::Right, 10))];
    core.step_xr_tool_tip_select(
        [0.0, 0.9],
        false,
        Some(HandSide::Right),
        None,
        None,
        &hits,
        false,
        false,
        false,
        false,
        None,
        false,
        Mat4::IDENTITY,
        &shared,
    );
    assert_eq!(
        core.hand_tools(HandSide::Right).inspector_target(),
        Some(10)
    );

    core.context_radial.open = true;
    core.context_radial.owner = Some(HandSide::Right);
    let visible = core.handle_xr_context_inspector(
        Vec3::new(0.0, 1.6, 0.0),
        Quat::IDENTITY,
        Some((Vec3::new(0.2, 1.4, -0.2), Quat::IDENTITY)),
        Mat4::IDENTITY,
        &shared,
    );
    assert!(visible);
    assert!(core.lens.is_visible());
    assert_eq!(core.lens.state.selected_entity_id, Some(10));

    // Tip-select empty space → clears selection to Root → Open Inspector targets Root (None).
    core.context_radial.close();
    core.step_xr_tool_tip_select(
        [0.0, 0.0],
        false,
        Some(HandSide::Right),
        None,
        None,
        &[None, None],
        false,
        false,
        false,
        false,
        None,
        false,
        Mat4::IDENTITY,
        &shared,
    );
    core.step_xr_tool_tip_select(
        [0.0, 0.9],
        false,
        Some(HandSide::Right),
        None,
        None,
        &[None, None],
        false,
        false,
        false,
        false,
        None,
        false,
        Mat4::IDENTITY,
        &shared,
    );
    assert_eq!(core.hand_tools(HandSide::Right).inspector_target(), None);

    core.context_radial.open = true;
    core.context_radial.owner = Some(HandSide::Right);
    let visible_root = core.handle_xr_context_inspector(
        Vec3::new(0.0, 1.6, 0.0),
        Quat::IDENTITY,
        Some((Vec3::new(0.2, 1.4, -0.2), Quat::IDENTITY)),
        Mat4::IDENTITY,
        &shared,
    );
    assert!(visible_root);
    assert_eq!(core.lens.state.selected_entity_id, None);
}

#[test]
fn xr_tool_state_clears_on_non_live_entity_and_room_leave() {
    let shared = SharedState::new_for_test();
    let mut store = SceneStore::default();
    assert!(store.seed_node(10, None));
    materialize_dev_tool(&mut store, 60, 4000);
    shared.scene_store.publish(store.clone());

    let mut core = XrFrameCore::new_for_test(&shared);
    let scene = shared.scene_store.load();
    let _ = core.hand_tools_mut(HandSide::Left).equip_grabbed(
        CommonToolKind::DevTool,
        60,
        &scene,
        false,
    );
    let _ = core.hand_tools_mut(HandSide::Left).select_tip_hit(Some(10));
    assert_eq!(core.hand_tools(HandSide::Left).tool_entity_id(), Some(60));
    assert_eq!(core.hand_tools(HandSide::Left).inspector_target(), Some(10));

    // Despawning target entity 10 and DevTool entity 60 clears selection and binding on pre_frame.
    assert!(store
        .apply(CrdtOp::MoveNode {
            ts: OpTimestamp::new(20, 0),
            node: 10,
            new_parent: Some(TRASH_ENTITY_ID),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::MoveNode {
            ts: OpTimestamp::new(21, 0),
            node: 60,
            new_parent: Some(TRASH_ENTITY_ID),
        })
        .is_success());
    shared.scene_store.publish(store);
    core.pre_frame(&shared);
    assert_eq!(core.hand_tools(HandSide::Left).inspector_target(), None);
    assert_eq!(core.hand_tools(HandSide::Left).tool_entity_id(), None);
    assert_eq!(
        core.hand_tools(HandSide::Left).equipped_kind(),
        Some(CommonToolKind::DevTool)
    );

    // Room switch (room_id change) resets both hands completely.
    let _ = core.hand_tools_mut(HandSide::Right).equip(
        CommonToolKind::DevTool,
        &shared.scene_store.load(),
        false,
    );
    assert_eq!(
        core.hand_tools(HandSide::Right).equipped_kind(),
        Some(CommonToolKind::DevTool)
    );
    if let Ok(mut rid) = shared.room_id.lock() {
        *rid = Arc::<str>::from("next-room");
    }
    core.pre_frame(&shared);
    assert_eq!(core.hand_tools(HandSide::Left).equipped_kind(), None);
    assert_eq!(core.hand_tools(HandSide::Right).equipped_kind(), None);

    // Leaving a live room while keeping the same room_id (`room_save_live: true -> false`)
    // also resets both hands completely.
    core.ui.state.room.worlds_in_room = true;
    core.ui.state.room.in_session_peer = true;
    core.ui.state.room.inventory_live_peer = true;
    core.pre_frame(&shared);
    let _ = core.hand_tools_mut(HandSide::Left).equip(
        CommonToolKind::DevTool,
        &shared.scene_store.load(),
        false,
    );
    assert_eq!(
        core.hand_tools(HandSide::Left).equipped_kind(),
        Some(CommonToolKind::DevTool)
    );
    core.ui.state.room.worlds_in_room = false;
    core.ui.state.room.in_session_peer = false;
    core.ui.state.room.inventory_live_peer = false;
    core.pre_frame(&shared);
    assert_eq!(core.hand_tools(HandSide::Left).equipped_kind(), None);
    assert_eq!(core.hand_tools(HandSide::Right).equipped_kind(), None);
}
