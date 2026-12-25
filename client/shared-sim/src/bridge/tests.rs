use super::*;
use crate::tape::{ReadinessMask, WorldTransformf64};
use crate::xpbd::XpbdWorld;

#[test]
fn patch_merge_preserves_dynamic_physics_coords() {
    let mut world = XpbdWorld::new(1);
    let h = world.curr.alloc_row();
    world
        .curr
        .set_transform(h.row_id, WorldTransformf64::identity_at([1.0, 2.0, 3.0]))
        .unwrap();
    world.curr.readiness[h.row_id as usize] =
        ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::DYNAMIC);
    xpbd::sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();

    let mut bridge = FrameBridge::default();
    bridge.queue_patch(PendingPatch::SetTransform {
        row_id: h.row_id,
        transform: WorldTransformf64::identity_at([9.0, 9.0, 9.0]),
        preserve_physics_coords: true,
    });
    let snaps = EpochSnapshotPair::new(world.prev.clone(), world.curr.clone());
    let mut topo = FlatTopology::default();
    world.gravity = [0.0, 0.0, 0.0];
    let errs = bridge
        .tick(
            &mut world,
            &mut topo,
            &snaps,
            &[],
            Some(SceneBounds::default()),
            1.0 / 60.0,
        )
        .unwrap();
    assert_eq!(errs.len(), 1);
    assert_eq!(errs[0].1, TapeError::PhysicsCoordsPreserved);
    assert_eq!(
        world.curr.world_transforms[h.row_id as usize].position,
        [1.0, 2.0, 3.0]
    );
    assert_ne!(
        snaps.load_curr().world_transforms[h.row_id as usize].position,
        [9.0, 9.0, 9.0]
    );
}

#[test]
fn publish_keeps_prev_curr_distinct_for_lerp() {
    let mut world = XpbdWorld::new(1);
    let h = world.curr.alloc_row();
    world
        .curr
        .set_transform(h.row_id, WorldTransformf64::identity_at([0.0, 10.0, 0.0]))
        .unwrap();
    world.curr.readiness[h.row_id as usize] =
        ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::DYNAMIC);
    world.curr.world_transforms[h.row_id as usize].inv_mass = 1.0;
    xpbd::sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();

    let snaps = EpochSnapshotPair::new(world.prev.clone(), world.curr.clone());
    let mut bridge = FrameBridge::default();
    let mut topo = FlatTopology::default();
    bridge
        .tick(
            &mut world,
            &mut topo,
            &snaps,
            &[],
            Some(SceneBounds::default()),
            1.0 / 60.0,
        )
        .unwrap();

    let pub_prev = snaps.load_prev().world_transforms[h.row_id as usize].position;
    let pub_curr = snaps.load_curr().world_transforms[h.row_id as usize].position;
    assert_eq!(pub_prev, [0.0, 10.0, 0.0]);
    assert!(
        pub_curr[1] < pub_prev[1],
        "curr should have fallen under gravity; prev={pub_prev:?} curr={pub_curr:?}"
    );
    // After commit, sim prev matches end-of-tick curr for next velocity step.
    assert_eq!(
        world.prev.world_transforms[h.row_id as usize].position,
        world.curr.world_transforms[h.row_id as usize].position
    );
}

#[test]
fn failed_reparent_restores_topology() {
    let mut bridge = FrameBridge::default();
    let mut topo = FlatTopology::from_parents(vec![u32::MAX, 0]).unwrap();
    bridge.queue_reparent(vec![1, 0]); // cycle
    let err = bridge.apply_reparent(&mut topo);
    assert!(err.is_err());
    assert_eq!(topo.parent_of, vec![u32::MAX, 0]);
    assert_eq!(bridge.pending_parents, Some(vec![1, 0]));
}

#[test]
fn tick_clears_dirty_after_publish() {
    let mut world = XpbdWorld::new(1);
    let h = world.curr.alloc_row();
    world.curr.readiness[h.row_id as usize] =
        ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::DYNAMIC);
    world.curr.world_transforms[h.row_id as usize].inv_mass = 1.0;
    xpbd::sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();
    world.gravity = [0.0, 0.0, 0.0];
    let snaps = EpochSnapshotPair::new(world.prev.clone(), world.curr.clone());
    let mut bridge = FrameBridge::default();
    let mut topo = FlatTopology::default();
    bridge
        .tick(
            &mut world,
            &mut topo,
            &snaps,
            &[],
            Some(SceneBounds::default()),
            1.0 / 60.0,
        )
        .unwrap();
    assert_eq!(world.curr.iter_dirty_rows().count(), 0);
}

#[test]
fn tick_mirror_publish_skips_when_idle() {
    let mut world = XpbdWorld::new(1);
    let h = world.curr.alloc_row();
    world
        .curr
        .set_transform(h.row_id, WorldTransformf64::identity_at([1.0, 2.0, 3.0]))
        .unwrap();
    xpbd::sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();
    let snaps = EpochSnapshotPair::new(world.prev.clone(), world.curr.clone());
    let published_ptr = snaps.load_curr().as_ref() as *const _;
    let mut bridge = FrameBridge::default();
    let mut topo = FlatTopology::default();
    let (_errs, published) = bridge
        .tick_mirror_publish(&mut world, &mut topo, &snaps, false)
        .unwrap();
    assert!(!published);
    // No patches → no re-publish (Arc identity retained).
    assert_eq!(snaps.load_curr().as_ref() as *const _, published_ptr);
}

#[test]
fn tick_mirror_publish_force_without_patches() {
    let mut world = XpbdWorld::new(1);
    let h = world.curr.alloc_row();
    world
        .curr
        .set_transform(h.row_id, WorldTransformf64::identity_at([1.0, 0.0, 0.0]))
        .unwrap();
    xpbd::sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();
    let snaps = EpochSnapshotPair::new(EpochSheet::default(), EpochSheet::default());
    let mut bridge = FrameBridge::default();
    let mut topo = FlatTopology::default();
    let (_errs, published) = bridge
        .tick_mirror_publish(&mut world, &mut topo, &snaps, true)
        .unwrap();
    assert!(published);
    assert_eq!(
        snaps.load_curr().world_transforms[h.row_id as usize].position,
        [1.0, 0.0, 0.0]
    );
}

#[test]
fn tick_mirror_publish_keeps_prev_curr_distinct() {
    let mut world = XpbdWorld::new(1);
    let h = world.curr.alloc_row();
    world
        .curr
        .set_transform(h.row_id, WorldTransformf64::identity_at([0.0, 0.0, 0.0]))
        .unwrap();
    xpbd::sync_prev_capacity(&mut world);
    world.prev = world.curr.clone();
    let snaps = EpochSnapshotPair::new(world.prev.clone(), world.curr.clone());
    let mut bridge = FrameBridge::default();
    bridge.queue_patch(PendingPatch::SetTransform {
        row_id: h.row_id,
        transform: WorldTransformf64::identity_at([5.0, 0.0, 0.0]),
        preserve_physics_coords: false,
    });
    let mut topo = FlatTopology::default();
    let (_errs, published) = bridge
        .tick_mirror_publish(&mut world, &mut topo, &snaps, false)
        .unwrap();
    assert!(published);
    assert_eq!(
        snaps.load_prev().world_transforms[h.row_id as usize].position,
        [0.0, 0.0, 0.0]
    );
    assert_eq!(
        snaps.load_curr().world_transforms[h.row_id as usize].position,
        [5.0, 0.0, 0.0]
    );
}

#[test]
fn arc_swap_readers_see_published_face() {
    let snaps = EpochSnapshotPair::new(EpochSheet::default(), EpochSheet::default());
    let mut sheet = EpochSheet::with_capacity(1);
    let h = sheet.alloc_row();
    sheet
        .set_transform(h.row_id, WorldTransformf64::identity_at([4.0, 5.0, 6.0]))
        .unwrap();
    snaps.publish(EpochSheet::default(), sheet);
    let loaded = snaps.load_curr();
    assert_eq!(loaded.world_transforms[0].position, [4.0, 5.0, 6.0]);
}

/// One Arena tick through the x00dc bridge barrier (carry → write → publish → rotate).
fn arena_bridge_tick(
    arena: &mut SimArena,
    snaps: &EpochSnapshotPair,
    write: impl FnOnce(&mut SimArena),
) {
    arena.carry_over();
    write(arena);
    let prev_sheet = epoch_sheet_from_sim_face(arena.published(), arena.epoch());
    let curr_sheet = epoch_sheet_from_sim_face(arena.work(), arena.work_epoch());
    publish_arena_then_rotate(arena, snaps, prev_sheet, curr_sheet);
}

#[test]
fn arena_bridge_publish_prevents_ancestor_regression_after_three_idle_ticks() {
    let slot = 0u32;
    let mut arena = SimArena::with_slots(2);
    let snaps = EpochSnapshotPair::new(EpochSheet::default(), EpochSheet::default());

    arena_bridge_tick(&mut arena, &snaps, |a| {
        a.write_pos(slot, 10.0, 0.0, 0.0);
        a.write_rot(slot, 0.0, 0.0, 0.0, 1.0);
    });
    arena_bridge_tick(&mut arena, &snaps, |a| {
        a.write_pos(slot, 20.0, 1.0, 0.0);
        a.write_rot(slot, 0.0, 1.0, 0.0, 0.0);
    });

    assert_eq!(
        snaps.load_curr().world_transforms[slot as usize].position,
        [20.0, 1.0, 0.0]
    );

    for tick in 0..3 {
        arena_bridge_tick(&mut arena, &snaps, |_| {});
        let curr = snaps.load_curr().world_transforms[slot as usize].position;
        assert_eq!(
            curr,
            [20.0, 1.0, 0.0],
            "idle bridge tick {tick}: Ring3 curr must not ancestor-regress"
        );
        assert_eq!(
            arena.published().pos(slot),
            [20.0, 1.0, 0.0],
            "idle bridge tick {tick}: pure-Arena path built Ring3 curr from Work→Published; face must keep pose (not a host sheet-SSoT claim)"
        );
    }
}

#[test]
fn arena_bridge_keeps_teleport_on_published_for_one_epoch() {
    // Arena TELEPORT survives one Published epoch. Pure-Arena bridge builds sheets
    // via `epoch_sheet_from_sim_face` (full face copy) — not host sparse stamp.
    let slot = 0u32;
    let mut arena = SimArena::with_slots(1);
    let snaps = EpochSnapshotPair::new(EpochSheet::default(), EpochSheet::default());

    arena_bridge_tick(&mut arena, &snaps, |a| {
        a.write_pos(slot, 1.0, 0.0, 0.0);
        a.write_teleport(slot, true);
    });
    // After publish→rotate, Work (with TELEPORT) is Arena.Published for one epoch.
    assert!(arena.published().is_teleport(slot));
    assert_eq!(
        snaps.load_curr().world_transforms[slot as usize].position,
        [1.0, 0.0, 0.0]
    );
    assert!(
        snaps.load_curr().world_transforms[slot as usize].is_teleport(),
        "x00eb: epoch_sheet_from_sim_face must copy FLAG_TELEPORT for Ring3 snap"
    );

    arena_bridge_tick(&mut arena, &snaps, |_| {});
    assert!(
        !arena.published().is_teleport(slot),
        "Published-leave clear must run on rotate after the snap was taken"
    );
    assert!(
        !snaps.load_curr().world_transforms[slot as usize].is_teleport(),
        "idle tick Work has no teleport → epoch_sheet_from_sim_face rebuilds Curr without FLAG"
    );
    assert_eq!(
        snaps.load_curr().world_transforms[slot as usize].position,
        [1.0, 0.0, 0.0]
    );
}

#[test]
fn stamp_teleport_flags_from_arena_work_does_not_rewrite_pose() {
    let mut arena = SimArena::with_slots(1);
    arena.carry_over();
    arena.write_pos(0, 7.0, 8.0, 9.0);
    arena.write_teleport(0, true);
    let mut sheet = EpochSheet::with_capacity(1);
    let h = sheet.alloc_row();
    sheet
        .set_transform(h.row_id, WorldTransformf64::identity_at([1.0, 2.0, 3.0]))
        .unwrap();
    assert!(!sheet.world_transforms[0].is_teleport());
    stamp_teleport_flags_from_arena_work(&mut sheet, &arena);
    assert!(sheet.world_transforms[0].is_teleport());
    assert_eq!(
        sheet.world_transforms[0].position,
        [1.0, 2.0, 3.0],
        "stamp is flags-only; f64 pose SSoT stays on the sheet"
    );
    arena.write_teleport(0, false);
    stamp_teleport_flags_from_arena_work(&mut sheet, &arena);
    assert!(!sheet.world_transforms[0].is_teleport());
}

#[test]
fn publish_arena_forbids_live_face_across_rotate() {
    // Owned sheets must outlive rotate: mutating live Published after publish must not
    // change the Arc already handed to Ring3.
    let mut arena = SimArena::with_slots(1);
    arena.carry_over();
    arena.write_pos(0, 3.0, 0.0, 0.0);
    let snaps = EpochSnapshotPair::new(EpochSheet::default(), EpochSheet::default());
    let prev_sheet = epoch_sheet_from_sim_face(arena.published(), 0);
    let curr_sheet = epoch_sheet_from_sim_face(arena.work(), 1);
    publish_arena_then_rotate(&mut arena, &snaps, prev_sheet, curr_sheet);
    let loaded = snaps.load_curr();
    assert_eq!(loaded.world_transforms[0].position, [3.0, 0.0, 0.0]);
    // Live Published is the old Work; leave-clear / later writers must not poke the Arc.
    arena.work_mut().set_pos(0, 99.0, 99.0, 99.0);
    assert_eq!(
        snaps.load_curr().world_transforms[0].position,
        [3.0, 0.0, 0.0]
    );
}

#[test]
fn publish_arena_keeps_caller_sheet_over_stale_arena_work() {
    // Regression (x00dc review): dirty-window Work must not clobber f64 sheet curr
    // when page→sheet omitted mark_dirty (MvccXpbd). Ring3 SSoT = caller sheets.
    let mut arena = SimArena::with_slots(1);
    arena.carry_over();
    arena.write_pos(0, 1.0, 0.0, 0.0);
    arena.rotate_faces();
    arena.carry_over();
    // Stale Work still holds 1.0 while authoritative sheet advanced to 9.0.
    let mut prev = EpochSheet::with_capacity(1);
    let mut curr = EpochSheet::with_capacity(1);
    let hp = prev.alloc_row();
    let hc = curr.alloc_row();
    prev.set_transform(hp.row_id, WorldTransformf64::identity_at([8.0, 0.0, 0.0]))
        .unwrap();
    curr.set_transform(hc.row_id, WorldTransformf64::identity_at([9.0, 0.0, 0.0]))
        .unwrap();
    let snaps = EpochSnapshotPair::new(EpochSheet::default(), EpochSheet::default());
    publish_arena_then_rotate(&mut arena, &snaps, prev, curr);
    assert_eq!(
        snaps.load_curr().world_transforms[0].position,
        [9.0, 0.0, 0.0],
        "stale Arena Work must not overlay Ring3 curr"
    );
    assert_eq!(
        snaps.load_prev().world_transforms[0].position,
        [8.0, 0.0, 0.0],
        "caller prev sheet must remain Ring3 prev SSoT"
    );
}

#[test]
fn publish_arena_faces_then_rotate_recycle_publishes_and_clears_teleport() {
    let mut arena = SimArena::with_slots(2);
    arena.seed_slot_full(0, [1.0, 2.0, 3.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);
    let snaps = ArenaSnapshotPair::new(SimFace::with_slots(2), SimFace::with_slots(2), 0);
    let mut rec_prev = SimFace::with_slots(2);
    let mut rec_pub = SimFace::with_slots(2);
    let mut grows = EpochHotGrowCounter::default();

    arena.carry_over();
    arena.write_world_pos_f64(0, [7.0, 8.0, 9.0]);
    arena.write_teleport(0, true);
    let _misses = publish_arena_faces_then_rotate_recycle(
        &mut arena,
        &snaps,
        100,
        &mut rec_prev,
        &mut rec_pub,
        &mut grows,
    );
    let pair = snaps.load_pair();
    assert_eq!(pair.epoch, 1);
    assert_eq!(pair.published_at_ns, 100);
    assert_eq!(pair.prev.pos(0), [1.0, 2.0, 3.0]);
    assert_eq!(pair.published.pos(0), [7.0, 8.0, 9.0]);
    assert!(pair.published.is_teleport(0));
    drop(pair);

    // Next idle publish: Carry-Over keeps pose (no ancestor regression) and clears TELEPORT.
    arena.carry_over();
    grows.begin_tick();
    let misses2 = publish_arena_faces_then_rotate_recycle(
        &mut arena,
        &snaps,
        200,
        &mut rec_prev,
        &mut rec_pub,
        &mut grows,
    );
    assert_eq!(misses2, 0, "unique prior faces must recycle");
    assert_eq!(grows.tick_grows(), 0, "steady recycle must not grow Vecs");
    let pair2 = snaps.load_pair();
    assert_eq!(pair2.published.pos(0), [7.0, 8.0, 9.0]);
    assert!(!pair2.published.is_teleport(0));
}
