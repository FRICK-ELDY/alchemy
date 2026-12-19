use super::*;
use crate::sim_pages::arena::MvccPageArena;
use crate::sim_pages::page::HISTORY_TICKS;

fn box_shape(half: f32) -> ColliderShape {
    ColliderShape {
        shape_type: ColliderShape::BOX,
        extents: [half, half, half],
    }
}

fn sphere_shape(r: f32) -> ColliderShape {
    ColliderShape {
        shape_type: ColliderShape::SPHERE,
        extents: [r, 0.0, 0.0],
    }
}

#[test]
fn page_path_body_body_boxes_do_not_remain_overlapping() {
    let bounds = SceneBounds {
        min: [-10.0, -10.0, -10.0],
        max: [10.0, 10.0, 10.0],
    };
    let mut adapter = PageXpbdAdapter::new(bounds);
    adapter.world.gravity = [0.0, 0.0, 0.0];
    adapter.world.substeps = 8;

    let mut page = HotPhysicsPage::zeroed_page();
    let half = 0.25_f32;
    adapter.seed_entity(
        &mut page,
        0,
        [-0.1, 0.0, 0.0],
        1.0,
        box_shape(half),
        [0.0, 0.0, 0.0],
    );
    adapter.seed_entity(
        &mut page,
        1,
        [0.1, 0.0, 0.0],
        1.0,
        box_shape(half),
        [0.0, 0.0, 0.0],
    );

    let dt = 1.0 / 60.0;
    for _ in 0..40 {
        adapter.step_page(&mut page, dt);
    }

    let dx = (page.soa.pos_x[0] - page.soa.pos_x[1]) as f64;
    let dy = (page.soa.pos_y[0] - page.soa.pos_y[1]) as f64;
    let dz = (page.soa.pos_z[0] - page.soa.pos_z[1]) as f64;
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    let radius = (3.0_f64 * (half as f64).powi(2)).sqrt();
    let min_sep = 2.0 * radius;
    assert!(
        dist + 1e-3 >= min_sep,
        "boxes still overlapping: dist={dist} min_sep={min_sep}"
    );
    assert!(page.soa.pos_x[0].is_finite() && page.soa.pos_x[1].is_finite());
}

#[test]
fn pull_page_inv_mass_zero_sphere_is_not_dynamic() {
    // Regression: stamping DYNAMIC on every active row let sensor spheres shove
    // dynamics on the mvcc page path (x00ad review).
    let bounds = SceneBounds {
        min: [-10.0, -10.0, -10.0],
        max: [10.0, 10.0, 10.0],
    };
    let mut adapter = PageXpbdAdapter::new(bounds);
    adapter.world.gravity = [0.0, 0.0, 0.0];
    adapter.world.substeps = 4;
    let mut page = HotPhysicsPage::zeroed_page();
    adapter.seed_entity(
        &mut page,
        0,
        [0.0, 0.0, 0.0],
        0.0,
        sphere_shape(0.5),
        [0.0, 0.0, 0.0],
    );
    adapter.seed_entity(
        &mut page,
        1,
        [0.2, 0.0, 0.0],
        1.0,
        sphere_shape(0.5),
        [0.0, 0.0, 0.0],
    );
    let x1_before = page.soa.pos_x[1];
    for _ in 0..20 {
        adapter.step_page(&mut page, 1.0 / 60.0);
    }
    assert!(
        !adapter.world.curr.readiness[0].is_ready(ReadinessMask::DYNAMIC),
        "inv_mass=0 sphere must stay non-DYNAMIC after pull_page"
    );
    assert!(
        adapter.world.curr.readiness[1].is_ready(ReadinessMask::DYNAMIC),
        "inv_mass>0 must be DYNAMIC"
    );
    assert!(
        (page.soa.pos_x[1] - x1_before).abs() < 1e-5,
        "sensor must not shove dynamic: before={x1_before} after={}",
        page.soa.pos_x[1]
    );
}

#[test]
fn page_path_static_box_still_shoves_dynamic() {
    let bounds = SceneBounds {
        min: [-10.0, -10.0, -10.0],
        max: [10.0, 10.0, 10.0],
    };
    let mut adapter = PageXpbdAdapter::new(bounds);
    adapter.world.gravity = [0.0, 0.0, 0.0];
    adapter.world.substeps = 8;
    let mut page = HotPhysicsPage::zeroed_page();
    let half = 0.5_f32;
    adapter.seed_entity(
        &mut page,
        0,
        [0.0, 0.0, 0.0],
        0.0,
        box_shape(half),
        [0.0, 0.0, 0.0],
    );
    adapter.seed_entity(
        &mut page,
        1,
        [0.2, 0.0, 0.0],
        1.0,
        sphere_shape(0.5),
        [0.0, 0.0, 0.0],
    );
    let x1_before = page.soa.pos_x[1];
    for _ in 0..40 {
        adapter.step_page(&mut page, 1.0 / 60.0);
    }
    assert!(
        page.soa.pos_x[1] > x1_before + 0.05,
        "static BOX must shove dynamic outward: before={x1_before} after={}",
        page.soa.pos_x[1]
    );
}

#[test]
fn arena_cow_1k_entities_500_ticks_page_alloc_bounded() {
    let mut arena = MvccPageArena::new(HISTORY_TICKS + 32);
    let bounds = SceneBounds::default();
    let mut adapter = PageXpbdAdapter::new(bounds);
    adapter.world.gravity = [0.0, -9.81, 0.0];
    adapter.world.substeps = 2;

    let mut page_id = arena.alloc_page().expect("initial page");
    {
        let page = arena.make_mut(&mut page_id).expect("mut");
        for i in 0..1000 {
            let x = (i % 32) as f32 * 0.5 - 8.0;
            let z = (i / 32) as f32 * 0.5 - 8.0;
            adapter.seed_entity(
                page,
                i,
                [x, 2.0 + (i % 7) as f32 * 0.01, z],
                1.0,
                sphere_shape(0.1),
                [0.0, 0.0, 0.0],
            );
        }
    }
    arena.commit_transfer_slice(0, &[page_id]).unwrap();

    const MAX_ALLOCS_PER_TICK: u32 = 2;
    let dt = 1.0 / 60.0;
    for tick in 1u64..=500 {
        arena.begin_tick();
        {
            let cap = arena.capacity();
            let total = arena.total_page_allocs();
            let page = arena.make_mut(&mut page_id).unwrap_or_else(|e| {
                panic!("make_mut failed at tick {tick}: {e:?}; capacity={cap} total_allocs={total}")
            });
            adapter.step_page(page, dt);
        }
        assert!(
            arena.tick_page_allocs() <= MAX_ALLOCS_PER_TICK,
            "tick {tick} page allocs {}",
            arena.tick_page_allocs()
        );
        arena.commit_transfer_slice(tick, &[page_id]).unwrap();
    }
    assert_eq!(arena.latest_tick(), 500);
    assert_eq!(arena.total_page_allocs(), 501);
}

#[test]
fn snapshot_at_rollback_checkout_resimulates() {
    let bounds = SceneBounds {
        min: [-20.0, -20.0, -20.0],
        max: [20.0, 20.0, 20.0],
    };
    let dt = 1.0 / 60.0;
    let mut arena = MvccPageArena::new(HISTORY_TICKS + 16);
    let mut adapter = PageXpbdAdapter::new(bounds);
    adapter.world.gravity = [0.0, -9.81, 0.0];
    adapter.world.substeps = 4;

    let mut page_id = arena.alloc_page().expect("page");
    {
        let page = arena.make_mut(&mut page_id).expect("mut");
        for i in 0..8 {
            adapter.seed_entity(
                page,
                i,
                [i as f32 * 0.6, 1.0 + i as f32 * 0.1, 0.0],
                1.0,
                sphere_shape(0.2),
                [0.0, 0.0, 0.0],
            );
        }
    }
    arena.commit_transfer_slice(0, &[page_id]).unwrap();

    // Advance far enough that HISTORY wraps, then checkout an in-window tick.
    for tick in 1u64..=200 {
        {
            let page = arena.make_mut(&mut page_id).expect("make_mut");
            adapter.step_page(page, dt);
        }
        arena.commit_transfer_slice(tick, &[page_id]).unwrap();
    }

    let rollback_tick = 200 - 50; // still inside 128-tick ring
    let snap = arena
        .snapshot_at(rollback_tick)
        .expect("rollback snapshot live");
    let rolled_id = snap.pages_slice()[0];
    let mut rolled = *arena.page(rolled_id).expect("rollback page live");

    let continuous_at_200 = *arena.page(page_id).expect("tip");

    let mut replay = PageXpbdAdapter::new(bounds);
    replay.world.gravity = [0.0, -9.81, 0.0];
    replay.world.substeps = 4;
    replay.colliders = adapter.colliders.clone();
    for _ in rollback_tick..200 {
        replay.step_page(&mut rolled, dt);
    }
    assert!(
        pages_bit_equal(&continuous_at_200, &rolled),
        "rollback resim mismatch fp_cont={} fp_roll={}",
        page_fingerprint(&continuous_at_200),
        page_fingerprint(&rolled)
    );
}

#[test]
fn bit_exact_replay_from_tick_50_to_100() {
    let bounds = SceneBounds {
        min: [-20.0, -20.0, -20.0],
        max: [20.0, 20.0, 20.0],
    };
    let dt = 1.0 / 60.0;

    let run_to = |end_tick: u64, checkout_at: Option<u64>| -> HotPhysicsPage {
        let mut arena = MvccPageArena::new(HISTORY_TICKS + 16);
        let mut adapter = PageXpbdAdapter::new(bounds);
        adapter.world.gravity = [0.0, -9.81, 0.0];
        adapter.world.substeps = 4;

        let mut page_id = arena.alloc_page().expect("page");
        {
            let page = arena.make_mut(&mut page_id).expect("mut");
            for i in 0..8 {
                adapter.seed_entity(
                    page,
                    i,
                    [i as f32 * 0.6, 1.0 + i as f32 * 0.1, 0.0],
                    1.0,
                    sphere_shape(0.2),
                    [0.0, 0.0, 0.0],
                );
            }
        }
        arena.commit_transfer_slice(0, &[page_id]).unwrap();

        let mut checkout: Option<HotPhysicsPage> = None;
        for tick in 1..=end_tick {
            {
                let page = arena.make_mut(&mut page_id).expect("make_mut");
                adapter.step_page(page, dt);
            }
            arena.commit_transfer_slice(tick, &[page_id]).unwrap();
            if Some(tick) == checkout_at {
                checkout = Some(*arena.page(page_id).expect("snap"));
            }
        }

        if let Some(mut mid) = checkout {
            let mut replay = PageXpbdAdapter::new(bounds);
            replay.world.gravity = [0.0, -9.81, 0.0];
            replay.world.substeps = 4;
            replay.colliders = adapter.colliders.clone();
            for _ in checkout_at.unwrap()..end_tick {
                replay.step_page(&mut mid, dt);
            }
            mid
        } else {
            *arena.page(page_id).expect("final")
        }
    };

    let continuous = run_to(100, None);
    let replayed = run_to(100, Some(50));
    assert!(
        pages_bit_equal(&continuous, &replayed),
        "fingerprint continuous={} replayed={}",
        page_fingerprint(&continuous),
        page_fingerprint(&replayed)
    );
}

#[test]
fn pull_quarantines_non_finite_active_entity() {
    let mut adapter = PageXpbdAdapter::new(SceneBounds::default());
    adapter.world.gravity = [0.0, 0.0, 0.0];
    let mut page = HotPhysicsPage::zeroed_page();
    adapter.seed_entity(
        &mut page,
        0,
        [0.0, 1.0, 0.0],
        1.0,
        sphere_shape(0.2),
        [0.0, 0.0, 0.0],
    );
    page.soa.pos_x[0] = f32::NAN;
    adapter.step_page(&mut page, 1.0 / 60.0);
    assert!(!page.is_active(0));
    assert!(page.soa.pos_x[0].is_finite());
    assert_eq!(page.soa.pos_x[0], 0.0);
    assert!(adapter.world.curr.readiness[0].contains(ReadinessMask::TOMBSTONE));
}

#[test]
fn frame_delta_restore_matches_continuous_tick() {
    let bounds = SceneBounds::default();
    let dt = 1.0 / 60.0;
    let mut continuous = PageXpbdAdapter::new(bounds);
    continuous.world.gravity = [0.0, -9.81, 0.0];
    continuous.world.substeps = 4;

    let mut page_cont = HotPhysicsPage::zeroed_page();
    continuous.seed_entity(
        &mut page_cont,
        0,
        [0.0, 5.0, 0.0],
        1.0,
        sphere_shape(0.25),
        [0.0, 0.0, 0.0],
    );

    for _ in 0..10 {
        continuous.step_page(&mut page_cont, dt);
    }
    let published = page_cont;

    let mut page_a = published;
    continuous.step_page(&mut page_a, dt);

    // Guest path: only published pos+delta; fresh adapter rebuilds Prev via pull.
    let mut page_b = published;
    let mut restored = PageXpbdAdapter::new(bounds);
    restored.world.gravity = [0.0, -9.81, 0.0];
    restored.world.substeps = 4;
    restored.colliders = continuous.colliders.clone();
    restored.step_page(&mut page_b, dt);

    assert!(
        pages_bit_equal(&page_a, &page_b),
        "handover trajectory mismatch: cont=({},{}) restore=({},{})",
        page_a.soa.pos_y[0],
        page_a.soa.delta_y[0],
        page_b.soa.pos_y[0],
        page_b.soa.delta_y[0]
    );
}

#[test]
fn s789_page_adapter_gravity_scale_linear_damping_and_zero_hot_grows() {
    let bounds = SceneBounds::default();
    let dt = 1.0 / 60.0;
    let mut adapter = PageXpbdAdapter::new(bounds);
    adapter.world.gravity = [0.0, -9.81, 0.0];
    adapter.world.substeps = 4;

    let mut page = HotPhysicsPage::zeroed_page();
    // 0: zero-G stationary
    adapter.seed_entity(
        &mut page,
        0,
        [0.0, 5.0, 0.0],
        1.0,
        box_shape(0.25),
        [0.0, 0.0, 0.0],
    );
    page.gravity_scale[0] = 0.0;
    // 1: reverse gravity (floats upward)
    adapter.seed_entity(
        &mut page,
        1,
        [4.0, 2.0, 0.0],
        1.0,
        box_shape(0.25),
        [0.0, 0.0, 0.0],
    );
    page.gravity_scale[1] = -1.0;
    // 2 & 3: zero-G with identical horizontal velocity (distinct Z lanes so no contact with slot 0);
    // slot 3 has linear_damping = 0.9.
    adapter.seed_entity(
        &mut page,
        2,
        [-4.0, 5.0, 4.0],
        1.0,
        box_shape(0.25),
        [0.1, 0.0, 0.0],
    );
    page.gravity_scale[2] = 0.0;
    page.soa.damping[2] = 0.0;
    adapter.seed_entity(
        &mut page,
        3,
        [-4.0, 9.0, -4.0],
        1.0,
        box_shape(0.25),
        [0.1, 0.0, 0.0],
    );
    page.gravity_scale[3] = 0.0;
    page.soa.damping[3] = 0.9;

    // Warmup tick allocates sheet capacities; subsequent ticks must incur 0 hot grows.
    adapter.step_page(&mut page, dt);
    for _ in 0..30 {
        adapter.step_page(&mut page, dt);
        assert_eq!(
            adapter.last_tick_hot_grows(),
            0,
            "MvccXpbd PageXpbdAdapter steady tick must not grow hot Vecs"
        );
    }

    assert!(
        (page.soa.pos_y[0] - 5.0).abs() < 1e-5,
        "zero-G body must not fall: y={}",
        page.soa.pos_y[0]
    );
    assert!(
        page.soa.pos_y[1] > 2.5,
        "negative gravity_scale body must rise: y={}",
        page.soa.pos_y[1]
    );
    assert!(
        page.soa.pos_x[3] < page.soa.pos_x[2] - 0.1,
        "damped body must travel less than undamped: damped={} undamped={}",
        page.soa.pos_x[3],
        page.soa.pos_x[2]
    );

    // Fingerprint / bit equality detects gravity_scale changes.
    let mut page_diff = page;
    assert!(pages_bit_equal(&page, &page_diff));
    assert_eq!(page_fingerprint(&page), page_fingerprint(&page_diff));
    page_diff.gravity_scale[0] = 0.5;
    assert!(!pages_bit_equal(&page, &page_diff));
    assert_ne!(page_fingerprint(&page), page_fingerprint(&page_diff));

    // Fail-closed quarantine: NaN gravity_scale or out-of-range damping quarantines slot.
    page.gravity_scale[0] = f32::NAN;
    page.soa.damping[1] = 1.5;
    adapter.step_page(&mut page, dt);
    assert!(!page.is_active(0));
    assert_eq!(page.gravity_scale[0], 1.0);
    assert!(!page.is_active(1));
    assert_eq!(page.soa.damping[1], 0.0);
}
