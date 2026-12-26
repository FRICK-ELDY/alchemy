use std::sync::Arc;

use alchemy_protocol::edit_field_id as fid;
use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};
use base64::Engine;
use glam::{Mat4, Vec3};

use crate::scene::{EntityPose, SharedState};
use crate::spatial_lens::extract::InspectorScalarScrub;
use crate::spatial_lens::laser::InteractionLaserConfig;
use crate::spatial_lens::shared_slot::{
    can_operate_shared_inspector, inspector_allows_grab_hit_multi, list_live_scene_inspector_slots,
    MAX_SHARED_INSPECTOR_SLOTS, SCENE_INSPECTOR_SLOT_NAME,
};
use crate::spatial_lens::{
    FrameViewPair, InspectorAction, SpatialLensCommand, SpatialLensController,
    SpatialLensPointerInput,
};
use crate::world_hit::Ray;

fn make_role_jwt(sub: &str, role: &str) -> String {
    let body = format!(r#"{{"sub":"{sub}","role":"{role}"}}"#);
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body.as_bytes());
    format!("eyJhbGciOiJSUzI1NiJ9.{payload}.sig")
}

fn make_connected_shared(
    sub: &str,
    role: &str,
    host_token: bool,
    owner_sub: Option<&str>,
) -> SharedState {
    let shared = SharedState::new_for_test();
    if let Ok(mut w) = shared.wire_cap.lock() {
        *w = Some(Arc::from("test-cap"));
    }
    shared.commit_room_aead([0xAB; 32], 1);
    if let Ok(mut s) = shared.intent_session.lock() {
        *s = Some(crate::sync::intent_session::IntentSession::new());
    }
    if let Ok(mut auth) = shared.auth.lock() {
        let jwt = make_role_jwt(sub, role);
        auth.apply_room(jwt.clone(), sub.to_string(), 300, false);
        if host_token {
            auth.set_host_room_token(Some(jwt));
        }
        auth.set_room_owner_sub(owner_sub.map(str::to_string));
    }
    shared
}

fn add_inspector_slot(
    store: &mut SceneStore,
    lamport: &mut u64,
    entity_id: u32,
    cid_base: u64,
    root_entity: u32,
    selected_entity: u32,
) -> u64 {
    let mut next_ts = || {
        *lamport += 1;
        OpTimestamp::new(*lamport, 1)
    };
    store.apply_sparse(CrdtOp::SpawnNode {
        ts: next_ts(),
        node: entity_id,
        parent: None,
    });
    store.apply_sparse(CrdtOp::SetProperty {
        ts: next_ts(),
        node: entity_id,
        prop_key: fid::NODE_NAME,
        value: PropValue::Bytes(format!("{SCENE_INSPECTOR_SLOT_NAME}-{entity_id}").into_bytes()),
    });
    store.apply_sparse(CrdtOp::SetProperty {
        ts: next_ts(),
        node: entity_id,
        prop_key: fid::NODE_ACTIVE,
        value: PropValue::Bool(true),
    });

    let cid_root = cid_base;
    let cid_collider = cid_base + 1;
    let cid_canvas = cid_base + 2;
    let cid_grab = cid_base + 3;
    let cid_inspector = cid_base + 4;

    for (cid, kind) in [
        (cid_root, ComponentKind::ObjectRoot),
        (cid_collider, ComponentKind::BoxCollider),
        (cid_canvas, ComponentKind::Canvas),
        (cid_grab, ComponentKind::Grabbable),
        (cid_inspector, ComponentKind::SceneInspector),
    ] {
        store.apply_sparse(CrdtOp::AttachComponent {
            ts: next_ts(),
            component_id: cid,
            owner: entity_id,
            kind,
        });
    }
    for (cid, prop_key, value) in [
        (cid_canvas, fid::UI_CANVAS_WIDTH_M, PropValue::F32(1.52)),
        (cid_canvas, fid::UI_CANVAS_HEIGHT_M, PropValue::F32(1.04)),
        (cid_canvas, fid::UI_CANVAS_RES_X, PropValue::F32(760.0)),
        (cid_canvas, fid::UI_CANVAS_RES_Y, PropValue::F32(520.0)),
        (
            cid_canvas,
            fid::UI_CANVAS_COLLIDER,
            PropValue::ComponentRef(cid_collider),
        ),
        (
            cid_inspector,
            fid::SCENE_INSPECTOR_ROOT_ENTITY,
            PropValue::EntityRef(root_entity),
        ),
        (
            cid_inspector,
            fid::SCENE_INSPECTOR_SELECTED_ENTITY,
            PropValue::EntityRef(selected_entity),
        ),
    ] {
        store.apply_sparse(CrdtOp::SetComponentProperty {
            ts: next_ts(),
            component_id: cid,
            prop_key,
            value,
        });
    }
    cid_inspector
}

fn spawn_named_node(
    store: &mut SceneStore,
    lamport: &mut u64,
    entity_id: u32,
    parent: Option<u32>,
    name: &str,
) {
    let mut next_ts = || {
        *lamport += 1;
        OpTimestamp::new(*lamport, 1)
    };
    store.apply_sparse(CrdtOp::SpawnNode {
        ts: next_ts(),
        node: entity_id,
        parent,
    });
    store.apply_sparse(CrdtOp::SetProperty {
        ts: next_ts(),
        node: entity_id,
        prop_key: fid::NODE_NAME,
        value: PropValue::Bytes(name.as_bytes().to_vec()),
    });
    store.apply_sparse(CrdtOp::SetProperty {
        ts: next_ts(),
        node: entity_id,
        prop_key: fid::NODE_ACTIVE,
        value: PropValue::Bool(true),
    });
}

fn set_pose(shared: &SharedState, entity_id: u32, pos: [f32; 3]) {
    {
        let mut world = shared.world.write();
        world.entities.insert(
            entity_id,
            EntityPose {
                x: pos[0],
                y: pos[1],
                z: pos[2],
                qx: 0.0,
                qy: 0.0,
                qz: 0.0,
                qw: 1.0,
                ..EntityPose::default()
            },
        );
    }
}

#[test]
fn multi_inspector_slots_keep_independent_root_selection_and_volatile_state() {
    let shared = make_connected_shared("u-host", "host", true, Some("u-host"));
    let mut store = SceneStore::new();
    let mut lamport = 1u64;

    // Two independent subtrees: 100 -> 101 and 200 -> 201.
    spawn_named_node(&mut store, &mut lamport, 100, None, "AlphaRoot");
    spawn_named_node(&mut store, &mut lamport, 101, Some(100), "AlphaChild");
    spawn_named_node(&mut store, &mut lamport, 200, None, "BetaRoot");
    spawn_named_node(&mut store, &mut lamport, 201, Some(200), "BetaChild");

    // Two shared SceneInspector Slots placed side by side facing +Z.
    let _cid_a = add_inspector_slot(&mut store, &mut lamport, 42, 1000, 100, 101);
    let _cid_b = add_inspector_slot(&mut store, &mut lamport, 77, 2000, 200, 201);
    set_pose(&shared, 42, [-2.0, 1.5, -2.0]);
    set_pose(&shared, 77, [2.0, 1.5, -2.0]);

    assert_eq!(
        list_live_scene_inspector_slots(&store, &[], MAX_SHARED_INSPECTOR_SLOTS),
        vec![42, 77]
    );
    assert!(inspector_allows_grab_hit_multi(
        &[42, 77],
        Some(2.0),
        42,
        2.0
    ));
    assert!(inspector_allows_grab_hit_multi(
        &[42, 77],
        Some(2.0),
        77,
        2.0
    ));
    assert!(!inspector_allows_grab_hit_multi(
        &[42, 77],
        Some(2.0),
        100,
        3.0
    ));

    let frame = FrameViewPair::new(None, Arc::new(store));
    let laser_cfg = InteractionLaserConfig::default();
    let mut ctrl = SpatialLensController::new();

    // First tick binds both Slots and packs 2 independent headers.
    let _ = ctrl.tick_with_space(
        SpatialLensPointerInput {
            eye_pos: Vec3::new(0.0, 1.5, 0.0),
            ray: None,
            ray_already_smoothed: true,
            primary_down: false,
            trigger_analog: 0.0,
            active_grab_entity: None,
        },
        Mat4::IDENTITY,
        &shared,
        &frame,
        &laser_cfg,
    );
    assert_eq!(ctrl.visible_panel_count(), 2);
    assert_eq!(ctrl.headers.len(), 2);
    assert!(ctrl.is_shared_slot_entity(42));
    assert!(ctrl.is_shared_slot_entity(77));

    // Verify each Slot's RootEntity / SelectedEntity and filtered Hierarchy rows are isolated.
    {
        let Some(slot_a) = ctrl.slot_state_mut(42) else {
            panic!("Slot 42 must be bound");
        };
        assert_eq!(slot_a.root_entity_id, Some(100));
        assert_eq!(slot_a.selected_entity_id, Some(101));
        let rows_a: Vec<u32> = slot_a
            .ensure_hierarchy_cache(&frame)
            .iter()
            .map(|r| r.entity_id)
            .collect();
        assert_eq!(rows_a, vec![100, 101]);
        // Set local volatile state on Slot 42 (search filter + collapsed sets).
        slot_a.set_hierarchy_filter("Alpha");
        slot_a.collapsed_components.insert(999);
        slot_a.toggle_hierarchy_collapse(100);
    }
    {
        let Some(slot_b) = ctrl.slot_state_mut(77) else {
            panic!("Slot 77 must be bound");
        };
        assert_eq!(slot_b.root_entity_id, Some(200));
        assert_eq!(slot_b.selected_entity_id, Some(201));
        let rows_b: Vec<u32> = slot_b
            .ensure_hierarchy_cache(&frame)
            .iter()
            .map(|r| r.entity_id)
            .collect();
        assert_eq!(rows_b, vec![200, 201]);
        assert!(slot_b.hierarchy_filter().is_empty());
        assert!(slot_b.collapsed_components.is_empty());
        assert!(slot_b.collapsed_entities().is_empty());
    }

    // Aim ray directly at Slot 77: focus swaps to Slot 77 without disturbing Slot 42's state.
    let ray_to_b = Ray {
        origin: Vec3::new(2.0, 1.5, 0.0),
        dir: Vec3::NEG_Z,
    };
    let _ = ctrl.tick_with_space(
        SpatialLensPointerInput {
            eye_pos: Vec3::new(2.0, 1.5, 0.0),
            ray: Some(ray_to_b),
            ray_already_smoothed: true,
            primary_down: false,
            trigger_analog: 0.0,
            active_grab_entity: None,
        },
        Mat4::IDENTITY,
        &shared,
        &frame,
        &laser_cfg,
    );
    assert_eq!(ctrl.state.shared_slot_entity_id, Some(77));
    {
        let Some(slot_a) = ctrl.slot_state(42) else {
            panic!("Slot 42 must remain bound");
        };
        assert_eq!(slot_a.root_entity_id, Some(100));
        assert_eq!(slot_a.selected_entity_id, Some(101));
        assert_eq!(slot_a.hierarchy_filter(), "Alpha");
        assert!(slot_a.collapsed_components.contains(&999));
        assert!(slot_a.is_hierarchy_collapsed(100));
        assert_eq!(slot_a.hovered_binding, 0);
    }

    // While Slot 77 holds an active scalar scrub, sweeping the ray over Slot 42 must NOT
    // steal focus or corrupt Slot 42's selection / volatile state.
    ctrl.state.scalar_scrub = Some(InspectorScalarScrub {
        field_binding: 12345,
        start_u: 100.0,
        base_value: 1.0,
    });
    let ray_to_a = Ray {
        origin: Vec3::new(-2.0, 1.5, 0.0),
        dir: Vec3::NEG_Z,
    };
    let _ = ctrl.tick_with_space(
        SpatialLensPointerInput {
            eye_pos: Vec3::new(-2.0, 1.5, 0.0),
            ray: Some(ray_to_a),
            ray_already_smoothed: true,
            primary_down: true,
            trigger_analog: 1.0,
            active_grab_entity: None,
        },
        Mat4::IDENTITY,
        &shared,
        &frame,
        &laser_cfg,
    );
    assert_eq!(ctrl.state.shared_slot_entity_id, Some(77));
    assert!(ctrl.state.scalar_scrub.is_some());
    {
        let Some(slot_a) = ctrl.slot_state(42) else {
            panic!("Slot 42 must remain intact");
        };
        assert_eq!(slot_a.selected_entity_id, Some(101));
        assert!(slot_a.scalar_scrub.is_none());
    }
}

#[test]
fn remote_peer_selected_entity_change_syncs_immediately_to_local_render() {
    let shared = make_connected_shared("u-host", "host", true, Some("u-host"));
    let mut store = SceneStore::new();
    let mut lamport = 1u64;

    spawn_named_node(&mut store, &mut lamport, 100, None, "FirstTarget");
    spawn_named_node(&mut store, &mut lamport, 200, None, "SecondTarget");
    let cid_inspector = add_inspector_slot(&mut store, &mut lamport, 42, 1000, 0, 100);
    set_pose(&shared, 42, [0.0, 1.5, -2.0]);

    let frame_v1 = FrameViewPair::new(None, Arc::new(store.clone()));
    let laser_cfg = InteractionLaserConfig::default();
    let mut ctrl = SpatialLensController::new();

    let _ = ctrl.tick_with_space(
        SpatialLensPointerInput {
            eye_pos: Vec3::new(0.0, 1.5, 0.0),
            ray: None,
            ray_already_smoothed: true,
            primary_down: false,
            trigger_analog: 0.0,
            active_grab_entity: None,
        },
        Mat4::IDENTITY,
        &shared,
        &frame_v1,
        &laser_cfg,
    );
    assert_eq!(ctrl.state.selected_entity_id, Some(100));
    let prims_v1 = ctrl.prims.clone();
    assert!(!prims_v1.is_empty());

    // Remote peer updates SceneInspector.SelectedEntity -> 200 in room SceneStore.
    lamport += 1;
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(lamport, 2),
        component_id: cid_inspector,
        prop_key: fid::SCENE_INSPECTOR_SELECTED_ENTITY,
        value: PropValue::EntityRef(200),
    });
    let frame_v2 = FrameViewPair::new(None, Arc::new(store));

    let _ = ctrl.tick_with_space(
        SpatialLensPointerInput {
            eye_pos: Vec3::new(0.0, 1.5, 0.0),
            ray: None,
            ray_already_smoothed: true,
            primary_down: false,
            trigger_analog: 0.0,
            active_grab_entity: None,
        },
        Mat4::IDENTITY,
        &shared,
        &frame_v2,
        &laser_cfg,
    );
    assert_eq!(
        ctrl.state.selected_entity_id,
        Some(200),
        "remote SelectedEntity change must reflect on the very next tick"
    );
    assert_ne!(
        ctrl.prims.len(),
        0,
        "repacked inspector panel must remain rendered"
    );
    // Clicking a hierarchy row on a shared Slot emits SetComponentField(SCENE_INSPECTOR_SELECTED_ENTITY).
    let pending = shared
        .pending_edits
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let row_binding = crate::spatial_lens::extract::INSPECT_ACTION_CLEAR_SELECTION;
    let (consumed, action) =
        ctrl.state
            .handle_click_with_frame(row_binding, &frame_v2, &pending, &shared.epoch);
    assert!(consumed);
    assert_eq!(
        action,
        Some(InspectorAction::SetComponentField {
            entity_id: 42,
            component_id: cid_inspector,
            field_id: fid::SCENE_INSPECTOR_SELECTED_ENTITY,
            value: PropValue::EntityRef(0),
        })
    );
}

#[test]
fn permission_gate_disables_inspector_input_for_view_only_guest_and_allows_authorized() {
    // 1) View-only guest (not host, not owner, not editor) -> read-only.
    let viewer = make_connected_shared("u-viewer", "guest", false, Some("u-owner"));
    assert!(!can_operate_shared_inspector(&viewer));

    let mut store = SceneStore::new();
    let mut lamport = 1u64;
    spawn_named_node(&mut store, &mut lamport, 100, None, "BoxA");
    let _cid = add_inspector_slot(&mut store, &mut lamport, 42, 1000, 0, 100);
    set_pose(&viewer, 42, [0.0, 1.5, -2.0]);
    let frame = FrameViewPair::new(None, Arc::new(store));
    let laser_cfg = InteractionLaserConfig::default();

    let mut ctrl = SpatialLensController::new();
    // Cannot spawn a new shared inspector when view-only.
    assert!(ctrl
        .spawn_additional_shared(Vec3::ZERO, Vec3::NEG_Z, 1.4, Mat4::IDENTITY, &viewer)
        .is_none());
    let (_vis, toggle_cmd) = ctrl.toggle_shared(
        Vec3::ZERO,
        Vec3::NEG_Z,
        None,
        1.4,
        Mat4::IDENTITY,
        &viewer,
        &frame,
    );
    assert!(toggle_cmd.is_none());

    // Peer-opened shared inspector IS visible to viewer, but strictly read-only.
    let ray_center = Ray {
        origin: Vec3::new(0.0, 1.5, 0.0),
        dir: Vec3::NEG_Z,
    };
    let cmds = ctrl.tick_with_space(
        SpatialLensPointerInput {
            eye_pos: Vec3::new(0.0, 1.5, 0.0),
            ray: Some(ray_center),
            ray_already_smoothed: true,
            primary_down: true,
            trigger_analog: 1.0,
            active_grab_entity: None,
        },
        Mat4::IDENTITY,
        &viewer,
        &frame,
        &laser_cfg,
    );
    assert!(ctrl.is_visible());
    assert!(ctrl.state.read_only);
    assert_eq!(ctrl.state.hovered_binding, 0);
    assert!(cmds.is_empty(), "view-only guest must emit zero commands");

    // Direct click on Close or Clear Selection is also blocked fail-closed.
    let pending = viewer
        .pending_edits
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let (consumed, act) = ctrl.state.handle_click_with_frame(
        crate::spatial_lens::extract::INSPECT_ACTION_CLOSE_PANEL,
        &frame,
        &pending,
        &viewer.epoch,
    );
    assert!(!consumed);
    assert!(act.is_none());
    assert!(ctrl.is_visible());

    // Toggle cannot despawn another user's shared inspector when view-only.
    let (still_vis, close_cmd) = ctrl.toggle_shared(
        Vec3::ZERO,
        Vec3::NEG_Z,
        None,
        1.4,
        Mat4::IDENTITY,
        &viewer,
        &frame,
    );
    assert!(still_vis);
    assert!(close_cmd.is_none());

    // Gizmo is also suppressed in view-only mode.
    let (gizmo_cmds, gizmo_mesh) =
        ctrl.tick_gizmo(&viewer, &frame, Vec3::ZERO, Some(ray_center), true, false);
    assert!(gizmo_cmds.is_empty());
    assert!(gizmo_mesh.is_none());

    // 2) Room owner bound as guest -> authorized via single permission gate.
    let owner = make_connected_shared("u-owner", "guest", false, Some("u-owner"));
    assert!(can_operate_shared_inspector(&owner));
    assert!(matches!(
        ctrl.spawn_additional_shared(Vec3::ZERO, Vec3::NEG_Z, 1.4, Mat4::IDENTITY, &owner),
        Some(SpatialLensCommand::SpawnSharedInspector { .. })
    ));

    // 3) Host-role session -> authorized via single permission gate.
    let host = make_connected_shared("u-host", "host", true, Some("u-owner"));
    assert!(can_operate_shared_inspector(&host));
}
