use super::*;
use crate::ids::LocalSlotId;
use crate::scene_store::{ApplyOutcome, CrdtOp, OpTimestamp, SceneStore};
use crate::sim_arena::SimArena;

fn ts(lamport: u64) -> OpTimestamp {
    OpTimestamp::new(lamport, 1)
}

fn spawn_anchor(store: &mut SceneStore, lamport: u64, node: u32) {
    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: ts(lamport),
            node,
            parent: None,
        }),
        ApplyOutcome::Applied
    );
}

#[test]
fn secondary_bones_do_not_allocate_scene_slots() -> Result<(), &'static str> {
    // §4.3: grow 128 sway bones while only anchor Spawns touch Scene Store.
    let mut store = SceneStore::new();
    spawn_anchor(&mut store, 1, 1); // Root
    spawn_anchor(&mut store, 2, 2); // Head
    spawn_anchor(&mut store, 3, 3); // LeftHand
    spawn_anchor(&mut store, 4, 4); // RightHand
    let mut arena = SimArena::with_slots(16);
    // Drain only the anchor Allocate patches — baseline after anchors exist.
    let patches: Vec<_> = store.drain_patches();
    assert_eq!(patches.len(), 4, "only four anchor Allocates expected");
    arena.step0_carry_and_apply_patches(&patches);
    let store_len = store.len();
    let arena_slots = arena.slot_count();
    assert!(store.pending_patches().is_empty());

    let mut anchors = AvatarSpatialAnchors::default();
    assert!(anchors.set_primary(AvatarAnchorKind::Root, Some(1 as LocalSlotId)));
    assert!(anchors.set_primary(AvatarAnchorKind::Head, Some(2)));
    assert!(anchors.set_primary(AvatarAnchorKind::LeftHand, Some(3)));
    assert!(anchors.set_primary(AvatarAnchorKind::RightHand, Some(4)));
    assert_eq!(anchors.spatial_slot_count(), 4);

    let mut rig = AvatarRigBuffer::with_capacity(128);
    let pinned = rig
        .push_pinned(AvatarAnchorKind::Head, [0.0, 1.6, 0.0])
        .ok_or("pinned bone push failed")?;
    assert_eq!(pinned, 0);
    for i in 1..128u32 {
        let y = 1.6 - 0.05 * i as f32;
        rig.push_secondary(i - 1, 0.05, 1e-4, [0.0, y, 0.0])
            .ok_or("secondary bone push failed")?;
    }
    assert_eq!(rig.bone_count(), 128);
    assert_eq!(
        anchors.spatial_slot_count(),
        4,
        "spatial refs stay at anchors only"
    );

    // Exercise snap_to_anchors and step — neither may enqueue Scene Store patches or grow Arena.
    let mut world = AvatarAnchorWorld::default();
    assert!(world.set(AvatarAnchorKind::Head, [5.0, 2.0, -3.0]));
    snap_to_anchors(&mut rig, &world);
    for _ in 0..8 {
        step(&mut rig, &world, 1.0 / 60.0, 4, [0.0, -9.81, 0.0]);
    }

    assert!(
        store.pending_patches().is_empty(),
        "AvatarRigBuffer must not enqueue SimPatch"
    );
    assert_eq!(store.len(), store_len);
    assert_eq!(arena.slot_count(), arena_slots);
    assert!(store.drain_patches().is_empty());
    Ok(())
}

#[test]
fn soft_chain_xpbd_moves_under_gravity() -> Result<(), &'static str> {
    let mut rig = AvatarRigBuffer::with_capacity(3);
    rig.push_pinned(AvatarAnchorKind::Root, [0.0, 0.0, 0.0])
        .ok_or("pinned")?;
    rig.push_secondary(0, 1.0, 0.0, [0.0, -1.0, 0.0])
        .ok_or("mid")?;
    rig.push_secondary(1, 1.0, 1e-3, [0.0, -1.0, 0.0])
        .ok_or("tip")?;

    let mut world = AvatarAnchorWorld::default();
    assert!(world.set(AvatarAnchorKind::Root, [0.0, 0.0, 0.0]));

    let tip_y0 = rig.pos_y(2);
    let dt = 1.0 / 60.0;
    for _ in 0..90 {
        step(&mut rig, &world, dt, 4, [0.0, -9.81, 0.0]);
    }
    let mid = [rig.pos_x(1), rig.pos_y(1), rig.pos_z(1)];
    let tip = [rig.pos_x(2), rig.pos_y(2), rig.pos_z(2)];
    assert!(mid.iter().all(|v| v.is_finite()), "mid finite: {mid:?}");
    assert!(tip.iter().all(|v| v.is_finite()), "tip finite: {tip:?}");
    assert!(
        tip[1] < tip_y0 - 0.5,
        "soft tip should drop under gravity (y0={tip_y0}, y={})",
        tip[1]
    );
    let dist_mid_pin = (mid[0].powi(2) + mid[1].powi(2) + mid[2].powi(2)).sqrt();
    assert!(
        (dist_mid_pin - 1.0).abs() < 0.1,
        "hard mid near rest=1 (dist={dist_mid_pin})"
    );
    let dist_tip_mid =
        ((tip[0] - mid[0]).powi(2) + (tip[1] - mid[1]).powi(2) + (tip[2] - mid[2]).powi(2)).sqrt();
    assert!(
        (dist_tip_mid - 1.0).abs() < 0.2,
        "soft tip near rest=1 (dist={dist_tip_mid})"
    );
    Ok(())
}

#[test]
fn pin_bone_snaps_to_anchor_each_step() -> Result<(), &'static str> {
    let mut rig = AvatarRigBuffer::with_capacity(1);
    rig.push_pinned(AvatarAnchorKind::Head, [0.0, 0.0, 0.0])
        .ok_or("pinned")?;
    let mut world = AvatarAnchorWorld::default();
    assert!(world.set(AvatarAnchorKind::Head, [1.0, 2.0, 3.0]));
    step(&mut rig, &world, 1.0 / 60.0, 2, [0.0, -9.81, 0.0]);
    assert_eq!([rig.pos_x(0), rig.pos_y(0), rig.pos_z(0)], [1.0, 2.0, 3.0]);
    Ok(())
}

#[test]
fn extra_discriminant_round_trips_in_range() -> Result<(), &'static str> {
    for i in 0..MAX_EXTRA_FULLBODY_ANCHORS as u8 {
        let kind = AvatarAnchorKind::Extra(i);
        let d = kind.try_discriminant().ok_or("in-range Extra")?;
        assert_eq!(AvatarAnchorKind::from_discriminant(d), Some(kind));
    }
    assert_eq!(AvatarAnchorKind::Root.try_discriminant(), Some(0));
    assert_eq!(
        AvatarAnchorKind::from_discriminant(0),
        Some(AvatarAnchorKind::Root)
    );
    Ok(())
}

#[test]
fn out_of_range_extra_rejected() {
    assert!(AvatarAnchorKind::Extra(8).try_discriminant().is_none());
    assert!(AvatarAnchorKind::Extra(255).try_discriminant().is_none());
    // Old bug: `4u8 + 252` wrapped to Root (0). Encoding must refuse Extra(252).
    assert_eq!(4u8.wrapping_add(252), 0);
    assert!(AvatarAnchorKind::Extra(252).try_discriminant().is_none());

    let mut rig = AvatarRigBuffer::with_capacity(1);
    assert!(rig
        .push_pinned(AvatarAnchorKind::Extra(8), [0.0, 0.0, 0.0])
        .is_none());
    assert!(rig
        .push_pinned(AvatarAnchorKind::Extra(255), [1.0, 0.0, 0.0])
        .is_none());
    assert_eq!(rig.bone_count(), 0);

    let mut anchors = AvatarSpatialAnchors::default();
    assert!(!anchors.set_primary(AvatarAnchorKind::Extra(0), Some(9)));
    for _ in 0..MAX_EXTRA_FULLBODY_ANCHORS {
        assert!(anchors.push_extra(10));
    }
    assert!(!anchors.push_extra(11));
    assert_eq!(anchors.spatial_slot_count(), MAX_EXTRA_FULLBODY_ANCHORS);
}

#[test]
fn push_secondary_rejects_bad_parent_and_non_finite() -> Result<(), &'static str> {
    let mut rig = AvatarRigBuffer::with_capacity(2);
    rig.push_pinned(AvatarAnchorKind::Root, [0.0, 0.0, 0.0])
        .ok_or("pinned")?;
    assert!(rig
        .push_secondary(BONE_PINNED, 1.0, 0.0, [0.0, -1.0, 0.0])
        .is_none());
    assert!(rig.push_secondary(99, 1.0, 0.0, [0.0, -1.0, 0.0]).is_none());
    assert!(rig
        .push_secondary(0, f32::NAN, 0.0, [0.0, -1.0, 0.0])
        .is_none());
    assert!(rig.push_secondary(0, 1.0, -0.1, [0.0, -1.0, 0.0]).is_none());
    assert!(rig
        .push_secondary(0, 1.0, 0.0, [f32::INFINITY, 0.0, 0.0])
        .is_none());
    assert!(rig
        .push_pinned(AvatarAnchorKind::Head, [f32::NAN, 0.0, 0.0])
        .is_none());
    assert_eq!(rig.bone_count(), 1);
    Ok(())
}

#[test]
fn non_finite_anchor_keeps_last_pin_pose() -> Result<(), &'static str> {
    let mut rig = AvatarRigBuffer::with_capacity(1);
    rig.push_pinned(AvatarAnchorKind::Head, [0.0, 0.0, 0.0])
        .ok_or("pinned")?;
    let mut world = AvatarAnchorWorld::default();
    assert!(world.set(AvatarAnchorKind::Head, [1.0, 2.0, 3.0]));
    step(&mut rig, &world, 1.0 / 60.0, 1, [0.0, 0.0, 0.0]);
    assert_eq!([rig.pos_x(0), rig.pos_y(0), rig.pos_z(0)], [1.0, 2.0, 3.0]);

    assert!(
        !world.set(AvatarAnchorKind::Head, [f32::NAN, 2.0, 3.0]),
        "set rejects non-finite (symmetric with push_pinned)"
    );
    assert_eq!(world.get(AvatarAnchorKind::Head), Some([1.0, 2.0, 3.0]));
    step(&mut rig, &world, 1.0 / 60.0, 1, [0.0, 0.0, 0.0]);
    assert_eq!(
        [rig.pos_x(0), rig.pos_y(0), rig.pos_z(0)],
        [1.0, 2.0, 3.0],
        "rejected non-finite set must leave pin at last good pose"
    );
    Ok(())
}

#[test]
fn pinned_extra_snaps_via_world() -> Result<(), &'static str> {
    let mut rig = AvatarRigBuffer::with_capacity(1);
    let idx = rig
        .push_pinned(AvatarAnchorKind::Extra(0), [0.0, 0.0, 0.0])
        .ok_or("pinned extra")?;
    assert_eq!(idx, 0);
    assert_eq!(
        AvatarAnchorKind::from_discriminant(rig.pin_discriminant(0)),
        Some(AvatarAnchorKind::Extra(0))
    );
    let mut world = AvatarAnchorWorld::default();
    assert!(world.set(AvatarAnchorKind::Extra(0), [4.0, 5.0, 6.0]));
    step(&mut rig, &world, 1.0 / 60.0, 1, [0.0, 0.0, 0.0]);
    assert_eq!([rig.pos_x(0), rig.pos_y(0), rig.pos_z(0)], [4.0, 5.0, 6.0]);
    Ok(())
}

#[test]
fn snap_to_anchors_places_chain_at_rest_length_and_zeroes_velocity() -> Result<(), &'static str> {
    let mut rig = AvatarRigBuffer::with_capacity(4);
    let pin = rig
        .push_pinned(AvatarAnchorKind::Head, [0.0, 1.6, 0.0])
        .ok_or("pin")?;
    let b1 = rig
        .push_secondary(pin, 0.15, 1e-3, [0.0, 1.45, 0.0])
        .ok_or("b1")?;
    let b2 = rig
        .push_secondary(b1, 0.20, 1e-3, [0.0, 1.25, 0.0])
        .ok_or("b2")?;
    // Second strand with lateral offset (+X) must stay distinct after snap.
    let side = rig
        .push_secondary(pin, 0.25, 1e-3, [0.25, 1.6, 0.0])
        .ok_or("side")?;

    // Build up velocity before teleporting.
    let mut world = AvatarAnchorWorld::default();
    assert!(world.set(AvatarAnchorKind::Head, [0.0, 1.6, 0.0]));
    for _ in 0..10 {
        step(&mut rig, &world, 1.0 / 60.0, 4, [0.0, -9.81, 0.0]);
    }

    // Teleport anchor 100 meters away and snap.
    assert!(world.set(AvatarAnchorKind::Head, [100.0, 5.0, -40.0]));
    snap_to_anchors(&mut rig, &world);

    assert_eq!(rig.pos(pin as usize), Some([100.0, 5.0, -40.0]));
    assert_eq!(rig.prev_pos(pin as usize), Some([100.0, 5.0, -40.0]));

    let p1 = rig.pos(b1 as usize).ok_or("p1")?;
    let p2 = rig.pos(b2 as usize).ok_or("p2")?;
    let ps = rig.pos(side as usize).ok_or("ps")?;
    assert!((p1[0] - 100.0).abs() < 1e-5);
    assert!((p1[1] - (5.0 - 0.15)).abs() < 1e-5);
    assert!((p1[2] - (-40.0)).abs() < 1e-5);
    assert_eq!(rig.prev_pos(b1 as usize), Some(p1));

    assert!((p2[0] - 100.0).abs() < 1e-5);
    assert!((p2[1] - (5.0 - 0.35)).abs() < 1e-5);
    assert!((p2[2] - (-40.0)).abs() < 1e-5);
    assert_eq!(rig.prev_pos(b2 as usize), Some(p2));

    assert!((ps[0] - 100.25).abs() < 1e-5);
    assert!((ps[1] - 5.0).abs() < 1e-5);
    assert!((ps[2] - (-40.0)).abs() < 1e-5);
    assert_ne!(p1, ps, "distinct strands must not collapse onto one line");

    // A zero-gravity step immediately after snap must produce zero displacement (velocity == 0).
    step(&mut rig, &world, 1.0 / 60.0, 4, [0.0, 0.0, 0.0]);
    assert_eq!(rig.pos(b2 as usize), Some(p2));
    assert_eq!(rig.pos(side as usize), Some(ps));
    Ok(())
}

#[test]
fn step_clamps_huge_dt_and_substeps_without_explosion() -> Result<(), &'static str> {
    let mut rig_clamped = AvatarRigBuffer::with_capacity(3);
    let p0 = rig_clamped
        .push_pinned(AvatarAnchorKind::Head, [0.0, 2.0, 0.0])
        .ok_or("p0")?;
    let p1 = rig_clamped
        .push_secondary(p0, 0.2, 1e-3, [0.2, 2.0, 0.0])
        .ok_or("p1")?;
    let _p2 = rig_clamped
        .push_secondary(p1, 0.2, 1e-3, [0.4, 2.0, 0.0])
        .ok_or("p2")?;
    let mut rig_huge = rig_clamped.clone();

    let mut world = AvatarAnchorWorld::default();
    assert!(world.set(AvatarAnchorKind::Head, [0.0, 2.0, 0.0]));

    step(
        &mut rig_clamped,
        &world,
        MAX_STEP_DT,
        MAX_STEP_SUBSTEPS,
        [0.0, -9.81, 0.0],
    );
    // Huge dt (10s hitch) and huge substeps (1000) must clamp identically to MAX_STEP_DT / MAX_STEP_SUBSTEPS.
    step(&mut rig_huge, &world, 10.0, 1000, [0.0, -9.81, 0.0]);

    for i in 0..rig_clamped.bone_count() {
        let a = rig_clamped.pos(i).ok_or("a")?;
        let b = rig_huge.pos(i).ok_or("b")?;
        assert!(b.iter().all(|v| v.is_finite()), "bone {i} finite: {b:?}");
        assert_eq!(a, b, "huge dt/substeps must clamp to safe upper bounds");
    }
    Ok(())
}

#[test]
fn step_ignores_non_finite_negative_dt_and_non_finite_gravity() -> Result<(), &'static str> {
    let mut rig = AvatarRigBuffer::with_capacity(2);
    let pin = rig
        .push_pinned(AvatarAnchorKind::Root, [0.0, 1.0, 0.0])
        .ok_or("pin")?;
    let tip = rig
        .push_secondary(pin, 0.5, 1e-3, [0.5, 1.0, 0.0])
        .ok_or("tip")?;
    let mut world = AvatarAnchorWorld::default();
    assert!(world.set(AvatarAnchorKind::Root, [0.0, 1.0, 0.0]));

    let before = rig.pos(tip as usize).ok_or("before")?;
    for bad_dt in [0.0, -0.016, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        step(&mut rig, &world, bad_dt, 4, [0.0, -9.81, 0.0]);
        assert_eq!(
            rig.pos(tip as usize),
            Some(before),
            "bad dt {bad_dt} must be no-op"
        );
    }
    for bad_g in [
        [f32::NAN, -9.81, 0.0],
        [0.0, f32::INFINITY, 0.0],
        [0.0, 0.0, f32::NEG_INFINITY],
    ] {
        step(&mut rig, &world, 1.0 / 60.0, 4, bad_g);
        assert_eq!(
            rig.pos(tip as usize),
            Some(before),
            "non-finite gravity {bad_g:?} must be no-op"
        );
    }
    Ok(())
}

#[test]
fn bone_segment_accessor_returns_parent_to_child_only_for_secondary() -> Result<(), &'static str> {
    let mut rig = AvatarRigBuffer::with_capacity(2);
    let pin = rig
        .push_pinned(AvatarAnchorKind::Head, [1.0, 2.0, 3.0])
        .ok_or("pin")?;
    let child = rig
        .push_secondary(pin, 0.25, 0.0, [1.0, 1.75, 3.0])
        .ok_or("child")?;

    assert!(rig.is_pinned(pin as usize));
    assert!(!rig.is_pinned(child as usize));
    assert_eq!(rig.bone_segment(pin as usize), None);
    assert_eq!(
        rig.bone_segment(child as usize),
        Some(([1.0, 2.0, 3.0], [1.0, 1.75, 3.0]))
    );
    assert_eq!(rig.bone_segment(99), None);
    Ok(())
}
