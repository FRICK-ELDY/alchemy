use glam::Vec4;

use crate::spatial_lens::gpu::{
    clamp_surface_cache_dims, surface_cache_slot_matches, SURFACE_CACHE_MAX_EDGE,
};
use crate::system_ui::{DashTab, HomeField, OnboardingShell, SystemUi, WidgetId};

use super::pack::DashPanelPack;
use super::viewport::{
    compute_initial_desktop_window_logical_size, sanitize_scale_factor, DesktopViewportController,
    DesktopViewportSnapshot, DEFAULT_DESKTOP_WINDOW_H_DP, DEFAULT_DESKTOP_WINDOW_W_DP,
    FALLBACK_DESKTOP_WINDOW_H_DP, FALLBACK_DESKTOP_WINDOW_W_DP,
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
    let eps_x = 0.5 * (snap.canvas_w / (snap.physical_w as f32).max(1.0));
    let eps_y = 0.5 * (snap.canvas_h / (snap.physical_h as f32).max(1.0));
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
    let extreme_lo = DesktopViewportSnapshot::from_physical(1920, 1080, 1e-308);
    assert!(extreme_lo.canvas_w.is_finite() && extreme_lo.canvas_h.is_finite());
    assert_corners_and_center_round_trip(&extreme_lo, "extreme-lo-scale");
    let extreme_hi = DesktopViewportSnapshot::from_physical(1920, 1080, 1e308);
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
        let snap = DesktopViewportSnapshot::from_physical(pw, ph, dpi);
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
    let mut ctrl_a = DesktopViewportController::new();
    ctrl_a.apply_immediate(1280, 720, 1.0);
    ctrl_a.queue_scale_factor(1.5, Some((1280, 720)));
    ctrl_a.queue_resize(1920, 1080);
    let out_a = ctrl_a.commit_pending();
    assert!(out_a.changed && out_a.physical_changed && out_a.logical_changed);

    // Order B: Resized -> ScaleFactorChanged.
    let mut ctrl_b = DesktopViewportController::new();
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
    let mut ctrl = DesktopViewportController::new();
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

fn open_dash_home(shell: OnboardingShell) -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.tab = DashTab::Home;
    ui.state.connection.shell = shell;
    if shell == OnboardingShell::Dash {
        ui.state.connection.home_logged_in_as = Some("alice".into());
    }
    ui
}

/// Locate a widget's hit rect center in Dash chrome.
fn find_chrome_widget_center(ui: &SystemUi, widget: WidgetId, label: &str) -> (f32, f32) {
    let (chrome, _, _) = ui.dash_pack_ref();
    let rect = match chrome.hits.iter().rev().find(|h| h.widget == widget) {
        Some(h) => h.rect,
        None => panic!("{label}: {widget:?} hit missing from chrome"),
    };
    (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5)
}

#[test]
fn burst_resize_coalesces_to_single_relayout_and_clears_stale_hits() {
    let mut ctrl = DesktopViewportController::default();
    let mut ui = open_dash_home(OnboardingShell::Dash);

    ctrl.apply_immediate(960, 540, 1.0);
    let snap0 = ctrl.active();
    assert!(ui.set_logical_canvas_size(snap0.canvas_w, snap0.canvas_h));

    // Locate Settings button (top-right chrome) at 960x540.
    let (old_cx, old_cy) = find_chrome_widget_center(&ui, WidgetId::TabSettings, "960x540");
    let old_settings_hit = ui.hit_test_with_rect(old_cx, old_cy);
    assert!(
        matches!(old_settings_hit, Some((WidgetId::TabSettings, _))),
        "expected TabSettings at ({old_cx},{old_cy}) on 960x540, got {old_settings_hit:?}"
    );
    // Hover it so stale hover would linger if resize didn't clear pointer state.
    ui.on_pointer(old_cx, old_cy, false);
    assert_eq!(ui.state.hover, Some(WidgetId::TabSettings));

    let chrome_epoch = |ui: &SystemUi, s: &DesktopViewportSnapshot| {
        ui.dash_pack_key(s.canvas_w, s.canvas_h, s.canvas_w, s.canvas_h)
            .chrome_epoch
    };
    let epoch_before_resize = chrome_epoch(&ui, &snap0);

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
    assert_eq!(
        chrome_epoch(&ui, &snap0),
        epoch_before_resize,
        "queued resize/DPI events must not rebuild before frame commit"
    );

    // Commit once at frame start -> exactly one UI rebuild.
    let out = ctrl.commit_pending();
    assert!(out.changed && out.logical_changed);
    let snap1 = ctrl.active();
    assert!(ui.set_logical_canvas_size(snap1.canvas_w, snap1.canvas_h));
    assert_eq!(
        chrome_epoch(&ui, &snap1) - epoch_before_resize,
        1,
        "burst resize must relayout at most once per frame"
    );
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
    assert!(
        !matches!(
            ui.hit_test_with_rect(mapped_old.0, mapped_old.1),
            Some((WidgetId::TabSettings, _))
        ),
        "old draw position must not retain TabSettings hit"
    );

    // New top-right logical position mapped to physical and back hits TabSettings accurately.
    let (new_cx, new_cy) = find_chrome_widget_center(&ui, WidgetId::TabSettings, "2400x1350");
    assert!(
        (new_cx - old_cx).abs() > 100.0,
        "TabSettings must have relocated on wider viewport (old={old_cx}, new={new_cx})"
    );
    let (new_px, new_py) = match snap1.logical_to_physical(new_cx, new_cy) {
        Some(p) => p,
        None => panic!("logical_to_physical failed"),
    };
    let (new_lx, new_ly) = match snap1.physical_to_logical(new_px, new_py) {
        Some(p) => p,
        None => panic!("physical_to_logical failed"),
    };
    let actual_hit = ui.hit_test_with_rect(new_lx, new_ly);
    assert!(
        matches!(actual_hit, Some((WidgetId::TabSettings, _))),
        "expected TabSettings at new top-right ({new_lx},{new_ly}), got {actual_hit:?} (uix rect={:?})",
        ui.uix_pages.widget_rect(WidgetId::TabSettings),
    );
    assert_corners_and_center_round_trip(&snap1, "burst-resize-final");
}

#[test]
fn fractional_dpi_draw_ime_and_click_align_and_exclude_secrets() {
    let cases = [
        ("125%-1080p", 1920u32, 1080u32, 1.25f64),
        ("125%-720p", 1280, 720, 1.25),
        ("125%-odd", 1001, 703, 1.25),
        ("150%-1080p", 1920, 1080, 1.5),
        ("150%-1366x768", 1366, 768, 1.5),
        ("960x540-100%-regression", 960, 540, 1.0),
        ("960x540-125%-regression", 960, 540, 1.25),
        ("960x540-150%-regression", 960, 540, 1.5),
    ];

    for (label, pw, ph, dpi) in cases {
        let snap = DesktopViewportSnapshot::from_physical(pw, ph, dpi);
        let mut ui = open_dash_home(OnboardingShell::Step2Auth);
        ui.state.connection.home_focus = Some(HomeField::Identifier);
        assert!(ui.set_logical_canvas_size(snap.canvas_w, snap.canvas_h));

        let focused = match ui.focused_ime_rect() {
            Some(r) => r,
            None => panic!("{label}: expected focused IME rect for Identifier field"),
        };
        let (ime_pos, ime_size) = match snap.ime_cursor_area_physical(focused) {
            Some(a) => a,
            None => panic!("{label}: expected physical IME cursor area"),
        };
        let (dx0, dy0) = project_logical_via_gpu_view_proj(&snap, focused[0], focused[1]);
        let (dx1, dy1) = project_logical_via_gpu_view_proj(
            &snap,
            focused[0] + focused[2],
            focused[1] + focused[3],
        );
        assert!(
            (ime_pos[0] - dx0).abs() <= 1.0 && (ime_pos[1] - dy0).abs() <= 1.0,
            "{label}: IME pos {ime_pos:?} diverged from draw origin ({dx0},{dy0})"
        );
        assert!(
            (ime_size[0] - (dx1 - dx0)).abs() <= 1.0 && (ime_size[1] - (dy1 - dy0)).abs() <= 1.0,
            "{label}: IME size {ime_size:?} diverged from draw extent ({},{})",
            dx1 - dx0,
            dy1 - dy0
        );

        // Clicking the physical center of the rendered field hits HomeFieldIdentifier.
        let (hit_lx, hit_ly) = match snap.physical_to_logical((dx0 + dx1) * 0.5, (dy0 + dy1) * 0.5)
        {
            Some(p) => p,
            None => panic!("{label}: physical_to_logical returned None for field center"),
        };
        assert!(
            matches!(
                ui.hit_test_with_rect(hit_lx, hit_ly),
                Some((WidgetId::HomeFieldIdentifier, _))
            ),
            "{label}: expected HomeFieldIdentifier click hit at ({hit_lx},{hit_ly})"
        );

        // Password field is secret: must never expose an IME rect.
        ui.state.connection.home_focus = Some(HomeField::Password);
        assert_eq!(ui.focused_ime_rect(), None, "{label}: secret IME leak");

        // Dash chrome button click alignment at the same non-integer DPI.
        ui.state.connection.shell = OnboardingShell::Dash;
        ui.state.connection.home_logged_in_as = Some("alice".into());
        ui.rebuild();
        let (cx, cy) = find_chrome_widget_center(&ui, WidgetId::TabSettings, label);
        let (sx, sy) = project_logical_via_gpu_view_proj(&snap, cx, cy);
        let (slx, sly) = match snap.physical_to_logical(sx, sy) {
            Some(p) => p,
            None => panic!("{label}: TabSettings physical_to_logical failed"),
        };
        assert!(
            matches!(
                ui.hit_test_with_rect(slx, sly),
                Some((WidgetId::TabSettings, _))
            ),
            "{label}: TabSettings draw-to-click mismatch"
        );
    }
}

#[test]
fn max_viewport_surface_cache_respects_cap_and_clean_frames_skip_rebake() {
    let cases = [
        ("960x540-regression", 960u32, 540u32, 1.0f64),
        ("ultrawide-3440x1440", 3440, 1440, 1.0),
        ("4k-150%", 3840, 2160, 1.5),
        ("5k-200%", 5120, 2880, 2.0),
        ("8k-200%", 7680, 4320, 2.0),
    ];

    for (label, pw, ph, dpi) in cases {
        let snap = DesktopViewportSnapshot::from_physical(pw, ph, dpi);
        let (cache_pw, cache_ph) = match snap.surface_cache_dims() {
            Some(d) => d,
            None => panic!("{label}: active viewport must yield surface_cache_dims"),
        };
        let (alloc_w, alloc_h) = match clamp_surface_cache_dims(cache_pw, cache_ph) {
            Some(d) => d,
            None => panic!("{label}: clamp_surface_cache_dims returned None"),
        };
        let valid_edge = 1..=SURFACE_CACHE_MAX_EDGE;
        assert!(
            valid_edge.contains(&alloc_w) && valid_edge.contains(&alloc_h),
            "{label}: allocation ({alloc_w}x{alloc_h}) exceeded SURFACE_CACHE_MAX_EDGE"
        );

        let mut ui = open_dash_home(OnboardingShell::Dash);
        assert!(ui.set_logical_canvas_size(snap.canvas_w, snap.canvas_h));

        let mut pack = DashPanelPack::default();
        let (cw, ch) = (snap.canvas_w, snap.canvas_h);
        let static_key = ui.dash_pack_key(cw, ch, cw, ch);
        let surface_key = ui.dash_static_surface_key(cw, ch, cache_pw, cache_ph);
        assert!(
            !pack.can_reuse_dash(static_key),
            "{label}: cold pack must bake once"
        );
        pack.begin_dash_tier2_frame();
        let _ = ui.ensure_dash_static_screen(&mut pack, cw, ch);
        let cached = Some((surface_key, alloc_w, alloc_h));

        // Clean frame (unchanged) and dynamic HUD-only tick must both skip static repack & rebake.
        for phase in ["clean-frame", "hud-only-tick"] {
            if phase == "hud-only-tick" {
                ui.rebuild_hud_only();
            }
            let s_key = ui.dash_pack_key(cw, ch, cw, ch);
            let c_key = ui.dash_static_surface_key(cw, ch, cache_pw, cache_ph);
            assert!(pack.can_reuse_dash(s_key), "{label}/{phase}: must reuse");
            assert!(
                surface_cache_slot_matches(cached, c_key),
                "{label}/{phase}: must not rebake static surface cache"
            );
        }

        // Viewport resize invalidates cache so new dimensions bake cleanly.
        let resized = DesktopViewportSnapshot::from_physical(pw + 16, ph, dpi);
        let (r_pw, r_ph) = match resized.surface_cache_dims() {
            Some(d) => d,
            None => panic!("{label}: resized viewport must yield surface_cache_dims"),
        };
        let resized_key =
            ui.dash_static_surface_key(resized.canvas_w, resized.canvas_h, r_pw, r_ph);
        assert!(
            !surface_cache_slot_matches(cached, resized_key),
            "{label}: viewport resize must invalidate surface cache"
        );
    }
}
