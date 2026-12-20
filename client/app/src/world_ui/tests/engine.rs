//! Unit tests for `UixEngine` per-canvas dirty separation, shared/local `SceneStore` parity,
//! distance LOD transitions, and 3D ray button hit testing.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{ComponentKind, PropValue, SceneStore};
use glam::{Mat4, Vec3};

use crate::world_hit::Ray;

use super::super::*;
use super::{attach, set_prop, spawn};

#[test]
fn hover_only_updates_visual_without_rerunning_layout_and_isolates_canvases() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, None, 1);
    spawn(&mut store, 11, Some(10), 2);
    attach(&mut store, 100, 10, ComponentKind::Canvas, 3);
    attach(&mut store, 101, 11, ComponentKind::Button, 4);

    spawn(&mut store, 20, None, 5);
    spawn(&mut store, 21, Some(20), 6);
    attach(&mut store, 200, 20, ComponentKind::Canvas, 7);
    attach(&mut store, 201, 21, ComponentKind::Image, 8);

    let mut engine = UixEngine::new();
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(engine.layout_rebuild_count(), 2);
    assert_eq!(engine.visual_rebuild_count(), 2);
    let normal_btn_color = engine.canvases()[0].prims[1].color_rgba;

    // Clean frame: neither layout nor visual runs.
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(engine.layout_rebuild_count(), 2);
    assert_eq!(engine.visual_rebuild_count(), 2);

    // Hover button on Canvas A: layout stays unchanged, only Canvas A visual patches in place.
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState {
            hovered_widget: Some(101),
            pressed_widget: None,
        },
        false,
        None,
    );
    assert_eq!(engine.layout_rebuild_count(), 2);
    assert_eq!(engine.visual_rebuild_count(), 3);
    assert_ne!(engine.canvases()[0].prims[1].color_rgba, normal_btn_color);

    // Mutate only visual color on Canvas B: layout still unchanged, only Canvas B visual rebakes.
    set_prop(
        &mut store,
        201,
        edit_field_id::UI_IMAGE_COLOR,
        PropValue::F32x4([0.9, 0.2, 0.1, 1.0]),
        9,
    );
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState {
            hovered_widget: Some(101),
            pressed_widget: None,
        },
        false,
        None,
    );
    assert_eq!(engine.layout_rebuild_count(), 2);
    assert_eq!(engine.visual_rebuild_count(), 4);
}

#[test]
fn uix_engine_drives_both_room_and_independent_local_scene_stores() {
    let mut room_store = SceneStore::new();
    spawn(&mut room_store, 10, None, 1);
    spawn(&mut room_store, 11, Some(10), 2);
    attach(&mut room_store, 100, 10, ComponentKind::Canvas, 3);
    attach(&mut room_store, 101, 11, ComponentKind::Button, 4);

    let mut local_store = SceneStore::new();
    spawn(&mut local_store, 50, None, 1);
    spawn(&mut local_store, 51, Some(50), 2);
    attach(&mut local_store, 500, 50, ComponentKind::Canvas, 3);
    attach(&mut local_store, 501, 51, ComponentKind::Image, 4);

    let mut room_engine = UixEngine::new();
    room_engine.sync(
        &room_store,
        UixPoseSource::DisplayFrame(None),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(room_engine.canvases().len(), 1);
    assert!(!room_engine.canvases()[0].has_valid_pose);
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    room_engine.append_to_upload(&mut headers, &mut prims);
    assert!(headers.is_empty());

    let mut local_engine = UixEngine::new();
    let local_pose = Mat4::from_translation(Vec3::new(0.0, 1.2, -0.8));
    local_engine.sync(
        &local_store,
        UixPoseSource::Fixed(local_pose),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(local_engine.canvases().len(), 1);
    assert!(local_engine.canvases()[0].has_valid_pose);
    local_engine.append_to_upload(&mut headers, &mut prims);
    assert_eq!(headers.len(), 1);
    assert_eq!(
        Mat4::from_cols_array_2d(&headers[0].world_matrix),
        local_pose
    );
    assert!(!prims.is_empty());
}

#[test]
fn distance_lod_transitions_and_lod2_omits_primitive_upload() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, None, 1);
    spawn(&mut store, 11, Some(10), 2);
    attach(&mut store, 100, 10, ComponentKind::Canvas, 3);
    attach(&mut store, 101, 11, ComponentKind::Image, 4);

    let mut engine = UixEngine::new();
    let pose = Mat4::IDENTITY;

    engine.sync(
        &store,
        UixPoseSource::Fixed(pose),
        Some(Vec3::new(0.0, 0.0, 2.0)),
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(engine.canvases()[0].lod_level, 0);

    engine.sync(
        &store,
        UixPoseSource::Fixed(pose),
        Some(Vec3::new(0.0, 0.0, 5.0)),
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(engine.canvases()[0].lod_level, 1);
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    engine.append_to_upload(&mut headers, &mut prims);
    assert_eq!(headers.len(), 1);
    assert_eq!(headers[0].lod_level, 1);
    assert!(!prims.is_empty());

    engine.sync(
        &store,
        UixPoseSource::Fixed(pose),
        Some(Vec3::new(0.0, 0.0, 15.0)),
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(engine.canvases()[0].lod_level, 2);
    headers.clear();
    prims.clear();
    engine.append_to_upload(&mut headers, &mut prims);
    assert_eq!(headers.len(), 1);
    assert_eq!(headers[0].lod_level, 2);
    assert_eq!(headers[0].prim_count, 0);
    assert!(prims.is_empty());

    let back_pose = Mat4::from_rotation_y(std::f32::consts::PI);
    engine.sync(
        &store,
        UixPoseSource::Fixed(back_pose),
        Some(Vec3::new(0.0, 0.0, 1.0)),
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(engine.canvases()[0].lod_level, 2);
}

#[test]
fn ray_hits_world_ui_button_and_respects_interactable_flag() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, None, 1);
    spawn(&mut store, 11, Some(10), 2);
    attach(&mut store, 100, 10, ComponentKind::Canvas, 3);
    attach(&mut store, 101, 11, ComponentKind::Button, 4);
    set_prop(
        &mut store,
        101,
        edit_field_id::UI_BUTTON_PULSE,
        PropValue::U32(7),
        5,
    );

    let mut engine = UixEngine::new();
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    let ray = Ray {
        origin: Vec3::new(0.0, 0.0, 2.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    };
    let hit = match pick_world_ui_widget(ray, engine.canvases()) {
        Some(h) => h,
        None => panic!("center ray should hit button"),
    };
    assert_eq!(hit.canvas_entity_id, 10);
    assert_eq!(hit.entity_id, 11);
    assert_eq!(hit.component_id, 101);
    assert_eq!(hit.kind, WorldUiWidgetKind::Button { current_pulse: 7 });

    set_prop(
        &mut store,
        100,
        edit_field_id::UI_CANVAS_INTERACTABLE,
        PropValue::Bool(false),
        6,
    );
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert!(pick_world_ui_widget(ray, engine.canvases()).is_none());
}

#[test]
fn dirty_signature_tracks_first_and_256th_nodes_when_children_exceed_ceiling() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, None, 1);
    attach(&mut store, 1, 1, ComponentKind::Canvas, 2);
    for i in 0..(MAX_NODES_PER_CANVAS as u32 + 40) {
        let eid = 100 + i;
        spawn(&mut store, eid, Some(1), 10 + u64::from(i));
        attach(
            &mut store,
            1000 + u64::from(i),
            eid,
            ComponentKind::Image,
            500 + u64::from(i),
        );
    }

    let mut engine = UixEngine::new();
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(engine.layout_rebuild_count(), 1);
    assert_eq!(engine.visual_rebuild_count(), 1);

    // Mutate the very first child (eid 100, cid 1000) -> visual dirty must trigger.
    set_prop(
        &mut store,
        1000,
        edit_field_id::UI_IMAGE_COLOR,
        PropValue::F32x4([1.0, 0.0, 0.0, 1.0]),
        2000,
    );
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(engine.layout_rebuild_count(), 1);
    assert_eq!(engine.visual_rebuild_count(), 2);

    // Mutate the 256th child (index 255 -> cid 1255) -> visual dirty must also trigger.
    set_prop(
        &mut store,
        1000 + (MAX_NODES_PER_CANVAS as u64 - 1),
        edit_field_id::UI_IMAGE_COLOR,
        PropValue::F32x4([0.0, 1.0, 0.0, 1.0]),
        2001,
    );
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(engine.layout_rebuild_count(), 1);
    assert_eq!(engine.visual_rebuild_count(), 3);
}
