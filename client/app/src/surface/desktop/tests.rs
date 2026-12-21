use crate::scene::{CameraLook, EntityPose};
use crate::spatial_lens::LaserCursorKind;
use crate::surface::xr::input::OPEN_AIR_LASER_LENGTH;
use crate::world_hit::{Ray, MAX_HIT_DISTANCE};

use super::grab_laser::*;
use super::run::parse_max_fps_interval;

use super::*;

#[test]
fn dash_open_with_look_capture_requires_release() {
    assert!(dash_requires_look_release(true, true));
    assert!(!dash_requires_look_release(true, false));
    assert!(!dash_requires_look_release(false, true));
    assert!(!dash_requires_look_release(false, false));
}

#[test]
fn escape_dash_toggle_ignores_repeat_and_focus_synthetic() {
    assert!(escape_toggles_dash(true, false, false));
    assert!(!escape_toggles_dash(true, true, false));
    assert!(!escape_toggles_dash(true, false, true));
    assert!(!escape_toggles_dash(false, false, false));
}

#[test]
fn shortcut_chord_handles_modifiers_and_keys_down() {
    let empty = HashSet::new();
    assert!(!is_shortcut_chord(ModifiersState::empty(), &empty));
    assert!(is_shortcut_chord(ModifiersState::CONTROL, &empty));
    assert!(is_shortcut_chord(ModifiersState::SUPER, &empty));
    // AltGr (Ctrl+Alt) must keep text input rather than triggering shortcuts (#362).
    assert!(!is_shortcut_chord(
        ModifiersState::CONTROL | ModifiersState::ALT,
        &empty
    ));

    // Synthetic X11/Xvfb chords may omit ModifiersChanged while ControlLeft is down (#362).
    let mut ctrl_key = HashSet::new();
    ctrl_key.insert(KeyCode::ControlLeft);
    assert!(is_shortcut_chord(ModifiersState::empty(), &ctrl_key));

    ctrl_key.insert(KeyCode::AltRight);
    assert!(!is_shortcut_chord(ModifiersState::empty(), &ctrl_key));
}

#[test]
fn desktop_grab_may_start_blocks_until_release() {
    let mut needs = false;
    assert!(desktop_grab_may_start(&mut needs, true, false));
    assert!(!desktop_grab_may_start(&mut needs, true, true));
    assert!(needs);
    assert!(!desktop_grab_may_start(&mut needs, true, false));
    assert!(!desktop_grab_may_start(&mut needs, false, false));
    assert!(!needs);
    assert!(desktop_grab_may_start(&mut needs, true, false));
}

#[test]
fn desktop_world_grab_is_rmb_only() {
    // s-695: LMB must never open world Grab; only RMB (unless a gizmo captures).
    assert!(!desktop_world_grab_button_held(false, false));
    assert!(desktop_world_grab_button_held(true, false));
    assert!(
        !desktop_world_grab_button_held(true, true),
        "gizmo capture must suppress RMB Grab"
    );
}

#[test]
fn mouse_look_yaw_pitch_and_clamp() {
    let look = CameraLook {
        yaw: 0.0,
        pitch: 0.0,
    };
    // Mouse right → +yaw; mouse up (negative dy) → +pitch.
    let next = look.apply_mouse_delta(100.0, -50.0, 0.01, PITCH_LIMIT);
    assert!((next.yaw - 1.0).abs() < 1e-5);
    assert!((next.pitch - 0.5).abs() < 1e-5);

    let high = CameraLook {
        yaw: 0.0,
        pitch: 1.5,
    }
    .apply_mouse_delta(0.0, -1000.0, 0.01, PITCH_LIMIT);
    assert!((high.pitch - PITCH_LIMIT).abs() < 1e-5);
}

#[test]
fn desktop_grab_aim_follows_look_and_eye() {
    let eye = EntityPose {
        x: 0.0,
        y: 1.6,
        z: 0.0,
        ..Default::default()
    };
    let display = EntityPose {
        x: 0.0,
        y: 0.25,
        z: -2.5,
        ..Default::default()
    };
    let look0 = CameraLook {
        yaw: 0.0,
        pitch: -0.5,
    };
    let local = desktop_grab_local_offset(eye, look0, display);
    let aim0 = desktop_grab_world_aim(eye, look0, local);
    assert!((aim0[0] - display.x).abs() < 1e-5);
    assert!((aim0[1] - display.y).abs() < 1e-5);
    assert!((aim0[2] - display.z).abs() < 1e-5);

    // Gaze-only yaw: eye fixed, aim must leave the grab-begin world point.
    let look_yaw = CameraLook {
        yaw: std::f32::consts::FRAC_PI_2,
        pitch: look0.pitch,
    };
    let aim_yaw = desktop_grab_world_aim(eye, look_yaw, local);
    let yaw_moved = (aim_yaw[0] - aim0[0]).hypot(aim_yaw[2] - aim0[2]);
    assert!(
        yaw_moved > 1.0,
        "look-only yaw should swing held aim; moved={yaw_moved}"
    );

    // Gaze-only pitch: aim leaves begin point; distance from eye preserved.
    let look_pitch = CameraLook {
        yaw: look0.yaw,
        pitch: 0.4,
    };
    let aim_pitch = desktop_grab_world_aim(eye, look_pitch, local);
    let pitch_moved = (aim_pitch[0] - aim0[0])
        .hypot(aim_pitch[1] - aim0[1])
        .hypot(aim_pitch[2] - aim0[2]);
    assert!(
        pitch_moved > 0.5,
        "look-only pitch should move held aim; moved={pitch_moved}"
    );

    let dist = |aim: [f32; 3]| (aim[0] - eye.x).hypot(aim[1] - eye.y).hypot(aim[2] - eye.z);
    let d0 = dist(aim0);
    assert!((d0 - dist(aim_yaw)).abs() < 1e-4);
    assert!((d0 - dist(aim_pitch)).abs() < 1e-4);

    // Restoring look0 returns aim to display.
    let aim_back = desktop_grab_world_aim(eye, look0, local);
    assert!((aim_back[0] - display.x).abs() < 1e-5);
    assert!((aim_back[1] - display.y).abs() < 1e-5);
    assert!((aim_back[2] - display.z).abs() < 1e-5);

    // Eye translation with fixed look: aim translates by the same delta.
    let eye2 = EntityPose {
        x: eye.x + 3.0,
        y: eye.y,
        z: eye.z - 1.0,
        ..eye
    };
    let aim_eye = desktop_grab_world_aim(eye2, look0, local);
    assert!((aim_eye[0] - (aim0[0] + 3.0)).abs() < 1e-5);
    assert!((aim_eye[1] - aim0[1]).abs() < 1e-5);
    assert!((aim_eye[2] - (aim0[2] - 1.0)).abs() < 1e-5);
}

#[test]
fn desktop_grab_wheel_scroll_pulls_on_negative_and_pushes_on_positive() {
    let start = [0.0, 0.0, -100.0];
    let closer = adjust_desktop_grab_local_distance(start, -1.0);
    assert!(closer[2] > -100.0 && closer[2] < 0.0, "closer={closer:?}");
    // Positive scroll pushes back out symmetrically.
    let back = adjust_desktop_grab_local_distance(closer, 1.0);
    assert!((back[2] - start[2]).abs() < 1e-3, "back={back:?}");

    let farther = adjust_desktop_grab_local_distance(start, 2.0);
    assert!(farther[2] < -100.0, "farther={farther:?}");

    // Clamps to DESKTOP_MIN_GRAB_DISTANCE and MAX_HIT_DISTANCE.
    let min_clamped = adjust_desktop_grab_local_distance([0.0, 0.0, -0.3], -100.0);
    assert!(
        (glam::Vec3::from_array(min_clamped).length() - DESKTOP_MIN_GRAB_DISTANCE).abs() < 1e-4
    );
    let max_clamped = adjust_desktop_grab_local_distance([0.0, 0.0, -9000.0], 100.0);
    assert!((glam::Vec3::from_array(max_clamped).length() - MAX_HIT_DISTANCE).abs() < 1e-2);

    // Non-finite scroll leaves offset unchanged.
    assert_eq!(adjust_desktop_grab_local_distance(start, f32::NAN), start);
}

#[test]
fn desktop_wheel_mode_self_scale_requires_context_scale_on() {
    // Context Scale OFF: Ctrl never selects SelfScale (falls to Distance / Shift→Scale).
    assert_eq!(
        desktop_wheel_mode(false, false, false),
        DesktopWheelMode::Distance
    );
    assert_eq!(
        desktop_wheel_mode(true, false, false),
        DesktopWheelMode::Scale
    );
    assert_eq!(
        desktop_wheel_mode(false, true, false),
        DesktopWheelMode::Distance
    );
    assert_eq!(
        desktop_wheel_mode(true, true, false),
        DesktopWheelMode::Scale
    );

    // Context Scale ON: Ctrl wins over Shift so self-scale does not collide with item Scale.
    assert_eq!(
        desktop_wheel_mode(false, false, true),
        DesktopWheelMode::Distance
    );
    assert_eq!(
        desktop_wheel_mode(true, false, true),
        DesktopWheelMode::Scale
    );
    assert_eq!(
        desktop_wheel_mode(true, true, true),
        DesktopWheelMode::SelfScale
    );
    assert_eq!(
        desktop_wheel_mode(false, true, true),
        DesktopWheelMode::SelfScale
    );
}

#[test]
fn desktop_ctrl_scroll_user_scale_grows_shrinks_and_clamps() {
    use alchemy_client_core::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};

    let grown = adjust_desktop_user_scale_uniform(1.0, 1.0);
    assert!(grown > 1.0 && grown < 2.0, "grown={grown}");
    let back = adjust_desktop_user_scale_uniform(grown, -1.0);
    assert!((back - 1.0).abs() < 1e-4, "back={back}");

    let shrunk = adjust_desktop_user_scale_uniform(1.0, -2.0);
    assert!(shrunk < 1.0 && shrunk > 0.0, "shrunk={shrunk}");

    assert!((adjust_desktop_user_scale_uniform(90.0, 100.0) - GIZMO_SCALE_MAX).abs() < 1e-4);
    assert!((adjust_desktop_user_scale_uniform(0.02, -100.0) - GIZMO_SCALE_MIN).abs() < 1e-5);
    assert_eq!(adjust_desktop_user_scale_uniform(1.0, 0.0), 1.0);
    assert_eq!(adjust_desktop_user_scale_uniform(1.0, f32::NAN), 1.0);
}

#[test]
fn desktop_grab_shift_scroll_uniform_scale_grows_shrinks_and_clamps() {
    use alchemy_client_core::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};

    let start = [1.0, 1.0, 1.0];
    let grown = adjust_desktop_grab_uniform_scale(start, 1.0);
    assert!(grown[0] > 1.0 && grown[0] < 2.0, "grown={grown:?}");
    assert_eq!(grown[0], grown[1]);
    assert_eq!(grown[1], grown[2]);
    let back = adjust_desktop_grab_uniform_scale(grown, -1.0);
    assert!((back[0] - 1.0).abs() < 1e-4, "back={back:?}");

    let shrunk = adjust_desktop_grab_uniform_scale(start, -2.0);
    assert!(shrunk[0] < 1.0 && shrunk[0] > 0.0, "shrunk={shrunk:?}");

    let maxed = adjust_desktop_grab_uniform_scale([90.0, 90.0, 90.0], 100.0);
    assert!((maxed[0] - GIZMO_SCALE_MAX).abs() < 1e-4);
    let mined = adjust_desktop_grab_uniform_scale([0.02, 0.02, 0.02], -100.0);
    assert!((mined[0] - GIZMO_SCALE_MIN).abs() < 1e-5);

    // Non-uniform start: shared mul keeps axis ratios when hitting MAX.
    let non_uni = adjust_desktop_grab_uniform_scale([50.0, 25.0, 25.0], 100.0);
    assert!((non_uni[0] - GIZMO_SCALE_MAX).abs() < 1e-3);
    assert!((non_uni[1] * 2.0 - non_uni[0]).abs() < 1e-2);
    assert!((non_uni[2] * 2.0 - non_uni[0]).abs() < 1e-2);

    assert_eq!(adjust_desktop_grab_uniform_scale(start, 0.0), start);
    assert_eq!(adjust_desktop_grab_uniform_scale(start, f32::NAN), start);
    assert_eq!(
        adjust_desktop_grab_uniform_scale([-1.0, 1.0, 1.0], 1.0),
        [-1.0, 1.0, 1.0]
    );
}

#[test]
fn grab_release_scale_commit_entries_skip_unchanged_and_emit_deltas() {
    assert!(grab_release_scale_commit_entries([1.0; 3], [1.0; 3]).is_empty());
    assert!(grab_release_scale_commit_entries([1.0; 3], [1.0005; 3]).is_empty());
    let entries = grab_release_scale_commit_entries([1.0, 2.0, 3.0], [1.5, 2.0, 4.0]);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].0, alchemy_protocol::edit_field_id::SCALE_X);
    assert!((entries[0].1 - 1.0).abs() < 1e-9);
    assert!((entries[0].2 - 1.5).abs() < 1e-9);
    assert_eq!(entries[1].0, alchemy_protocol::edit_field_id::SCALE_Z);
    assert!(grab_release_scale_commit_entries([0.0; 3], [2.0; 3]).is_empty());
    assert!(grab_release_scale_commit_entries([1.0; 3], [-1.0; 3]).is_empty());
}

#[test]
fn desktop_grab_e_mouse_rotate_turns_front_right_and_down() {
    let look = CameraLook::default();
    let id = [0.0, 0.0, 0.0, 1.0];
    // Mouse right (+dx) rotates front face (+Z) toward +X (right).
    let rot_r = apply_desktop_grab_mouse_rotate(id, look, 100.0, 0.0);
    let front_r = glam::Quat::from_array(rot_r) * glam::Vec3::Z;
    assert!(front_r.x > 0.3, "front_r={front_r:?}");

    // Mouse down (+dy) rotates front face (+Z) toward -Y (down).
    let rot_d = apply_desktop_grab_mouse_rotate(id, look, 0.0, 100.0);
    let front_d = glam::Quat::from_array(rot_d) * glam::Vec3::Z;
    assert!(front_d.y < -0.3, "front_d={front_d:?}");

    // Non-finite delta preserves current rotation.
    assert_eq!(
        apply_desktop_grab_mouse_rotate(rot_r, look, f64::NAN, 0.0),
        rot_r
    );
}

#[test]
fn sanitize_desktop_grab_rot_normalizes_and_falls_back() {
    let q = sanitize_desktop_grab_rot([0.0, 2.0, 0.0, 2.0]);
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    assert!((n - 1.0).abs() < 1e-5);
    assert_eq!(sanitize_desktop_grab_rot([0.0; 4]), [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(
        sanitize_desktop_grab_rot([f32::NAN, 0.0, 0.0, 1.0]),
        [0.0, 0.0, 0.0, 1.0]
    );
}

#[test]
fn desktop_laser_draw_starts_at_hand_offset_and_preserves_target_and_cursor() {
    let eye_ray = Ray {
        origin: glam::Vec3::new(0.0, 1.6, 0.0),
        dir: glam::Vec3::NEG_Z,
    };
    let target = glam::Vec3::new(0.0, 1.6, -3.0);
    let draw = build_desktop_laser_draw(eye_ray, target, LaserCursorKind::Grab);
    assert_eq!(draw.cursor, LaserCursorKind::Grab);
    assert_eq!(draw.curve.target, target.to_array());
    // Lower-right forward hand offset: +X, -Y, -Z from eye.
    assert!(draw.curve.origin[0] > 0.1, "origin={:?}", draw.curve.origin);
    assert!(draw.curve.origin[1] < 1.5, "origin={:?}", draw.curve.origin);
    assert!(
        draw.curve.origin[2] < -0.05,
        "origin={:?}",
        draw.curve.origin
    );
    assert!(draw.curve.control.iter().all(|c| c.is_finite()));
}

#[test]
fn desktop_laser_resolver_gates_and_prioritizes_targets() {
    let look_ray = Ray {
        origin: glam::Vec3::new(0.0, 1.6, 0.0),
        dir: glam::Vec3::NEG_Z,
    };
    let base = || DesktopLaserInput {
        show_in_desktop: true,
        owns_input: true,
        dash_open: false,
        look_captured: true,
        spatial_lens_visible: false,
        context_open: false,
        context_hover: false,
        context_board: None,
        context_ray: None,
        held_aim: None,
        holding_ref_grab: false,
        spatial_lens_hit: None,
        world_ui_hit: None,
        world_hit_t: None,
        world_hit_peer_locked: false,
        look_ray,
    };

    // Gating checks: off / !owns_input / dash_open / idle uncaptured all return None.
    assert!(resolve_desktop_laser_draw(DesktopLaserInput {
        show_in_desktop: false,
        ..base()
    })
    .is_none());
    assert!(resolve_desktop_laser_draw(DesktopLaserInput {
        owns_input: false,
        ..base()
    })
    .is_none());
    assert!(resolve_desktop_laser_draw(DesktopLaserInput {
        dash_open: true,
        ..base()
    })
    .is_none());
    assert!(resolve_desktop_laser_draw(DesktopLaserInput {
        look_captured: false,
        ..base()
    })
    .is_none());

    // Open air -> Default cursor at OPEN_AIR_LASER_LENGTH.
    let open = resolve_desktop_laser_draw(base()).expect("open air");
    assert_eq!(open.cursor, LaserCursorKind::Default);
    assert!((open.curve.target[2] - (-OPEN_AIR_LASER_LENGTH)).abs() < 1e-4);

    // World hit -> Grab cursor; peer-soft-leased world hit -> PeerLocked cursor (S10).
    let world = resolve_desktop_laser_draw(DesktopLaserInput {
        world_hit_t: Some(2.5),
        ..base()
    })
    .expect("world hit");
    assert_eq!(world.cursor, LaserCursorKind::Grab);

    let world_locked = resolve_desktop_laser_draw(DesktopLaserInput {
        world_hit_t: Some(2.5),
        world_hit_peer_locked: true,
        ..base()
    })
    .expect("peer locked world hit");
    assert_eq!(world_locked.cursor, LaserCursorKind::PeerLocked);

    // Held grab takes priority over Spatial Lens panel hit (matches XR tip lock).
    let held_target = glam::Vec3::new(0.5, 1.5, -2.0);
    let held = resolve_desktop_laser_draw(DesktopLaserInput {
        held_aim: Some(held_target),
        spatial_lens_visible: true,
        spatial_lens_hit: Some((glam::Vec3::NEG_Z, 1.0, LaserCursorKind::Slider)),
        ..base()
    })
    .expect("held grab");
    assert_eq!(held.cursor, LaserCursorKind::Grab);
    assert_eq!(held.curve.target, held_target.to_array());

    // Spatial Lens slider hit -> Slider cursor.
    let lens = resolve_desktop_laser_draw(DesktopLaserInput {
        look_captured: false,
        spatial_lens_visible: true,
        spatial_lens_hit: Some((glam::Vec3::NEG_Z, 1.2, LaserCursorKind::Slider)),
        ..base()
    })
    .expect("lens hit");
    assert_eq!(lens.cursor, LaserCursorKind::Slider);

    // Uncaptured Context Radial uses context_ray (screen cursor ray) and Interaction cursor.
    let ctx_ray = Ray {
        origin: glam::Vec3::new(0.0, 1.6, 0.0),
        dir: glam::Vec3::new(0.2, 0.0, -1.0).normalize(),
    };
    let ctx = resolve_desktop_laser_draw(DesktopLaserInput {
        look_captured: false,
        context_open: true,
        context_hover: true,
        context_board: Some((glam::Vec3::new(0.0, 1.6, -1.2), glam::Quat::IDENTITY)),
        context_ray: Some(ctx_ray),
        ..base()
    })
    .expect("context radial");
    assert_eq!(ctx.cursor, LaserCursorKind::Interaction);
    assert!(ctx.curve.target[0] > 0.1, "target={:?}", ctx.curve.target);
}

#[test]
fn parse_max_fps_interval_handles_unset_zero_and_positive() {
    assert_eq!(parse_max_fps_interval(None), None);
    assert_eq!(parse_max_fps_interval(Some("")), None);
    assert_eq!(parse_max_fps_interval(Some("0")), None);
    assert_eq!(parse_max_fps_interval(Some("-30")), None);
    assert_eq!(parse_max_fps_interval(Some("abc")), None);

    let iv60 = parse_max_fps_interval(Some(" 60 ")).expect("60 fps");
    assert_eq!(iv60, std::time::Duration::from_nanos(1_000_000_000 / 60));

    let clamped = parse_max_fps_interval(Some("5000")).expect("clamped");
    assert_eq!(clamped, std::time::Duration::from_millis(1));
}

#[test]
fn s885_desktop_grab_suppressed_by_world_ui_drag_requires_rmb_release_before_starting() {
    let mut needs_release = false;
    // RMB pressed while Slider/ScrollRect drag is active latches `needs_release = true`.
    let suppressed = crate::world_ui::grab_suppressed_by_world_ui(true);
    assert!(suppressed);
    if suppressed {
        needs_release = true;
    }
    // Drag finishes while RMB remains held: Grab must NOT fire until RMB is released.
    assert!(!desktop_grab_may_start(&mut needs_release, true, false));
    // Releasing RMB clears the latch; the next RMB press may start Grab normally.
    assert!(!desktop_grab_may_start(&mut needs_release, false, false));
    assert!(desktop_grab_may_start(&mut needs_release, true, false));
}

#[test]
fn s905_desktop_laser_ref_grab_cursor_and_panel_margin_arbitration() {
    use crate::spatial_lens::binding::{comp_header_binding, COMP_HEADER_COLLAPSE};
    use crate::spatial_lens::{
        FrameViewPair, GrabbedRefPayload, LaserCursorKind, SpatialLensController,
    };
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

    let look_ray = crate::world_hit::Ray {
        origin: glam::Vec3::new(0.0, 1.6, 0.0),
        dir: glam::Vec3::NEG_Z,
    };
    // While holding a reference grab, off-panel Desktop laser uses RefGrab cursor.
    let draw = match resolve_desktop_laser_draw(DesktopLaserInput {
        show_in_desktop: true,
        owns_input: true,
        dash_open: false,
        look_captured: true,
        spatial_lens_visible: true,
        context_open: false,
        context_hover: false,
        context_board: None,
        context_ray: None,
        held_aim: None,
        holding_ref_grab: true,
        spatial_lens_hit: None,
        world_ui_hit: None,
        world_hit_t: Some(2.0),
        world_hit_peer_locked: false,
        look_ray,
    }) {
        Some(d) => d,
        None => panic!("expected desktop laser draw while holding ref grab"),
    };
    assert_eq!(draw.cursor, LaserCursorKind::RefGrab);

    // Arbitration: RMB on component header starts HeldRefGrab (suppressing panel Grab);
    // RMB on panel margin returns None so shared panel Grab remains allowed.
    let mut store = SceneStore::new();
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp {
            lamport: 1,
            actor_id: 1,
        },
        node: 10,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp {
            lamport: 2,
            actor_id: 1,
        },
        owner: 10,
        component_id: 100,
        kind: ComponentKind::BoxMesh,
    });
    let frame = FrameViewPair::new(None, std::sync::Arc::new(store));
    let shared = crate::scene::SharedState::new_for_test();
    let mut ctrl = SpatialLensController::new();
    ctrl.state.visible = true;
    ctrl.state.shared_slot_entity_id = Some(900);
    ctrl.state.hierarchy_root_open = true;
    ctrl.state.selected_entity_id = Some(10);
    ctrl.state.world_matrix = glam::Mat4::from_translation(glam::Vec3::new(0.0, 1.4, -1.5));
    let _ = ctrl.tick_without_slot_sync(
        crate::spatial_lens::SpatialLensPointerInput {
            eye_pos: glam::Vec3::new(0.0, 1.4, 0.0),
            ray: None,
            ray_already_smoothed: true,
            primary_down: false,
            trigger_analog: 0.0,
            active_grab_entity: None,
        },
        &shared,
        &frame,
        &crate::spatial_lens::InteractionLaserConfig::default(),
    );

    let hdr = ctrl.headers[0];
    let header_binding = comp_header_binding(0, COMP_HEADER_COLLAPSE);
    let comp_prim = match ctrl.prims.iter().find(|p| p.binding_id == header_binding) {
        Some(p) => *p,
        None => panic!("BoxMesh component header prim missing"),
    };
    let u = comp_prim.rect[0] + comp_prim.rect[2] * 0.5;
    let v = hdr.dimensions[1] - (comp_prim.rect[1] + comp_prim.rect[3] * 0.5);
    let target = crate::spatial_lens::canvas_uv_to_world_pos(&hdr, u, v, 0.0);
    let ray_comp = crate::world_hit::Ray {
        origin: target + glam::Vec3::Z,
        dir: glam::Vec3::NEG_Z,
    };
    let grabbed = match ctrl.try_begin_ref_grab_for_ray(ray_comp, &frame) {
        Some(h) => h,
        None => panic!("expected ref grab on component header"),
    };
    assert_eq!(
        grabbed.payload,
        GrabbedRefPayload::Component {
            owner_entity_id: 10,
            component_id: 100,
            kind: ComponentKind::BoxMesh,
        }
    );
    assert!(ctrl.release_held_ref());

    // Margin ray returns None -> inspector_allows_grab_hit_multi still permits grabbing panel Slot 900.
    let margin_target = crate::spatial_lens::canvas_uv_to_world_pos(&hdr, 4.0, 4.0, 0.0);
    let ray_margin = crate::world_hit::Ray {
        origin: margin_target + glam::Vec3::Z,
        dir: glam::Vec3::NEG_Z,
    };
    assert_eq!(ctrl.try_begin_ref_grab_for_ray(ray_margin, &frame), None);
    let (slot_ids, slot_len) = ctrl.shared_slot_entity_ids();
    assert!(
        crate::spatial_lens::shared_slot::inspector_allows_grab_hit_multi(
            &slot_ids[..slot_len],
            Some(1.0),
            900,
            1.0,
        )
    );
}

#[test]
fn s906_desktop_rmb_release_emits_drop_reparent_and_keeps_isolation() {
    use crate::spatial_lens::binding::encode_hierarchy_binding;
    use crate::spatial_lens::extract::{
        GrabbedRefPayload, InspectorAction, INSPECT_ACTION_REPARENT_ROOT,
    };
    use crate::spatial_lens::{FrameViewPair, SpatialLensCommand, SpatialLensController};
    use alchemy_shared_sim::{CrdtOp, OpTimestamp, SceneStore};

    let mut store = SceneStore::new();
    for (idx, (node, parent)) in [(10u32, None), (11, Some(10)), (20, None)]
        .into_iter()
        .enumerate()
    {
        let _ = store.apply_sparse(CrdtOp::SpawnNode {
            ts: OpTimestamp {
                lamport: (idx + 1) as u64,
                actor_id: 1,
            },
            node,
            parent,
        });
    }
    let frame = FrameViewPair::new(None, std::sync::Arc::new(store));
    let shared = crate::scene::SharedState::new_for_test();
    let mut ctrl = SpatialLensController::new();
    ctrl.state.visible = true;
    ctrl.state.shared_slot_entity_id = Some(900);
    ctrl.state.hierarchy_root_open = true;
    ctrl.state.world_matrix = glam::Mat4::from_translation(glam::Vec3::new(0.0, 1.4, -1.5));
    let _ = ctrl.tick_without_slot_sync(
        crate::spatial_lens::SpatialLensPointerInput {
            eye_pos: glam::Vec3::new(0.0, 1.4, 0.0),
            ray: None,
            ray_already_smoothed: true,
            primary_down: false,
            trigger_analog: 0.0,
            active_grab_entity: None,
        },
        &shared,
        &frame,
        &crate::spatial_lens::InteractionLaserConfig::default(),
    );

    let ray_to_binding = |ctrl: &SpatialLensController, binding: u32| -> crate::world_hit::Ray {
        let hdr = ctrl.headers[0];
        let prim = match ctrl.prims.iter().find(|p| p.binding_id == binding) {
            Some(p) => *p,
            None => panic!("binding {binding} prim missing"),
        };
        let u = prim.rect[0] + prim.rect[2] * 0.5;
        let v = hdr.dimensions[1] - (prim.rect[1] + prim.rect[3] * 0.5);
        let target = crate::spatial_lens::canvas_uv_to_world_pos(&hdr, u, v, 0.0);
        crate::world_hit::Ray {
            origin: target + glam::Vec3::Z,
            dir: glam::Vec3::NEG_Z,
        }
    };

    let idx_11 = match ctrl
        .state
        .ensure_hierarchy_cache(&frame)
        .iter()
        .position(|r| r.entity_id == 11)
    {
        Some(i) => i as u32,
        None => panic!("entity 11 missing"),
    };
    let idx_20 = match ctrl
        .state
        .ensure_hierarchy_cache(&frame)
        .iter()
        .position(|r| r.entity_id == 20)
    {
        Some(i) => i as u32,
        None => panic!("entity 20 missing"),
    };

    // RMB press on Entity 11 row -> starts Entity ref grab.
    let ray_11 = ray_to_binding(&ctrl, encode_hierarchy_binding(idx_11));
    let grabbed = ctrl.try_begin_ref_grab_for_ray(ray_11, &frame);
    assert_eq!(
        grabbed.map(|h| h.payload),
        Some(GrabbedRefPayload::Entity { entity_id: 11 })
    );

    // RMB release over Entity 20 row -> emits SpatialLensCommand::Action(ReparentNode(11 -> 20)).
    let ray_20 = ray_to_binding(&ctrl, encode_hierarchy_binding(idx_20));
    let cmd = ctrl.release_held_ref_for_ray(Some(ray_20), &frame);
    assert!(
        matches!(
            cmd,
            Some(SpatialLensCommand::Action(InspectorAction::ReparentNode {
                child_entity_id: 11,
                new_parent_entity_id: 20,
            }))
        ),
        "expected Desktop RMB drop ReparentNode(11 -> 20), got {cmd:?}"
    );
    assert!(!ctrl.is_holding_ref());

    // RMB press on Entity 11 again, tick to pack `* Root` drop rect, release over `* Root` -> ReparentNode(11 -> 0).
    assert!(ctrl.try_begin_ref_grab_for_ray(ray_11, &frame).is_some());
    let _ = ctrl.tick_without_slot_sync(
        crate::spatial_lens::SpatialLensPointerInput {
            eye_pos: glam::Vec3::new(0.0, 1.4, 0.0),
            ray: None,
            ray_already_smoothed: true,
            primary_down: false,
            trigger_analog: 0.0,
            active_grab_entity: None,
        },
        &shared,
        &frame,
        &crate::spatial_lens::InteractionLaserConfig::default(),
    );
    let ray_root = ray_to_binding(&ctrl, INSPECT_ACTION_REPARENT_ROOT);
    let cmd_root = ctrl.release_held_ref_for_ray(Some(ray_root), &frame);
    assert!(
        matches!(
            cmd_root,
            Some(SpatialLensCommand::Action(InspectorAction::ReparentNode {
                child_entity_id: 11,
                new_parent_entity_id: 0,
            }))
        ),
        "expected Desktop RMB drop ReparentNode(11 -> 0), got {cmd_root:?}"
    );
}
