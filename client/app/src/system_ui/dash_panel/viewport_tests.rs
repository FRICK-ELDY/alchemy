use glam::Vec4;

use crate::system_ui::{DashTab, HomeField, OnboardingShell, SystemUi, WidgetId};

use super::screen_fit::desktop_dash_view_proj;
use super::viewport::{
    compute_initial_desktop_window_logical_size, sanitize_scale_factor, DesktopDashViewportMode,
    DesktopViewportController, DesktopViewportSnapshot, DEFAULT_DESKTOP_WINDOW_H_DP,
    DEFAULT_DESKTOP_WINDOW_W_DP, FALLBACK_DESKTOP_WINDOW_H_DP, FALLBACK_DESKTOP_WINDOW_W_DP,
};

/// Project logical canvas `(lx, ly)` (top-left, y-down) through the GPU `view_proj` matrix
/// into physical framebuffer pixels (top-left, y-down), matching `SpatialLensGpu` vertex shader.
fn project_logical_via_gpu_view_proj(
    snap: &DesktopViewportSnapshot,
    lx: f32,
    ly: f32,
) -> (f32, f32) {
    let local_x = lx - 0.5 * snap.canvas_w;
    let local_y = 0.5 * snap.canvas_h - ly;
    let clip = snap.view_proj() * Vec4::new(local_x, local_y, 0.0, 1.0);
    let ndc_x = clip.x / clip.w;
    let ndc_y = clip.y / clip.w;
    let sx = (ndc_x + 1.0) * 0.5 * (snap.physical_w as f32);
    let sy = (1.0 - ndc_y) * 0.5 * (snap.physical_h as f32);
    (sx, sy)
}

/// Verify four corners (inset by 0.5 physical px so right/bottom stay inside half-open `[0, w)`)
/// and center round-trip within `< 1.0` physical px across both `view_proj` and `logical_to_physical`.
fn assert_corners_and_center_round_trip(snap: &DesktopViewportSnapshot, label: &str) {
    assert!(!snap.suspended, "{label}: snapshot must not be suspended");
    let eps_x = 0.5 * (snap.canvas_w / snap.placement.pw.max(1.0));
    let eps_y = 0.5 * (snap.canvas_h / snap.placement.ph.max(1.0));
    let samples = [
        ("top-left", eps_x, eps_y),
        ("top-right", snap.canvas_w - eps_x, eps_y),
        ("bottom-left", eps_x, snap.canvas_h - eps_y),
        ("bottom-right", snap.canvas_w - eps_x, snap.canvas_h - eps_y),
        ("center", snap.canvas_w * 0.5, snap.canvas_h * 0.5),
    ];

    for (pt_name, lx, ly) in samples {
        let (gpu_px, gpu_py) = project_logical_via_gpu_view_proj(snap, lx, ly);
        let (fwd_px, fwd_py) = match snap.logical_to_physical(lx, ly) {
            Some(p) => p,
            None => panic!("{label}/{pt_name}: logical_to_physical returned None"),
        };
        assert!(
            (gpu_px - fwd_px).abs() < 1e-2 && (gpu_py - fwd_py).abs() < 1e-2,
            "{label}/{pt_name}: view_proj ({gpu_px},{gpu_py}) diverged from logical_to_physical ({fwd_px},{fwd_py})"
        );

        let (rt_lx, rt_ly) = match snap.physical_to_logical(gpu_px, gpu_py) {
            Some(p) => p,
            None => {
                panic!("{label}/{pt_name}: physical_to_logical({gpu_px},{gpu_py}) returned None")
            }
        };
        let (rt_px, rt_py) = match snap.logical_to_physical(rt_lx, rt_ly) {
            Some(p) => p,
            None => panic!("{label}/{pt_name}: second logical_to_physical returned None"),
        };
        let err_x = (rt_px - gpu_px).abs();
        let err_y = (rt_py - gpu_py).abs();
        assert!(
            err_x < 1.0 && err_y < 1.0,
            "{label}/{pt_name}: round-trip error ({err_x}, {err_y}) physical px >= 1.0"
        );
    }
}

#[test]
fn initial_window_size_fits_monitor_work_area_across_dpis() {
    // 1080p @ 100%: fits default 1280x720.
    assert_eq!(
        compute_initial_desktop_window_logical_size(Some((1920, 1080)), 1.0),
        (DEFAULT_DESKTOP_WINDOW_W_DP, DEFAULT_DESKTOP_WINDOW_H_DP)
    );
    // 1080p @ 125%: logical 1536x864 -> work area fits 1280x720.
    assert_eq!(
        compute_initial_desktop_window_logical_size(Some((1920, 1080)), 1.25),
        (DEFAULT_DESKTOP_WINDOW_W_DP, DEFAULT_DESKTOP_WINDOW_H_DP)
    );
    // 1080p @ 150%: logical 1280x720 -> clamped to work area (1152x612).
    let (w150, h150) = compute_initial_desktop_window_logical_size(Some((1920, 1080)), 1.5);
    assert!(w150 <= 1280.0 * 0.90 && h150 <= 720.0 * 0.85);
    assert!(w150 >= 480.0 && h150 >= 360.0);
    // 1080p @ 200%: logical 960x540 -> clamped to work area (864x459).
    let (w200, h200) = compute_initial_desktop_window_logical_size(Some((1920, 1080)), 2.0);
    assert!(w200 <= 960.0 * 0.90 && h200 <= 540.0 * 0.85);
    assert!(w200 >= 480.0 && h200 >= 360.0);
    // 4K @ 150%: logical 2560x1440 -> default 1280x720.
    assert_eq!(
        compute_initial_desktop_window_logical_size(Some((3840, 2160)), 1.5),
        (DEFAULT_DESKTOP_WINDOW_W_DP, DEFAULT_DESKTOP_WINDOW_H_DP)
    );
    // Unavailable or zero monitor falls back safely.
    assert_eq!(
        compute_initial_desktop_window_logical_size(None, 1.0),
        (FALLBACK_DESKTOP_WINDOW_W_DP, FALLBACK_DESKTOP_WINDOW_H_DP)
    );
    assert_eq!(
        compute_initial_desktop_window_logical_size(Some((0, 1080)), 1.0),
        (FALLBACK_DESKTOP_WINDOW_W_DP, FALLBACK_DESKTOP_WINDOW_H_DP)
    );
    assert_eq!(sanitize_scale_factor(0.0), 1.0);
    assert_eq!(sanitize_scale_factor(f64::NAN), 1.0);
    assert_eq!(sanitize_scale_factor(1e-308), 0.25);
    assert_eq!(sanitize_scale_factor(1e308), 16.0);
    // Extreme scale factors never yield non-finite snapshot dimensions.
    let extreme_lo = DesktopViewportSnapshot::from_physical(
        1920,
        1080,
        1e-308,
        DesktopDashViewportMode::Responsive,
    );
    assert!(extreme_lo.canvas_w.is_finite() && extreme_lo.canvas_h.is_finite());
    assert_corners_and_center_round_trip(&extreme_lo, "extreme-lo-scale");
    let extreme_hi = DesktopViewportSnapshot::from_physical(
        1920,
        1080,
        1e308,
        DesktopDashViewportMode::Responsive,
    );
    assert!(extreme_hi.canvas_w.is_finite() && extreme_hi.canvas_h.is_finite());
    assert_corners_and_center_round_trip(&extreme_hi, "extreme-hi-scale");
}

#[test]
fn round_trip_within_one_physical_px_across_100_125_150_200_dpi() {
    let cases = [
        ("100%-hd", 1280u32, 720u32, 1.0f64),
        ("100%-narrow", 480, 800, 1.0),
        ("100%-ultrawide", 3440, 1440, 1.0),
        ("125%-1080p", 1920, 1080, 1.25),
        ("125%-odd", 1001, 703, 1.25),
        ("150%-1080p", 1920, 1080, 1.5),
        ("150%-non-int-dp", 1280, 720, 1.5),
        ("150%-1366x768", 1366, 768, 1.5),
        ("200%-4k", 3840, 2160, 2.0),
        ("200%-960x540", 960, 540, 2.0),
    ];
    for (name, pw, ph, dpi) in cases {
        let snap = DesktopViewportSnapshot::from_physical(
            pw,
            ph,
            dpi,
            DesktopDashViewportMode::Responsive,
        );
        assert_corners_and_center_round_trip(&snap, name);
        assert_eq!(snap.surface_cache_dims(), Some((pw, ph)));
        assert_eq!(
            snap.clip_rect_logical(),
            [0.0, 0.0, snap.canvas_w, snap.canvas_h]
        );
        assert_eq!(snap.clip_rect_physical(), [0.0, 0.0, pw as f32, ph as f32]);
    }
}

#[test]
fn monitor_move_both_event_orders_converge_and_stay_within_one_physical_px() {
    // Order A: ScaleFactorChanged -> Resized (100% -> 150% -> 200% -> 125%).
    let mut ctrl_a = DesktopViewportController::new(DesktopDashViewportMode::Responsive);
    ctrl_a.apply_immediate(1280, 720, 1.0);
    ctrl_a.queue_scale_factor(1.5, Some((1280, 720)));
    ctrl_a.queue_resize(1920, 1080);
    let out_a = ctrl_a.commit_pending();
    assert!(out_a.changed && out_a.physical_changed && out_a.logical_changed);

    // Order B: Resized -> ScaleFactorChanged.
    let mut ctrl_b = DesktopViewportController::new(DesktopDashViewportMode::Responsive);
    ctrl_b.apply_immediate(1280, 720, 1.0);
    ctrl_b.queue_resize(1920, 1080);
    ctrl_b.queue_scale_factor(1.5, Some((1920, 1080)));
    let out_b = ctrl_b.commit_pending();
    assert!(out_b.changed && out_b.physical_changed && out_b.logical_changed);

    assert_eq!(ctrl_a.active(), ctrl_b.active());
    assert_corners_and_center_round_trip(&ctrl_a.active(), "move-100-to-150");

    // Continue moving across 200% and 125% monitors.
    for (label, w, h, dpi) in [
        ("move-to-200", 2560, 1440, 2.0),
        ("move-to-125", 1600, 900, 1.25),
    ] {
        ctrl_a.queue_scale_factor(dpi, None);
        ctrl_a.queue_resize(w, h);
        let res = ctrl_a.commit_pending();
        assert!(res.changed);
        assert_corners_and_center_round_trip(&ctrl_a.active(), label);
    }
}

#[test]
fn minimize_suspends_safely_and_restore_recovers_accuracy() {
    let mut ctrl = DesktopViewportController::new(DesktopDashViewportMode::Responsive);
    ctrl.apply_immediate(1600, 900, 1.25);
    assert!(!ctrl.is_suspended());

    // Minimize to 0x0: immediately reports suspended even before frame commit.
    ctrl.queue_resize(0, 0);
    assert!(ctrl.is_suspended());
    let min_out = ctrl.commit_pending();
    assert!(min_out.suspended && min_out.changed);
    let min_snap = ctrl.active();
    assert!(min_snap.suspended);
    assert_eq!(min_snap.physical_to_logical(100.0, 100.0), None);
    assert_eq!(min_snap.logical_to_physical(100.0, 100.0), None);
    assert_eq!(min_snap.surface_cache_dims(), None);
    assert_eq!(min_snap.clip_logical_rect([10.0, 10.0, 50.0, 20.0]), None);
    assert_eq!(
        min_snap.ime_cursor_area_physical([10.0, 10.0, 120.0, 32.0]),
        None
    );

    // Partial 0-axis also stays suspended.
    ctrl.queue_resize(1280, 0);
    assert!(ctrl.is_suspended());
    assert!(ctrl.commit_pending().suspended);

    // Restore at 150% DPI.
    ctrl.queue_scale_factor(1.5, None);
    ctrl.queue_resize(1920, 1080);
    assert!(!ctrl.is_suspended());
    let rest_out = ctrl.commit_pending();
    assert!(!rest_out.suspended && rest_out.changed && rest_out.physical_changed);
    assert_corners_and_center_round_trip(&ctrl.active(), "minimize-restore-150");
}

#[test]
fn burst_resize_coalesces_to_single_relayout_and_clears_stale_hits() {
    let mut ctrl = DesktopViewportController::new(DesktopDashViewportMode::Responsive);
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.tab = DashTab::Home;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.connection.home_logged_in_as = Some("alice".into());

    ctrl.apply_immediate(960, 540, 1.0);
    let snap0 = ctrl.active();
    assert!(ui.set_logical_canvas_size(snap0.canvas_w, snap0.canvas_h));

    let find_settings_center = |ui: &SystemUi| -> (f32, f32) {
        let (chrome, _, _) = ui.dash_pack_ref();
        let rect = match chrome
            .hits
            .iter()
            .rev()
            .find(|h| h.widget == WidgetId::TabSettings)
        {
            Some(h) => h.rect,
            None => panic!("TabSettings hit missing from chrome"),
        };
        (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5)
    };

    // Locate Settings button (top-right chrome) at 960x540.
    let (old_cx, old_cy) = find_settings_center(&ui);
    let old_settings_hit = ui.hit_test_with_rect(old_cx, old_cy);
    assert!(
        matches!(old_settings_hit, Some((WidgetId::TabSettings, _))),
        "expected TabSettings at ({old_cx},{old_cy}) on 960x540, got {old_settings_hit:?}"
    );
    // Hover it so stale hover would linger if resize didn't clear pointer state.
    ui.on_pointer(old_cx, old_cy, false);
    assert_eq!(ui.state.hover, Some(WidgetId::TabSettings));

    let epoch_before_resize = ui
        .dash_pack_key(
            snap0.canvas_w,
            snap0.canvas_h,
            snap0.canvas_w,
            snap0.canvas_h,
        )
        .chrome_epoch;

    // Burst 100 resize events within a single frame (mirroring lifecycle.rs queue + pointer clear).
    for i in 0..100u32 {
        ctrl.queue_resize(980 + i * 10, 560 + i * 5);
        ui.clear_pointer_without_rebuild();
    }
    ctrl.queue_scale_factor(1.5, None);
    ui.clear_pointer_without_rebuild();
    ctrl.queue_resize(2400, 1350); // final logical = 1600x900
    ui.clear_pointer_without_rebuild();
    assert!(ctrl.has_pending_update());
    // Queued events must not have triggered any rebuild yet.
    assert_eq!(
        ui.dash_pack_key(
            snap0.canvas_w,
            snap0.canvas_h,
            snap0.canvas_w,
            snap0.canvas_h,
        )
        .chrome_epoch,
        epoch_before_resize,
        "queued resize/DPI events must not rebuild before frame commit"
    );

    // Commit once at frame start -> exactly one UI rebuild.
    let out = ctrl.commit_pending();
    assert!(out.changed && out.logical_changed);
    let snap1 = ctrl.active();
    assert!(ui.set_logical_canvas_size(snap1.canvas_w, snap1.canvas_h));
    let epoch_after = ui
        .dash_pack_key(
            snap1.canvas_w,
            snap1.canvas_h,
            snap1.canvas_w,
            snap1.canvas_h,
        )
        .chrome_epoch;
    assert_eq!(
        epoch_after - epoch_before_resize,
        1,
        "burst resize must relayout at most once per frame"
    );
    // Repeat with unchanged dimensions must not rebuild again.
    assert!(!ui.set_logical_canvas_size(snap1.canvas_w, snap1.canvas_h));
    assert_eq!(
        ui.state.hover, None,
        "stale hover must be cleared on resize"
    );

    // Old physical position must NOT hit TabSettings on the new 2400x1350 @ 1.5x layout.
    let mapped_old = match snap1.physical_to_logical(old_cx, old_cy) {
        Some(p) => p,
        None => panic!("old physical point should still be inside new 2400x1350 window"),
    };
    let stale_hit = ui.hit_test_with_rect(mapped_old.0, mapped_old.1);
    assert!(
        !matches!(stale_hit, Some((WidgetId::TabSettings, _))),
        "old draw position must not retain TabSettings hit: {stale_hit:?}"
    );

    // New top-right logical position mapped to physical and back hits TabSettings accurately.
    let (new_cx, new_cy) = find_settings_center(&ui);
    assert!(
        (new_cx - old_cx).abs() > 100.0,
        "TabSettings must have relocated on wider viewport (old={old_cx}, new={new_cx})"
    );
    let (new_phys_x, new_phys_y) = match snap1.logical_to_physical(new_cx, new_cy) {
        Some(p) => p,
        None => panic!("logical_to_physical failed"),
    };
    let (new_lx, new_ly) = match snap1.physical_to_logical(new_phys_x, new_phys_y) {
        Some(p) => p,
        None => panic!("physical_to_logical failed"),
    };
    let new_hit = ui.hit_test_with_rect(new_lx, new_ly);
    assert!(
        matches!(new_hit, Some((WidgetId::TabSettings, _))),
        "expected TabSettings at new top-right ({new_lx},{new_ly}), got {new_hit:?}"
    );
    assert_corners_and_center_round_trip(&snap1, "burst-resize-final");
}

#[test]
fn ime_cursor_area_and_clip_share_viewport_snapshot_and_exclude_secrets() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.tab = DashTab::Home;
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.connection.home_focus = Some(HomeField::Identifier);

    let snap = DesktopViewportSnapshot::from_physical(
        1920,
        1080,
        1.5,
        DesktopDashViewportMode::Responsive,
    );
    assert!(ui.set_logical_canvas_size(snap.canvas_w, snap.canvas_h));

    let focused = match ui.focused_ime_rect() {
        Some(r) => r,
        None => panic!("expected focused IME rect for Identifier field"),
    };
    let (pos, size) = match snap.ime_cursor_area_physical(focused) {
        Some(a) => a,
        None => panic!("expected physical IME cursor area"),
    };
    assert!((pos[0] - (focused[0] * 1.5).round()).abs() <= 1.0);
    assert!((pos[1] - (focused[1] * 1.5).round()).abs() <= 1.0);
    assert!((size[0] - (focused[2] * 1.5).round()).abs() <= 1.0);
    assert!((size[1] - (focused[3] * 1.5).round()).abs() <= 1.0);

    // Password field is secret: must never expose an IME rect.
    ui.state.connection.home_focus = Some(HomeField::Password);
    assert_eq!(ui.focused_ime_rect(), None);
}

#[test]
fn fixed_canvas_compatibility_mode_preserves_round_trip_and_rejects_letterbox() {
    let snap = DesktopViewportSnapshot::from_physical(
        1920,
        1080,
        1.5,
        DesktopDashViewportMode::FixedCanvas {
            canvas_w: 960.0,
            canvas_h: 540.0,
        },
    );
    assert_eq!(snap.canvas_w, 960.0);
    assert_eq!(snap.canvas_h, 540.0);
    assert_eq!(
        snap.view_proj(),
        desktop_dash_view_proj(1920.0, 1080.0, 960.0, 540.0)
    );
    assert_corners_and_center_round_trip(&snap, "fixed-canvas-1920x1080");

    // Non-16:9 window produces letterbox margins outside placement rect -> None.
    let ultra = DesktopViewportSnapshot::from_physical(
        2560,
        1080,
        1.0,
        DesktopDashViewportMode::FixedCanvas {
            canvas_w: 960.0,
            canvas_h: 540.0,
        },
    );
    assert!(ultra.placement.ox > 0.0);
    assert_eq!(ultra.physical_to_logical(0.0, 540.0), None);
    assert_corners_and_center_round_trip(&ultra, "fixed-canvas-ultrawide");
}
