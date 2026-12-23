//! Unit tests for client-local Desktop first-person 3D laser grab in `gateway_scene` (s-1034).

use std::time::{Duration, Instant};

use glam::Vec3;

use super::interaction::{GardenInteractionState, BRIDGE_STEP_INTERVAL};
use super::laser_grab::{
    GardenLaserFeedback, GardenLaserGrabController, GARDEN_LASER_MAX_GRAB_DISTANCE,
    GARDEN_LASER_MIN_GRAB_DISTANCE,
};
use super::locomotion::{GardenLocomotionState, GardenMoveKeys};
use super::scene::{CRYSTAL_IDLE_POS, PEDESTAL_POS};
use super::state::{GardenInputGate, GardenTouchPhase, BRIDGE_SCAFFOLD_COUNT};

fn exploration_gate() -> GardenInputGate {
    GardenInputGate {
        garden_visible: true,
        renderer_ready: true,
        owns_input: true,
        dash_open: false,
        welcome_active: false,
        modal_active: false,
        text_input_active: false,
        warning_active: false,
        context_radial_open: false,
        look_captured: true,
    }
}

fn ray_aiming_at(origin: Vec3, target: [f32; 3]) -> (Vec3, Vec3) {
    let dir = (Vec3::from_array(target) - origin).normalize();
    (origin, dir)
}

fn at(base: Instant, ms: u64) -> Instant {
    base + Duration::from_millis(ms)
}

#[test]
fn gate_enables_laser_grab_only_during_dash_closed_look_captured_exploration() {
    let b = exploration_gate();
    assert!(b.allows_laser_grab() && !b.allows_interaction() && b.allows_any_interaction());

    let blocking = [
        (
            "dash_open",
            GardenInputGate {
                dash_open: true,
                welcome_active: true,
                ..b
            },
        ),
        (
            "not_look_captured",
            GardenInputGate {
                look_captured: false,
                ..b
            },
        ),
        (
            "context_radial_open",
            GardenInputGate {
                context_radial_open: true,
                ..b
            },
        ),
        (
            "modal_active",
            GardenInputGate {
                modal_active: true,
                ..b
            },
        ),
        (
            "text_input_active",
            GardenInputGate {
                text_input_active: true,
                ..b
            },
        ),
        (
            "warning_active",
            GardenInputGate {
                warning_active: true,
                ..b
            },
        ),
        (
            "not_owns_input",
            GardenInputGate {
                owns_input: false,
                ..b
            },
        ),
        (
            "not_renderer_ready",
            GardenInputGate {
                renderer_ready: false,
                ..b
            },
        ),
        (
            "garden_hidden",
            GardenInputGate {
                garden_visible: false,
                ..b
            },
        ),
    ];

    for (label, g) in blocking {
        assert!(
            !g.allows_laser_grab(),
            "gate `{label}` must block laser grab"
        );
    }
}

#[test]
fn aim_hover_carry_to_pedestal_and_release_builds_bridge() {
    let now = Instant::now();
    let mut garden = GardenInteractionState::default();
    let mut grab = GardenLaserGrabController::new();
    let loco = GardenLocomotionState::new();
    let eye = Vec3::from_array(loco.eye_position());

    // 1. Hover crystal with look ray.
    let (origin, dir_crystal) = ray_aiming_at(eye, CRYSTAL_IDLE_POS);
    let fb = grab.update_aim(true, origin, dir_crystal, &mut garden, now);
    assert!(
        matches!(fb, GardenLaserFeedback::HoverCrystal { hit_t } if hit_t > 0.0),
        "expected HoverCrystal, got {fb:?}"
    );
    assert!(garden.is_hovered());

    // 2. RMB press starts laser grab and spawns first scaffold.
    assert!(grab.on_right_button(true, origin, dir_crystal, true, &mut garden, now));
    assert!(grab.is_grabbing());
    assert!(garden.is_dragging());
    assert_eq!(garden.phase(), GardenTouchPhase::FirstScaffoldSpawned);

    // 3. Aim toward pedestal while holding RMB: crystal follows and previews on pedestal.
    let (_, dir_ped) = ray_aiming_at(eye, PEDESTAL_POS);
    let fb_hold = grab.update_aim(true, origin, dir_ped, &mut garden, at(now, 16));
    assert!(
        matches!(fb_hold, GardenLaserFeedback::GrabbingCrystal { .. }),
        "expected GrabbingCrystal, got {fb_hold:?}"
    );
    assert!(garden.is_pedestal_hovered());

    // 4. RMB release over pedestal places crystal and starts sequential bridge build.
    assert!(grab.on_right_button(true, origin, dir_ped, false, &mut garden, at(now, 32)));
    assert!(!grab.is_grabbing());
    assert!(!garden.is_dragging());
    assert_eq!(
        garden.phase(),
        GardenTouchPhase::BridgeBuilding { built_scaffolds: 1 }
    );

    // 5. Bridge completes over time while still in look-captured exploration mode.
    let done_at = at(now, 32) + BRIDGE_STEP_INTERVAL * (u32::from(BRIDGE_SCAFFOLD_COUNT) + 1);
    assert!(garden.tick(done_at));
    assert_eq!(garden.phase(), GardenTouchPhase::BridgeComplete);
}

#[test]
fn walking_while_holding_crystal_carries_it_in_garden_space() {
    let now = Instant::now();
    let mut garden = GardenInteractionState::default();
    let mut grab = GardenLaserGrabController::new();
    let mut loco = GardenLocomotionState::new();

    let eye0 = Vec3::from_array(loco.eye_position());
    let (origin0, dir0) = ray_aiming_at(eye0, CRYSTAL_IDLE_POS);
    assert!(grab.on_right_button(true, origin0, dir0, true, &mut garden, now));

    // Walk sideways while holding RMB.
    let moved = loco.step_dt(
        0.2,
        GardenMoveKeys {
            forward: false,
            back: false,
            left: false,
            right: true,
        },
        false,
        garden.phase().visible_scaffolds(),
    );
    assert!(moved);

    let eye1 = Vec3::from_array(loco.eye_position());
    let fb = grab.update_aim(
        true,
        eye1,
        dir0,
        &mut garden,
        now + Duration::from_millis(200),
    );
    match fb {
        GardenLaserFeedback::GrabbingCrystal { crystal_pos } => {
            assert!(
                crystal_pos[0] > CRYSTAL_IDLE_POS[0] + 0.1,
                "carried crystal should move with walker: {crystal_pos:?}"
            );
        }
        other => panic!("expected GrabbingCrystal while walking, got {other:?}"),
    }
}

#[test]
fn release_away_from_pedestal_restores_origin_phase_without_stuck_grab() {
    let now = Instant::now();
    let mut garden = GardenInteractionState::default();
    let mut grab = GardenLaserGrabController::new();
    let eye = Vec3::from_array(GardenLocomotionState::new().eye_position());

    let (origin, dir_crystal) = ray_aiming_at(eye, CRYSTAL_IDLE_POS);
    assert!(grab.on_right_button(true, origin, dir_crystal, true, &mut garden, now));

    // Move aim far away from pedestal.
    let dir_away = Vec3::new(-0.9, 0.2, 0.35).normalize();
    let _ = grab.update_aim(
        true,
        origin,
        dir_away,
        &mut garden,
        now + Duration::from_millis(16),
    );
    assert!(!garden.is_pedestal_hovered());

    // Release away from pedestal immediately after pedestal snap (without an intervening
    // update_aim) must recompute from the live release ray and NOT accidentally place.
    let (_, dir_ped) = ray_aiming_at(eye, PEDESTAL_POS);
    assert!(grab.on_right_button(true, origin, dir_crystal, true, &mut garden, at(now, 48)));
    let _ = grab.update_aim(true, origin, dir_ped, &mut garden, at(now, 64));
    assert!(garden.is_pedestal_hovered());
    assert!(grab.on_right_button(true, origin, dir_away, false, &mut garden, at(now, 72)));
    assert!(!grab.is_grabbing());
    assert!(!garden.is_dragging());
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);
}

#[test]
fn wheel_adjusts_grab_distance_within_clamped_bounds() {
    let now = Instant::now();
    let mut garden = GardenInteractionState::default();
    let mut grab = GardenLaserGrabController::new();
    let eye = Vec3::from_array(GardenLocomotionState::new().eye_position());

    // Ignored when not grabbing.
    assert!(!grab.adjust_distance(1.0));

    let (origin, dir_crystal) = ray_aiming_at(eye, CRYSTAL_IDLE_POS);
    assert!(grab.on_right_button(true, origin, dir_crystal, true, &mut garden, now));
    let d0 = grab.grab_distance();

    assert!(grab.adjust_distance(2.0));
    assert!(grab.grab_distance() > d0);

    // Extreme scroll clamps safely; non-finite is ignored.
    assert!(grab.adjust_distance(100.0));
    assert!((grab.grab_distance() - GARDEN_LASER_MAX_GRAB_DISTANCE).abs() < 1e-5);
    assert!(!grab.adjust_distance(f32::NAN));
    assert!(grab.adjust_distance(-100.0));
    assert!((grab.grab_distance() - GARDEN_LASER_MIN_GRAB_DISTANCE).abs() < 1e-5);
}

#[test]
fn rmb_on_placed_crystal_resets_to_idle_and_cancel_is_fail_closed() {
    let now = Instant::now();
    let mut garden = GardenInteractionState::default();
    let mut grab = GardenLaserGrabController::new();
    let eye = Vec3::from_array(GardenLocomotionState::new().eye_position());

    // Short RMB click selects crystal -> FirstScaffoldSpawned.
    let (origin, dir_crystal) = ray_aiming_at(eye, CRYSTAL_IDLE_POS);
    assert!(grab.on_right_button(true, origin, dir_crystal, true, &mut garden, now));
    assert!(grab.on_right_button(true, origin, dir_crystal, false, &mut garden, at(now, 16)));
    assert_eq!(garden.phase(), GardenTouchPhase::FirstScaffoldSpawned);

    // Hover & RMB on pedestal places crystal directly.
    let (_, dir_ped) = ray_aiming_at(eye, PEDESTAL_POS);
    let fb_ped = grab.update_aim(true, origin, dir_ped, &mut garden, at(now, 32));
    assert!(
        matches!(fb_ped, GardenLaserFeedback::HoverPedestal { hit_t } if hit_t > 0.0),
        "expected HoverPedestal, got {fb_ped:?}"
    );
    assert!(grab.on_right_button(true, origin, dir_ped, true, &mut garden, at(now, 48)));
    assert!(garden.phase().is_crystal_placed());

    // RMB on placed crystal resets back to Idle.
    let placed_pos = super::scene::CRYSTAL_PLACED_POS;
    let (_, dir_placed) = ray_aiming_at(eye, placed_pos);
    assert!(grab.on_right_button(true, origin, dir_placed, true, &mut garden, at(now, 64)));
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);

    // Start grab again, then gate blocks (e.g. Esc / Dash open / focus loss / handoff): must cancel cleanly.
    assert!(grab.on_right_button(true, origin, dir_crystal, true, &mut garden, at(now, 80)));
    let dir_away = Vec3::new(-0.9, 0.2, 0.35).normalize();
    let _ = grab.update_aim(true, origin, dir_away, &mut garden, at(now, 96));
    let fb_blocked = grab.update_aim(false, origin, dir_crystal, &mut garden, at(now, 112));
    assert_eq!(fb_blocked, GardenLaserFeedback::OpenAir);
    assert!(!grab.is_grabbing());
    assert!(!garden.is_dragging());
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);
}

#[test]
fn cancel_is_noop_when_not_laser_grabbing() {
    let now = Instant::now();
    let mut garden = GardenInteractionState::default();
    let mut grab = GardenLaserGrabController::new();
    // Simulate a non-laser phase/state; idle controller cancel must not touch it.
    let _ = garden.on_keyboard_action(
        GardenInputGate {
            dash_open: true,
            welcome_active: true,
            look_captured: false,
            ..exploration_gate()
        },
        super::state::GardenKey::FocusToggle,
        now,
    );
    assert!(garden.is_keyboard_focused());
    grab.cancel(&mut garden, now + Duration::from_millis(10));
    assert!(garden.is_keyboard_focused());
}

#[test]
fn short_rmb_click_with_pedestal_behind_crystal_does_not_accidental_place() {
    let now = Instant::now();
    let mut garden = GardenInteractionState::default();
    let mut grab = GardenLaserGrabController::new();
    // Stand on the left side of the near island so the ray through the crystal also hits the pedestal behind it.
    let crystal = Vec3::from_array(CRYSTAL_IDLE_POS);
    let pedestal = Vec3::from_array(PEDESTAL_POS);
    let dir = (pedestal - crystal).normalize();
    let eye = crystal - dir * 1.2;

    assert!(grab.on_right_button(true, eye, dir, true, &mut garden, now));
    let _ = grab.update_aim(true, eye, dir, &mut garden, now + Duration::from_millis(16));
    assert!(
        !garden.is_pedestal_hovered(),
        "stationary short click must not immediately snap onto pedestal behind crystal"
    );
    assert!(grab.on_right_button(
        true,
        eye,
        dir,
        false,
        &mut garden,
        now + Duration::from_millis(32),
    ));
    assert_eq!(garden.phase(), GardenTouchPhase::FirstScaffoldSpawned);
}

#[test]
fn keyboard_actions_and_double_rmb_press_never_desync_active_laser_grab() {
    let now = Instant::now();
    let mut garden = GardenInteractionState::default();
    let mut grab = GardenLaserGrabController::new();
    let eye = Vec3::from_array(GardenLocomotionState::new().eye_position());
    let (origin, dir_crystal) = ray_aiming_at(eye, CRYSTAL_IDLE_POS);

    assert!(grab.on_right_button(true, origin, dir_crystal, true, &mut garden, now));
    assert!(grab.is_grabbing());
    assert!(garden.is_dragging());

    // Pressing 2D garden keys (Tab / Enter / Space / R / Backspace) during look-captured
    // exploration must be ignored without clearing active laser-grab state.
    let gate = exploration_gate();
    for key in [
        super::state::GardenKey::FocusToggle,
        super::state::GardenKey::Activate,
        super::state::GardenKey::Reset,
    ] {
        assert_eq!(
            garden.on_keyboard_action(gate, key, now + Duration::from_millis(8)),
            super::state::GardenKeyOutcome::Ignored
        );
    }
    assert!(grab.is_grabbing());
    assert!(garden.is_dragging());

    // Duplicate pressed=true (e.g. missed OS release) over pedestal cancels cleanly before acting.
    let (_, dir_ped) = ray_aiming_at(eye, PEDESTAL_POS);
    let _ = grab.on_right_button(
        true,
        origin,
        dir_ped,
        true,
        &mut garden,
        now + Duration::from_millis(16),
    );
    assert!(!grab.is_grabbing());
    assert!(!garden.is_dragging());
}

#[test]
fn first_scaffold_toggle_back_and_off_pedestal_drop_preserve_origin_phase() {
    let now = Instant::now();
    let mut garden = GardenInteractionState::default();
    let mut grab = GardenLaserGrabController::new();
    let eye = Vec3::from_array(GardenLocomotionState::new().eye_position());
    let (origin, dir_crystal) = ray_aiming_at(eye, CRYSTAL_IDLE_POS);

    // 1. Short click selects Idle -> FirstScaffoldSpawned.
    assert!(grab.on_right_button(true, origin, dir_crystal, true, &mut garden, now));
    assert!(grab.on_right_button(true, origin, dir_crystal, false, &mut garden, at(now, 16)));
    assert_eq!(garden.phase(), GardenTouchPhase::FirstScaffoldSpawned);

    // 2. Drag away from pedestal and release: restores FirstScaffoldSpawned.
    assert!(grab.on_right_button(true, origin, dir_crystal, true, &mut garden, at(now, 32)));
    let dir_away = Vec3::new(-0.9, 0.2, 0.35).normalize();
    let _ = grab.update_aim(true, origin, dir_away, &mut garden, at(now, 48));
    assert!(grab.on_right_button(true, origin, dir_away, false, &mut garden, at(now, 64)));
    assert_eq!(garden.phase(), GardenTouchPhase::FirstScaffoldSpawned);

    // 3. Short click without moving toggles FirstScaffoldSpawned -> Idle.
    assert!(grab.on_right_button(true, origin, dir_crystal, true, &mut garden, at(now, 80)));
    assert!(grab.on_right_button(true, origin, dir_crystal, false, &mut garden, at(now, 96)));
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);
}

#[test]
fn non_finite_rays_are_rejected_fail_closed() {
    let now = Instant::now();
    let mut garden = GardenInteractionState::default();
    let mut grab = GardenLaserGrabController::new();
    assert!(!grab.on_right_button(
        true,
        Vec3::new(f32::NAN, 1.0, 0.0),
        Vec3::NEG_Z,
        true,
        &mut garden,
        now,
    ));
    let fb = grab.update_aim(true, Vec3::ZERO, Vec3::ZERO, &mut garden, now);
    assert_eq!(fb, GardenLaserFeedback::OpenAir);
}
