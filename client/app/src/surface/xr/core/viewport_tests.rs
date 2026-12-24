//! Regression tests for XR Dash physical-dimensions-based variable viewport (s-994).
//!
//! Covers:
//! - Physical meters + distance → dmm logical dimensions shared between draw pack and ray hit
//! - Left / Right laser four-corner + center hit accuracy (default and custom boards)
//! - `Density::Vr` application and Virtual Keyboard independent board ray-picking
//! - Desktop ⇄ XR hotswitch logical screen parity, no Desktop window size leakage, and
//!   single-sided input ownership

use alchemy_ui_core::Density;
use glam::{Mat4, Quat, Vec3};

use super::laser::DashClickTarget;
use super::XrFrameCore;
use crate::context_radial::HandSide;
use crate::scene::SharedState;
use crate::spatial_lens::{canvas_uv_to_world_pos, InteractionLaserConfig};
use crate::surface::xr::input::{
    pick_open_dash_ui_board, pose_to_ray, UiBoardHitKind, LASER_TIP_GAP,
};
use crate::system_ui::dash_panel::XrDashViewport;
use crate::system_ui::{DashTab, OnboardingShell, SystemUi};
use crate::virtual_keyboard::{
    keyboard_board_size, keyboard_board_world_matrix, KB_CANVAS_H, KB_CANVAS_W,
};

fn aim_pose_at(origin: Vec3, target: Vec3) -> (Vec3, Quat) {
    let dir = (target - origin).normalize_or_zero();
    (origin, Quat::from_rotation_arc(Vec3::NEG_Z, dir))
}

#[test]
fn xr_dash_draw_and_ray_hit_share_same_dmm_viewport() {
    let shared = SharedState::new_for_test();
    let mut core = XrFrameCore::new_for_test(&shared);
    let default_vp = XrDashViewport::default();
    assert_eq!(core.dash_viewport, default_vp);
    assert_eq!(core.ui.state.density, Density::Vr);
    assert!((core.ui.state.canvas_w - default_vp.logical_w_dmm).abs() < 1e-3);
    assert!((core.ui.state.canvas_h - default_vp.logical_h_dmm).abs() < 1e-3);

    // Switch to a custom physical board (1.6m × 0.9m @ 1.25m → 1280 × 720 dmm).
    let custom_vp = XrDashViewport::from_meters(1.6, 0.9, 1.25);
    assert!(core.set_dash_viewport(custom_vp));
    assert!(!core.set_dash_viewport(custom_vp));
    assert!((core.ui.state.canvas_w - 1280.0).abs() < 1e-3);
    assert!((core.ui.state.canvas_h - 720.0).abs() < 1e-3);

    core.ui.state.open = true;
    core.ui.rebuild();
    core.ui.prepare_dash_frame();

    let head_pos = Vec3::new(0.0, 1.6, 0.0);
    let head_orient = Quat::IDENTITY;
    let cfg = InteractionLaserConfig::default();
    let out = core.pack_ui_and_world_panels(
        head_pos,
        head_orient,
        None,
        None,
        [0.0, 0.0],
        false,
        None,
        None,
        None,
        false,
        false,
        false,
        &cfg,
        1.0 / 90.0,
        Mat4::IDENTITY,
        &shared,
    );
    assert!(out.draw_ui_panels);
    assert_eq!(core.ui_upload_headers.len(), 1);
    let draw_header = core.ui_upload_headers[0];
    let hit_header = custom_vp.header(head_pos, head_orient);
    assert_eq!(draw_header.world_matrix, hit_header.world_matrix);
    assert_eq!(draw_header.dimensions, hit_header.dimensions);
}

#[test]
fn xr_dash_left_and_right_lasers_hit_four_corners_and_center_accurately() {
    let shared = SharedState::new_for_test();
    let mut core = XrFrameCore::new_for_test(&shared);
    core.ui.state.open = true;
    core.ui.rebuild();
    core.ui.prepare_dash_frame();

    let head_pos = Vec3::new(0.0, 1.6, 0.0);
    let head_orient = Quat::IDENTITY;
    let cfg = InteractionLaserConfig {
        laser_stickiness: 0.0,
        ..Default::default()
    };

    for vp in [
        XrDashViewport::default(),
        XrDashViewport::from_meters(1.5, 0.84, 1.2),
    ] {
        let _ = core.set_dash_viewport(vp);
        let header = vp.header(head_pos, head_orient);
        let margin = 12.0;
        let sample_points = [
            (margin, margin),
            (vp.logical_w_dmm - margin, margin),
            (margin, vp.logical_h_dmm - margin),
            (vp.logical_w_dmm - margin, vp.logical_h_dmm - margin),
            (vp.logical_w_dmm * 0.5, vp.logical_h_dmm * 0.5),
        ];

        for (hand, hand_origin) in [
            (HandSide::Left, head_pos + Vec3::new(-0.25, -0.25, -0.15)),
            (HandSide::Right, head_pos + Vec3::new(0.25, -0.25, -0.15)),
        ] {
            for &(expected_x, expected_y) in &sample_points {
                // Target the panel OBB front face (+0.01 m) so oblique hand rays intersect
                // at the exact logical (expected_x, expected_y) UV.
                let target_world = canvas_uv_to_world_pos(&header, expected_x, expected_y, 0.01);
                let aim = aim_pose_at(hand_origin, target_world);
                let (click_target, tip, _) = core.resolve_dash_pointer_step(
                    head_pos,
                    head_orient,
                    Some(aim),
                    Some(hand),
                    [0.0, 0.0],
                    false,
                    false,
                    &cfg,
                    1.0 / 90.0,
                );
                let (hit_x, hit_y) = match click_target {
                    Some(DashClickTarget::Dash(px, py)) => (px, py),
                    other => panic!(
                        "expected Dash hit for {hand:?} at ({expected_x}, {expected_y}), got {other:?}"
                    ),
                };
                assert!(
                    (hit_x - expected_x).abs() < 1.0 && (hit_y - expected_y).abs() < 1.0,
                    "hand={hand:?} expected=({expected_x:.2},{expected_y:.2}) got=({hit_x:.2},{hit_y:.2})"
                );
                let expected_tip =
                    canvas_uv_to_world_pos(&header, expected_x, expected_y, LASER_TIP_GAP);
                let Some(actual_tip) = tip else {
                    panic!("expected laser tip for {hand:?}");
                };
                assert!(
                    actual_tip.distance(expected_tip) < 0.01,
                    "tip mismatch for {hand:?}: actual={actual_tip:?} expected={expected_tip:?}"
                );
            }
        }
    }
}

#[test]
fn xr_dash_vr_density_and_virtual_keyboard_stay_independent() {
    let shared = SharedState::new_for_test();
    let mut core = XrFrameCore::new_for_test(&shared);
    assert_eq!(core.ui.state.theme().density, Density::Vr);
    assert!((core.ui.state.theme().density.min_hit_dp() - 44.0).abs() < 1e-6);
    assert!((core.ui.state.theme().density.min_text_dp() - 16.0).abs() < 1e-6);

    // Verify Density::Vr (min_hit_dp = 44 dmm) is reflected in actual laid-out hit geometry.
    core.ui.state.open = true;
    core.ui.state.connection.shell = OnboardingShell::Step1Operator;
    core.ui.rebuild();
    core.ui.prepare_dash_frame();
    let (_, page, _) = core.ui.dash_pack_ref();
    let Some(page_layout) = page else {
        panic!("expected Step1 page layout");
    };
    let Some(primary_hit) = page_layout
        .hits
        .iter()
        .find(|h| h.widget == crate::system_ui::WidgetId::WelcomeStart)
    else {
        panic!("expected WelcomeStart hit in Step1 Welcome layout");
    };
    assert!(
        primary_hit.rect[3] >= Density::Vr.min_hit_dp() - 0.5,
        "WelcomeStart hit height {:.2} must honor Density::Vr min_hit_dp (44.0)",
        primary_hit.rect[3]
    );

    let head_pos = Vec3::new(0.0, 1.6, 0.0);
    let head_orient = Quat::IDENTITY;
    let (kb_w, kb_h) = keyboard_board_size();
    let kb_header = crate::spatial_lens::GpuPanelHeader {
        world_matrix: keyboard_board_world_matrix(head_pos, head_orient).to_cols_array_2d(),
        dimensions: [KB_CANVAS_W, KB_CANVAS_H, kb_w, kb_h],
        prim_start_index: 0,
        prim_count: 0,
        lod_level: 0,
        _pad: 0,
    };
    let kb_center = canvas_uv_to_world_pos(&kb_header, KB_CANVAS_W * 0.5, KB_CANVAS_H * 0.5, 0.0);
    let (origin, orient) = aim_pose_at(head_pos + Vec3::new(0.2, -0.2, -0.1), kb_center);
    let hit = pick_open_dash_ui_board(
        head_pos,
        head_orient,
        pose_to_ray(origin, orient),
        core.dash_viewport,
        true,
        false,
    );
    let Some(picked) = hit else {
        panic!("expected virtual keyboard board hit");
    };
    assert_eq!(picked.kind, UiBoardHitKind::Keyboard);
    assert!((picked.hit.px - KB_CANVAS_W * 0.5).abs() < 5.0);
    assert!((picked.hit.py - KB_CANVAS_H * 0.5).abs() < 5.0);
}

#[test]
fn desktop_xr_hotswitch_preserves_logical_screen_without_copying_window_size() {
    let shared = SharedState::new_for_test();
    let mut desktop = SystemUi::new();
    desktop.state.room.home_session_actions_enabled = true;
    desktop.set_density(Density::Compact);
    let _ = desktop.set_logical_canvas_size(1440.0, 900.0);
    desktop.state.open = true;
    desktop.state.tab = DashTab::Settings;
    desktop.state.connection.shell = OnboardingShell::MainHub;
    desktop.state.connection.home_logged_in_as = Some("alice".into());
    desktop.mark_dash_chrome_dirty();
    desktop.mark_dash_logic_dirty();
    desktop.push_dash_logic(&shared);

    let mut xr = XrFrameCore::new_for_test(&shared);
    xr.pre_frame(&shared);

    // Logical screen matches Desktop, while XR keeps its own physical dmm viewport and VR density.
    assert!(xr.ui.state.open);
    assert_eq!(xr.ui.state.tab, DashTab::Settings);
    assert_eq!(xr.ui.state.connection.shell, OnboardingShell::MainHub);
    assert_eq!(xr.ui.state.density, Density::Vr);
    assert!(!xr.ui.state.room.home_session_actions_enabled);
    assert!((xr.ui.state.canvas_w - xr.dash_viewport.logical_w_dmm).abs() < 1e-3);
    assert!((xr.ui.state.canvas_h - xr.dash_viewport.logical_h_dmm).abs() < 1e-3);
    assert!((xr.ui.state.canvas_w - 1440.0).abs() > 1.0);

    // XR -> Desktop yield clears XR MoveIntent so only Desktop owns input.
    match shared.intent.lock() {
        Ok(mut slot) => slot.move_x = 1.0,
        Err(e) => panic!("intent lock poisoned: {e}"),
    }
    xr.apply_vr_active_edge(&shared, false);
    match shared.intent.lock() {
        Ok(slot) => {
            assert_eq!(slot.move_x, 0.0);
            assert_eq!(slot.move_z, 0.0);
        }
        Err(e) => panic!("intent lock poisoned: {e}"),
    }

    // XR navigates back to Home and pushes logical state; Desktop adopts logical state without
    // losing its own Desktop logical window size or Compact density.
    xr.apply_vr_active_edge(&shared, true);
    xr.ui.state.tab = DashTab::Home;
    xr.ui.mark_dash_chrome_dirty();
    xr.push_dash_logic(&shared);

    desktop.pull_dash_logic(&shared);
    assert_eq!(desktop.state.tab, DashTab::Home);
    assert_eq!(desktop.state.density, Density::Compact);
    assert!((desktop.state.canvas_w - 1440.0).abs() < 1e-3);
    assert!((desktop.state.canvas_h - 900.0).abs() < 1e-3);
}
