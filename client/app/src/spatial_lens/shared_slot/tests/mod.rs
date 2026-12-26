use std::sync::Arc;

mod multi_user;

use alchemy_protocol::edit_field_id as fid;
use alchemy_shared_sim::{
    canvas_driven_target_collider_id, is_box_collider_field_driven,
    subtree_prefab_from_edit_spawn_prefab, ComponentKind, CrdtOp, OpTimestamp, PropValue,
    SceneStore,
};
use glam::{Mat4, Quat, Vec3};

use crate::scene::{EntityPose, SharedState};
use crate::spatial_lens::extract::INSPECT_ACTION_CLOSE_PANEL;
use crate::spatial_lens::frame_view::flatten_scene_hierarchy;
use crate::spatial_lens::laser::InteractionLaserConfig;
use crate::spatial_lens::shared_slot::{
    build_shared_scene_inspector_prefab, compute_spawn_pose_in_front_of_ray,
    find_live_scene_inspector_slot, inspector_allows_grab_hit, inspector_suppresses_grab,
    resolve_scene_inspector_slot_pose, SCENE_INSPECTOR_SLOT_NAME,
};
use crate::spatial_lens::{
    FrameViewPair, InspectorAction, SpatialLensCommand, SpatialLensController,
    SpatialLensPointerInput,
};
use crate::sync::owned_prediction::PredictionPose;
use crate::world_ui::{UixEngine, UixPoseSource, WorldUiHoverState};

fn make_shared_inspector_store(entity_id: u32) -> (SceneStore, u64, u64) {
    let mut store = SceneStore::new();
    let mut lamport = 1u64;
    let mut next_ts = || {
        lamport += 1;
        OpTimestamp::new(lamport, 1)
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
        value: PropValue::Bytes(SCENE_INSPECTOR_SLOT_NAME.as_bytes().to_vec()),
    });
    store.apply_sparse(CrdtOp::SetProperty {
        ts: next_ts(),
        node: entity_id,
        prop_key: fid::NODE_ACTIVE,
        value: PropValue::Bool(true),
    });

    let cid_root = 101;
    let cid_collider = 102;
    let cid_canvas = 103;
    let cid_grab = 104;
    let cid_inspector = 105;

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
        (
            cid_collider,
            fid::BOX_COLLIDER_SIZE,
            PropValue::F32x3([0.76, 0.52, 0.02]),
        ),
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
            PropValue::EntityRef(0),
        ),
        (
            cid_inspector,
            fid::SCENE_INSPECTOR_SELECTED_ENTITY,
            PropValue::EntityRef(0),
        ),
    ] {
        store.apply_sparse(CrdtOp::SetComponentProperty {
            ts: next_ts(),
            component_id: cid,
            prop_key,
            value,
        });
    }
    (store, cid_canvas, cid_collider)
}

fn set_world_entity_pose(shared: &SharedState, entity_id: u32, pos: [f32; 3], rot: Quat) {
    {
        let mut world = shared.world.write();
        world.entities.insert(
            entity_id,
            EntityPose {
                x: pos[0],
                y: pos[1],
                z: pos[2],
                qx: rot.x,
                qy: rot.y,
                qz: rot.z,
                qw: rot.w,
                ..EntityPose::default()
            },
        );
    }
}

#[test]
fn build_shared_scene_inspector_prefab_decodes_and_has_driven_canvas_collider() {
    let (pos, rot) = compute_spawn_pose_in_front_of_ray(Vec3::new(0.0, 1.5, 0.0), Vec3::NEG_Z, 1.4);
    let Some(prefab) = build_shared_scene_inspector_prefab(pos, rot, 1.52, 1.04, 760.0, 520.0)
    else {
        panic!("expected valid SceneInspector prefab");
    };
    let Some(doc) = subtree_prefab_from_edit_spawn_prefab(&prefab) else {
        panic!("wire decoder rejected SceneInspector prefab");
    };
    assert_eq!(doc.prefab.nodes.len(), 1);
    assert_eq!(doc.prefab.components.len(), 5);
    let kinds: Vec<ComponentKind> = doc.prefab.components.iter().map(|c| c.kind).collect();
    assert!(kinds.contains(&ComponentKind::ObjectRoot));
    assert!(kinds.contains(&ComponentKind::BoxCollider));
    assert!(kinds.contains(&ComponentKind::Canvas));
    assert!(kinds.contains(&ComponentKind::Grabbable));
    assert!(kinds.contains(&ComponentKind::SceneInspector));

    // Non-finite inputs fail closed.
    assert!(build_shared_scene_inspector_prefab(
        Vec3::new(f32::NAN, 0.0, 0.0),
        rot,
        1.52,
        1.04,
        760.0,
        520.0
    )
    .is_none());
    assert!(build_shared_scene_inspector_prefab(
        pos,
        Quat::from_xyzw(0.0, 0.0, 0.0, 0.0),
        1.52,
        1.04,
        760.0,
        520.0
    )
    .is_none());
    assert!(
        build_shared_scene_inspector_prefab(pos, rot, f32::INFINITY, 1.04, 760.0, 520.0).is_none()
    );
}

#[test]
fn shared_inspector_slot_drives_collider_appears_in_hierarchy_and_skips_uix_duplicate_draw() {
    let (mut store, cid_canvas, cid_collider) = make_shared_inspector_store(42);
    assert_eq!(
        canvas_driven_target_collider_id(&store, cid_canvas),
        Some(cid_collider)
    );
    assert!(is_box_collider_field_driven(
        &store,
        cid_collider,
        fid::BOX_COLLIDER_SIZE
    ));
    assert!(is_box_collider_field_driven(
        &store,
        cid_collider,
        fid::BOX_COLLIDER_OFFSET
    ));

    // Appears in hierarchy like any other world Slot.
    let rows = flatten_scene_hierarchy(&store);
    assert!(rows.iter().any(|r| r.entity_id == 42));

    // Add a regular world Canvas on entity 99 to verify UixEngine renders regular Canvases
    // while skipping the SceneInspector Canvas (no Z-fighting / double draw).
    store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(200, 1),
        node: 99,
        parent: None,
    });
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(201, 1),
        component_id: 201,
        owner: 99,
        kind: ComponentKind::Canvas,
    });
    let mut engine = UixEngine::new();
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(engine.canvases().len(), 1);
    assert_eq!(engine.canvases()[0].entity_id, 99);
}

#[test]
fn controller_tracks_shared_slot_pose_through_grab_and_closes_cleanly() {
    let shared = SharedState::new_for_test();
    let (store, _, _) = make_shared_inspector_store(42);
    shared.scene_store.publish(store.clone());
    let store_arc = Arc::new(store);

    // Offline toggle keeps local fallback without spawning a shared Slot.
    let mut ctrl = SpatialLensController::new();
    let empty_frame = FrameViewPair::new(None, Arc::new(SceneStore::new()));
    let (visible, cmd) = ctrl.toggle_shared(
        Vec3::new(0.0, 1.5, 0.0),
        Vec3::NEG_Z,
        None,
        1.4,
        Mat4::IDENTITY,
        &shared,
        &empty_frame,
    );
    assert!(visible);
    assert!(cmd.is_none());
    assert_eq!(ctrl.state.shared_slot_entity_id, None);
    ctrl.close(&shared);

    // Once a live SceneInspector Slot appears in room SceneStore, tick binds and tracks its pose.
    let rot_a = Quat::from_rotation_y(0.35);
    set_world_entity_pose(&shared, 42, [1.0, 1.6, -2.0], rot_a);
    let frame_a = FrameViewPair::new(None, Arc::clone(&store_arc));
    let laser_cfg = InteractionLaserConfig::default();
    let _ = ctrl.tick_with_space(
        SpatialLensPointerInput {
            eye_pos: Vec3::new(0.0, 1.6, 0.0),
            ray: None,
            ray_already_smoothed: false,
            primary_down: false,
            trigger_analog: 0.0,
            active_grab_entity: None,
        },
        Mat4::IDENTITY,
        &shared,
        &frame_a,
        &laser_cfg,
    );
    assert!(ctrl.is_visible());
    assert_eq!(ctrl.state.shared_slot_entity_id, Some(42));
    assert_eq!(ctrl.headers.len(), 1);
    let pos_a = ctrl.state.world_matrix.transform_point3(Vec3::ZERO);
    assert!((pos_a - Vec3::new(1.0, 1.6, -2.0)).length() < 1e-4);

    // Live Grab prediction moves & rotates the inspector panel with zero lag.
    let rot_b = Quat::from_rotation_y(-0.6);
    let pred = PredictionPose::xyz_quat(2.5, 1.9, -1.2, rot_b.x, rot_b.y, rot_b.z, rot_b.w);
    assert!(shared.begin_held_grab(42, pred));
    let _ = ctrl.tick_with_space(
        SpatialLensPointerInput {
            eye_pos: Vec3::new(0.0, 1.6, 0.0),
            ray: None,
            ray_already_smoothed: false,
            primary_down: false,
            trigger_analog: 0.0,
            active_grab_entity: Some(42),
        },
        Mat4::IDENTITY,
        &shared,
        &frame_a,
        &laser_cfg,
    );
    let pos_b = ctrl.state.world_matrix.transform_point3(Vec3::ZERO);
    assert!((pos_b - Vec3::new(2.5, 1.9, -1.2)).length() < 1e-4);
    shared.clear_held_grab_prediction();

    // XR stage space transform (`floor_model`) is applied to the resolved matrix.
    let floor_model = Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0));
    let Some(xr_resolved) = resolve_scene_inspector_slot_pose(
        &store_arc,
        &shared,
        frame_a.display.as_deref(),
        42,
        floor_model,
    ) else {
        panic!("expected XR resolved pose");
    };
    let xr_pos = xr_resolved.world_matrix.transform_point3(Vec3::ZERO);
    assert!((xr_pos - Vec3::new(11.0, 1.6, -2.0)).length() < 1e-4);

    // Closing via `toggle_shared` emits DespawnSharedInspector and immediately clears draw/hit.
    let (visible_after, close_cmd) = ctrl.toggle_shared(
        Vec3::new(0.0, 1.6, 0.0),
        Vec3::NEG_Z,
        None,
        1.4,
        Mat4::IDENTITY,
        &shared,
        &frame_a,
    );
    assert!(!visible_after);
    assert!(matches!(
        close_cmd,
        Some(SpatialLensCommand::DespawnSharedInspector { entity_id: 42 })
    ));
    assert!(ctrl.headers.is_empty());
    assert!(ctrl.prims.is_empty());
    assert!(ctrl.hit_t().is_none());

    // While Despawn is in flight (entity 42 still in SceneStore), tick must NOT re-bind it.
    let _ = ctrl.tick_with_space(
        SpatialLensPointerInput {
            eye_pos: Vec3::new(0.0, 1.6, 0.0),
            ray: None,
            ray_already_smoothed: false,
            primary_down: false,
            trigger_analog: 0.0,
            active_grab_entity: None,
        },
        Mat4::IDENTITY,
        &shared,
        &frame_a,
        &laser_cfg,
    );
    assert!(!ctrl.is_visible());
    assert!(ctrl.headers.is_empty());

    // Once SceneStore reflects Despawn, closing guard clears.
    let _ = ctrl.tick_with_space(
        SpatialLensPointerInput {
            eye_pos: Vec3::new(0.0, 1.6, 0.0),
            ray: None,
            ray_already_smoothed: false,
            primary_down: false,
            trigger_analog: 0.0,
            active_grab_entity: None,
        },
        Mat4::IDENTITY,
        &shared,
        &empty_frame,
        &laser_cfg,
    );
    assert_eq!(ctrl.state.closing_slot_entity_id, None);
}

#[test]
fn close_button_emits_close_shared_inspector_and_external_despawn_hides_immediately() {
    let shared = SharedState::new_for_test();
    let (store, _, _) = make_shared_inspector_store(77);
    shared.scene_store.publish(store.clone());
    let store_arc = Arc::new(store);
    set_world_entity_pose(&shared, 77, [0.0, 1.5, -1.5], Quat::IDENTITY);
    let frame = FrameViewPair::new(None, Arc::clone(&store_arc));

    let mut ctrl = SpatialLensController::new();
    ctrl.sync_shared_slot_from_scene(&shared, &frame, Mat4::IDENTITY);
    assert!(ctrl.is_visible());
    assert_eq!(ctrl.state.shared_slot_entity_id, Some(77));

    // Clicking the panel's × button emits `CloseSharedInspector { entity_id: 77 }`.
    let pending = alchemy_client_core::pending_edits::PendingEditOverlay::default();
    let (consumed, act) = ctrl.state.handle_click_with_frame(
        INSPECT_ACTION_CLOSE_PANEL,
        &frame,
        &pending,
        &shared.epoch,
    );
    assert!(consumed);
    assert_eq!(
        act,
        Some(InspectorAction::CloseSharedInspector { entity_id: 77 })
    );
    assert!(!ctrl.state.visible);
    assert_eq!(ctrl.state.shared_slot_entity_id, None);
    assert_eq!(ctrl.state.closing_slot_entity_id, Some(77));

    // External Despawn (e.g. another peer closes the Slot) hides the panel immediately.
    let mut peer_ctrl = SpatialLensController::new();
    peer_ctrl.sync_shared_slot_from_scene(&shared, &frame, Mat4::IDENTITY);
    assert!(peer_ctrl.is_visible());
    let empty_frame = FrameViewPair::new(None, Arc::new(SceneStore::new()));
    let _ = peer_ctrl.tick_with_space(
        SpatialLensPointerInput {
            eye_pos: Vec3::new(0.0, 1.5, 0.0),
            ray: None,
            ray_already_smoothed: false,
            primary_down: false,
            trigger_analog: 0.0,
            active_grab_entity: None,
        },
        Mat4::IDENTITY,
        &shared,
        &empty_frame,
        &InteractionLaserConfig::default(),
    );
    assert!(!peer_ctrl.is_visible());
    assert!(peer_ctrl.headers.is_empty());
    assert!(peer_ctrl.prims.is_empty());
    assert!(peer_ctrl.hit_t().is_none());
}

#[test]
fn grab_arbitration_allows_self_inspector_slot_and_blocks_behind_panel() {
    // Shared inspector at t = 1.5 on entity 42:
    assert!(inspector_allows_grab_hit(Some(42), Some(1.5), 42, 1.52));
    assert!(inspector_allows_grab_hit(Some(42), Some(1.5), 99, 0.8));
    assert!(!inspector_allows_grab_hit(Some(42), Some(1.5), 99, 2.2));
    assert!(inspector_allows_grab_hit(Some(42), None, 99, 2.2));

    // Local offline inspector blocks all world grabs through the panel.
    assert!(!inspector_allows_grab_hit(None, Some(1.5), 42, 1.5));
    assert!(!inspector_allows_grab_hit(None, Some(1.5), 99, 0.8));
    assert!(inspector_allows_grab_hit(None, None, 99, 2.2));

    // Active scalar scrub suppresses Grab.
    let mut state = crate::spatial_lens::SpatialLensState::default();
    assert!(!inspector_suppresses_grab(&state));
    state.visible = true;
    state.scalar_scrub = Some(crate::spatial_lens::extract::InspectorScalarScrub {
        field_binding: 1,
        start_u: 10.0,
        base_value: 1.0,
    });
    assert!(inspector_suppresses_grab(&state));

    // Lookup prefers bound entity and skips closing entity.
    let (store, _, _) = make_shared_inspector_store(42);
    assert_eq!(find_live_scene_inspector_slot(&store, None, None), Some(42));
    assert_eq!(
        find_live_scene_inspector_slot(&store, Some(42), Some(42)),
        None
    );
}

#[test]
fn xr_user_scale_folds_into_dimensions_and_close_resets_defaults() {
    let shared = SharedState::new_for_test();
    let (store, _, _) = make_shared_inspector_store(88);
    shared.scene_store.publish(store.clone());
    let store_arc = Arc::new(store);
    let frame = FrameViewPair::new(None, Arc::clone(&store_arc));

    // Before DisplayFrame / World pose arrives, unbound peer does not flash panel at default pos.
    let mut peer = SpatialLensController::new();
    assert!(peer
        .sync_shared_slot_from_scene(&shared, &frame, Mat4::IDENTITY)
        .is_none());
    assert!(!peer.is_visible());
    assert_eq!(peer.state.shared_slot_entity_id, None);

    // Once pose arrives with XR `user_scale = 2.0` (`floor_model` has scale `0.5`),
    // `world_matrix` stays rigid (unit scale) and `width_m` / `height_m` absorb the `0.5` factor.
    set_world_entity_pose(&shared, 88, [0.0, 2.0, -3.0], Quat::IDENTITY);
    let xr_floor = Mat4::from_scale(Vec3::splat(0.5));
    let Some(resolved) = resolve_scene_inspector_slot_pose(&store_arc, &shared, None, 88, xr_floor)
    else {
        panic!("expected resolved XR scaled pose");
    };
    let (mat_scale, _, mat_pos) = resolved.world_matrix.to_scale_rotation_translation();
    assert!((mat_scale - Vec3::ONE).length() < 1e-4);
    assert!((mat_pos - Vec3::new(0.0, 1.0, -1.5)).length() < 1e-4);
    assert!((resolved.width_m - 0.76).abs() < 1e-4);
    assert!((resolved.height_m - 0.52).abs() < 1e-4);

    // Binding applies scaled dimensions, and `close()` restores defaults so next Spawn is unscaled.
    assert!(peer
        .sync_shared_slot_from_scene(&shared, &frame, xr_floor)
        .is_none());
    assert!(peer.is_visible());
    assert!((peer.state.width_m - 0.76).abs() < 1e-4);
    peer.close(&shared);
    assert!((peer.state.width_m - 1.52).abs() < 1e-4);
    assert!((peer.state.height_m - 1.04).abs() < 1e-4);

    // Closing while a local Spawn is still in flight cancels on bind and emits Despawn (while connected).
    let connected = SharedState::new_for_test();
    if let Ok(mut w) = connected.wire_cap.lock() {
        *w = Some(Arc::from("test-cap"));
    }
    connected.commit_room_aead([0xAA; 32], 1);
    if let Ok(mut s) = connected.intent_session.lock() {
        *s = Some(crate::sync::intent_session::IntentSession::new());
    }
    if let Ok(mut auth) = connected.auth.lock() {
        use base64::Engine;
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"sub":"u-host","role":"host"}"#);
        let host_jwt = format!("eyJhbGciOiJSUzI1NiJ9.{payload}.sig");
        auth.apply_room(host_jwt.clone(), "u-host".into(), 300, false);
        auth.set_host_room_token(Some(host_jwt));
    }
    set_world_entity_pose(&connected, 88, [0.0, 2.0, -3.0], Quat::IDENTITY);
    let mut racer = SpatialLensController::new();
    racer.state.shared_spawn_pending =
        crate::spatial_lens::extract::SharedSpawnPending::CancelOnBind(std::time::Instant::now());
    let cancel_cmd = racer.sync_shared_slot_from_scene(&connected, &frame, Mat4::IDENTITY);
    assert!(matches!(
        cancel_cmd,
        Some(SpatialLensCommand::DespawnSharedInspector { entity_id: 88 })
    ));
    assert!(!racer.is_visible());
    assert_eq!(racer.state.closing_slot_entity_id, Some(88));

    // Reopening while Despawn RTT is still in flight (`closing_slot_entity_id == Some(88)` live)
    // skips the dying Slot and emits a fresh `SpawnSharedInspector`.
    let (vis_reopen, cmd_reopen) = racer.toggle_shared(
        Vec3::ZERO,
        Vec3::NEG_Z,
        None,
        1.5,
        Mat4::IDENTITY,
        &connected,
        &frame,
    );
    assert!(vis_reopen);
    assert!(matches!(
        cmd_reopen,
        Some(SpatialLensCommand::SpawnSharedInspector { .. })
    ));
    assert_eq!(racer.state.shared_slot_entity_id, None);

    // Closing then reopening while that Spawn is in flight (`CancelOnBind` -> `AwaitingBind`)
    // does not emit a duplicate `SpawnSharedInspector`.
    let (vis_close, cmd_close) = racer.toggle_shared(
        Vec3::ZERO,
        Vec3::NEG_Z,
        None,
        1.5,
        Mat4::IDENTITY,
        &connected,
        &frame,
    );
    assert!(!vis_close);
    assert!(cmd_close.is_none());
    let (vis_reopen2, cmd_reopen2) = racer.toggle_shared(
        Vec3::ZERO,
        Vec3::NEG_Z,
        None,
        1.5,
        Mat4::IDENTITY,
        &connected,
        &frame,
    );
    assert!(vis_reopen2);
    assert!(cmd_reopen2.is_none());

    // Disconnecting clears stale `CancelOnBind` so joining another room never despawns peers' Slot.
    let mut disconnected_racer = SpatialLensController::new();
    disconnected_racer.state.shared_spawn_pending =
        crate::spatial_lens::extract::SharedSpawnPending::CancelOnBind(std::time::Instant::now());
    let offline_empty = FrameViewPair::new(None, Arc::new(SceneStore::new()));
    assert!(disconnected_racer
        .sync_shared_slot_from_scene(&shared, &offline_empty, Mat4::IDENTITY)
        .is_none());
    // Now connected in a new room with an existing Slot: binds instead of despawning.
    assert!(disconnected_racer
        .sync_shared_slot_from_scene(&connected, &frame, Mat4::IDENTITY)
        .is_none());
    assert!(disconnected_racer.is_visible());
    assert_eq!(disconnected_racer.state.shared_slot_entity_id, Some(88));
}
