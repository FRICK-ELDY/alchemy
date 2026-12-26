//! Unit tests for `Canvas` + driven `BoxCollider` + `Grabbable` interaction arbitration,
//! immediate Grab pose follow-through, and Canvas resize collider regression (s-885).

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{ComponentKind, PropValue, SceneStore};
use glam::{Mat4, Quat, Vec3};

use crate::scene::{EntityPose, SharedState};
use crate::sync::owned_prediction::PredictionPose;
use crate::world_hit::{pick_grabbable_desktop, ray_hit_grabbable_boxes_with_obbs, Ray};

use super::super::*;
use super::{attach, set_prop, spawn};

fn build_grabbable_canvas_panel(width_m: f32, height_m: f32) -> (SceneStore, u32, u32, u64, u64) {
    use edit_field_id as f;
    let mut s = SceneStore::new();
    let (root, btn) = (10, 11);
    spawn(&mut s, root, None, 1);
    spawn(&mut s, btn, Some(root), 2);
    attach(&mut s, 103, root, ComponentKind::ObjectRoot, 3);
    attach(&mut s, 101, root, ComponentKind::BoxCollider, 4);
    attach(&mut s, 102, root, ComponentKind::Grabbable, 5);
    attach(&mut s, 100, root, ComponentKind::Canvas, 6);
    set_prop(
        &mut s,
        100,
        f::UI_CANVAS_WIDTH_M,
        PropValue::F32(width_m),
        7,
    );
    set_prop(
        &mut s,
        100,
        f::UI_CANVAS_HEIGHT_M,
        PropValue::F32(height_m),
        8,
    );
    set_prop(
        &mut s,
        100,
        f::UI_CANVAS_COLLIDER,
        PropValue::ComponentRef(101),
        9,
    );
    attach(&mut s, 104, btn, ComponentKind::RectTransform, 10);
    attach(&mut s, 105, btn, ComponentKind::Button, 11);
    set_prop(
        &mut s,
        104,
        f::UI_RECT_ANCHORS,
        PropValue::F32x4([0.25, 0.25, 0.75, 0.75]),
        12,
    );
    set_prop(
        &mut s,
        104,
        f::UI_RECT_OFFSETS,
        PropValue::F32x4([0.0; 4]),
        13,
    );
    (s, root, btn, 100, 105)
}

#[test]
fn s885_arbitration_mutual_exclusion_between_grab_and_world_ui() {
    let base = WorldUiGateInput {
        owns_input: true,
        pointer_available: true,
        ..WorldUiGateInput::default()
    };
    assert!(world_ui_allows_interaction(base));
    assert!(!grab_suppressed_by_world_ui(false));
    assert!(grab_suppressed_by_world_ui(true));
    for blocked in [
        WorldUiGateInput {
            held_grab_active: true,
            ..base
        },
        WorldUiGateInput {
            dash_open: true,
            ..base
        },
        WorldUiGateInput {
            context_radial_open: true,
            ..base
        },
        WorldUiGateInput {
            higher_priority_ui_active: true,
            ..base
        },
    ] {
        assert!(!world_ui_allows_interaction(blocked));
    }
}

#[test]
fn s885_self_driven_box_collider_does_not_occlude_own_canvas_while_foreign_box_does() {
    let (store, root_eid, _btn_eid, _canvas_cid, btn_cid) = build_grabbable_canvas_panel(1.2, 0.8);
    let shared = SharedState::new_for_test();
    shared.scene_store.publish(store.clone());
    shared.sync_render_defs_from_scene_store();
    let defs = shared.box_defs_snapshot();

    let panel_pose = EntityPose::default();
    let boxes = vec![(root_eid, panel_pose)];

    let mut engine = UixEngine::new();
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );

    // Ray from z = +2.0 toward origin:
    // - Desktop grab adds DESKTOP_PICK_HALF_PAD (0.12) → front face at z = +0.13 (t ≈ 1.87).
    // - `panel_obb` uses thin half-depth 0.01 → Canvas hit at z = +0.01 (t ≈ 1.99).
    // - XR exact grab with z-scale 2.0 puts front face at z = +0.02 (t ≈ 1.98 < ui_hit.t).
    let ray = Ray {
        origin: Vec3::new(0.0, 0.0, 2.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    };
    let Some(grab_hit) = pick_grabbable_desktop(ray, &boxes, &defs) else {
        panic!("driven BoxCollider must be grabbable on Desktop");
    };
    assert_eq!(grab_hit.entity_id, root_eid);

    let scaled_boxes = vec![(
        root_eid,
        EntityPose {
            sz: 2.0,
            ..panel_pose
        },
    )];
    let Some(xr_grab_hit) = ray_hit_grabbable_boxes_with_obbs(ray, &scaled_boxes, |id| {
        let obb = defs.grab_hit_obb(id);
        (
            Vec3::from_array(obb.half_extents),
            Vec3::from_array(obb.offset),
        )
    }) else {
        panic!("driven BoxCollider must be grabbable on XR");
    };
    assert_eq!(xr_grab_hit.entity_id, root_eid);

    let Some(ui_hit) = pick_world_ui_widget_for_user(ray, engine.canvases(), &store, None) else {
        panic!("button on Canvas must be hit by front ray");
    };
    assert_eq!(ui_hit.component_id, btn_cid);
    assert!(ui_hit.t > grab_hit.t && ui_hit.t > xr_grab_hit.t);

    // Same panel Canvas-driven collider does NOT occlude its own Canvas (Desktop & XR).
    assert!(world_hit_is_same_canvas_panel(&store, root_eid, root_eid));
    assert!(!world_ui_occluded_by_world_hit(
        &store,
        ui_hit.canvas_entity_id,
        ui_hit.t,
        Some(grab_hit.entity_id),
        Some(grab_hit.t),
    ));
    assert!(!world_ui_occluded_by_world_hit(
        &store,
        ui_hit.canvas_entity_id,
        ui_hit.t,
        Some(xr_grab_hit.entity_id),
        Some(xr_grab_hit.t),
    ));

    // Undriven BoxCollider on the SAME entity MUST fail closed and occlude the Canvas.
    let mut undriven_store = store.clone();
    set_prop(
        &mut undriven_store,
        100,
        edit_field_id::UI_CANVAS_COLLIDER,
        PropValue::ComponentRef(0),
        50,
    );
    assert!(!world_hit_is_same_canvas_panel(
        &undriven_store,
        root_eid,
        root_eid
    ));
    assert!(world_ui_occluded_by_world_hit(
        &undriven_store,
        ui_hit.canvas_entity_id,
        ui_hit.t,
        Some(root_eid),
        Some(grab_hit.t),
    ));

    // A foreign opaque object in front of the Canvas MUST still occlude it.
    let foreign_eid = 999;
    assert!(!world_hit_is_same_canvas_panel(
        &store,
        root_eid,
        foreign_eid
    ));
    assert!(world_ui_occluded_by_world_hit(
        &store,
        ui_hit.canvas_entity_id,
        ui_hit.t,
        Some(foreign_eid),
        Some(1.0),
    ));
    // A foreign object behind the Canvas does not occlude it.
    assert!(!world_ui_occluded_by_world_hit(
        &store,
        ui_hit.canvas_entity_id,
        ui_hit.t,
        Some(foreign_eid),
        Some(3.0),
    ));
}

#[test]
fn s885_uix_pose_and_hit_obb_follow_live_grab_prediction_and_release_without_lag() {
    let (store, root_eid, _btn_eid, _canvas_cid, btn_cid) = build_grabbable_canvas_panel(1.0, 0.6);

    let shared = SharedState::new_for_test();
    shared.scene_store.publish(store.clone());
    let initial_pose = EntityPose {
        y: 1.0,
        ..EntityPose::default()
    };
    {
        let mut world = shared.world.write();
        world.entities.insert(root_eid, initial_pose);
    }

    let mut engine = UixEngine::new();
    engine.sync(
        &store,
        UixPoseSource::Shared {
            shared: &shared,
            display: None,
        },
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );

    let old_ray = Ray {
        origin: Vec3::new(0.0, 1.0, 2.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    };
    assert!(
        pick_world_ui_widget_for_user(old_ray, engine.canvases(), &store, None).is_some(),
        "button must be hittable at initial pose"
    );

    // Begin Grab and move + rotate panel by 90° around Y to (3.0, 1.5, -2.0).
    let rot_90_y = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    let moved_pred = PredictionPose::xyz_quat(
        3.0, 1.5, -2.0, rot_90_y.x, rot_90_y.y, rot_90_y.z, rot_90_y.w,
    );
    assert!(shared.begin_held_grab(root_eid, moved_pred));
    shared.predict_held_grab(Some(root_eid), Some(moved_pred));

    // Sync poses immediately (zero 1-frame lag): both world_matrix and OBB hit follow.
    engine.sync_poses(
        UixPoseSource::Shared {
            shared: &shared,
            display: None,
        },
        None,
    );
    let canvas_mat = Mat4::from_cols_array_2d(&engine.canvases()[0].header.world_matrix);
    let canvas_pos = canvas_mat.w_axis.truncate();
    assert!(
        (canvas_pos - Vec3::new(3.0, 1.5, -2.0)).length() < 1e-4,
        "Canvas world_matrix must follow live Grab prediction immediately, got {canvas_pos:?}"
    );
    assert!(
        pick_world_ui_widget_for_user(old_ray, engine.canvases(), &store, None).is_none(),
        "old pose must no longer hit after Grab translation"
    );

    // After +90° Y rotation, local +Z normal points along +X; ray from +X toward -X hits the front.
    let new_ray = Ray {
        origin: Vec3::new(5.0, 1.5, -2.0),
        dir: Vec3::new(-1.0, 0.0, 0.0),
    };
    let Some(moved_hit) = pick_world_ui_widget_for_user(new_ray, engine.canvases(), &store, None)
    else {
        panic!("rotated & translated Canvas button must be hit immediately during Grab");
    };
    assert_eq!(moved_hit.component_id, btn_cid);

    // Release Grab and apply authoritative wire pose: Canvas stays locked on released pose.
    shared.clear_held_grab_prediction();
    {
        let mut world = shared.world.write();
        world.entities.insert(
            root_eid,
            EntityPose {
                x: 3.0,
                y: 1.5,
                z: -2.0,
                qx: rot_90_y.x,
                qy: rot_90_y.y,
                qz: rot_90_y.z,
                qw: rot_90_y.w,
                ..initial_pose
            },
        );
    }
    engine.sync_poses(
        UixPoseSource::Shared {
            shared: &shared,
            display: None,
        },
        None,
    );
    assert!(
        pick_world_ui_widget_for_user(new_ray, engine.canvases(), &store, None).is_some(),
        "released Canvas must remain hittable at authoritative pose"
    );
}

#[test]
fn s885_child_canvas_inherits_parent_object_root_grab_prediction_and_self_occlusion() {
    use edit_field_id as f;
    let mut s = SceneStore::new();
    let (root_eid, canvas_eid, btn_eid) = (20, 21, 22);
    spawn(&mut s, root_eid, None, 1);
    spawn(&mut s, canvas_eid, Some(root_eid), 2);
    spawn(&mut s, btn_eid, Some(canvas_eid), 3);
    attach(&mut s, 200, root_eid, ComponentKind::ObjectRoot, 4);
    attach(&mut s, 201, root_eid, ComponentKind::Grabbable, 5);
    attach(&mut s, 202, canvas_eid, ComponentKind::BoxCollider, 6);
    attach(&mut s, 203, canvas_eid, ComponentKind::Canvas, 7);
    set_prop(
        &mut s,
        203,
        f::UI_CANVAS_COLLIDER,
        PropValue::ComponentRef(202),
        8,
    );
    attach(&mut s, 204, btn_eid, ComponentKind::RectTransform, 9);
    attach(&mut s, 205, btn_eid, ComponentKind::Button, 10);
    set_prop(
        &mut s,
        204,
        f::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 1.0, 1.0]),
        11,
    );
    set_prop(
        &mut s,
        204,
        f::UI_RECT_OFFSETS,
        PropValue::F32x4([0.0; 4]),
        12,
    );
    let store = s;

    // Child Canvas inside ObjectRoot scope is recognized as same grab panel (no self-occlusion).
    assert!(world_hit_is_same_canvas_panel(&store, canvas_eid, root_eid));
    assert!(!world_ui_occluded_by_world_hit(
        &store,
        canvas_eid,
        2.0,
        Some(root_eid),
        Some(1.99),
    ));

    let shared = SharedState::new_for_test();
    shared.scene_store.publish(store.clone());
    {
        let mut world = shared.world.write();
        world.entities.insert(root_eid, EntityPose::default());
        world.entities.insert(
            canvas_eid,
            EntityPose {
                x: 0.0,
                y: 0.5,
                z: 0.0,
                ..EntityPose::default()
            },
        );
    }

    let mut engine = UixEngine::new();
    engine.sync(
        &store,
        UixPoseSource::Shared {
            shared: &shared,
            display: None,
        },
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );

    // Grab the parent ObjectRoot and translate by +2.0 in X; child Canvas must follow with its +0.5 Y offset.
    let pred = PredictionPose::xyz_quat(2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0);
    assert!(shared.begin_held_grab(root_eid, pred));
    shared.predict_held_grab(Some(root_eid), Some(pred));

    engine.sync_poses(
        UixPoseSource::Shared {
            shared: &shared,
            display: None,
        },
        None,
    );
    let mat = Mat4::from_cols_array_2d(&engine.canvases()[0].header.world_matrix);
    let pos = mat.w_axis.truncate();
    assert!(
        (pos - Vec3::new(2.0, 0.5, 0.0)).length() < 1e-4,
        "child Canvas must inherit parent ObjectRoot Grab prediction, got {pos:?}"
    );
}

#[test]
fn s885_canvas_resize_updates_driven_box_collider_grab_bounds_regression() {
    let (mut store, root_eid, _btn_eid, canvas_cid, _btn_cid) =
        build_grabbable_canvas_panel(1.0, 0.6);
    let panel_pose = EntityPose::default();
    let boxes = vec![(root_eid, panel_pose)];

    let shared = SharedState::new_for_test();
    shared.scene_store.publish(store.clone());
    shared.sync_render_defs_from_scene_store();
    let defs = shared.box_defs_snapshot();

    let ray_at = |x: f32, y: f32| Ray {
        origin: Vec3::new(x, y, 2.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    };
    let pick_exact = |ray: Ray, d: &crate::scene::BoxDefs| {
        ray_hit_grabbable_boxes_with_obbs(ray, &boxes, |id| {
            let obb = d.grab_hit_obb(id);
            (
                Vec3::from_array(obb.half_extents),
                Vec3::from_array(obb.offset),
            )
        })
    };

    // Initial 1.0m x 0.6m: exact half extents = (0.5, 0.3, 0.01); Desktop adds DESKTOP_PICK_HALF_PAD (0.12).
    assert!(pick_exact(ray_at(0.48, 0.28), &defs).is_some());
    assert!(pick_exact(ray_at(0.55, 0.0), &defs).is_none());
    assert!(pick_exact(ray_at(0.0, 0.35), &defs).is_none());
    assert!(pick_grabbable_desktop(ray_at(0.48, 0.28), &boxes, &defs).is_some());
    assert!(pick_grabbable_desktop(ray_at(0.75, 0.0), &boxes, &defs).is_none());
    assert!(pick_grabbable_desktop(ray_at(0.0, 0.55), &boxes, &defs).is_none());

    let mut resize_and_sync = |w: f32, h: f32, l: u64| {
        set_prop(
            &mut store,
            canvas_cid,
            edit_field_id::UI_CANVAS_WIDTH_M,
            PropValue::F32(w),
            l,
        );
        set_prop(
            &mut store,
            canvas_cid,
            edit_field_id::UI_CANVAS_HEIGHT_M,
            PropValue::F32(h),
            l + 1,
        );
        shared.scene_store.publish(store.clone());
        shared.sync_render_defs_from_scene_store();
        shared.box_defs_snapshot()
    };

    // Resize Canvas to 2.4m x 1.2m (exact half extents = 1.2, 0.6, 0.01).
    let defs = resize_and_sync(2.4, 1.2, 20);

    for (x, y) in [(1.18, 0.58), (-1.18, 0.58), (1.18, -0.58), (-1.18, -0.58)] {
        assert!(
            pick_exact(ray_at(x, y), &defs).is_some(),
            "resized 2.4x1.2 driven BoxCollider must be grabbable on XR at corner ({x}, {y})"
        );
        assert!(
            pick_grabbable_desktop(ray_at(x, y), &boxes, &defs).is_some(),
            "resized 2.4x1.2 driven BoxCollider must be grabbable on Desktop at corner ({x}, {y})"
        );
    }
    assert!(pick_exact(ray_at(1.25, 0.0), &defs).is_none());
    assert!(pick_exact(ray_at(0.0, 0.65), &defs).is_none());
    assert!(pick_grabbable_desktop(ray_at(1.40, 0.0), &boxes, &defs).is_none());
    assert!(pick_grabbable_desktop(ray_at(0.0, 0.80), &boxes, &defs).is_none());

    // Shrink Canvas to 0.4m x 0.3m (exact half extents = 0.2, 0.15, 0.01).
    let defs = resize_and_sync(0.4, 0.3, 30);

    assert!(pick_exact(ray_at(0.18, 0.13), &defs).is_some());
    assert!(pick_exact(ray_at(0.25, 0.0), &defs).is_none());
    assert!(pick_exact(ray_at(0.0, 0.20), &defs).is_none());
    assert!(pick_grabbable_desktop(ray_at(0.18, 0.13), &boxes, &defs).is_some());
    assert!(pick_grabbable_desktop(ray_at(0.40, 0.0), &boxes, &defs).is_none());
    assert!(pick_grabbable_desktop(ray_at(0.0, 0.35), &boxes, &defs).is_none());
}
