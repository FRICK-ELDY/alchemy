use super::*;

#[test]
fn smooth_moves_toward_raw() {
    let mut h = HandLaserState::default();
    let cfg = InteractionLaserConfig::default();
    let d = h.update_smoothed_direction([0.0, 1.0, 0.0], &cfg, 1.0 / 60.0);
    assert!(d[1] > 0.0);
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    assert!((len - 1.0).abs() < 1e-4);
}

#[test]
fn modulate_large_angle_boosts_toward_raw() {
    let raw = [0.0, 1.0, 0.0];
    let dt = 1.0 / 90.0;
    let mut slow = HandLaserState::default();
    let mut fast = HandLaserState::default();
    let base = InteractionLaserConfig {
        laser_smooth_speed: 4.0,
        modulate_start_angle_deg: 1.0,
        modulate_end_angle_deg: 10.0,
        modulate_exponent: 1.0,
        modulate_speed_multiplier: 1.0,
        ..InteractionLaserConfig::default()
    };
    let boosted = InteractionLaserConfig {
        modulate_speed_multiplier: 16.0,
        ..base
    };
    let d_slow = slow.update_smoothed_direction(raw, &base, dt);
    let d_fast = fast.update_smoothed_direction(raw, &boosted, dt);
    // Large 90° step → boost should pull closer to raw Y than unboosted.
    assert!(
        d_fast[1] > d_slow[1],
        "boosted y={} slow y={}",
        d_fast[1],
        d_slow[1]
    );
}

#[test]
fn snap_direction_sets_unit() {
    let mut h = HandLaserState::default();
    h.snap_direction([3.0, 0.0, 0.0]);
    assert!((h.smoothed_dir[0] - 1.0).abs() < 1e-5);
    assert!(h.sticky_target_binding == 0);
}

#[test]
fn stickiness_keeps_prior_target_in_margin() {
    let mut h = HandLaserState {
        sticky_target_binding: 42,
        sticky_rect_px: [10.0, 10.0, 40.0, 20.0],
        ..Default::default()
    };
    let cfg = InteractionLaserConfig {
        laser_stickiness: 1.0,
        ..Default::default()
    };
    let (uv, id) =
        h.apply_stickiness_and_press_lock([55.0, 20.0], 0, [0.0; 4], 0.0, &cfg, 1.0 / 60.0);
    assert_eq!(id, 42);
    assert!(uv[0] < 55.0);
    assert!(uv[0] >= 50.0 - 1e-3);

    // Pulling trigger from inside the stickiness margin keeps the pulled UV (no outward jump).
    let (uv_lock, id_lock) =
        h.apply_stickiness_and_press_lock([55.0, 20.0], 0, [0.0; 4], 0.2, &cfg, 1.0 / 60.0);
    assert_eq!(id_lock, 42);
    assert!(uv_lock[0] < 55.0 && uv_lock[0] >= 50.0 - 1e-3);

    // Moving directly onto an adjacent widget switches immediately without being trapped.
    let mut h2 = HandLaserState {
        sticky_target_binding: 42,
        sticky_rect_px: [10.0, 10.0, 40.0, 20.0],
        ..Default::default()
    };
    let (uv_adj, id_adj) = h2.apply_stickiness_and_press_lock(
        [55.0, 20.0],
        99,
        [52.0, 10.0, 40.0, 20.0],
        0.0,
        &cfg,
        1.0 / 60.0,
    );
    assert_eq!(id_adj, 99);
    assert_eq!(uv_adj, [55.0, 20.0]);
}

#[test]
fn press_lock_holds_binding() {
    let mut h = HandLaserState {
        sticky_target_binding: 7,
        sticky_rect_px: [0.0, 0.0, 10.0, 10.0],
        locked_uv_px: [5.0, 5.0],
        prev_trigger_val: 0.0,
        ..Default::default()
    };
    let cfg = InteractionLaserConfig::default();
    let (_uv, id) =
        h.apply_stickiness_and_press_lock([5.0, 5.0], 7, [0.0, 0.0, 10.0, 10.0], 0.2, &cfg, 0.0);
    assert_eq!(id, 7);
    assert!(h.press_lock_timer > 0.0);
    let (_uv2, id2) =
        h.apply_stickiness_and_press_lock([100.0, 100.0], 0, [0.0; 4], 0.5, &cfg, 0.01);
    assert_eq!(id2, 7);
    // Continuing to pull the analog trigger while press-lock is active must NOT overwrite locked_uv_px.
    let (uv3, id3) =
        h.apply_stickiness_and_press_lock([120.0, 120.0], 0, [0.0; 4], 0.8, &cfg, 0.01);
    assert_eq!(id3, 7);
    assert_eq!(uv3, [5.0, 5.0]);

    // Pulling trigger on the same frame as moving onto a different widget locks the NEW widget.
    let mut h_adj = HandLaserState {
        sticky_target_binding: 7,
        sticky_rect_px: [0.0, 0.0, 10.0, 10.0],
        ..Default::default()
    };
    let (uv_b, id_b) = h_adj.apply_stickiness_and_press_lock(
        [25.0, 5.0],
        8,
        [20.0, 0.0, 10.0, 10.0],
        0.2,
        &cfg,
        0.01,
    );
    assert_eq!(id_b, 8);
    assert_eq!(uv_b, [25.0, 5.0]);
    assert!(h_adj.press_lock_timer > 0.0);

    // Pulling trigger after leaving to empty space (stickiness=0) does NOT lock the prior widget.
    let mut h_miss = HandLaserState {
        sticky_target_binding: 7,
        sticky_rect_px: [0.0, 0.0, 10.0, 10.0],
        ..Default::default()
    };
    let (uv_m, id_m) =
        h_miss.apply_stickiness_and_press_lock([100.0, 100.0], 0, [0.0; 4], 0.2, &cfg, 0.01);
    assert_eq!(id_m, 0);
    assert_eq!(uv_m, [100.0, 100.0]);
    assert_eq!(h_miss.press_lock_timer, 0.0);
}

#[test]
fn beam_visible_gates_on_primary_min() {
    let cfg = InteractionLaserConfig::default();
    assert!((cfg.laser_show_primary_min - 0.1).abs() < 1e-6);
    assert!(!cfg.beam_visible(0.0));
    assert!(!cfg.beam_visible(0.099));
    assert!(cfg.beam_visible(0.1));
    assert!(cfg.beam_visible(0.7));
    // Grab/UI threshold stays independent: visibility can be true below 0.7.
    assert!(cfg.beam_visible(0.2));
    let tight = InteractionLaserConfig {
        laser_show_primary_min: 0.5,
        ..Default::default()
    };
    assert!(!tight.beam_visible(0.2));
}

#[test]
fn show_in_desktop_defaults_off() {
    assert!(!InteractionLaserConfig::default().show_lasers_in_desktop_mode);
}

#[test]
fn nudge_float_clamps() {
    let mut cfg = InteractionLaserConfig::default();
    for _ in 0..100 {
        cfg.nudge_float(LaserFloatParam::Stickiness, 1);
    }
    assert!((cfg.laser_stickiness - 1.0).abs() < 1e-5);
    for _ in 0..100 {
        cfg.nudge_float(LaserFloatParam::Stickiness, -1);
    }
    assert!((cfg.laser_stickiness - 0.0).abs() < 1e-5);
}

#[test]
fn defaults_match_alchemy_laser_baseline() {
    let d = InteractionLaserConfig::default();
    assert!((d.laser_smooth_speed - 0.0).abs() < 1e-5);
    assert!((d.modulate_start_angle_deg - 0.0).abs() < 1e-5);
    assert!((d.modulate_end_angle_deg - 18.0).abs() < 1e-5);
    assert!((d.modulate_exponent - 1.8).abs() < 1e-5);
    assert!((d.modulate_speed_multiplier - 8.0).abs() < 1e-5);
    assert!((d.laser_stickiness - 0.0).abs() < 1e-5);
    assert!((d.laser_show_primary_min - 0.1).abs() < 1e-5);
    assert!(!d.show_lasers_in_desktop_mode);
}

#[test]
fn smooth_speed_zero_passthrough_raw() {
    let mut h = HandLaserState {
        smoothed_dir: [1.0, 0.0, 0.0],
        ..Default::default()
    };
    let cfg = InteractionLaserConfig::default();
    assert!(cfg.laser_smooth_speed <= 0.0);
    let d = h.update_smoothed_direction([0.0, 1.0, 0.0], &cfg, 1.0 / 90.0);
    assert!((d[1] - 1.0).abs() < 1e-4);
    assert!(d[0].abs() < 1e-4);
}

#[test]
fn reset_to_defaults_restores_baseline() {
    let mut cfg = InteractionLaserConfig {
        laser_smooth_speed: 40.0,
        modulate_start_angle_deg: 10.0,
        laser_stickiness: 0.9,
        show_lasers_in_desktop_mode: true,
        ..InteractionLaserConfig::default()
    };
    assert!(cfg.reset_to_defaults());
    assert_eq!(cfg, InteractionLaserConfig::default());
    assert!(!cfg.reset_to_defaults());
}

#[test]
fn serde_roundtrip_defaults() {
    let cfg = InteractionLaserConfig::default();
    let raw = serde_json::to_string(&cfg).unwrap();
    let back: InteractionLaserConfig = serde_json::from_str(&raw).unwrap();
    assert_eq!(cfg, back);
}

#[test]
fn serde_missing_keys_use_default() {
    let back: InteractionLaserConfig = serde_json::from_str("{}").unwrap();
    assert_eq!(back, InteractionLaserConfig::default());
}

#[test]
fn clamp_replaces_non_finite() {
    let cfg = InteractionLaserConfig {
        laser_smooth_speed: f32::NAN,
        laser_stickiness: f32::INFINITY,
        ..Default::default()
    }
    .clamp();
    let d = InteractionLaserConfig::default();
    assert_eq!(cfg.laser_smooth_speed, d.laser_smooth_speed);
    assert_eq!(cfg.laser_stickiness, d.laser_stickiness);
    assert_eq!(cfg, cfg); // PartialEq stable after clamp
}

#[test]
fn bezier_straight_when_raw_aligns_with_target() {
    let curve = QuadraticBezier3::from_raw_aim([0.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 0.0, -4.0]);
    let mid = curve.sample(0.5);
    assert!(mid[0].abs() < 1e-5 && mid[1].abs() < 1e-5);
    assert!((mid[2] - (-2.0)).abs() < 1e-5);
    assert_eq!(curve.sample(0.0), [0.0, 0.0, 0.0]);
    assert_eq!(curve.sample(1.0), [0.0, 0.0, -4.0]);
}

#[test]
fn bezier_bends_toward_raw_aim_and_lands_on_target() {
    // Muzzle already swung toward +X while smoothed/locked tip is still at -Z.
    let curve = QuadraticBezier3::from_raw_aim([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -2.0]);
    assert_eq!(curve.sample(0.0), [0.0, 0.0, 0.0]);
    assert_eq!(curve.sample(1.0), [0.0, 0.0, -2.0]);
    let mid = curve.sample(0.5);
    // Midpoint bows toward +X (raw aim) while staying between z=0 and z=-2.
    assert!(mid[0] > 0.4, "mid={mid:?}");
    assert!(mid[2] < -0.4 && mid[2] > -1.0, "mid={mid:?}");
    // Tangent at origin aligns with raw_dir (+X).
    let t0 = curve.tangent(0.0);
    assert!(t0[0] > 0.0 && t0[1].abs() < 1e-5 && t0[2].abs() < 1e-5);
}

#[test]
fn bezier_handles_degenerate_and_non_finite_inputs() {
    let zero_dir =
        QuadraticBezier3::from_raw_aim([1.0, 2.0, 3.0], [0.0, 0.0, 0.0], [1.0, 2.0, 1.0]);
    let mid = zero_dir.sample(0.5);
    assert!((mid[2] - 2.0).abs() < 1e-5);

    let nan_in = QuadraticBezier3::from_raw_aim(
        [f32::NAN, 0.0, 0.0],
        [0.0, f32::INFINITY, 0.0],
        [0.0, 0.0, -1.0],
    );
    let p = nan_in.sample(0.5);
    assert!(p.iter().all(|c| c.is_finite()));
    let t = nan_in.tangent(f32::NAN);
    assert!(t.iter().all(|c| c.is_finite()));

    // Extreme finite coordinates must not overflow midpoint or tangent to Inf.
    let huge = QuadraticBezier3::from_raw_aim(
        [-f32::MAX * 0.75, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [f32::MAX * 0.75, 0.0, 0.0],
    );
    assert!(huge.control.iter().all(|c| c.is_finite()));
    assert!(huge.tangent(0.0).iter().all(|c| c.is_finite()));
    assert!(huge.tangent(0.5).iter().all(|c| c.is_finite()));
    assert!(huge.tangent(1.0).iter().all(|c| c.is_finite()));
}

#[test]
fn cursor_kind_scales_and_handles_non_finite_distance() {
    let d = 1.5;
    let r_text = LaserCursorKind::Text.tip_radius(d);
    let r_def = LaserCursorKind::Default.tip_radius(d);
    let r_int = LaserCursorKind::Interaction.tip_radius(d);
    let r_slider = LaserCursorKind::Slider.tip_radius(d);
    let r_locked = LaserCursorKind::PeerLocked.tip_radius(d);
    let r_grab = LaserCursorKind::Grab.tip_radius(d);
    assert!(r_text < r_def);
    assert!(r_def < r_int);
    assert!(r_int < r_slider);
    assert!(r_slider < r_locked);
    assert!(r_locked < r_grab);
    assert_ne!(
        LaserCursorKind::PeerLocked.color(),
        LaserCursorKind::Grab.color()
    );
    assert!(LaserCursorKind::Grab.tip_radius(f32::NAN).is_finite());
    assert!(LaserCursorKind::Grab.tip_radius(-1.0) > 0.0);
}

#[test]
fn clamp_uv_to_sticky_rect_keeps_margin_hit_inside_half_open_rect() {
    let h = HandLaserState {
        sticky_target_binding: 9,
        sticky_rect_px: [10.0, 20.0, 40.0, 30.0],
        ..Default::default()
    };
    let clamped = h.clamp_uv_to_sticky_rect([58.0, 55.0]);
    assert!(clamped[0] >= 10.0 && clamped[0] < 50.0);
    assert!(clamped[1] >= 20.0 && clamped[1] < 50.0);

    let cleared = HandLaserState::default();
    assert_eq!(cleared.clamp_uv_to_sticky_rect([58.0, 55.0]), [58.0, 55.0]);

    // Non-finite width/height must return uv unchanged instead of panicking in `f32::clamp`.
    let nan_rect = HandLaserState {
        sticky_target_binding: 9,
        sticky_rect_px: [10.0, 20.0, f32::NAN, f32::INFINITY],
        ..Default::default()
    };
    assert_eq!(nan_rect.clamp_uv_to_sticky_rect([58.0, 55.0]), [58.0, 55.0]);
}
