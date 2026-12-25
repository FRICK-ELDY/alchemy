//! Regression tests for per-bone dynamics: rest-pose restore, gravity power, drag, stretch cap,
//! fail-closed input.

use super::*;

const DT: f32 = 1.0 / 30.0;
const SUBSTEPS: u32 = 8;
const GRAVITY: [f32; 3] = [0.0, -9.81, 0.0];

fn head_world() -> Result<AvatarAnchorWorld, &'static str> {
    let mut world = AvatarAnchorWorld::default();
    if !world.set(AvatarAnchorKind::Head, [0.0, 1.6, 0.0]) {
        return Err("head anchor");
    }
    Ok(world)
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// One horizontal bone (rest direction +X) hanging from the head pin under full gravity.
fn horizontal_bone_after_10s(stiffness: f32) -> Result<[f32; 3], &'static str> {
    let mut rig = AvatarRigBuffer::with_capacity(2);
    let pin = rig
        .push_pinned(AvatarAnchorKind::Head, [0.0, 1.6, 0.0])
        .ok_or("pin")?;
    let dynamics = SecondaryBoneDynamics {
        stiffness,
        damping: 0.4,
        gravity_power: 1.0,
        gravity_dir: [0.0, -1.0, 0.0],
    };
    rig.push_secondary_with_dynamics(pin, 0.07, 0.0, [0.07, 1.6, 0.0], dynamics)
        .ok_or("secondary")?;
    let world = head_world()?;
    for _ in 0..600 {
        step(&mut rig, &world, 1.0 / 60.0, SUBSTEPS, GRAVITY);
    }
    rig.pos(1).ok_or("pos")
}

#[test]
fn rest_pose_pull_holds_horizontal_bone_against_gravity() -> Result<(), &'static str> {
    let p_stiff = horizontal_bone_after_10s(1.0)?;
    let p_free = horizontal_bone_after_10s(0.0)?;
    // With k = 250 N/m and g = 9.81 m/s², steady sag is ~3.9 cm (well above free-hanging 7 cm).
    assert!(
        p_stiff[1] > p_free[1] + 0.02,
        "stiff bone should stay well above free hang: stiff={p_stiff:?} free={p_free:?}"
    );
    assert!(
        p_stiff[0] > 0.04,
        "stiff bone should keep horizontal rest bias: {p_stiff:?}"
    );
    Ok(())
}

#[test]
fn default_stiffness_and_damping_do_not_bounce_wildly() -> Result<(), &'static str> {
    let mut rig = AvatarRigBuffer::with_capacity(2);
    let pin = rig
        .push_pinned(AvatarAnchorKind::Head, [0.0, 1.6, 0.0])
        .ok_or("pin")?;
    let dynamics = SecondaryBoneDynamics {
        stiffness: 1.0,
        damping: 0.4,
        gravity_power: 0.0,
        gravity_dir: [0.0, -1.0, 0.0],
    };
    rig.push_secondary_with_dynamics(pin, 0.07, 0.0, [0.07, 1.6, 0.0], dynamics)
        .ok_or("secondary")?;
    // Move head abruptly by 10 cm in +Z, then hold still; tip should settle without big overshoot.
    let mut world = head_world()?;
    assert!(world.set(AvatarAnchorKind::Head, [0.0, 1.6, 0.10]));
    let mut max_z_overshoot = 0.0_f32;
    for _ in 0..120 {
        step(&mut rig, &world, 1.0 / 60.0, SUBSTEPS, GRAVITY);
        let p = rig.pos(1).ok_or("pos")?;
        max_z_overshoot = max_z_overshoot.max(p[2] - 0.10);
    }
    // Tight bound: with `PIN_MOTION_COMPENSATION` only ~1 cm of the 10 cm jump is left to the
    // restore spring, so an undamped spring would overshoot by roughly that amount.
    assert!(
        max_z_overshoot < 0.002,
        "default stiffness/damping overshot too much: {max_z_overshoot}"
    );
    Ok(())
}

#[test]
fn zero_stiffness_bone_falls_under_gravity() -> Result<(), &'static str> {
    let p = horizontal_bone_after_10s(0.0)?;
    assert!(
        p[1] < 1.6 - 0.05,
        "unrestored bone should hang down, got {p:?}"
    );
    Ok(())
}

#[test]
fn zero_gravity_power_bone_does_not_sag() -> Result<(), &'static str> {
    let mut rig = AvatarRigBuffer::with_capacity(4);
    let mut parent = rig
        .push_pinned(AvatarAnchorKind::Head, [0.0, 1.6, 0.0])
        .ok_or("pin")?;
    let dynamics = SecondaryBoneDynamics {
        stiffness: 0.0,
        damping: 0.4,
        gravity_power: 0.0,
        gravity_dir: [0.0, -1.0, 0.0],
    };
    for i in 0..3 {
        let y = 1.6 - 0.07 * (i as f32 + 1.0);
        parent = rig
            .push_secondary_with_dynamics(parent, 0.07, 0.0, [0.0, y, 0.0], dynamics)
            .ok_or("secondary")?;
    }
    let before: Vec<[f32; 3]> = (0..rig.bone_count()).filter_map(|i| rig.pos(i)).collect();
    let world = head_world()?;
    for _ in 0..120 {
        step(&mut rig, &world, DT, SUBSTEPS, GRAVITY);
    }
    for (i, b) in before.iter().enumerate() {
        let p = rig.pos(i).ok_or("pos")?;
        assert!(
            dist(*b, p) < 1e-4,
            "bone {i} sagged with gravity_power 0: {b:?} -> {p:?}"
        );
    }
    Ok(())
}

#[test]
fn soft_gravity_chain_respects_stretch_cap() -> Result<(), &'static str> {
    let rest = 0.07_f32;
    let mut rig = AvatarRigBuffer::with_capacity(7);
    let mut parent = rig
        .push_pinned(AvatarAnchorKind::Head, [0.0, 1.6, 0.0])
        .ok_or("pin")?;
    let dynamics = SecondaryBoneDynamics {
        stiffness: 1.0,
        damping: 0.4,
        gravity_power: 1.0,
        gravity_dir: [0.0, -1.0, 0.0],
    };
    // Length compliance is not used by VRM paths; keep it soft here to exercise the cap.
    for i in 0..6 {
        let y = 1.6 - rest * (i as f32 + 1.0);
        parent = rig
            .push_secondary_with_dynamics(parent, rest, 0.05, [0.0, y, 0.0], dynamics)
            .ok_or("secondary")?;
    }
    let world = head_world()?;
    for _ in 0..300 {
        step(&mut rig, &world, DT, SUBSTEPS, GRAVITY);
    }
    for i in 0..rig.bone_count() {
        let Some(p) = rig.parent(i) else {
            continue;
        };
        if p == BONE_PINNED {
            continue;
        }
        let a = rig.pos(p as usize).ok_or("parent pos")?;
        let b = rig.pos(i).ok_or("child pos")?;
        let r = rig.rest_len(i).ok_or("rest")?;
        let d = dist(a, b);
        assert!(
            d <= r * MAX_SECONDARY_STRETCH_RATIO + 1e-4,
            "bone {i} stretched to {d} (rest {r})"
        );
    }
    Ok(())
}

#[test]
fn heavy_drag_settles_pendulum_to_hang() -> Result<(), &'static str> {
    let mut rig = AvatarRigBuffer::with_capacity(2);
    let pin = rig
        .push_pinned(AvatarAnchorKind::Head, [0.0, 1.6, 0.0])
        .ok_or("pin")?;
    let dynamics = SecondaryBoneDynamics {
        stiffness: 0.0,
        damping: 0.9,
        gravity_power: 1.0,
        gravity_dir: [0.0, -1.0, 0.0],
    };
    rig.push_secondary_with_dynamics(pin, 0.07, 0.0, [0.07, 1.55, 0.0], dynamics)
        .ok_or("secondary")?;
    let world = head_world()?;
    for _ in 0..600 {
        step(&mut rig, &world, 1.0 / 60.0, SUBSTEPS, GRAVITY);
    }
    let p = rig.pos(1).ok_or("pos")?;
    let prev = rig.prev_pos(1).ok_or("prev")?;
    let hang = [0.0, 1.6 - 0.07, 0.0];
    assert!(
        dist(p, hang) < 1e-3,
        "damped pendulum should hang straight down, got {p:?}"
    );
    assert!(
        dist(p, prev) < 1e-4,
        "damped pendulum should be at rest, speed={}",
        dist(p, prev)
    );
    Ok(())
}

#[test]
fn invalid_dynamics_rejected_fail_closed() -> Result<(), &'static str> {
    let mut rig = AvatarRigBuffer::with_capacity(2);
    let pin = rig
        .push_pinned(AvatarAnchorKind::Root, [0.0, 0.0, 0.0])
        .ok_or("pin")?;
    let base = SecondaryBoneDynamics::default();
    let bad = [
        SecondaryBoneDynamics {
            stiffness: -1.0,
            ..base
        },
        SecondaryBoneDynamics {
            stiffness: f32::NAN,
            ..base
        },
        SecondaryBoneDynamics {
            stiffness: 1.0e9,
            ..base
        },
        SecondaryBoneDynamics {
            damping: 2.0,
            ..base
        },
        SecondaryBoneDynamics {
            damping: f32::NAN,
            ..base
        },
        SecondaryBoneDynamics {
            gravity_power: -1.0,
            ..base
        },
        SecondaryBoneDynamics {
            gravity_dir: [0.0; 3],
            ..base
        },
    ];
    for dynamics in bad {
        assert!(rig
            .push_secondary_with_dynamics(pin, 1.0, 0.0, [0.0, -1.0, 0.0], dynamics)
            .is_none());
    }
    assert_eq!(rig.bone_count(), 1, "rejected bones must not be pushed");
    Ok(())
}

/// Max angle (rad) between the bone's offset from the pin and its rest direction while the pin
/// translates at a constant speed and then stops.
fn max_whip_angle_rad() -> Result<f32, &'static str> {
    let mut rig = AvatarRigBuffer::with_capacity(2);
    let pin = rig
        .push_pinned(AvatarAnchorKind::Head, [0.0, 1.6, 0.0])
        .ok_or("pin")?;
    let dynamics = SecondaryBoneDynamics {
        stiffness: 1.0,
        damping: 0.4,
        gravity_power: 0.0,
        gravity_dir: [0.0, -1.0, 0.0],
    };
    rig.push_secondary_with_dynamics(pin, 0.07, 0.0, [0.0, 1.53, 0.0], dynamics)
        .ok_or("secondary")?;
    let mut max_angle = 0.0_f32;
    for frame in 0..160 {
        let x = if frame < 40 {
            0.03 * (frame as f32 + 1.0)
        } else {
            1.2
        };
        let mut world = AvatarAnchorWorld::default();
        if !world.set(AvatarAnchorKind::Head, [x, 1.6, 0.0]) {
            return Err("head anchor");
        }
        step(&mut rig, &world, 1.0 / 60.0, SUBSTEPS, GRAVITY);
        let p = rig.pos(1).ok_or("pos")?;
        let offset = [p[0] - x, p[1] - 1.6, p[2]];
        let len = (offset[0] * offset[0] + offset[1] * offset[1] + offset[2] * offset[2]).sqrt();
        let cos = (-offset[1] / len).clamp(-1.0, 1.0);
        max_angle = max_angle.max(cos.acos());
    }
    Ok(max_angle)
}

#[test]
fn moving_pin_does_not_whip_secondary_bone() -> Result<(), &'static str> {
    let angle = max_whip_angle_rad()?;
    assert!(
        angle < 0.35,
        "bone whipped {:.1} deg while the pin translated",
        angle.to_degrees()
    );
    Ok(())
}
