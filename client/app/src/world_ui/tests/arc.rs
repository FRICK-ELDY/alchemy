//! Unit tests for Wave 4 UIX (`OutlinedArc` SDF prim packing, `ArcLayout` deterministic polar
//! sector calculation, fail-closed geometry rejection, and polar annular hit testing with `Mask`
//! `clip_rect` enforcement · s-869).

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{ComponentKind, PropValue, SceneStore};
use glam::{Mat4, Vec3};

use crate::spatial_lens::prim::{unpack_kind, UiPrimKind};
use crate::world_hit::Ray;

use super::super::*;
use super::{attach, set_prop, spawn};

fn ray_for_canvas_uv(u: f32, v: f32, res_x: f32, res_y: f32, width_m: f32, height_m: f32) -> Ray {
    let nx = (u / res_x) - 0.5;
    let ny = 0.5 - (v / res_y);
    Ray {
        origin: Vec3::new(nx * width_m, ny * height_m, 2.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    }
}

#[test]
fn s869_arc_layout_computes_deterministic_sectors_gaps_and_label_centers() {
    let bounds = UiRectPx {
        x: 0.0,
        y: 0.0,
        w: 400.0,
        h: 400.0,
    };
    let full_circle = ArcLayoutSpec {
        start_angle_deg: 90.0,
        total_arc_deg: 360.0,
        separation_deg: 4.0,
        inner_radius: 0.4,
        outer_radius: 0.9,
        clockwise: true,
        label_radius: 0.0, // auto midpoint = 0.65 -> r = 130 px
    };

    // N = 4 clockwise starting at 12 o'clock (90°): 90°, 0°, -90°, -180°, each sweep = 86°.
    let expected_mids = [90.0_f32, 0.0, -90.0, -180.0];
    let expected_labels = [
        [200.0_f32, 70.0], // 12 o'clock (Y-down: cy - 130)
        [330.0, 200.0],    // 3 o'clock (cx + 130)
        [200.0, 330.0],    // 6 o'clock (cy + 130)
        [70.0, 200.0],     // 9 o'clock (cx - 130)
    ];
    for i in 0..4 {
        let Some(sec) = compute_arc_sector(bounds, full_circle, i, 4) else {
            panic!("expected valid sector {i}");
        };
        assert!((sec.mid_angle_deg - expected_mids[i]).abs() < 1e-4);
        assert!((sec.sweep_angle_deg - 86.0).abs() < 1e-4);
        assert!(
            (sec.label_center[0] - expected_labels[i][0]).abs() < 1e-3
                && (sec.label_center[1] - expected_labels[i][1]).abs() < 1e-3,
            "sector {i} label center mismatch: got {:?}",
            sec.label_center
        );
    }

    // Partial arc (180° from 180° clockwise with N = 3, gap = 6° -> sweep = 56° each).
    let partial = ArcLayoutSpec {
        start_angle_deg: 180.0,
        total_arc_deg: 180.0,
        separation_deg: 6.0,
        inner_radius: 0.3,
        outer_radius: 0.9,
        clockwise: true,
        label_radius: 0.6,
    };
    let expected_partial_mids = [152.0_f32, 90.0, 28.0];
    for (i, expected_mid) in expected_partial_mids.iter().enumerate() {
        let Some(sec) = compute_arc_sector(bounds, partial, i, 3) else {
            panic!("expected valid partial sector {i}");
        };
        assert!((sec.sweep_angle_deg - 56.0).abs() < 1e-4);
        assert!((sec.mid_angle_deg - *expected_mid).abs() < 1e-4);
    }

    // Fail-closed on inverted radii / zero count / out-of-bounds index.
    let inverted = ArcLayoutSpec {
        inner_radius: 0.8,
        outer_radius: 0.3,
        ..full_circle
    };
    assert!(compute_arc_sector(bounds, inverted, 0, 4).is_none());
    assert!(compute_arc_sector(bounds, full_circle, 0, 0).is_none());
    assert!(compute_arc_sector(bounds, full_circle, 4, 4).is_none());
}

#[test]
fn s869_arc_layout_bake_emits_outlined_arc_prims_and_hover_skips_layout() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, None, 1);
    attach(&mut store, 100, 10, ComponentKind::Canvas, 2);
    set_prop(
        &mut store,
        100,
        edit_field_id::UI_CANVAS_RES_X,
        PropValue::F32(400.0),
        3,
    );
    set_prop(
        &mut store,
        100,
        edit_field_id::UI_CANVAS_RES_Y,
        PropValue::F32(400.0),
        4,
    );
    set_prop(
        &mut store,
        100,
        edit_field_id::UI_CANVAS_WIDTH_M,
        PropValue::F32(1.0),
        5,
    );
    set_prop(
        &mut store,
        100,
        edit_field_id::UI_CANVAS_HEIGHT_M,
        PropValue::F32(1.0),
        6,
    );
    attach(&mut store, 101, 10, ComponentKind::ArcLayout, 7);

    // 4 sector children (each: OutlinedArc + Button + Text) + 1 IgnoreLayout center hub.
    for idx in 0..4u32 {
        let eid = 20 + idx;
        let base_cid = 200 + u64::from(idx) * 10;
        spawn(&mut store, eid, Some(10), 10 + u64::from(idx));
        attach(
            &mut store,
            base_cid,
            eid,
            ComponentKind::OutlinedArc,
            20 + u64::from(idx),
        );
        attach(
            &mut store,
            base_cid + 1,
            eid,
            ComponentKind::Button,
            30 + u64::from(idx),
        );
        attach(
            &mut store,
            base_cid + 2,
            eid,
            ComponentKind::Text,
            40 + u64::from(idx),
        );
        set_prop(
            &mut store,
            base_cid + 2,
            edit_field_id::UI_TEXT_CONTENT,
            PropValue::Bytes(format!("S{idx}").into_bytes()),
            50 + u64::from(idx),
        );
    }
    spawn(&mut store, 99, Some(10), 60);
    attach(&mut store, 990, 99, ComponentKind::LayoutElement, 61);
    set_prop(
        &mut store,
        990,
        edit_field_id::LAYOUT_ELEMENT_IGNORE_LAYOUT,
        PropValue::Bool(true),
        62,
    );
    attach(&mut store, 991, 99, ComponentKind::Image, 63);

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
    let arc_prim_count = engine.canvases()[0]
        .prims
        .iter()
        .filter(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::OutlinedArc)
        .count();
    assert_eq!(arc_prim_count, 4, "1 OutlinedArc prim per sector");

    // Hovering sector 0 patches prim color in place without re-running layout.
    let before_layout = engine.layout_rebuild_count();
    let before_color = engine.canvases()[0]
        .prims
        .iter()
        .find(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::OutlinedArc)
        .map(|p| p.color_rgba);
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState {
            hovered_widget: Some(201),
            pressed_widget: None,
        },
        false,
        None,
    );
    assert_eq!(engine.layout_rebuild_count(), before_layout);
    let after_color = engine.canvases()[0]
        .prims
        .iter()
        .find(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::OutlinedArc)
        .map(|p| p.color_rgba);
    assert_ne!(
        before_color, after_color,
        "hover must patch OutlinedArc fill color"
    );
}

#[test]
fn s869_polar_hit_test_respects_annulus_angles_and_mask_clip_rect() {
    let mut store = SceneStore::new();
    // Canvas 400x400 (1m x 1m at identity).
    spawn(&mut store, 10, None, 1);
    attach(&mut store, 100, 10, ComponentKind::Canvas, 2);
    set_prop(
        &mut store,
        100,
        edit_field_id::UI_CANVAS_RES_X,
        PropValue::F32(400.0),
        3,
    );
    set_prop(
        &mut store,
        100,
        edit_field_id::UI_CANVAS_RES_Y,
        PropValue::F32(400.0),
        4,
    );
    set_prop(
        &mut store,
        100,
        edit_field_id::UI_CANVAS_WIDTH_M,
        PropValue::F32(1.0),
        5,
    );
    set_prop(
        &mut store,
        100,
        edit_field_id::UI_CANVAS_HEIGHT_M,
        PropValue::F32(1.0),
        6,
    );

    // Mask covering right half only: x in [200, 400], y in [0, 400].
    spawn(&mut store, 11, Some(10), 7);
    attach(&mut store, 110, 11, ComponentKind::RectTransform, 8);
    set_prop(
        &mut store,
        110,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.5, 0.0, 1.0, 1.0]),
        9,
    );
    attach(&mut store, 111, 11, ComponentKind::Mask, 10);

    // Standalone OutlinedArc + Button centered at (200, 200) via full-canvas RectTransform:
    // anchor [-1, 0, 1, 1] inside right-half mask [200..400] -> rect [0..400, 0..400] clipped to [200..400, 0..400].
    // Use offsets instead so anchors stay in [0, 1]: offsets [-200, 0, 0, 0] expands left by 200px.
    spawn(&mut store, 12, Some(11), 11);
    attach(&mut store, 120, 12, ComponentKind::RectTransform, 12);
    set_prop(
        &mut store,
        120,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([-200.0, 0.0, 0.0, 0.0]),
        13,
    );
    attach(&mut store, 121, 12, ComponentKind::OutlinedArc, 14);
    // Start 0°, sweep 180° (upper half: right 0°..180° left), inner 0.4 (80px), outer 0.9 (180px).
    set_prop(
        &mut store,
        121,
        edit_field_id::OUTLINED_ARC_START_ANGLE,
        PropValue::F32(0.0),
        15,
    );
    set_prop(
        &mut store,
        121,
        edit_field_id::OUTLINED_ARC_SWEEP_ANGLE,
        PropValue::F32(180.0),
        16,
    );
    set_prop(
        &mut store,
        121,
        edit_field_id::OUTLINED_ARC_INNER_RADIUS,
        PropValue::F32(0.4),
        17,
    );
    set_prop(
        &mut store,
        121,
        edit_field_id::OUTLINED_ARC_OUTER_RADIUS,
        PropValue::F32(0.9),
        18,
    );
    attach(&mut store, 122, 12, ComponentKind::Button, 19);

    let mut engine = UixEngine::new();
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );

    // 1) Inside upper-right sector (angle 45°, r = 130px -> dx = +91.9, dy_up = +91.9 -> u=291.9, v=108.1): HIT!
    let hit = pick_world_ui_widget(
        ray_for_canvas_uv(291.9, 108.1, 400.0, 400.0, 1.0, 1.0),
        engine.canvases(),
    );
    assert_eq!(hit.map(|h| h.component_id), Some(122));

    // 2) Inside inner hole (r = 40px < 80px, angle 45°): MISS!
    let hole_hit = pick_world_ui_widget(
        ray_for_canvas_uv(228.0, 172.0, 400.0, 400.0, 1.0, 1.0),
        engine.canvases(),
    );
    assert!(hole_hit.is_none(), "inner hole must not hit");

    // 3) Outside outer radius (r = 195px > 180px, angle 45°): MISS!
    let outer_hit = pick_world_ui_widget(
        ray_for_canvas_uv(338.0, 62.0, 400.0, 400.0, 1.0, 1.0),
        engine.canvases(),
    );
    assert!(outer_hit.is_none(), "outside outer radius must not hit");

    // 4) Inside annulus radius (r = 130px) but outside angle sweep (angle -45° -> lower-right): MISS!
    let wrong_angle_hit = pick_world_ui_widget(
        ray_for_canvas_uv(291.9, 291.9, 400.0, 400.0, 1.0, 1.0),
        engine.canvases(),
    );
    assert!(
        wrong_angle_hit.is_none(),
        "outside angular sweep must not hit"
    );

    // 5) Inside annulus & angle sweep (angle 135° -> upper-left: u = 108.1, v = 108.1),
    //    but OUTSIDE Mask clip_rect [200..400]: MISS!
    let clipped_hit = pick_world_ui_widget(
        ray_for_canvas_uv(108.1, 108.1, 400.0, 400.0, 1.0, 1.0),
        engine.canvases(),
    );
    assert!(
        clipped_hit.is_none(),
        "Mask clip_rect must reject clipped arc hit"
    );
}

#[test]
fn s869_invalid_outlined_arc_geometry_fails_closed_for_bake_and_hit() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, None, 1);
    attach(&mut store, 100, 10, ComponentKind::Canvas, 2);
    set_prop(
        &mut store,
        100,
        edit_field_id::UI_CANVAS_RES_X,
        PropValue::F32(400.0),
        3,
    );
    set_prop(
        &mut store,
        100,
        edit_field_id::UI_CANVAS_RES_Y,
        PropValue::F32(400.0),
        4,
    );
    set_prop(
        &mut store,
        100,
        edit_field_id::UI_CANVAS_WIDTH_M,
        PropValue::F32(1.0),
        5,
    );
    set_prop(
        &mut store,
        100,
        edit_field_id::UI_CANVAS_HEIGHT_M,
        PropValue::F32(1.0),
        6,
    );

    spawn(&mut store, 11, Some(10), 7);
    attach(&mut store, 111, 11, ComponentKind::OutlinedArc, 8);
    // Inverted radii: inner 0.9 > outer 0.3 -> must fail closed!
    set_prop(
        &mut store,
        111,
        edit_field_id::OUTLINED_ARC_INNER_RADIUS,
        PropValue::F32(0.9),
        9,
    );
    set_prop(
        &mut store,
        111,
        edit_field_id::OUTLINED_ARC_OUTER_RADIUS,
        PropValue::F32(0.3),
        10,
    );
    attach(&mut store, 112, 11, ComponentKind::Button, 11);

    let mut engine = UixEngine::new();
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );

    let arc_prims = engine.canvases()[0]
        .prims
        .iter()
        .filter(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::OutlinedArc)
        .count();
    assert_eq!(arc_prims, 0, "inverted OutlinedArc must emit 0 prims");
    assert!(
        engine.canvases()[0].widgets.is_empty(),
        "Button on invalid OutlinedArc must fail closed without registering hit"
    );
}

#[test]
fn s869_polar_arc_hit_rejects_nan_and_out_of_range_half_sweep() {
    use super::super::bake::PolarArcHit;

    let valid = PolarArcHit {
        center_x: 100.0,
        center_y: 100.0,
        inner_r_px: 20.0,
        outer_r_px: 80.0,
        mid_angle_rad: 0.0,
        half_sweep_rad: core::f32::consts::PI,
    };
    assert!(valid.contains(150.0, 100.0));

    let nan_center = PolarArcHit {
        center_x: f32::NAN,
        ..valid
    };
    assert!(!nan_center.contains(150.0, 100.0));

    let nan_angle = PolarArcHit {
        mid_angle_rad: f32::NAN,
        half_sweep_rad: 1.0,
        ..valid
    };
    assert!(!nan_angle.contains(150.0, 100.0));

    let excessive_sweep = PolarArcHit {
        half_sweep_rad: core::f32::consts::PI + 0.5,
        ..valid
    };
    assert!(!excessive_sweep.contains(150.0, 100.0));
}
