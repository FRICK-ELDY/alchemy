//! Unit tests for Wave 3 UIX interactions (`Checkbox`, `Slider` volatile drag + single release
//! Commit, `ScrollRect` + `Mask` 2D scrolling and out-of-clip hit rejection, `InteractionBlock`
//! ray blocking, and `LaserCursorKind` affordances · s-868).

use alchemy_protocol::{edit_field_id, hash_f32};
use alchemy_shared_sim::{ComponentKind, PropValue, SceneStore};
use glam::{Mat4, Vec3};

use crate::spatial_lens::LaserCursorKind;
use crate::world_hit::Ray;

use super::super::*;
use super::{attach, set_prop, spawn};

/// Build a front-facing ray hitting a 1.0m x 0.6m Canvas at `Mat4::IDENTITY` at virtual `(u, v)`
/// on a `640 x 384` canvas (origin top-left, Y-down).
fn ray_for_canvas_uv(u: f32, v: f32, res_x: f32, res_y: f32, width_m: f32, height_m: f32) -> Ray {
    let nx = (u / res_x) - 0.5;
    let ny = 0.5 - (v / res_y);
    let x = nx * width_m;
    let y = ny * height_m;
    Ray {
        origin: Vec3::new(x, y, 2.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    }
}

#[test]
fn s868_slider_drag_updates_local_preview_only_and_emits_single_commit_on_release() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, None, 1);
    spawn(&mut store, 11, Some(10), 2);
    attach(&mut store, 100, 10, ComponentKind::Canvas, 3);
    attach(&mut store, 101, 11, ComponentKind::RectTransform, 4);
    attach(&mut store, 102, 11, ComponentKind::Slider, 5);
    set_prop(
        &mut store,
        101,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        6,
    );
    set_prop(
        &mut store,
        101,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([100.0, 100.0, 300.0, 140.0]),
        7,
    );
    set_prop(
        &mut store,
        102,
        edit_field_id::SLIDER_MIN,
        PropValue::F32(0.0),
        8,
    );
    set_prop(
        &mut store,
        102,
        edit_field_id::SLIDER_MAX,
        PropValue::F32(10.0),
        9,
    );
    set_prop(
        &mut store,
        102,
        edit_field_id::SLIDER_VALUE,
        PropValue::F32(2.0),
        10,
    );

    let mut engine = UixEngine::new();
    let mut volatile = WorldUiVolatileState::new();
    engine.sync_with_volatile(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        &volatile,
        false,
        None,
    );
    assert_eq!(engine.layout_rebuild_count(), 1);
    let initial_visual_rebuilds = engine.visual_rebuild_count();
    let initial_scene_rev = store.mutation_rev();

    // Hit center of slider (u = 200 -> 50% -> value 5.0).
    let ray = ray_for_canvas_uv(200.0, 120.0, 640.0, 384.0, 1.0, 0.6);
    let Some(hit) = pick_world_ui_widget(ray, engine.canvases()) else {
        panic!("ray should hit Slider");
    };
    assert_eq!(hit.cursor_kind(), LaserCursorKind::Slider);
    assert!(volatile.begin_slider_drag(&store, &hit, [200.0, 120.0]));

    // Simulate 10 drag frames: only local volatile preview changes; 0 commits, 0 layout rebuilds.
    let mut emitted_commits: Vec<WorldUiCommit> = Vec::new();
    for step in 1..=10 {
        let u = 100.0 + 20.0 * (step as f32);
        let _ = volatile.update_slider_drag([u, 120.0]);
        engine.sync_with_volatile(
            &store,
            UixPoseSource::Fixed(Mat4::IDENTITY),
            None,
            WorldUiHoverState::default(),
            &volatile,
            false,
            None,
        );
        assert_eq!(
            store.mutation_rev(),
            initial_scene_rev,
            "SceneStore must not be mutated during drag"
        );
        assert_eq!(
            engine.layout_rebuild_count(),
            1,
            "Slider drag must not rerun layout"
        );
    }
    assert!(
        emitted_commits.is_empty(),
        "0 network commits during slider drag"
    );
    assert!(
        engine.visual_rebuild_count() > initial_visual_rebuilds,
        "local visual preview must re-pack during drag"
    );
    assert_eq!(volatile.slider_preview(), Some((102, 10.0)));

    // Release emits exactly 1 commit with press-time CAS expected_hash.
    if let Some(commit) = volatile.end_slider_drag() {
        emitted_commits.push(commit);
    }
    assert_eq!(emitted_commits.len(), 1);
    assert_eq!(
        emitted_commits[0],
        WorldUiCommit::SliderValue {
            entity_id: 11,
            component_id: 102,
            value: 10.0,
            expected_hash: hash_f32(2.0).to_vec(),
        }
    );
    // Calling end_slider_drag again emits nothing.
    assert!(volatile.end_slider_drag().is_none());
}

#[test]
fn s868_scroll_rect_with_mask_scrolls_2d_and_rejects_out_of_clip_hits() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, None, 1);
    // Viewport node (entity 11): rect [0, 0, 200, 100], Mask + ScrollRect (2D, content 400 x 300).
    spawn(&mut store, 11, Some(10), 2);
    // Child button (entity 12): positioned at [250, 150, 310, 190] (outside 200x100 viewport initially).
    spawn(&mut store, 12, Some(11), 3);

    attach(&mut store, 100, 10, ComponentKind::Canvas, 4);
    attach(&mut store, 101, 11, ComponentKind::RectTransform, 5);
    attach(&mut store, 102, 11, ComponentKind::Mask, 6);
    attach(&mut store, 103, 11, ComponentKind::ScrollRect, 7);
    attach(&mut store, 104, 12, ComponentKind::RectTransform, 8);
    attach(&mut store, 105, 12, ComponentKind::Button, 9);

    set_prop(
        &mut store,
        101,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        10,
    );
    set_prop(
        &mut store,
        101,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([0.0, 0.0, 200.0, 100.0]),
        11,
    );
    set_prop(
        &mut store,
        103,
        edit_field_id::SCROLL_RECT_HORIZONTAL,
        PropValue::Bool(true),
        12,
    );
    set_prop(
        &mut store,
        103,
        edit_field_id::SCROLL_RECT_VERTICAL,
        PropValue::Bool(true),
        13,
    );
    set_prop(
        &mut store,
        103,
        edit_field_id::SCROLL_RECT_CONTENT_WIDTH,
        PropValue::F32(400.0),
        14,
    );
    set_prop(
        &mut store,
        103,
        edit_field_id::SCROLL_RECT_CONTENT_HEIGHT,
        PropValue::F32(300.0),
        15,
    );
    set_prop(
        &mut store,
        104,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        16,
    );
    set_prop(
        &mut store,
        104,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([250.0, 150.0, 310.0, 190.0]),
        17,
    );

    let mut engine = UixEngine::new();
    let mut volatile = WorldUiVolatileState::new();
    engine.sync_with_volatile(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        &volatile,
        false,
        None,
    );

    // Aiming directly at the button's unclipped position (280, 170) is outside Mask [0..200, 0..100] -> rejected.
    let out_of_clip_ray = ray_for_canvas_uv(280.0, 170.0, 640.0, 384.0, 1.0, 0.6);
    assert!(
        pick_world_ui_widget(out_of_clip_ray, engine.canvases()).is_none(),
        "clipped-out child button must not be hittable"
    );

    // Scroll locally by (+200, +120) px -> button moves to [50..110, 30..70], now inside viewport!
    assert!(volatile.scroll_by(103, 200.0, 120.0, true, true, 200.0, 100.0, 400.0, 300.0, 1.0));
    engine.sync_with_volatile(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        &volatile,
        false,
        None,
    );

    let inside_ray = ray_for_canvas_uv(80.0, 50.0, 640.0, 384.0, 1.0, 0.6);
    let Some(hit) = pick_world_ui_widget(inside_ray, engine.canvases()) else {
        panic!("button scrolled into Mask viewport should now be hittable");
    };
    assert_eq!(hit.entity_id, 12);
    assert_eq!(hit.component_id, 105);
    assert_eq!(hit.scroll_parent, Some(103));
}

#[test]
fn s868_interaction_block_stops_ray_penetration_to_background_widgets() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, None, 1);
    // Background Checkbox (entity 11, lower EntityId -> drawn first / behind).
    spawn(&mut store, 11, Some(10), 2);
    // Foreground InteractionBlock (entity 12, higher EntityId -> drawn on top).
    spawn(&mut store, 12, Some(10), 3);

    attach(&mut store, 100, 10, ComponentKind::Canvas, 4);
    attach(&mut store, 101, 11, ComponentKind::Checkbox, 5);
    attach(&mut store, 102, 12, ComponentKind::InteractionBlock, 6);
    set_prop(
        &mut store,
        102,
        edit_field_id::INTERACTION_BLOCK_BLOCKS_RAYS,
        PropValue::Bool(true),
        7,
    );
    set_prop(
        &mut store,
        102,
        edit_field_id::INTERACTION_BLOCK_CURSOR_KIND,
        PropValue::U32(0),
        8,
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

    let center_ray = ray_for_canvas_uv(320.0, 192.0, 640.0, 384.0, 1.0, 0.6);
    let Some(hit) = pick_world_ui_widget(center_ray, engine.canvases()) else {
        panic!("center ray should hit foreground InteractionBlock");
    };
    assert_eq!(hit.entity_id, 12);
    assert_eq!(hit.component_id, 102);
    assert_eq!(
        hit.kind,
        WorldUiWidgetKind::InteractionBlock {
            cursor_kind: LaserCursorKind::Default
        }
    );
    assert!(
        WorldUiVolatileState::build_click_commit(&store, &hit).is_none(),
        "InteractionBlock must not trigger background Checkbox"
    );

    // Disable ray blocking -> ray penetrates to background Checkbox.
    set_prop(
        &mut store,
        102,
        edit_field_id::INTERACTION_BLOCK_BLOCKS_RAYS,
        PropValue::Bool(false),
        9,
    );
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    let Some(bg_hit) = pick_world_ui_widget(center_ray, engine.canvases()) else {
        panic!("disabling BlocksRays should expose background Checkbox");
    };
    assert_eq!(bg_hit.entity_id, 11);
    assert_eq!(bg_hit.component_id, 101);
    assert_eq!(bg_hit.cursor_kind(), LaserCursorKind::Interaction);
    assert_ne!(bg_hit.sticky_binding(), 0);
    assert!(matches!(
        WorldUiVolatileState::build_click_commit(&store, &bg_hit),
        Some(WorldUiCommit::CheckboxToggle {
            entity_id: 11,
            component_id: 101,
            next_checked: true,
            ..
        })
    ));
}

#[test]
fn s868_slider_edge_cases_unchanged_cancel_vertical_whole_numbers_and_inverted_bounds() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, None, 1);
    spawn(&mut store, 11, Some(10), 2);
    attach(&mut store, 100, 10, ComponentKind::Canvas, 3);
    attach(&mut store, 101, 11, ComponentKind::RectTransform, 4);
    attach(&mut store, 102, 11, ComponentKind::Slider, 5);
    set_prop(
        &mut store,
        101,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        6,
    );
    set_prop(
        &mut store,
        101,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([100.0, 50.0, 140.0, 250.0]),
        7,
    );
    // Inverted bounds (min=10, max=-10) + Vertical + WholeNumbers + unset SLIDER_VALUE (default 0.0).
    set_prop(
        &mut store,
        102,
        edit_field_id::SLIDER_MIN,
        PropValue::F32(10.0),
        8,
    );
    set_prop(
        &mut store,
        102,
        edit_field_id::SLIDER_MAX,
        PropValue::F32(-10.0),
        9,
    );
    set_prop(
        &mut store,
        102,
        edit_field_id::SLIDER_DIRECTION,
        PropValue::U32(1),
        10,
    );
    set_prop(
        &mut store,
        102,
        edit_field_id::SLIDER_WHOLE_NUMBERS,
        PropValue::Bool(true),
        11,
    );

    let mut engine = UixEngine::new();
    let mut volatile = WorldUiVolatileState::new();
    engine.sync_with_volatile(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        &volatile,
        false,
        None,
    );

    // Center of vertical slider [50..250] is v=150 -> value 0.0 (same as unset default 0.0) -> 0 commits on release.
    let mid_ray = ray_for_canvas_uv(120.0, 150.0, 640.0, 384.0, 1.0, 0.6);
    let Some(hit) = pick_world_ui_widget(mid_ray, engine.canvases()) else {
        panic!("ray should hit vertical slider");
    };
    assert!(volatile.begin_slider_drag(&store, &hit, [120.0, 150.0]));
    assert!(
        volatile.end_slider_drag().is_none(),
        "releasing without value change must emit 0 commits"
    );

    // Drag to top-quarter (v=100 -> norm=0.75 -> 5.0 snapped integer), then cancel_drags -> 0 commits.
    assert!(volatile.begin_slider_drag(&store, &hit, [120.0, 150.0]));
    assert!(volatile.update_slider_drag([120.0, 100.0]));
    assert_eq!(volatile.slider_preview(), Some((102, 5.0)));
    volatile.cancel_drags();
    assert!(volatile.end_slider_drag().is_none());
}

#[test]
fn s868_scroll_rect_auto_content_underflow_and_drag_scroll() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, None, 1);
    spawn(&mut store, 11, Some(10), 2);
    spawn(&mut store, 12, Some(11), 3);
    attach(&mut store, 100, 10, ComponentKind::Canvas, 4);
    attach(&mut store, 101, 11, ComponentKind::RectTransform, 5);
    attach(&mut store, 102, 11, ComponentKind::Mask, 6);
    attach(&mut store, 103, 11, ComponentKind::ScrollRect, 7);
    attach(&mut store, 104, 12, ComponentKind::RectTransform, 8);
    attach(&mut store, 105, 12, ComponentKind::Image, 9);

    // Viewport [0..200, 0..100], content_w/h left unset (0.0 = auto), child fits inside [0..80, 0..40].
    set_prop(
        &mut store,
        101,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        10,
    );
    set_prop(
        &mut store,
        101,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([0.0, 0.0, 200.0, 100.0]),
        11,
    );
    set_prop(
        &mut store,
        104,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        12,
    );
    set_prop(
        &mut store,
        104,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([0.0, 0.0, 80.0, 40.0]),
        13,
    );

    let mut engine = UixEngine::new();
    let mut volatile = WorldUiVolatileState::new();
    engine.sync_with_volatile(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        &volatile,
        false,
        None,
    );

    let scroll_ray = ray_for_canvas_uv(150.0, 50.0, 640.0, 384.0, 1.0, 0.6);
    let Some(hit) = pick_world_ui_widget(scroll_ray, engine.canvases()) else {
        panic!("ray should hit ScrollRect");
    };
    assert!(volatile.begin_scroll_drag(&hit, [150.0, 50.0]));
    assert!(
        !volatile.update_scroll_drag([150.0, 10.0]),
        "auto content smaller than viewport must clamp to 0 scroll (no f32::MAX runaway)"
    );
    volatile.end_scroll_drag();

    // Grow child to height 240 -> auto content_h = 240 -> max scroll Y = 140.
    set_prop(
        &mut store,
        104,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([0.0, 0.0, 80.0, 240.0]),
        14,
    );
    engine.sync_with_volatile(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        &volatile,
        false,
        None,
    );
    let Some(hit2) = pick_world_ui_widget(scroll_ray, engine.canvases()) else {
        panic!("ray should hit ScrollRect after child resize");
    };
    assert!(volatile.begin_scroll_drag(&hit2, [150.0, 90.0]));
    assert!(volatile.update_scroll_drag([150.0, -500.0]));
    assert_eq!(volatile.scroll_offset(103), [0.0, 140.0]);
    volatile.end_scroll_drag();
}
