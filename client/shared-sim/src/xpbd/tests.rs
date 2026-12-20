use super::*;
use crate::spatial::{FlatLbvh, SceneBounds};
use crate::tape::{
    ColliderShape, EpochHotGrowCounter, EpochSheet, ReadinessMask, WorldTransformf64,
    XpbdConstraintRow,
};
use crate::topology::{validate_color_batches, FlatTopology};

fn dynamic_at(sheet: &mut EpochSheet, pos: [f64; 3]) -> u32 {
    let h = sheet.alloc_row();
    let mut xf = WorldTransformf64::identity_at(pos);
    xf.inv_mass = 1.0;
    sheet.set_transform(h.row_id, xf).unwrap();
    sheet.readiness[h.row_id as usize] =
        ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::DYNAMIC | ReadinessMask::TRANSFORM);
    h.row_id
}

#[test]
fn free_fall_moves_down_static_stays() {
    let mut world = XpbdWorld::new(2);
    let dyn_row = dynamic_at(&mut world.curr, [0.0, 10.0, 0.0]);
    let static_row = {
        let h = world.curr.alloc_row();
        let mut xf = WorldTransformf64::identity_at([0.0, 0.0, 0.0]);
        xf.inv_mass = 0.0;
        world.curr.set_transform(h.row_id, xf).unwrap();
        world.curr.readiness[h.row_id as usize] =
            ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::DYNAMIC);
        h.row_id
    };
    sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();
    world.sub_prev_scratch = world
        .prev
        .world_transforms
        .iter()
        .map(|t| t.position)
        .collect();
    predict_integrate(&mut world, 1.0 / 60.0);
    assert!(world.curr.world_transforms[dyn_row as usize].position[1] < 10.0);
    assert_eq!(
        world.curr.world_transforms[static_row as usize].position,
        [0.0, 0.0, 0.0]
    );
}

#[test]
fn sync_prev_does_not_loop_when_prev_has_freelist() {
    let mut world = XpbdWorld::new(2);
    let a = world.prev.alloc_row();
    world.prev.tombstone(a).unwrap();
    // Curr longer than Prev occupied slots but Prev free_list non-empty.
    let _ = world.curr.alloc_row();
    let _ = world.curr.alloc_row();
    sync_prev_capacity(&mut world);
    assert_eq!(world.prev.len(), world.curr.len());
}

#[test]
fn sync_prev_resets_aba_generation_mismatch() {
    let mut world = XpbdWorld::new(1);
    let old = world.curr.alloc_row();
    world
        .curr
        .set_transform(old.row_id, WorldTransformf64::identity_at([1.0, 2.0, 3.0]))
        .unwrap();
    sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();
    world.curr.tombstone(old).unwrap();
    let neu = world.curr.alloc_row();
    assert_eq!(neu.row_id, old.row_id);
    world
        .curr
        .set_transform(neu.row_id, WorldTransformf64::identity_at([9.0, 9.0, 9.0]))
        .unwrap();
    // Without sync, prev still has [1,2,3] at same row_id → false velocity.
    sync_prev_capacity(&mut world);
    assert_eq!(
        world.prev.world_transforms[neu.row_id as usize].position,
        [9.0, 9.0, 9.0]
    );
    assert_eq!(
        world.prev.generation(neu.row_id),
        world.curr.generation(neu.row_id)
    );
}

#[test]
fn sync_prev_copies_appended_gen0_live_over_tombstone_pad() {
    let mut world = XpbdWorld::new(0);
    // Curr grows with a live gen=0 row; Prev pad from ensure_len is also gen=0 TOMBSTONE.
    let h = world.curr.alloc_row();
    world
        .curr
        .set_transform(h.row_id, WorldTransformf64::identity_at([3.0, 4.0, 5.0]))
        .unwrap();
    world.curr.readiness[h.row_id as usize] =
        ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::DYNAMIC);
    sync_prev_capacity(&mut world);
    assert_eq!(
        world.prev.world_transforms[h.row_id as usize].position,
        [3.0, 4.0, 5.0]
    );
    assert!(!world.prev.readiness[h.row_id as usize].contains(ReadinessMask::TOMBSTONE));
}

#[test]
fn multi_substep_fall_matches_single_order() {
    let mut one = XpbdWorld::new(1);
    let mut four = XpbdWorld::new(1);
    one.substeps = 1;
    four.substeps = 4;
    for w in [&mut one, &mut four] {
        let _ = dynamic_at(&mut w.curr, [0.0, 10.0, 0.0]);
        sync_prev_capacity(w);
        w.prev = w.curr.clone();
    }
    let mut topo = FlatTopology::default();
    let dt = 1.0 / 60.0;
    step(&mut one, &mut topo, &[], &[], None, dt);
    step(&mut four, &mut topo, &[], &[], None, dt);
    let drop1 = 10.0 - one.curr.world_transforms[0].position[1];
    let drop4 = 10.0 - four.curr.world_transforms[0].position[1];
    assert!(drop1 > 0.0 && drop4 > 0.0);
    // Must not explode (~4×) nor collapse to ~1/n (solve-after sub_prev=curr bug).
    let ratio = drop4 / drop1;
    assert!(
        (0.5..=2.0).contains(&ratio),
        "4-substep/1-substep drop ratio {ratio} (drop1={drop1} drop4={drop4})"
    );
}

#[test]
fn hard_distance_converges() {
    let mut world = XpbdWorld::new(2);
    let a = dynamic_at(&mut world.curr, [0.0, 0.0, 0.0]);
    let b = dynamic_at(&mut world.curr, [2.0, 0.0, 0.0]);
    sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();
    let mut topo = FlatTopology::default();
    let constraints = [XpbdConstraintRow {
        node_a: a,
        node_b: b,
        target_distance: 1.0,
        ..Default::default()
    }];
    color_constraints(&mut world, &constraints, &mut topo);
    assert!(validate_color_batches(&topo));
    for _ in 0..20 {
        solve_distance_batches(&mut world.curr, &topo, &[], 1.0 / 60.0);
    }
    let pa = world.curr.world_transforms[a as usize].position;
    let pb = world.curr.world_transforms[b as usize].position;
    let dist = ((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2) + (pa[2] - pb[2]).powi(2)).sqrt();
    assert!((dist - 1.0).abs() < 1e-3, "dist={dist}");
    assert!(dist.is_finite());
}

#[test]
fn coloring_chain_and_star_disjoint() {
    let mut world = XpbdWorld::new(4);
    let mut topo = FlatTopology::default();
    // chain 0-1, 1-2, 2-3
    let chain = [
        XpbdConstraintRow {
            node_a: 0,
            node_b: 1,
            ..Default::default()
        },
        XpbdConstraintRow {
            node_a: 1,
            node_b: 2,
            ..Default::default()
        },
        XpbdConstraintRow {
            node_a: 2,
            node_b: 3,
            ..Default::default()
        },
    ];
    color_constraints(&mut world, &chain, &mut topo);
    assert!(validate_color_batches(&topo));
    // star: 0-1, 0-2, 0-3 → each own color
    color_constraints(
        &mut world,
        &[
            XpbdConstraintRow {
                node_a: 0,
                node_b: 1,
                ..Default::default()
            },
            XpbdConstraintRow {
                node_a: 0,
                node_b: 2,
                ..Default::default()
            },
            XpbdConstraintRow {
                node_a: 0,
                node_b: 3,
                ..Default::default()
            },
        ],
        &mut topo,
    );
    assert!(validate_color_batches(&topo));
    assert!(topo.color_batch_offsets.len() >= 4); // 3 batches + terminal offset
}

#[test]
fn grab_follows_target_then_releases() {
    let mut world = XpbdWorld::new(1);
    let row = dynamic_at(&mut world.curr, [0.0, 0.0, 0.0]);
    world.curr.readiness[row as usize] =
        world.curr.readiness[row as usize].with_bits(ReadinessMask::GRABBED);
    sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();
    let mut topo = FlatTopology::default();
    let mut grabs = Vec::new();
    grab_constraint_rows_into(&world.curr, &mut grabs, &mut world.hot_grows);
    color_constraints(&mut world, &grabs, &mut topo);
    solve_distance_batches(
        &mut world.curr,
        &topo,
        &[(row, [5.0, 1.0, 2.0])],
        1.0 / 60.0,
    );
    assert_eq!(
        world.curr.world_transforms[row as usize].position,
        [5.0, 1.0, 2.0]
    );
    world.curr.readiness[row as usize] =
        world.curr.readiness[row as usize].without_bits(ReadinessMask::GRABBED);
    assert!(!world.curr.readiness[row as usize].contains(ReadinessMask::GRABBED));
}

#[test]
fn contact_keeps_sphere_above_floor_estimate() {
    let mut world = XpbdWorld::new(2);
    let ball = dynamic_at(&mut world.curr, [0.0, 0.4, 0.0]);
    let floor = {
        let h = world.curr.alloc_row();
        let mut xf = WorldTransformf64::identity_at([0.0, -1.0, 0.0]);
        xf.inv_mass = 0.0;
        world.curr.set_transform(h.row_id, xf).unwrap();
        world.curr.colliders[h.row_id as usize] = ColliderShape {
            shape_type: ColliderShape::BOX,
            extents: [5.0, 1.0, 5.0],
        };
        world.curr.readiness[h.row_id as usize] = ReadinessMask(
            ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER | ReadinessMask::TRANSFORM,
        );
        h.row_id
    };
    world.curr.colliders[ball as usize] = ColliderShape {
        shape_type: ColliderShape::SPHERE,
        extents: [0.5, 0.0, 0.0],
    };
    world.curr.readiness[ball as usize] =
        world.curr.readiness[ball as usize].with_bits(ReadinessMask::COLLIDER);
    sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();
    let mut tree = FlatLbvh::build_from_sheet(&world.curr, SceneBounds::default());
    let mut topo = FlatTopology::default();
    let mut contacts = Vec::new();
    contact_constraints_from_lbvh_into(&world.curr, &mut tree, &mut contacts, &mut world.hot_grows);
    color_constraints(&mut world, &contacts, &mut topo);
    for _ in 0..30 {
        solve_distance_batches(&mut world.curr, &topo, &[], 1.0 / 60.0);
    }
    let y = world.curr.world_transforms[ball as usize].position[1];
    let floor_y = world.curr.world_transforms[floor as usize].position[1];
    // radius estimate separation should push ball up relative to deep overlap
    assert!(y.is_finite());
    assert!(y > floor_y);
}

#[test]
fn contact_never_attracts() {
    // Two spheres far apart with an inequality contact at rest=1 must not pull together.
    let mut world = XpbdWorld::new(2);
    let a = dynamic_at(&mut world.curr, [0.0, 0.0, 0.0]);
    let b = dynamic_at(&mut world.curr, [5.0, 0.0, 0.0]);
    sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();
    let mut topo = FlatTopology::default();
    let constraints = [XpbdConstraintRow {
        node_a: a,
        node_b: b,
        target_distance: 1.0,
        flags: XpbdConstraintRow::FLAG_INEQUALITY,
        ..Default::default()
    }];
    color_constraints(&mut world, &constraints, &mut topo);
    for _ in 0..20 {
        solve_distance_batches(&mut world.curr, &topo, &[], 1.0 / 60.0);
    }
    let pa = world.curr.world_transforms[a as usize].position;
    let pb = world.curr.world_transforms[b as usize].position;
    let dist = ((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2) + (pa[2] - pb[2]).powi(2)).sqrt();
    assert!(
        (dist - 5.0).abs() < 1e-6,
        "inequality must not attract: dist={dist}"
    );
}

#[test]
fn step_rebuilds_once_then_refits_remaining_substeps() {
    // x00d8: default-shaped tick with bounds → 1 rebuild + (substeps−1) successful refits.
    let mut world = XpbdWorld::new(2);
    world.gravity = [0.0, 0.0, 0.0];
    world.substeps = 4;
    let a = dynamic_at(&mut world.curr, [-0.1, 0.0, 0.0]);
    let b = dynamic_at(&mut world.curr, [0.1, 0.0, 0.0]);
    for row in [a, b] {
        world.curr.colliders[row as usize] = ColliderShape {
            shape_type: ColliderShape::SPHERE,
            extents: [0.5, 0.0, 0.0],
        };
        world.curr.readiness[row as usize] =
            world.curr.readiness[row as usize].with_bits(ReadinessMask::COLLIDER);
    }
    sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();
    {
        let lbvh = world.lbvh_scratch_for_test();
        lbvh.test_rebuild_calls = 0;
        lbvh.test_refit_ok_calls = 0;
        lbvh.test_refit_fail_calls = 0;
    }
    let mut topo = FlatTopology::default();
    let bounds = SceneBounds {
        min: [-10.0, -10.0, -10.0],
        max: [10.0, 10.0, 10.0],
    };
    step(&mut world, &mut topo, &[], &[], Some(bounds), 1.0 / 60.0);
    let lbvh = world.lbvh_scratch_for_test();
    assert_eq!(lbvh.test_rebuild_calls, 1, "one rebuild on first substep");
    assert_eq!(lbvh.test_refit_ok_calls, 3, "refit on substeps 1..3");
    assert_eq!(lbvh.test_refit_fail_calls, 0);
}

#[test]
fn contact_never_attracts_via_lbvh_step() {
    // Overlapping spheres: LBVH must emit FLAG_INEQUALITY rows, push apart, then stop
    // (no pull-back once separated).
    let mut world = XpbdWorld::new(2);
    world.gravity = [0.0, 0.0, 0.0];
    world.substeps = 8;
    let a = dynamic_at(&mut world.curr, [-0.1, 0.0, 0.0]);
    let b = dynamic_at(&mut world.curr, [0.1, 0.0, 0.0]);
    let radius = 0.5_f32;
    world.curr.colliders[a as usize] = ColliderShape {
        shape_type: ColliderShape::SPHERE,
        extents: [radius, 0.0, 0.0],
    };
    world.curr.colliders[b as usize] = ColliderShape {
        shape_type: ColliderShape::SPHERE,
        extents: [radius, 0.0, 0.0],
    };
    world.curr.readiness[a as usize] =
        world.curr.readiness[a as usize].with_bits(ReadinessMask::COLLIDER);
    world.curr.readiness[b as usize] =
        world.curr.readiness[b as usize].with_bits(ReadinessMask::COLLIDER);
    sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();

    let bounds = SceneBounds {
        min: [-10.0, -10.0, -10.0],
        max: [10.0, 10.0, 10.0],
    };
    let mut tree = FlatLbvh::build_from_sheet(&world.curr, bounds);
    let mut contacts = Vec::new();
    contact_constraints_from_lbvh_into(&world.curr, &mut tree, &mut contacts, &mut world.hot_grows);
    assert!(
        !contacts.is_empty(),
        "overlapping spheres must produce LBVH contact rows"
    );
    assert!(
        contacts.iter().all(|c| c.is_inequality()),
        "every LBVH contact row must carry FLAG_INEQUALITY"
    );

    let mut topo = FlatTopology::default();
    let dt = 1.0 / 60.0;
    for _ in 0..40 {
        step(&mut world, &mut topo, &[], &[], Some(bounds), dt);
    }
    let pa = world.curr.world_transforms[a as usize].position;
    let pb = world.curr.world_transforms[b as usize].position;
    let dist = ((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2) + (pa[2] - pb[2]).powi(2)).sqrt();
    let min_sep = f64::from(radius) * 2.0;
    assert!(
        dist + 1e-3 >= min_sep,
        "must separate overlapping spheres: dist={dist} min_sep={min_sep}"
    );

    // Place exactly at rest with zero frame_delta; inequality must not pull closer.
    {
        let xa = &mut world.curr.world_transforms[a as usize];
        xa.position = [-f64::from(radius), 0.0, 0.0];
        xa.frame_delta_xyz = [0.0, 0.0, 0.0];
        let xb = &mut world.curr.world_transforms[b as usize];
        xb.position = [f64::from(radius), 0.0, 0.0];
        xb.frame_delta_xyz = [0.0, 0.0, 0.0];
    }
    world.prev = world.curr.clone();
    for _ in 0..20 {
        step(&mut world, &mut topo, &[], &[], Some(bounds), dt);
    }
    let pa2 = world.curr.world_transforms[a as usize].position;
    let pb2 = world.curr.world_transforms[b as usize].position;
    let dist2 =
        ((pa2[0] - pb2[0]).powi(2) + (pa2[1] - pb2[1]).powi(2) + (pa2[2] - pb2[2]).powi(2)).sqrt();
    assert!(
        dist2 + 1e-4 >= min_sep,
        "resting contact must not attract: dist={dist2} min_sep={min_sep}"
    );
    assert!(
        (dist2 - min_sep).abs() < 1e-3,
        "resting spheres should stay near rest distance: dist={dist2}"
    );
}

#[test]
fn sensor_sphere_emits_no_contact_with_dynamic() {
    // Non-DYNAMIC SPHERE (user_root sensor) × DYNAMIC must yield 0 contact rows.
    let mut sheet = EpochSheet::with_capacity(2);
    let sensor = {
        let h = sheet.alloc_row();
        let mut xf = WorldTransformf64::identity_at([0.0, 0.0, 0.0]);
        xf.inv_mass = 0.0;
        sheet.set_transform(h.row_id, xf).unwrap();
        sheet.colliders[h.row_id as usize] = ColliderShape {
            shape_type: ColliderShape::SPHERE,
            extents: [0.5, 0.0, 0.0],
        };
        sheet.readiness[h.row_id as usize] = ReadinessMask(
            ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
        );
        h.row_id
    };
    let dyn_row = {
        let h = sheet.alloc_row();
        let mut xf = WorldTransformf64::identity_at([0.2, 0.0, 0.0]);
        xf.inv_mass = 1.0;
        sheet.set_transform(h.row_id, xf).unwrap();
        sheet.colliders[h.row_id as usize] = ColliderShape {
            shape_type: ColliderShape::SPHERE,
            extents: [0.5, 0.0, 0.0],
        };
        sheet.readiness[h.row_id as usize] = ReadinessMask(
            ReadinessMask::ALLOCATED
                | ReadinessMask::TRANSFORM
                | ReadinessMask::COLLIDER
                | ReadinessMask::DYNAMIC,
        );
        h.row_id
    };
    let _ = (sensor, dyn_row);
    let mut tree = FlatLbvh::build_from_sheet(&sheet, SceneBounds::default());
    let mut contacts = Vec::new();
    let mut grows = EpochHotGrowCounter::default();
    contact_constraints_from_lbvh_into(&sheet, &mut tree, &mut contacts, &mut grows);
    assert!(
        contacts.is_empty(),
        "sensor SPHERE must not emit body contact, got {}",
        contacts.len()
    );
}

#[test]
fn static_box_emits_contact_with_dynamic() {
    // Non-DYNAMIC BOX (wall) × DYNAMIC must yield ≥1 contact when overlapping.
    let mut sheet = EpochSheet::with_capacity(2);
    let wall = {
        let h = sheet.alloc_row();
        let mut xf = WorldTransformf64::identity_at([0.0, 0.0, 0.0]);
        xf.inv_mass = 0.0;
        sheet.set_transform(h.row_id, xf).unwrap();
        sheet.colliders[h.row_id as usize] = ColliderShape {
            shape_type: ColliderShape::BOX,
            extents: [0.5, 0.5, 0.5],
        };
        sheet.readiness[h.row_id as usize] = ReadinessMask(
            ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
        );
        h.row_id
    };
    let dyn_row = {
        let h = sheet.alloc_row();
        let mut xf = WorldTransformf64::identity_at([0.2, 0.0, 0.0]);
        xf.inv_mass = 1.0;
        sheet.set_transform(h.row_id, xf).unwrap();
        sheet.colliders[h.row_id as usize] = ColliderShape {
            shape_type: ColliderShape::SPHERE,
            extents: [0.5, 0.0, 0.0],
        };
        sheet.readiness[h.row_id as usize] = ReadinessMask(
            ReadinessMask::ALLOCATED
                | ReadinessMask::TRANSFORM
                | ReadinessMask::COLLIDER
                | ReadinessMask::DYNAMIC,
        );
        h.row_id
    };
    let _ = (wall, dyn_row);
    let mut tree = FlatLbvh::build_from_sheet(&sheet, SceneBounds::default());
    let mut contacts = Vec::new();
    let mut grows = EpochHotGrowCounter::default();
    contact_constraints_from_lbvh_into(&sheet, &mut tree, &mut contacts, &mut grows);
    assert_eq!(
        contacts.len(),
        1,
        "static BOX × DYNAMIC must emit one contact"
    );
    assert!(contacts[0].is_inequality());
}

#[test]
fn soft_leaves_more_error_than_hard() {
    let mut hard = XpbdWorld::new(2);
    let mut soft = XpbdWorld::new(2);
    for w in [&mut hard, &mut soft] {
        let _a = dynamic_at(&mut w.curr, [0.0, 0.0, 0.0]);
        let _b = dynamic_at(&mut w.curr, [2.0, 0.0, 0.0]);
        sync_prev_capacity(w);
        w.prev = w.curr.clone();
    }
    let mut th = FlatTopology::default();
    let mut ts = FlatTopology::default();
    color_constraints(
        &mut hard,
        &[XpbdConstraintRow {
            node_a: 0,
            node_b: 1,
            target_distance: 1.0,
            compliance: 0.0,
            ..Default::default()
        }],
        &mut th,
    );
    color_constraints(
        &mut soft,
        &[XpbdConstraintRow {
            node_a: 0,
            node_b: 1,
            target_distance: 1.0,
            compliance: 0.5,
            ..Default::default()
        }],
        &mut ts,
    );
    for _ in 0..5 {
        solve_distance_batches(&mut hard.curr, &th, &[], 1.0 / 60.0);
        solve_distance_batches(&mut soft.curr, &ts, &[], 1.0 / 60.0);
    }
    let dist = |s: &EpochSheet| {
        let a = s.world_transforms[0].position;
        let b = s.world_transforms[1].position;
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    };
    let eh = (dist(&hard.curr) - 1.0).abs();
    let es = (dist(&soft.curr) - 1.0).abs();
    assert!(es + 1e-6 >= eh, "soft={es} hard={eh}");
    assert!(dist(&soft.curr).is_finite());
}

#[test]
fn sleeping_and_dirty_extraction() {
    let mut world = XpbdWorld::new(1);
    let row = dynamic_at(&mut world.curr, [0.0, 0.0, 0.0]);
    sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();
    world.curr.clear_dirty();
    update_sleeping(&mut world);
    assert!(world.curr.readiness[row as usize].contains(ReadinessMask::SLEEPING));
    // Grab wakes
    world.curr.readiness[row as usize] =
        world.curr.readiness[row as usize].with_bits(ReadinessMask::GRABBED);
    update_sleeping(&mut world);
    assert!(!world.curr.readiness[row as usize].contains(ReadinessMask::SLEEPING));
    world.curr.mark_dirty(row);
    let deltas = extract_dirty_deltas(&world.curr);
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].row_id, row);
}

#[test]
fn epoch_xpbd_1k_entities_500_ticks_hot_grow_bounded() {
    // x0106: after warmup, capacity-stable Epoch XPBD records 0 counted Vec grows/tick.
    // Spacing 0.15 < 2r=0.3 so neighbors overlap; static floor feeds contacts /
    // color batches / overlap scratch (not sheet-only).
    let mut world = XpbdWorld::new(1100);
    world.gravity = [0.0, -9.81, 0.0];
    world.substeps = 4;
    const RADIUS: f32 = 0.15;
    const SPACING: f64 = 0.15;
    let floor = {
        let h = world.curr.alloc_row();
        let mut xf = WorldTransformf64::identity_at([0.0, -1.0, 0.0]);
        xf.inv_mass = 0.0;
        world.curr.set_transform(h.row_id, xf).unwrap();
        world.curr.colliders[h.row_id as usize] = ColliderShape {
            shape_type: ColliderShape::BOX,
            extents: [20.0, 1.0, 20.0],
        };
        world.curr.readiness[h.row_id as usize] = ReadinessMask(
            ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
        );
        h.row_id
    };
    let _ = floor;
    for i in 0..1000 {
        let x = (i % 32) as f64 * SPACING - 2.4;
        let z = (i / 32) as f64 * SPACING - 2.4;
        let row = dynamic_at(&mut world.curr, [x, 1.5 + (i % 7) as f64 * 0.01, z]);
        world.curr.colliders[row as usize] = ColliderShape {
            shape_type: ColliderShape::SPHERE,
            extents: [RADIUS, 0.0, 0.0],
        };
        world.curr.readiness[row as usize] =
            world.curr.readiness[row as usize].with_bits(ReadinessMask::COLLIDER);
    }
    sync_prev_capacity(&mut world);
    world.commit_prev_from_curr();

    let mut topo = FlatTopology::default();
    let bounds = SceneBounds {
        min: [-20.0, -5.0, -20.0],
        max: [20.0, 20.0, 20.0],
    };
    let dt = 1.0 / 60.0;

    // First tick: dense overlapping spawn must hit contact → color → overlap scratch.
    world.hot_grows.begin_tick();
    step(&mut world, &mut topo, &[], &[], Some(bounds), dt);
    world.commit_prev_from_curr();
    assert!(
        !topo.constraint_color_batches.is_empty(),
        "overlapping spawn + floor must emit colored contacts (got 0 batches)"
    );

    // Warm remaining capacity after contact path is live.
    for _ in 0..31 {
        world.hot_grows.begin_tick();
        step(&mut world, &mut topo, &[], &[], Some(bounds), dt);
        world.commit_prev_from_curr();
    }

    for tick in 1u32..=500 {
        world.hot_grows.begin_tick();
        step(&mut world, &mut topo, &[], &[], Some(bounds), dt);
        world.commit_prev_from_curr();
        assert_eq!(
            world.hot_grows.tick_grows(),
            0,
            "tick {tick} hot grows {}",
            world.hot_grows.tick_grows()
        );
    }
}

/// Wall-clock probe for SceneBudget ceiling (x0106). Not a CI SLA.
///
/// Documented p95 budget is **16.6 ms** (aspirational / architecture). The assert
/// below uses a loose **500 ms** ceiling only to catch pathological O(n²)-class
/// regressions in ignored local runs — it does **not** enforce the p95 budget.
#[test]
#[ignore]
fn epoch_step_timing_1024_4096() {
    for n in [1024usize, 4096usize] {
        let mut world = XpbdWorld::new(n);
        world.gravity = [0.0, -9.81, 0.0];
        world.substeps = 4;
        // Spacing 0.2 < 2r=0.4 so neighbors overlap (contact/color path exercised).
        for i in 0..n {
            let x = (i % 64) as f64 * 0.2 - 6.4;
            let z = (i / 64) as f64 * 0.2 - 6.4;
            let row = dynamic_at(&mut world.curr, [x, 1.0, z]);
            world.curr.colliders[row as usize] = ColliderShape {
                shape_type: ColliderShape::SPHERE,
                extents: [0.2, 0.0, 0.0],
            };
            world.curr.readiness[row as usize] =
                world.curr.readiness[row as usize].with_bits(ReadinessMask::COLLIDER);
        }
        sync_prev_capacity(&mut world);
        world.commit_prev_from_curr();
        let mut topo = FlatTopology::default();
        let bounds = SceneBounds::default();
        let dt = 1.0 / 60.0;
        for _ in 0..4 {
            step(&mut world, &mut topo, &[], &[], Some(bounds), dt);
            world.commit_prev_from_curr();
        }
        let t0 = std::time::Instant::now();
        const ITERS: u32 = 30;
        for _ in 0..ITERS {
            step(&mut world, &mut topo, &[], &[], Some(bounds), dt);
            world.commit_prev_from_curr();
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / f64::from(ITERS);
        eprintln!(
            "epoch_step n={n} mean_ms={ms:.3} (aspirational p95=16.6ms; assert ceiling=500ms)"
        );
        // 500ms ≠ p95 budget: aspirational 16.6ms is documentation-only; this
        // enforce is only a pathological-regression tripwire for ignored runs.
        assert!(
            ms < 500.0,
            "n={n} mean_ms={ms} (pathological ceiling 500ms; aspirational p95 16.6ms)"
        );
    }
}

/// s-788: A static (`!DYNAMIC`, `inv_mass == 0.0`) grabbable body follows an active `GRABBED`
/// target while held and remains suspended in mid-air after release; non-grabbed world pin
/// constraints with `inv_mass == 0.0` stay immovable.
#[test]
fn s788_grabbed_static_body_follows_target_and_stays_in_air_after_release() {
    let mut world = XpbdWorld::new(4);
    world.gravity = [0.0, -9.81, 0.0];
    world.substeps = 4;

    let grabbed_row = world.curr.alloc_row().row_id;
    let mut xf = WorldTransformf64::identity_at([0.0, 2.0, 0.0]);
    xf.inv_mass = 0.0;
    let _ = world.curr.set_transform(grabbed_row, xf);
    world.curr.colliders[grabbed_row as usize] = ColliderShape {
        shape_type: ColliderShape::BOX,
        extents: [0.5, 0.5, 0.5],
    };
    world.curr.readiness[grabbed_row as usize] = ReadinessMask(
        ReadinessMask::ALLOCATED
            | ReadinessMask::TRANSFORM
            | ReadinessMask::COLLIDER
            | ReadinessMask::GRABBED,
    );

    let pinned_row = world.curr.alloc_row().row_id;
    let mut pinned_xf = WorldTransformf64::identity_at([3.0, 2.0, 0.0]);
    pinned_xf.inv_mass = 0.0;
    let _ = world.curr.set_transform(pinned_row, pinned_xf);
    world.curr.readiness[pinned_row as usize] = ReadinessMask(
        ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
    );

    sync_prev_capacity(&mut world);
    world.commit_prev_from_curr();
    let mut topo = FlatTopology::default();
    let dt = 1.0 / 60.0;

    let user_pin = [XpbdConstraintRow {
        node_a: pinned_row,
        node_b: u32::MAX,
        ..Default::default()
    }];
    let targets = [
        (grabbed_row, [1.5, 3.25, -0.75]),
        (pinned_row, [9.0, 9.0, 9.0]),
    ];
    step(&mut world, &mut topo, &user_pin, &targets, None, dt);
    world.commit_prev_from_curr();

    let moved = world.curr.world_transforms[grabbed_row as usize].position;
    assert!((moved[0] - 1.5).abs() < 1e-6);
    assert!((moved[1] - 3.25).abs() < 1e-6);
    assert!((moved[2] - (-0.75)).abs() < 1e-6);

    let stayed = world.curr.world_transforms[pinned_row as usize].position;
    assert!(
        (stayed[0] - 3.0).abs() < 1e-9 && (stayed[1] - 2.0).abs() < 1e-9,
        "non-grabbed inv_mass==0 row must stay immovable under world pin constraint"
    );

    // Release GRABBED and run 60 ticks under gravity: static body remains suspended at y=3.25.
    world.curr.readiness[grabbed_row as usize] =
        world.curr.readiness[grabbed_row as usize].without_bits(ReadinessMask::GRABBED);
    for _ in 0..60 {
        step(&mut world, &mut topo, &[], &[], None, dt);
        world.commit_prev_from_curr();
    }
    let after_release = world.curr.world_transforms[grabbed_row as usize].position;
    assert!((after_release[0] - 1.5).abs() < 1e-9);
    assert!((after_release[1] - 3.25).abs() < 1e-9);
    assert!((after_release[2] - (-0.75)).abs() < 1e-9);
}

#[test]
fn s789_predict_integrate_gravity_scale_and_linear_damping() {
    let mut world = XpbdWorld {
        gravity: [0.0, -9.81, 0.0],
        substeps: 4,
        ..Default::default()
    };

    let spawn_dyn = |w: &mut XpbdWorld, pos: [f64; 3], gs: f32, ld: f32| -> u32 {
        let row = w.curr.alloc_row().row_id;
        let mut xf = WorldTransformf64::identity_at(pos);
        xf.inv_mass = 1.0;
        w.curr.set_transform(row, xf).unwrap();
        w.curr.readiness[row as usize] = ReadinessMask(
            ReadinessMask::ALLOCATED
                | ReadinessMask::TRANSFORM
                | ReadinessMask::COLLIDER
                | ReadinessMask::DYNAMIC,
        );
        w.curr.set_dynamics_params(row, gs, ld).unwrap();
        row
    };

    let r_normal = spawn_dyn(&mut world, [0.0, 10.0, 0.0], 1.0, 0.0);
    let r_zero_g = spawn_dyn(&mut world, [2.0, 10.0, 0.0], 0.0, 0.0);
    let r_upward = spawn_dyn(&mut world, [4.0, 10.0, 0.0], -1.0, 0.0);
    let r_undamped = spawn_dyn(&mut world, [6.0, 10.0, 0.0], 0.0, 0.0);
    let r_damped = spawn_dyn(&mut world, [8.0, 10.0, 0.0], 0.0, 0.9);

    sync_prev_capacity(&mut world);
    world.commit_prev_from_curr();
    // Give r_undamped and r_damped identical initial +X velocity (prev.x = curr.x - 0.1).
    world.prev.world_transforms[r_undamped as usize].position[0] -= 0.1;
    world.prev.world_transforms[r_damped as usize].position[0] -= 0.1;

    let mut topo = FlatTopology::default();
    let dt = 1.0 / 60.0;
    for _ in 0..60 {
        step(&mut world, &mut topo, &[], &[], None, dt);
        // Carry Verlet velocity into next tick via last substep's `sub_prev_scratch`.
        for i in 0..world.curr.len() {
            world.prev.world_transforms[i].position = world.sub_prev_scratch[i];
        }
    }

    let y_norm = world.curr.world_transforms[r_normal as usize].position[1];
    let y_zero = world.curr.world_transforms[r_zero_g as usize].position[1];
    let y_up = world.curr.world_transforms[r_upward as usize].position[1];
    assert!(
        y_norm < 7.0,
        "default gravity_scale=1.0 must fall: {y_norm}"
    );
    assert!(
        (y_zero - 10.0).abs() < 1e-12,
        "gravity_scale=0.0 must stay at y=10.0: {y_zero}"
    );
    assert!(
        y_up > 13.0,
        "gravity_scale=-1.0 must float upward above y=13.0: {y_up}"
    );

    let dx_undamped = world.curr.world_transforms[r_undamped as usize].position[0] - 6.0;
    let dx_damped = world.curr.world_transforms[r_damped as usize].position[0] - 8.0;
    assert!(dx_undamped.is_finite() && dx_damped.is_finite());
    assert!(
        dx_damped > 0.0 && dx_damped < dx_undamped * 0.75,
        "linear_damping=0.9 must damp horizontal drift: damped={dx_damped} undamped={dx_undamped}"
    );
}
