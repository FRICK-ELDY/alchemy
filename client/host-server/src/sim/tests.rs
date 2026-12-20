//! Unit tests for [`super::PhysicsWorld`] (Epoch/XPBD, MVCC, Grab, projection, handover).

use super::*;
use crate::sim_state::SimStateImportKind;

#[test]
fn physics_world_stays_stack_thin() {
    // Size ceiling is compile-time (`PHYSICS_WORLD_STACK_BUDGET`); this only
    // checks the niche and prints the live size if that regresses.
    assert_eq!(
        std::mem::size_of::<Option<Box<HostMvccState>>>(),
        std::mem::size_of::<usize>(),
        "mvcc must stay niche-optimized Option<Box<_>> (PhysicsWorld is {} bytes, budget {})",
        std::mem::size_of::<PhysicsWorld>(),
        PHYSICS_WORLD_STACK_BUDGET,
    );
}

#[test]
fn epoch_step_dt_hot_grow_bounded_after_warmup() {
    // x0106: host EpochXpbd `step_dt` (publish + commit) records 0 counted Vec grows/tick
    // after capacity warmup. Do not retain Ring3 Arc faces across ticks so recycle works.
    let mut world = test_world();
    assert_eq!(world.backend, SimBackendKind::EpochXpbd);
    for _ in 0..32 {
        let _ = world.step_dt(DEFAULT_DT as f32);
    }
    let misses_before = world.publish_recycle_misses;
    for tick in 1u32..=500 {
        let _ = world.step_dt(DEFAULT_DT as f32);
        assert_eq!(
            world.world.hot_grows.tick_grows(),
            0,
            "tick {tick} hot grows {}",
            world.world.hot_grows.tick_grows()
        );
    }
    // No external Ring3 holders in this fixture → recycle should succeed after warmup.
    assert_eq!(
        world.publish_recycle_misses, misses_before,
        "unexpected recycle misses under non-holding test"
    );
}

#[test]
fn publish_recycle_misses_when_ring3_holds_curr() {
    // Positive: retaining `load_curr()` keeps the Curr Arc alive → recycle miss ≥1.
    // Force `publish_dirty` each tick so idle `moved==false` cannot skip publish.
    let mut world = test_world();
    for _ in 0..8 {
        world.publish_dirty = true;
        let _ = world.step_dt(DEFAULT_DT as f32);
    }
    let held = world.snapshots().load_curr();
    let misses_before = world.publish_recycle_misses;
    let publishes_before = world.publishes;
    for _ in 0..5 {
        world.publish_dirty = true;
        let _ = world.step_dt(DEFAULT_DT as f32);
    }
    assert!(
        world.publishes > publishes_before,
        "forced publish_dirty must advance publishes: before={publishes_before} after={}",
        world.publishes
    );
    assert!(
        world.publish_recycle_misses > misses_before,
        "holding load_curr must increase recycle misses: before={misses_before} after={}",
        world.publish_recycle_misses
    );
    drop(held);
}

#[test]
fn sheet_arena_sync_observability_updates_on_publish() {
    // x0116: publish path records sync ran; idle skip (moved==false) clears ran/us/rows.
    let mut world = test_world();
    world.publish_dirty = true;
    let _ = world.step_dt(DEFAULT_DT as f32);
    assert!(
        world.last_sheet_arena_sync_ran,
        "forced publish must run Sheet→Arena sync"
    );
    // Empty active set → poses cannot differ / no grab / no ground → idle skip.
    world.world.curr.clear_dirty();
    world.world.curr.readiness.fill(ReadinessMask(0));
    world.publish_dirty = false;
    let _ = world.step_dt(DEFAULT_DT as f32);
    assert!(
        !world.last_sheet_arena_sync_ran,
        "idle tick must not mark Sheet→Arena sync as ran"
    );
    assert_eq!(world.last_sheet_arena_sync_us, 0);
    assert_eq!(world.last_sheet_arena_sync_rows, 0);
    // Positive path again: force publish and expect ran.
    world.publish_dirty = true;
    let _ = world.step_dt(DEFAULT_DT as f32);
    assert!(world.last_sheet_arena_sync_ran);
}

#[test]
fn sim_patch_wins_over_same_tick_sheet_arena_sync() {
    // P2-3: Carry-Over → Sheet sync → SimPatch. Same-column conflict → SimPatch wins.
    use alchemy_shared_sim::SimPatch;

    let mut world = PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
    world.world.gravity = [0.0, 0.0, 0.0];
    for _ in 0..8 {
        let _ = world.step_dt(DEFAULT_DT as f32);
    }

    let mesh_id = world.mesh_entity_id().expect("demo mesh");
    let row = world.entity_row(mesh_id).unwrap().row_id;
    let sheet_pos = [11.0_f64, 22.0, 33.0];
    let patch_pos = [77.0_f32, 88.0, 99.0];

    {
        let xf = &mut world.world.curr.world_transforms[row as usize];
        xf.position = sheet_pos;
        xf.rotation = [0.0, 0.0, 0.0, 1.0];
        xf.frame_delta_xyz = [0.0, 0.0, 0.0];
        let mask = world.world.curr.readiness[row as usize];
        world.world.curr.readiness[row as usize] = mask.with_bits(ReadinessMask::SLEEPING);
    }
    // Align Verlet prev so XPBD does not invent velocity before Sheet sync.
    world.world.prev.world_transforms[row as usize] =
        world.world.curr.world_transforms[row as usize];
    world.world.curr.mark_dirty(row);

    let queued = world.apply_sim_patches(&[SimPatch::SetLocalTransform {
        slot: mesh_id,
        pos: patch_pos,
        rot: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
        teleport: false,
    }]);
    assert_eq!(queued, 1, "known entity must remap and queue");

    let _ = world.step_dt(DEFAULT_DT as f32);
    assert!(
        world.last_sheet_arena_sync_ran,
        "pending SimPatch must force publish/sync path"
    );
    assert!(
        world.last_sheet_arena_sync_rows >= 1,
        "Sheet sync must write at least the planted dirty row (rows={})",
        world.last_sheet_arena_sync_rows
    );

    // After rotate, the face that received Sheet sync + SimPatch is Published.
    let published = world.arena.published().pos(row);
    assert!(
            (published[0] - patch_pos[0]).abs() < 1e-5
                && (published[1] - patch_pos[1]).abs() < 1e-5
                && (published[2] - patch_pos[2]).abs() < 1e-5,
            "SimPatch must beat Sheet sync on Arena Work/Published; got {published:?} want {patch_pos:?}"
        );
    assert!(
            (published[0] - sheet_pos[0] as f32).abs() > 1.0
                || (published[1] - sheet_pos[1] as f32).abs() > 1.0
                || (published[2] - sheet_pos[2] as f32).abs() > 1.0,
            "published pose must not remain at the Sheet-synced value near {sheet_pos:?}; got {published:?}"
        );
}

#[test]
fn apply_sim_patches_skips_unmapped_high_wire_ids() {
    // S26 fail-closed: IDs absent from entity_rows never resize Arena.
    use alchemy_shared_sim::SimPatch;

    let mut world = test_world();
    let orphan = 0x0FFF_FFFE_u32;
    assert!(
        world.entity_row(orphan).is_none(),
        "fixture must not map the orphan wire id"
    );
    let before = world.arena.slot_count();
    let queued = world.apply_sim_patches(&[
        SimPatch::SetLocalTransform {
            slot: orphan,
            pos: [1.0, 2.0, 3.0],
            rot: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            teleport: false,
        },
        SimPatch::AllocateSlot {
            slot: 0xDEAD_BEEF,
            parent: None,
        },
    ]);
    assert_eq!(queued, 0);
    assert_eq!(world.arena.slot_count(), before);
    assert!(world.pending_sim_patches.is_empty());
}

#[test]
fn ball_falls_onto_floor() {
    let mut world =
        PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Walk, DEFAULT_MOVE_SPEED);
    let (x0, y0, z0) = world.moving_translation();
    assert!(y0 > 4.5, "spawn above floor");
    for _ in 0..600 {
        world.step();
    }
    let (x, y, z) = world.moving_translation();
    assert!(
        x.is_finite() && y.is_finite() && z.is_finite(),
        "mesh must stay finite, got ({x},{y},{z}) from ({x0},{y0},{z0})"
    );
    assert!(y > 0.1 && y < 1.0, "expected resting on floor, got y={y}");
    // #404: no demo kick + grounded delta kill → stay near spawn xz.
    assert!(
        x.abs() < 0.05 && z.abs() < 0.05,
        "horizontal must stay near spawn, got ({x},{z})"
    );
}

#[test]
fn mesh_stays_near_spawn_idle_long_run() {
    // #404 regression: ~0.1 m/s demo kick would drift ~6 m in 60 s.
    let mut world =
        PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Walk, DEFAULT_MOVE_SPEED);
    for _ in 0..(60 * 60) {
        world.step();
    }
    let (x, y, z) = world.moving_translation();
    assert!(
        x.is_finite() && y.is_finite() && z.is_finite(),
        "mesh must stay finite after 60s idle, got ({x},{y},{z})"
    );
    assert!(y > 0.1 && y < 1.0, "expected resting on floor, got y={y}");
    assert!(
        x.abs() < 0.05 && z.abs() < 0.05,
        "idle mesh must not slide (#404), got ({x},{z})"
    );
    let mesh_id = world.mesh_entity_id().unwrap();
    let row = world.entity_row(mesh_id).unwrap().row_id as usize;
    let d = world.world.curr.world_transforms[row].frame_delta_xyz;
    assert!(
        d[0].abs() <= 1e-6 && d[1].abs() <= 1e-6 && d[2].abs() <= 1e-6,
        "resting frame_delta must be ~0, got {d:?}"
    );
}

#[test]
fn airborne_horizontal_delta_stops_after_landing() {
    // #404: leftover horizontal Verlet must not persist once grounded.
    let mut world =
        PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Walk, DEFAULT_MOVE_SPEED);
    let mesh_id = world.mesh_entity_id().unwrap();
    let row = world.entity_row(mesh_id).unwrap().row_id as usize;
    let min_y = GROUND_Y + PHYS_BALL_RADIUS as f64;
    {
        let xf = &mut world.world.curr.world_transforms[row];
        xf.position = [0.0, min_y + 1.0, 0.0];
        xf.frame_delta_xyz = [0.1 * DEFAULT_DT as f32, 0.0, 0.05 * DEFAULT_DT as f32];
        let mask = world.world.curr.readiness[row];
        world.world.curr.readiness[row] = mask.without_bits(ReadinessMask::SLEEPING);
    }
    world.world.prev.world_transforms[row] = world.world.curr.world_transforms[row];
    for _ in 0..180 {
        world.step();
    }
    let (x, y, z) = world.moving_translation();
    let d = world.world.curr.world_transforms[row].frame_delta_xyz;
    assert!(y > 0.1 && y < 1.0, "expected resting on floor, got y={y}");
    assert!(
        d[0].abs() <= 1e-6 && d[1].abs() <= 1e-6 && d[2].abs() <= 1e-6,
        "post-landing frame_delta must be ~0, got {d:?}"
    );
    // 180 ticks × ~0.1 m/s ≈ 0.3 m if slide persisted; allow brief airborne travel only.
    assert!(
        x.abs() < 0.2 && z.abs() < 0.15,
        "horizontal must stop after landing, got ({x},{z})"
    );
}

#[test]
fn ground_contact_tick_zeros_frame_delta() {
    let mut world =
        PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Walk, DEFAULT_MOVE_SPEED);
    let mesh_id = world.mesh_entity_id().unwrap();
    let row = world.entity_row(mesh_id).unwrap().row_id as usize;
    let min_y = GROUND_Y + PHYS_BALL_RADIUS as f64;
    // Place just above floor with residual horizontal + downward Verlet (#404).
    {
        let xf = &mut world.world.curr.world_transforms[row];
        xf.position = [0.0, min_y + 0.02, 0.0];
        xf.frame_delta_xyz = [0.1 * DEFAULT_DT as f32, -1.0, 0.05 * DEFAULT_DT as f32];
        let mask = world.world.curr.readiness[row];
        world.world.curr.readiness[row] = mask.without_bits(ReadinessMask::SLEEPING);
    }
    let y_before = world.world.curr.world_transforms[row].position[1];
    assert!(y_before > min_y, "fixture must start above ground");
    world.step();
    let y_after = world.world.curr.world_transforms[row].position[1];
    let d = world.world.curr.world_transforms[row].frame_delta_xyz;
    assert!(
        (y_after - min_y).abs() < 1e-9,
        "contact tick must clamp to ground, y_after={y_after} min_y={min_y}"
    );
    assert!(
        world.ground_scratch.contains(&(row as u32)),
        "contact tick must mark row grounded"
    );
    assert!(
        d[0].abs() <= 1e-6 && d[1].abs() <= 1e-6 && d[2].abs() <= 1e-6,
        "contact tick frame_delta must be 0 (±eps), got {d:?}"
    );
}

#[test]
fn intent_forces_snapshot_publish_when_poses_unchanged_by_xpbd() {
    let mut world = PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
    // Settle so idle ticks would skip publish.
    for _ in 0..30 {
        world.step();
    }
    let pubs = world.publishes;
    world.publish_dirty = false;
    world.apply_user_intent(0, 1.0, 0.0, 0.0, 1.0 / 60.0);
    world.step();
    assert!(
        world.publishes > pubs,
        "Intent kinematic move must publish snapshots for consumers"
    );
    let snap = world.snapshots().load_curr();
    let id = PhysicsWorld::user_root_entity_id(0);
    let row = world.entity_row(id).unwrap().row_id as usize;
    let live = world.world.curr.world_transforms[row].position;
    let published = snap.world_transforms[row].position;
    assert_eq!(
        live, published,
        "snapshot Curr must match live after Intent"
    );
}

#[test]
fn arena_host_barrier_no_ancestor_regression_after_idle_publishes() {
    // x00dc DoD: host publish path goes through Carry-Over + publish→rotate.
    let mut world = PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
    for _ in 0..20 {
        world.step();
    }
    world.apply_user_intent(0, 1.0, 0.0, 0.0, 1.0 / 60.0);
    world.step();
    world.apply_user_intent(0, 1.0, 0.0, 0.0, 1.0 / 60.0);
    world.step();
    let id = PhysicsWorld::user_root_entity_id(0);
    let row = world.entity_row(id).unwrap().row_id as usize;
    let frozen = world.snapshots().load_curr().world_transforms[row].position;
    let pubs_before = world.publishes;
    for tick in 0..3 {
        // Force Ring3 + Arena barrier even when XPBD would skip publish.
        world.publish_dirty = true;
        world.step();
        let curr = world.snapshots().load_curr().world_transforms[row].position;
        assert_eq!(
            curr, frozen,
            "idle host barrier tick {tick}: Ring3 curr must not ancestor-regress"
        );
    }
    assert!(
        world.publishes >= pubs_before + 3,
        "forced idle publishes must advance Ring3 via Arena barrier"
    );
    assert!(
        world.arena.epoch() > 0,
        "Arena rotate must run on the host publish path"
    );
}

#[test]
fn mvcc_ring3_curr_matches_live_sheet_not_stale_arena() {
    // Integration smoke: MvccXpbd publish path keeps Ring3 curr == live sheet.
    // Overlay-regression itself is pinned by shared-sim
    // `publish_arena_keeps_caller_sheet_over_stale_arena_work` (this test's
    // `write_pos(42,…)` is overwritten by `sync_dirty_sheet_to_arena_work`
    // before publish, so it alone would not catch an overlay revival).
    let mut world = test_world_mvcc();
    world.world.gravity = [0.0, -9.8, 0.0];
    let mesh_id = world.mesh_entity_id().expect("demo mesh");
    let row = world.entity_row(mesh_id).unwrap().row_id as usize;
    world.arena.write_pos(row as u32, 42.0, 42.0, 42.0);
    for _ in 0..5 {
        world.step();
    }
    let live = world.world.curr.world_transforms[row].position;
    let published = world.snapshots().load_curr().world_transforms[row].position;
    assert_eq!(live, published, "MvccXpbd Ring3 curr must track live sheet");
    assert!(
        (published[0] - 42.0).abs() > 1.0 || (published[1] - 42.0).abs() > 1.0,
        "published pose must have left the planted stale seed (got {published:?})"
    );
}

#[test]
fn neutral_intent_does_not_set_publish_dirty() {
    let mut world = PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
    for _ in 0..10 {
        world.step();
    }
    world.publish_dirty = false;
    world.apply_user_intent(0, 0.0, 0.0, 0.0, 1.0 / 60.0);
    assert!(
        !world.publish_dirty,
        "zero-displacement Intent must leave idle publish skip intact"
    );
}

#[test]
fn release_grab_and_place_held_set_publish_dirty() {
    let mut world = test_world();
    for _ in 0..60 {
        world.step();
    }
    let id = 14u32;
    let (bx, by, bz) = world.box_pose(4).0;
    world.apply_grab(0, true, id, (bx, by, bz));
    assert_eq!(world.grab_entity_id(0), Some(id));
    world.publish_dirty = false;
    world.apply_grab(0, false, 0, (bx, by, bz));
    assert!(world.publish_dirty, "release_grab must set publish_dirty");

    world.apply_grab(0, true, id, (bx, by, bz));
    world.publish_dirty = false;
    assert!(world.place_held(0));
    assert!(
        world.publish_dirty,
        "place_held → release_grab must set publish_dirty"
    );
}

#[test]
fn noclip_passes_through_floor() {
    let mut world = PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
    let dt = 1.0 / 60.0;
    for _ in 0..120 {
        world.apply_user_intent(0, 0.0, -1.0, 0.0, dt);
        world.step();
    }
    let (_, y, _) = world.user_root_translation(0);
    assert!(y < 0.0, "noclip should pass below floor, got y={y}");
}

#[test]
fn two_slots_move_independently() {
    let mut world = PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
    let dt = 1.0 / 60.0;
    for _ in 0..60 {
        world.apply_user_intent(0, 1.0, 0.0, 0.0, dt);
        world.apply_user_intent(1, -1.0, 0.0, 0.0, dt);
        world.step();
    }
    let (x0, _, _) = world.user_root_translation(0);
    let (x1, _, _) = world.user_root_translation(1);
    assert!(x0 > 0.5, "slot0 should move +X, got {x0}");
    assert!(x1 < 1.0, "slot1 should move -X from 1.5, got {x1}");
    assert!(x0 > x1, "slot0 ahead of slot1 on X");
}

#[test]
fn four_slots_have_distinct_spawns() {
    let world = test_world();
    assert_eq!(world.user_root_slot_count(), 4);
    const { assert!(USER_ROOT_SLOTS_MAX >= 5) };
    assert_eq!(
        PhysicsWorld::user_root_entity_id(3),
        USER_ROOT_ENTITY_FIRST + 3
    );
    let n = world.user_root_slot_count();
    let mut xs = Vec::with_capacity(n);
    for slot in 0..n {
        let (x, y, z) = world.user_root_translation(slot);
        assert!((y - 1.6).abs() < 0.01 && (z - 6.0).abs() < 0.01);
        xs.push(x);
    }
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    for w in xs.windows(2) {
        assert!(
            (w[1] - w[0]).abs() > 0.5,
            "spawns should differ on X: {xs:?}"
        );
    }
}

#[test]
fn slots_follow_manifest_entry_count() {
    let mut entries = demo_entries_for_test();
    entries.retain(|e| {
        !alchemy_protocol::scene_entry_is_user_root(e.entity_id)
            || e.entity_id <= USER_ROOT_ENTITY_FIRST + 1
    });
    let world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
    assert_eq!(world.user_root_slot_count(), 2);
    assert_eq!(
        PhysicsWorld::user_root_entity_id(1),
        USER_ROOT_ENTITY_FIRST + 1
    );
}

#[test]
fn five_manifest_roots_within_band_ceiling() {
    let mut entries = demo_entries_for_test();
    entries.push(SceneEntry {
        entity_id: USER_ROOT_ENTITY_FIRST + 4,
        x: 4.5,
        y: 1.6,
        z: 6.0,
        r: 0.8,
        g: 0.8,
        b: 0.2,
        a: 1.0,
        ..Default::default()
    });
    let world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
    assert_eq!(world.user_root_slot_count(), 5);
    assert_eq!(
        PhysicsWorld::user_root_entity_id(4),
        USER_ROOT_ENTITY_FIRST + 4
    );
}

#[test]
fn unspecified_maps_to_noclip() {
    assert_eq!(LocoMode::from_proto(0), LocoMode::Noclip);
    assert_eq!(LocoMode::from_proto(1), LocoMode::Noclip);
}

#[test]
fn boxes_spawn_as_3x3_grabbable() {
    let world = test_world();
    assert_eq!(world.boxes.len(), 10);
    assert_eq!(world.boxes.entity_ids[0], 10);
    assert_eq!(world.boxes.entity_ids[8], 18);
    assert_eq!(world.boxes.entity_ids[9], 19);
    assert!(world.boxes.grabbable[..9].iter().all(|&g| g));
    assert!(!world.boxes.grabbable[9]);
    let (x4, y4, z4) = world.box_pose(4).0;
    assert!((y4 - 0.25).abs() < 0.01);
    assert!(
        x4.abs() < 0.01 && (z4 - 3.5).abs() < 0.01,
        "center=({x4},{z4})"
    );
}

#[test]
fn s715_sync_promotes_empty_node_to_grabbable_box() {
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

    let mut world = test_world();
    let eid = 9001u32;
    world
        .spawn_created_node(
            eid,
            0,
            [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .expect("spawn empty");
    assert!(world.empty_node_entity_ids().contains(&eid));

    let mut store = SceneStore::new();
    assert!(store.seed_node(eid, None));
    for (cid, kind) in [
        (1u64, ComponentKind::BoxCollider),
        (2, ComponentKind::Grabbable),
        (3, ComponentKind::BoxMesh),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(cid, 0),
                component_id: cid,
                owner: eid,
                kind,
            })
            .is_success());
    }

    world.sync_procedural_box_projection(&store);
    assert!(!world.empty_node_entity_ids().contains(&eid));
    let idx = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == eid)
        .expect("promoted into boxes");
    assert!(world.boxes.grabbable[idx]);
    assert!((world.boxes.half_extents[idx] - 0.5).abs() < 1e-5);

    // Detach BoxCollider → demote back to empty (hit/grab must not linger).
    assert!(store
        .apply(CrdtOp::DetachComponent {
            ts: OpTimestamp::new(10, 0),
            component_id: 1,
        })
        .is_success());
    world.sync_procedural_box_projection(&store);
    assert!(world.empty_node_entity_ids().contains(&eid));
    assert!(!world.boxes.entity_ids.contains(&eid));
}

/// s-728: Attach SimPatches drained while physics unmapped, then Create spawn — resync promotes.
#[test]
fn s728_attach_patches_before_spawn_then_resync_promotes() {
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

    let mut world = test_world();
    let eid = 8728u32;
    let mut store = SceneStore::new();
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(1, 0),
            node: eid,
            parent: None,
        })
        .is_success());
    for (cid, kind) in [
        (1u64, ComponentKind::BoxCollider),
        (2, ComponentKind::Grabbable),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(cid + 1, 0),
                component_id: cid,
                owner: eid,
                kind,
            })
            .is_success());
    }
    let patches = store.drain_patches();
    assert!(!patches.is_empty());
    // Live race: patches apply while entity_rows missing → discarded.
    let _ = world.apply_sim_patches(&patches);
    world.sync_procedural_box_projection(&store);
    assert!(
        !world.empty_node_entity_ids().contains(&eid),
        "physics not spawned yet"
    );
    assert!(!world.boxes.entity_ids.contains(&eid));

    world
        .spawn_created_node(
            eid,
            0,
            [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .expect("spawn empty");
    assert!(world.empty_node_entity_ids().contains(&eid));

    // host_loop s-728: resync after Create (and while empties remain).
    world.sync_procedural_box_projection(&store);
    assert!(!world.empty_node_entity_ids().contains(&eid));
    let idx = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == eid)
        .expect("promoted into boxes");
    assert!(world.boxes.grabbable[idx]);
    assert!((world.boxes.half_extents[idx] - 0.5).abs() < 1e-5);
}

/// s-735: ObjectRoot + Grabbable on root, BoxCollider on child → Cuboid/Grab is ObjectRoot.
#[test]
fn s735_sync_promotes_object_root_not_collider_child() {
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

    let mut world = test_world();
    let root = 8735u32;
    let child = 8736u32;
    world
        .spawn_created_node(
            root,
            0,
            [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .expect("spawn root empty");
    world
        .spawn_created_node(
            child,
            root,
            [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .expect("spawn child empty");
    assert!(world.empty_node_entity_ids().contains(&root));
    assert!(world.empty_node_entity_ids().contains(&child));

    let mut store = SceneStore::new();
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(1, 0),
            node: root,
            parent: None,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(2, 0),
            node: child,
            parent: Some(root),
        })
        .is_success());
    for (cid, owner, kind) in [
        (1u64, root, ComponentKind::ObjectRoot),
        (2, root, ComponentKind::Grabbable),
        (3, child, ComponentKind::BoxCollider),
        (4, child, ComponentKind::BoxMesh),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(cid + 2, 0),
                component_id: cid,
                owner,
                kind,
            })
            .is_success());
    }

    world.sync_procedural_box_projection(&store);
    assert!(
        !world.empty_node_entity_ids().contains(&root),
        "ObjectRoot must leave empty set"
    );
    assert!(
        world.empty_node_entity_ids().contains(&child),
        "collider child must stay empty (not Grab move target)"
    );
    assert!(!world.boxes.entity_ids.contains(&child));
    let idx = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == root)
        .expect("ObjectRoot promoted into boxes");
    assert!(world.boxes.grabbable[idx]);
    assert!((world.boxes.half_extents[idx] - 0.5).abs() < 1e-5);
    assert!(
        world.empty_node_entity_ids().contains(&child),
        "collider child may remain empty for transform"
    );
    assert!(
        !world.has_pending_procedural_box_empties(&store),
        "projected ObjectRoot must stop empty-poll forever (s-735)"
    );

    // Detach child collider → demote ObjectRoot back to empty.
    assert!(store
        .apply(CrdtOp::DetachComponent {
            ts: OpTimestamp::new(20, 0),
            component_id: 3,
        })
        .is_success());
    world.sync_procedural_box_projection(&store);
    assert!(world.empty_node_entity_ids().contains(&root));
    assert!(!world.boxes.entity_ids.contains(&root));
    assert!(
        world.has_pending_procedural_box_empties(&store),
        "demoted ObjectRoot Empty resumes promote polling"
    );
}

/// s-736: box→view→render の深い階層でも ObjectRoot が Cuboid/Grab になる。
#[test]
fn s736_sync_promotes_object_root_across_view_render_slots() {
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

    let mut world = test_world();
    let (box_e, view, render) = (8836u32, 8837u32, 8838u32);
    for (eid, parent) in [(box_e, 0u32), (view, box_e), (render, view)] {
        world
            .spawn_created_node(
                eid,
                parent,
                [0.0, 1.2, -1.5, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .expect("spawn hierarchy empty");
    }

    let mut store = SceneStore::new();
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(1, 0),
            node: box_e,
            parent: None,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(2, 0),
            node: view,
            parent: Some(box_e),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(3, 0),
            node: render,
            parent: Some(view),
        })
        .is_success());
    for (cid, owner, kind) in [
        (1u64, box_e, ComponentKind::ObjectRoot),
        (2, box_e, ComponentKind::Grabbable),
        (3, render, ComponentKind::BoxCollider),
        (4, render, ComponentKind::MeshRenderer),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(cid + 3, 0),
                component_id: cid,
                owner,
                kind,
            })
            .is_success());
    }

    world.sync_procedural_box_projection(&store);
    assert!(
        !world.empty_node_entity_ids().contains(&box_e),
        "ObjectRoot must leave empty set"
    );
    assert!(world.empty_node_entity_ids().contains(&render));
    assert!(!world.boxes.entity_ids.contains(&render));
    let idx = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == box_e)
        .expect("ObjectRoot promoted");
    assert!(world.boxes.grabbable[idx]);
    assert!((world.boxes.half_extents[idx] - 0.5).abs() < 1e-5);
    // Remaining Empty slots must be readable for full-scan Frame (not mesh_pose_for).
    assert!(
        world.empty_pose_for(render).is_some(),
        "Empty render pose must publish"
    );
    assert!(
        world.mesh_pose_for(render).is_none(),
        "mesh_pose_for must not pretend Empties are meshes"
    );
}

/// s-736: Empty ワイヤは mesh_pose_for ではなく empty_pose_for（full-scan 欠落回帰止め）。
#[test]
fn s736_empty_pose_for_works_without_mesh_membership() {
    let mut world = test_world();
    let eid = 8901u32;
    world
        .spawn_created_node(
            eid,
            0,
            [1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .expect("spawn empty");
    assert!(world.empty_nodes.contains(&eid));
    let (t, _) = world.empty_pose_for(eid).expect("empty_pose_for");
    assert!((t.0 - 1.0).abs() < 1e-5 && (t.1 - 2.0).abs() < 1e-5 && (t.2 - 3.0).abs() < 1e-5);
    assert!(world.mesh_pose_for(eid).is_none());
}

/// s-735: Phase1 昇格後に祖先へ ObjectRoot を付けても Cuboid は二重化せず ObjectRoot へ移る。
#[test]
fn s735_late_object_root_reattaches_without_dual_cuboid() {
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

    let mut world = test_world();
    let root = 8740u32;
    let child = 8741u32;
    world
        .spawn_created_node(
            root,
            0,
            [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .expect("spawn root empty");
    world
        .spawn_created_node(
            child,
            root,
            [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .expect("spawn child empty");

    let mut store = SceneStore::new();
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(1, 0),
            node: root,
            parent: None,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(2, 0),
            node: child,
            parent: Some(root),
        })
        .is_success());
    // Phase1: collider+grabbable on child only (no ObjectRoot yet).
    for (cid, kind) in [
        (1u64, ComponentKind::BoxCollider),
        (2, ComponentKind::Grabbable),
        (3, ComponentKind::BoxMesh),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(cid + 2, 0),
                component_id: cid,
                owner: child,
                kind,
            })
            .is_success());
    }
    world.sync_procedural_box_projection(&store);
    assert!(world.boxes.entity_ids.contains(&child));
    assert!(!world.boxes.entity_ids.contains(&root));

    // Late ObjectRoot + move Grabbable to root → child demotes, root promotes.
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(10, 0),
            component_id: 10,
            owner: root,
            kind: ComponentKind::ObjectRoot,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::DetachComponent {
            ts: OpTimestamp::new(11, 0),
            component_id: 2,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(12, 0),
            component_id: 11,
            owner: root,
            kind: ComponentKind::Grabbable,
        })
        .is_success());
    world.sync_procedural_box_projection(&store);
    assert!(
        !world.boxes.entity_ids.contains(&child),
        "Phase1 child Cuboid must demote after ObjectRoot appears"
    );
    assert!(world.empty_node_entity_ids().contains(&child));
    let idx = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == root)
        .expect("ObjectRoot becomes sole Cuboid");
    assert!(world.boxes.grabbable[idx]);
    assert_eq!(
        world
            .boxes
            .entity_ids
            .iter()
            .filter(|&&id| id == root || id == child)
            .count(),
        1,
        "no dual Cuboid"
    );
}

/// s-735: ObjectRoot 除去後は Collider 載体へ再ターゲットし、旧 ObjectRoot Cuboid を残さない。
#[test]
fn s735_object_root_detach_falls_back_to_collider_owner() {
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

    let mut world = test_world();
    let root = 8742u32;
    let child = 8743u32;
    world
        .spawn_created_node(
            root,
            0,
            [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .expect("spawn root empty");
    world
        .spawn_created_node(
            child,
            root,
            [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .expect("spawn child empty");

    let mut store = SceneStore::new();
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(1, 0),
            node: root,
            parent: None,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(2, 0),
            node: child,
            parent: Some(root),
        })
        .is_success());
    for (cid, owner, kind) in [
        (1u64, root, ComponentKind::ObjectRoot),
        (2, root, ComponentKind::Grabbable),
        (3, child, ComponentKind::BoxCollider),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(cid + 2, 0),
                component_id: cid,
                owner,
                kind,
            })
            .is_success());
    }

    world.sync_procedural_box_projection(&store);
    assert!(world.boxes.entity_ids.contains(&root));
    assert!(!world.boxes.entity_ids.contains(&child));

    assert!(store
        .apply(CrdtOp::DetachComponent {
            ts: OpTimestamp::new(20, 0),
            component_id: 1,
        })
        .is_success());
    // Phase1 grab needs same-entity collider+grabbable on the promote target.
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(21, 0),
            component_id: 4,
            owner: child,
            kind: ComponentKind::Grabbable,
        })
        .is_success());
    world.sync_procedural_box_projection(&store);
    assert!(
        !world.boxes.entity_ids.contains(&root),
        "former ObjectRoot Cuboid must demote"
    );
    assert!(world.empty_node_entity_ids().contains(&root));
    let idx = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == child)
        .expect("collider owner becomes Phase1 promote target");
    assert!(world.boxes.grabbable[idx]);
}

/// s-718: Create Empty → Attach 6 種フル積み上げで CuboidBoxes へ昇格し掴める。
#[test]
fn s718_sync_full_six_component_procedural_box() {
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

    let mut world = test_world();
    let eid = 8718u32;
    world
        .spawn_created_node(
            eid,
            0,
            [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .expect("spawn empty");
    assert!(world.empty_node_entity_ids().contains(&eid));

    let mut store = SceneStore::new();
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(1, 0),
            node: eid,
            parent: None,
        })
        .is_success());
    for (cid, kind) in [
        (1u64, ComponentKind::ObjectRoot),
        (2, ComponentKind::Grabbable),
        (3, ComponentKind::BoxMesh),
        (4, ComponentKind::Material),
        (5, ComponentKind::MeshRenderer),
        (6, ComponentKind::BoxCollider),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(cid + 1, 0),
                component_id: cid,
                owner: eid,
                kind,
            })
            .is_success());
    }

    world.sync_procedural_box_projection(&store);
    assert!(!world.empty_node_entity_ids().contains(&eid));
    let idx = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == eid)
        .expect("promoted into boxes");
    assert!(world.boxes.grabbable[idx]);
    assert!((world.boxes.half_extents[idx] - 0.5).abs() < 1e-5);
}

#[test]
fn center_box_spawns_with_manifest_trs() {
    let world = test_world();
    let id = world.boxes.entity_ids[4];
    let scale = world.scale_for(id);
    assert!((scale[0] - 1.5).abs() < 1e-5);
    assert!((scale[1] - 1.0).abs() < 1e-5);
    assert!((scale[2] - 1.0).abs() < 1e-5);
    let (_, q) = world.box_pose(4);
    assert!((q[0]).abs() < 1e-4);
    assert!((q[1] - 0.38268343).abs() < 1e-4);
    assert!((q[2]).abs() < 1e-4);
    assert!((q[3] - 0.9238795).abs() < 1e-4);
    assert!((world.boxes.half_extents[4] - 0.25).abs() < 1e-6);
}

#[test]
fn non_grabbable_box_is_fixed() {
    let entries = vec![
        SceneEntry {
            entity_id: USER_ROOT_ENTITY_FIRST,
            ..Default::default()
        },
        SceneEntry {
            entity_id: 20,
            blake3: String::new(),
            x: 0.0,
            y: 0.25,
            z: 0.0,
            half_extent: 0.25,
            flags: 0,
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
            ..Default::default()
        },
    ];
    let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
    assert_eq!(world.boxes.len(), 1);
    assert!(!world.boxes.grabbable[0]);
    let (_, y0, _) = world.box_pose(0).0;
    for _ in 0..120 {
        world.step();
    }
    let (_, y1, _) = world.box_pose(0).0;
    assert!(
        (y1 - y0).abs() < 1e-4,
        "Fixed non-Grab box must not settle under gravity: {y0} → {y1}"
    );
}

#[test]
fn boxes_rest_on_floor_after_settle() {
    let mut world = test_world();
    for _ in 0..300 {
        world.step();
    }
    for i in 0..world.boxes.len() {
        let (_, y, _) = world.box_pose(i).0;
        assert!(y > 0.15 && y < 0.6, "box {i} expected on floor, y={y}");
    }
}

#[test]
fn grab_hold_follows_aim_then_drops() {
    let mut world = test_world();
    for _ in 0..120 {
        world.step();
    }
    let id = 14u32;
    let (bx, by, bz) = world.box_pose(4).0;
    let aim0 = (bx - 0.1, by, bz - 0.2);
    world.apply_grab(0, true, id, aim0);
    assert_eq!(world.grab_entity_id(0), Some(id));
    let holder = PhysicsWorld::user_root_entity_id(0);
    assert_eq!(world.slot_graph().parent(id), Some(holder));
    let aim1 = (aim0.0 + 3.0, aim0.1 + 2.5, aim0.2);
    for _ in 0..10 {
        world.apply_grab(0, true, id, aim1);
        world.step();
    }
    let (x, y, z) = world.box_pose(4).0;
    assert!(
        (x - (bx + 3.0)).abs() < 0.05 && (y - (by + 2.5)).abs() < 0.05 && (z - bz).abs() < 0.05,
        "expected follow, got ({x},{y},{z})"
    );
    world.apply_grab(0, false, 0, aim1);
    assert!(world.grab_entity_id(0).is_none());
    assert_eq!(world.slot_graph().parent(id), None);
    for _ in 0..300 {
        world.step();
    }
    let (_, y_after, _) = world.box_pose(4).0;
    assert!(y_after < 1.0 && y_after < y - 1.0);
}

#[test]
fn grab_syncs_slot_graph_held_parent() {
    let mut world = test_world();
    for _ in 0..60 {
        world.step();
    }
    let id = 14u32;
    let (bx, by, bz) = world.box_pose(4).0;
    let holder = PhysicsWorld::user_root_entity_id(0);
    world.apply_grab(0, true, id, (bx, by, bz));
    assert!(world.slot_graph().is_held_by(id, holder));
    world.release_slot(0);
    assert_eq!(world.slot_graph().parent(id), None);
}

#[test]
fn reparent_stamps_teleport_flag_on_published_curr() {
    // x00eb: live reparent → sync → write_teleport → flags stamp on publish clone.
    let mut world = test_world();
    world.ensure_topo_len();
    let child = *world.meshes.first().expect("mesh");
    let parent = world.boxes.entity_ids[0];
    let child_row = world.entity_rows.get(&child).unwrap().row_id;
    world
        .queue_live_reparent(child, parent)
        .expect("queue reparent");
    world.step();
    let curr = world.snapshots.load_curr();
    assert!(
        curr.world_transforms[child_row as usize].is_teleport(),
        "published Curr must carry FLAG_TELEPORT for GPU snap"
    );
    assert!(
        !world.world.curr.world_transforms[child_row as usize].is_teleport(),
        "live world.curr must not sticky-carry FLAG_TELEPORT"
    );
    // Next publish without reparent clears the stamp on Curr.
    world.publish_dirty = true;
    world.step();
    let curr2 = world.snapshots.load_curr();
    assert!(
        !curr2.world_transforms[child_row as usize].is_teleport(),
        "teleport lifetime is one publish epoch"
    );
}

#[test]
fn reparent_preserves_world_and_parent_move_follows_child() {
    // x00ef F0-2: contract A + Step 3 depth-bucket follow.
    let mut world = test_world();
    world.ensure_topo_len();
    let child = *world.meshes.first().expect("mesh");
    let parent = world.boxes.entity_ids[0];
    let child_row = world.entity_rows.get(&child).unwrap().row_id as usize;
    let parent_row = world.entity_rows.get(&parent).unwrap().row_id as usize;
    // Kinematic so XPBD does not fight hierarchy this tick.
    world.world.curr.world_transforms[child_row].inv_mass = 0.0;
    world.world.curr.world_transforms[parent_row].inv_mass = 0.0;
    let child_before = world.world.curr.world_transforms[child_row].position;
    world
        .queue_live_reparent(child, parent)
        .expect("queue reparent");
    world.step();
    let child_after_reparent = world.world.curr.world_transforms[child_row].position;
    assert!(
            (child_after_reparent[0] - child_before[0]).abs() < 1e-5
                && (child_after_reparent[1] - child_before[1]).abs() < 1e-5
                && (child_after_reparent[2] - child_before[2]).abs() < 1e-5,
            "contract A: world pose preserved on reparent; before={child_before:?} after={child_after_reparent:?}"
        );
    assert_ne!(
        world.topo.parent_of[child_row],
        u32::MAX,
        "child must be parented"
    );
    let parent_pos = world.world.curr.world_transforms[parent_row].position;
    world.world.curr.world_transforms[parent_row].position =
        [parent_pos[0] + 3.0, parent_pos[1], parent_pos[2]];
    world.publish_dirty = true;
    world.step();
    let child_after_move = world.world.curr.world_transforms[child_row].position;
    assert!(
        (child_after_move[0] - (child_after_reparent[0] + 3.0)).abs() < 1e-4
            && (child_after_move[1] - child_after_reparent[1]).abs() < 1e-4
            && (child_after_move[2] - child_after_reparent[2]).abs() < 1e-4,
        "parent +3x must drag child; before={child_after_reparent:?} after={child_after_move:?}"
    );
}

#[test]
fn parented_dirty_world_write_survives_step3() {
    // x00ef review: Grab/Intent-like world write on a parented row must not be
    // overwritten by stale local; dirty → local recompute then propagate.
    let mut world = test_world();
    world.ensure_topo_len();
    let child = *world.meshes.first().expect("mesh");
    let parent = world.boxes.entity_ids[0];
    let child_row = world.entity_rows.get(&child).unwrap().row_id as usize;
    let parent_row = world.entity_rows.get(&parent).unwrap().row_id as usize;
    world.world.curr.world_transforms[child_row].inv_mass = 0.0;
    world.world.curr.world_transforms[parent_row].inv_mass = 0.0;
    world
        .queue_live_reparent(child, parent)
        .expect("queue reparent");
    world.step();
    let aim = [7.5, 3.25, -1.0];
    world.world.curr.world_transforms[child_row].position = aim;
    world.world.curr.mark_dirty(child_row as u32);
    world.publish_dirty = true;
    world.step();
    let got = world.world.curr.world_transforms[child_row].position;
    assert!(
        (got[0] - aim[0]).abs() < 1e-4
            && (got[1] - aim[1]).abs() < 1e-4
            && (got[2] - aim[2]).abs() < 1e-4,
        "parented world write must survive Step 3; got={got:?} aim={aim:?}"
    );
    assert_eq!(
        world.world.curr.world_transforms[child_row].inv_mass, 0.0,
        "propagate must not clobber inv_mass from local"
    );
}

#[test]
fn dirty_child_keeps_world_when_grandparent_moves() {
    // x00ef review: G dirty + P idle + C dirty absolute — invert must use P_new.
    let mut world = test_world();
    world.ensure_topo_len();
    assert!(world.boxes.len() >= 2, "need two boxes as G/P");
    let g = world.boxes.entity_ids[0];
    let p = world.boxes.entity_ids[1];
    let c = *world.meshes.first().expect("mesh");
    let g_row = world.entity_rows.get(&g).unwrap().row_id as usize;
    let p_row = world.entity_rows.get(&p).unwrap().row_id as usize;
    let c_row = world.entity_rows.get(&c).unwrap().row_id as usize;
    for row in [g_row, p_row, c_row] {
        world.world.curr.world_transforms[row].inv_mass = 0.0;
    }
    world.queue_live_reparent(p, g).expect("P under G");
    world.step();
    world.queue_live_reparent(c, p).expect("C under P");
    world.step();
    world.world.curr.world_transforms[g_row].position = [0.0, 0.0, 0.0];
    world.world.curr.world_transforms[p_row].position = [1.0, 0.0, 0.0];
    world.world.curr.world_transforms[c_row].position = [5.0, 0.0, 0.0];
    world.refresh_locals_preserve_world();
    // Same tick: G → 10, C insists on world 5; P not dirty.
    world.world.curr.world_transforms[g_row].position = [10.0, 0.0, 0.0];
    world.world.curr.mark_dirty(g_row as u32);
    world.world.curr.world_transforms[c_row].position = [5.0, 0.0, 0.0];
    world.world.curr.mark_dirty(c_row as u32);
    world.step3_hierarchy_resolve();
    let p_got = world.world.curr.world_transforms[p_row].position;
    let c_got = world.world.curr.world_transforms[c_row].position;
    assert!(
        (p_got[0] - 11.0).abs() < 1e-5,
        "idle P must follow G; got={p_got:?}"
    );
    assert!(
        (c_got[0] - 5.0).abs() < 1e-5
            && (c_got[1] - 0.0).abs() < 1e-5
            && (c_got[2] - 0.0).abs() < 1e-5,
        "dirty C absolute must not pick up ancestor delta; got={c_got:?}"
    );
}

#[test]
fn spawn_then_reparent_same_tick_stamps_teleport_after_arena_grow() {
    // x00eb review: write_teleport must run after sync_dirty (arena.resize).
    use alchemy_protocol::SceneEntry;
    let mut world = test_world();
    world.ensure_topo_len();
    let arena_before = world.arena.slot_count();
    let parent = world.boxes.entity_ids[0];
    let new_id = 9_001u32;
    let entry = SceneEntry {
        entity_id: new_id,
        blake3: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        x: 1.0,
        y: 2.0,
        z: 3.0,
        half_extent: 0.0,
        flags: 0,
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        parent_entity_id: 0,
    };
    assert!(world.spawn_mesh_entry(&entry), "spawn must grow sheet");
    let child_row = world.entity_rows.get(&new_id).unwrap().row_id;
    assert!(
        world.world.curr.len() > arena_before,
        "fixture should stress grow: arena_before={arena_before} sheet={}",
        world.world.curr.len()
    );
    world
        .queue_live_reparent(new_id, parent)
        .expect("queue reparent on freshly spawned row");
    world.step();
    let curr = world.snapshots.load_curr();
    assert!(
        (child_row as usize) < curr.world_transforms.len(),
        "child row must be on published sheet"
    );
    assert!(
        curr.world_transforms[child_row as usize].is_teleport(),
        "grow-path reparent must not drop pending_teleport_rows before sync resize"
    );
}

#[test]
fn edit_applies_at_tick_boundary() {
    let mut world = test_world();
    world.ensure_topo_len();
    let child = *world.meshes.first().expect("mesh");
    let parent = world.boxes.entity_ids[0];
    world
        .queue_live_reparent(child, parent)
        .expect("queue reparent");
    // Queued but not yet applied until step barrier.
    assert!(
        world.topo.parent_of.is_empty()
            || world.entity_rows.get(&child).and_then(|h| world
                .topo
                .parent_of
                .get(h.row_id as usize)
                .copied())
                != Some(
                    world
                        .entity_rows
                        .get(&parent)
                        .map(|h| h.row_id)
                        .unwrap_or(u32::MAX)
                )
    );
    world.step();
    let child_row = world.entity_rows.get(&child).unwrap().row_id as usize;
    let parent_row = world.entity_rows.get(&parent).unwrap().row_id;
    assert_eq!(world.topo.parent_of[child_row], parent_row);
}

#[test]
fn set_field_pos_x_updates_world_and_teleports() {
    use alchemy_protocol::{encode_f64, hash_f64};
    let mut world = test_world();
    world.ensure_topo_len();
    let id = world.boxes.entity_ids[0];
    let row = world.entity_rows.get(&id).unwrap().row_id as usize;
    let before = world.world.curr.world_transforms[row].position[0];
    let next = before + 1.25;
    world
        .queue_live_set_field(
            id,
            alchemy_protocol::edit_field_id::POS_X,
            &encode_f64(next),
            &hash_f64(before),
        )
        .expect("queue POS_X");
    world.step();
    let after = world.world.curr.world_transforms[row].position[0];
    assert!((after - next).abs() < 1e-9, "pos x={after} want={next}");
    let curr = world.snapshots.load_curr();
    assert!(
        curr.world_transforms[row].is_teleport(),
        "POS SetField should stamp TELEPORT for GPU snap"
    );
}

#[test]
fn set_field_pos_stale_hash_rejects_queue() {
    use alchemy_protocol::{encode_f64, hash_f64};
    let mut world = test_world();
    let id = world.boxes.entity_ids[0];
    let row = world.entity_rows.get(&id).unwrap().row_id as usize;
    let before = world.world.curr.world_transforms[row].position[0];
    let err = world
        .queue_live_set_field(
            id,
            alchemy_protocol::edit_field_id::POS_X,
            &encode_f64(before + 1.0),
            &hash_f64(before + 9.0),
        )
        .expect_err("stale expected_hash");
    assert_eq!(err, "stale pose");
}

#[test]
fn set_field_pos_batch_stale_second_axis_leaves_pending_clean() {
    // x00f4: verify-all-then-queue — second-axis stale must not leave first axis queued.
    use alchemy_protocol::{encode_f64, hash_f64, EditSetField};
    let mut world = test_world();
    // Use the static procedural box (entity 19) so AVBD gravity settling on dynamic boxes
    // does not introduce sub-millimeter contact movement during the step.
    let id = world.boxes.entity_ids[9];
    let row = world.entity_rows.get(&id).unwrap().row_id as usize;
    let px = world.world.curr.world_transforms[row].position[0];
    let py = world.world.curr.world_transforms[row].position[1];
    let ops = [
        EditSetField {
            entity_id: id,
            field_id: alchemy_protocol::edit_field_id::POS_X,
            value: encode_f64(px + 1.0).to_vec(),
            expected_value_hash: hash_f64(px).to_vec(),
            component_id: 0,
        },
        EditSetField {
            entity_id: id,
            field_id: alchemy_protocol::edit_field_id::POS_Y,
            value: encode_f64(py + 1.0).to_vec(),
            expected_value_hash: hash_f64(py + 9.0).to_vec(), // stale
            component_id: 0,
        },
    ];
    let err = world
        .queue_live_set_field_ops(&ops)
        .expect_err("second axis stale");
    assert_eq!(err, "stale pose");
    assert!(
        world.pending_pos.is_empty(),
        "failed multi-axis batch must not contaminate pending_pos"
    );
    world.step();
    let after = world.world.curr.world_transforms[row].position;
    assert!(
        (after[0] - px).abs() < 1e-9 && (after[1] - py).abs() < 1e-9,
        "reject must not apply any axis of the batch"
    );
}

#[test]
fn inspector_rot_and_scale_commit_persists_across_ticks() {
    use alchemy_protocol::{encode_f64, encode_quat_f64};
    let mut world = test_world();
    let id = world.boxes.entity_ids[0];
    let row = world.entity_rows.get(&id).unwrap().row_id as usize;

    let s = std::f64::consts::FRAC_1_SQRT_2;
    let target_q = [0.0, s, 0.0, s];
    world
        .queue_live_set_field(
            id,
            alchemy_protocol::edit_field_id::ROT_QUAT,
            &encode_quat_f64(target_q),
            &[],
        )
        .expect("queue ROT_QUAT");
    world
        .queue_live_set_field(
            id,
            alchemy_protocol::edit_field_id::SCALE_X,
            &encode_f64(2.5),
            &[],
        )
        .expect("queue SCALE_X");
    world
        .queue_live_set_field(
            id,
            alchemy_protocol::edit_field_id::SCALE_Y,
            &encode_f64(1.5),
            &[],
        )
        .expect("queue SCALE_Y");
    world.step();
    for _ in 0..10 {
        world.step();
    }
    let xf = world.world.curr.world_transforms[row];
    assert!((f64::from(xf.rotation[1]) - s).abs() < 1e-5);
    assert!((f64::from(xf.rotation[3]) - s).abs() < 1e-5);
    assert!((xf.scale[0] - 2.5).abs() < 1e-5);
    assert!((xf.scale[1] - 1.5).abs() < 1e-5);
}

#[test]
fn set_field_pos_batch_both_axes_apply() {
    use alchemy_protocol::{encode_f64, hash_f64, EditSetField};
    let mut world = test_world();
    let id = world.boxes.entity_ids[0];
    let row = world.entity_rows.get(&id).unwrap().row_id as usize;
    let px = world.world.curr.world_transforms[row].position[0];
    let py = world.world.curr.world_transforms[row].position[1];
    let ops = [
        EditSetField {
            entity_id: id,
            field_id: alchemy_protocol::edit_field_id::POS_X,
            value: encode_f64(px + 0.5).to_vec(),
            expected_value_hash: hash_f64(px).to_vec(),
            component_id: 0,
        },
        EditSetField {
            entity_id: id,
            field_id: alchemy_protocol::edit_field_id::POS_Y,
            value: encode_f64(py + 0.75).to_vec(),
            expected_value_hash: hash_f64(py).to_vec(),
            component_id: 0,
        },
    ];
    world.queue_live_set_field_ops(&ops).expect("batch ok");
    world.step();
    let after = world.world.curr.world_transforms[row].position;
    assert!((after[0] - (px + 0.5)).abs() < 1e-9);
    assert!((after[1] - (py + 0.75)).abs() < 1e-9);
}

#[test]
fn set_field_flags_does_not_clobber_readiness() {
    use alchemy_protocol::{encode_flags, SCENE_FLAG_GRABBABLE};
    let mut world = PhysicsWorld::from_entries(
        &legacy_demo_entries_for_test(),
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
    );
    let id = world.boxes.entity_ids[0];
    let row = world.entity_rows.get(&id).unwrap().row_id as usize;
    let before = world.world.curr.readiness[row];
    assert!(before.0 & ReadinessMask::ALLOCATED != 0);
    world
        .queue_live_set_field(
            id,
            alchemy_protocol::edit_field_id::FLAGS,
            &encode_flags(0),
            &[],
        )
        .unwrap();
    world.step();
    let after = world.world.curr.readiness[row];
    assert_eq!(
        after.0 & ReadinessMask::ALLOCATED,
        before.0 & ReadinessMask::ALLOCATED
    );
    assert_eq!(world.scene_flags.get(&id).copied(), Some(0));
    world
        .queue_live_set_field(
            id,
            alchemy_protocol::edit_field_id::FLAGS,
            &encode_flags(SCENE_FLAG_GRABBABLE),
            &[],
        )
        .unwrap();
    world.step();
    assert_eq!(
        world.scene_flags.get(&id).copied(),
        Some(SCENE_FLAG_GRABBABLE)
    );
    assert!(world.boxes.grabbable[0]);
}

#[test]
fn barrier_patch_fail_restores_atoms_dirty_epoch() {
    use alchemy_protocol::encode_flags;
    let mut world = test_world();
    world.ensure_topo_len();
    world.publish_dirty = false;
    let id = *world.meshes.first().expect("mesh");
    let row = world.entity_rows.get(&id).unwrap().row_id;
    let atom_before = world.world.curr.asset_atoms[row as usize];
    let epoch_before = world.world.curr.epoch_id;
    world
        .queue_live_set_field(
            id,
            alchemy_protocol::edit_field_id::FLAGS,
            &encode_flags(1),
            &[],
        )
        .unwrap();
    // First patch would succeed; second is OOB → barrier Err + compensate first.
    world.frame_bridge.queue_patch(PendingPatch::SetAssetAtom {
        row_id: row,
        blake3: [0xab; 32],
    });
    world.frame_bridge.queue_patch(PendingPatch::SetAssetAtom {
        row_id: 999_999,
        blake3: [0xcd; 32],
    });
    assert_eq!(
        world.apply_frame_bridge_barrier().unwrap_err(),
        "patch apply failed"
    );
    assert_eq!(world.world.curr.asset_atoms[row as usize], atom_before);
    assert_eq!(world.world.curr.epoch_id, epoch_before);
    assert!(!world.publish_dirty);
    assert!(world.pending_flags.is_empty());
    // FLAGS pending abandoned — must not apply the queued value `1`.
    assert_ne!(world.scene_flags.get(&id).copied(), Some(1));
    assert!(!world.world.curr.iter_dirty_rows().any(|r| r == row));
}

#[test]
fn barrier_reparent_fail_restores_atoms_and_topo() {
    let mut world = test_world();
    world.ensure_topo_len();
    world.publish_dirty = false;
    let child = *world.meshes.first().expect("mesh");
    let parent = world.boxes.entity_ids[0];
    let child_row = world.entity_rows.get(&child).unwrap().row_id;
    let parent_row = world.entity_rows.get(&parent).unwrap().row_id;
    let atom_before = world.world.curr.asset_atoms[child_row as usize];
    let epoch_before = world.world.curr.epoch_id;
    let topo_before = world.topo.parent_of.clone();

    // Patch applies first; then cyclic reparent fails → atoms+topo restored.
    world.frame_bridge.queue_patch(PendingPatch::SetAssetAtom {
        row_id: child_row,
        blake3: [0x11; 32],
    });
    world.queue_live_reparent(child, parent).unwrap();
    let mut parents = world
        .frame_bridge
        .pending_parents
        .clone()
        .unwrap_or_else(|| world.topo.parent_of.clone());
    parents[child_row as usize] = parent_row;
    parents[parent_row as usize] = child_row;
    world.frame_bridge.queue_reparent(parents);

    assert_eq!(
        world.apply_frame_bridge_barrier().unwrap_err(),
        "reparent bake failed"
    );
    assert_eq!(
        world.world.curr.asset_atoms[child_row as usize],
        atom_before
    );
    assert_eq!(world.world.curr.epoch_id, epoch_before);
    assert_eq!(world.topo.parent_of, topo_before);
    assert!(!world.publish_dirty);
    assert!(!world.frame_bridge.parents_dirty);
    assert!(world.frame_bridge.pending_parents.is_none());
}

#[test]
fn spawn_then_reparent_preserves_topo_across_grow() {
    use alchemy_protocol::SceneEntry;
    let mut world = test_world();
    world.ensure_topo_len();
    let parent = world.boxes.entity_ids[0];
    let child = *world.meshes.first().unwrap();
    world.queue_live_reparent(child, parent).unwrap();
    world.step();
    let child_row = world.entity_rows.get(&child).unwrap().row_id as usize;
    let parent_row = world.entity_rows.get(&parent).unwrap().row_id;
    assert_eq!(world.topo.parent_of[child_row], parent_row);

    let entry = SceneEntry {
        entity_id: 100,
        blake3: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        x: 0.0,
        y: 2.0,
        z: 0.0,
        half_extent: 0.0,
        flags: 0,
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        parent_entity_id: 0,
    };
    assert!(world.spawn_mesh_entry(&entry));
    world.step();
    // Creative parent must survive sheet grow + ensure_topo_len.
    let child_row = world.entity_rows.get(&child).unwrap().row_id as usize;
    assert_eq!(world.topo.parent_of[child_row], parent_row);
}

#[test]
fn pass_held_moves_to_other_slot_place_clears() {
    let mut world = test_world();
    for _ in 0..60 {
        world.step();
    }
    let id = 14u32;
    let (bx, by, bz) = world.box_pose(4).0;
    let (x0, y0, z0) = world.user_root_translation(0);
    world.teleport_user_root(1, (x0 + 0.5, y0, z0));
    world.apply_grab(0, true, id, (bx, by, bz));
    assert_eq!(world.grab_entity_id(0), Some(id));
    assert!(world.pass_held(0, 1));
    assert!(world.grab_entity_id(0).is_none());
    assert_eq!(world.grab_entity_id(1), Some(id));
    let holder1 = PhysicsWorld::user_root_entity_id(1);
    assert!(world.slot_graph().is_held_by(id, holder1));
    assert!(world.place_held(1));
    assert!(world.grab_entity_id(1).is_none());
    assert_eq!(world.slot_graph().parent(id), None);
}

#[test]
fn grab_ignores_non_box_entity() {
    let mut world = test_world();
    world.apply_grab(0, true, 1, (0.0, 1.0, 0.0));
    assert!(world.grab_entity_id(0).is_none());
}

#[test]
fn release_slot_clears_grab_and_resets_spawn() {
    let entries = demo_entries_for_test();
    let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, 10.0);
    project_demo_boxes(&mut world, &entries);
    for _ in 0..30 {
        world.step();
    }
    let id = 14u32;
    let (bx, by, bz) = world.box_pose(4).0;
    world.apply_grab(0, true, id, (bx, by, bz));
    assert_eq!(world.grab_entity_id(0), Some(id));
    let dt = 1.0 / 60.0;
    for _ in 0..60 {
        world.apply_user_intent(0, 1.0, 0.0, 0.0, dt);
        world.apply_grab(0, true, id, (bx + 1.0, by, bz));
        world.step();
    }
    world.release_slot(0);
    assert!(world.grab_entity_id(0).is_none());
    let (x, y, z) = world.user_root_translation(0);
    let (sx, sy, sz) = world.user_root_spawns[0];
    assert!((x - sx).abs() < 0.01 && (y - sy).abs() < 0.01 && (z - sz).abs() < 0.01);
}

#[test]
fn grab_no_steal_from_other_slot() {
    let mut world = test_world();
    for _ in 0..60 {
        world.step();
    }
    let id = 14u32;
    let (bx, by, bz) = world.box_pose(4).0;
    world.apply_grab(0, true, id, (bx, by, bz));
    world.apply_grab(1, true, id, (bx + 1.0, by, bz));
    assert!(world.grab_entity_id(1).is_none());
    assert_eq!(world.grab_entity_id(0), Some(id));
}

#[test]
fn grab_start_rejects_when_player_far() {
    let mut world = PhysicsWorld::from_entries(
        &demo_entries_for_test(),
        LocoMode::Noclip,
        crate::finite::MAX_GRAB_START_DISTANCE * 0.6,
    );
    let dt = 1.0 / 60.0;
    for _ in 0..120 {
        world.apply_user_intent(0, 1.0, 0.0, 0.0, dt);
        world.step();
    }
    let id = 14u32;
    let (bx, by, bz) = world.box_pose(4).0;
    let (ux, uy, uz) = world.user_root_translation(0);
    assert!(!crate::finite::within_grab_start_distance(
        (ux, uy, uz),
        (bx, by, bz)
    ));
    world.apply_grab(0, true, id, (bx, by, bz));
    assert!(world.grab_entity_id(0).is_none());
}

#[test]
fn grab_with_rot_applies_and_persists_across_both_backends() {
    let entries = demo_entries_for_test();
    for backend in [SimBackendKind::EpochXpbd, SimBackendKind::MvccXpbd] {
        let mut world = PhysicsWorld::from_entries_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            backend,
        )
        .expect("from_entries_with_backend");
        project_demo_boxes(&mut world, &entries);
        for _ in 0..10 {
            world.step();
        }
        let id = 14u32;
        let (bx, by, bz) = world.box_pose(4).0;
        let half_angle = std::f32::consts::FRAC_PI_4;
        let target_rot = [0.0, half_angle.sin(), 0.0, half_angle.cos()];
        world.apply_grab_with_rot(0, true, id, (bx, by, bz), target_rot);
        world.step();
        let got = world.box_pose(4).1;
        for i in 0..4 {
            assert!(
                (got[i] - target_rot[i]).abs() < 1e-4,
                "backend={backend:?} rot[{i}] got={got:?} expected={target_rot:?}"
            );
        }
        // Releasing preserves the rotated orientation.
        world.apply_grab_with_rot(0, false, 0, (0.0, 0.0, 0.0), [0.0; 4]);
        world.step();
        let after_release = world.box_pose(4).1;
        for i in 0..4 {
            assert!(
                (after_release[i] - target_rot[i]).abs() < 1e-4,
                "backend={backend:?} after release rot[{i}] got={after_release:?}"
            );
        }
    }
}

#[test]
fn spawn_mesh_entry_adds_second_mesh() {
    let mut world = PhysicsWorld::from_entries(
        &demo_entries_for_test(),
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
    );
    let before = world.mesh_entity_ids().count();
    let entry = SceneEntry {
        entity_id: 100,
        blake3: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        x: 1.0,
        y: 2.0,
        z: 3.0,
        half_extent: 0.0,
        flags: 0,
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        parent_entity_id: 0,
    };
    assert!(world.spawn_mesh_entry(&entry));
    assert_eq!(world.mesh_entity_ids().count(), before + 1);
    assert!(world.mesh_pose_for(100).is_some());
    assert!(!world.spawn_mesh_entry(&entry));
    assert_eq!(world.mesh_entity_ids().count(), before + 1);
    assert!(world.despawn_mesh_entity(100));
    assert_eq!(world.mesh_entity_ids().count(), before);
    assert!(world.mesh_pose_for(100).is_none());
    assert!(!world.despawn_mesh_entity(100));
}

/// x0110: overlay Failed 補償 — XPBD 除去後に sparse が live のままなら mesh を戻し、
/// SceneStore live 集合と EpochSheet（mesh ids）の存在が一致する。
#[test]
fn despawn_failed_physics_restore_aligns_store_and_sheet_existence() {
    use crate::live_edit::LiveEditLedger;
    use std::collections::HashSet;

    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(100, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));

    let entry = SceneEntry {
        entity_id: 100,
        blake3: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        x: 1.0,
        y: 2.0,
        z: 3.0,
        half_extent: 0.0,
        flags: 0,
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        parent_entity_id: 0,
    };
    let mut world = PhysicsWorld::from_entries(
        &demo_entries_for_test(),
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
    );
    assert!(world.spawn_mesh_entry(&entry));
    // prepare snapshots compensate_entry before overlay DELETE; shared then drops the row.
    let compensate_entry = entry.clone();
    assert!(world.despawn_mesh_entity(100), "simulate apply XPBD remove");
    assert!(!world.mesh_entity_ids().any(|id| id == 100));

    // Sparse still live (Failed race) → restore from snapshot (not shared).
    assert!(led.contains_entity(100));
    assert!(LiveEditLedger::despawn_failed_needs_physics_restore(
        true,
        led.contains_entity(100)
    ));
    assert!(world.spawn_mesh_entry(&compensate_entry));

    let store_live: HashSet<u32> = led
        .entity_ids()
        .iter()
        .copied()
        .filter(|&id| led.contains_entity(id))
        .collect();
    let sheet_ids: HashSet<u32> = world.mesh_entity_ids().collect();
    assert!(
        store_live.contains(&100) && sheet_ids.contains(&100),
        "after Failed compensate, entity must exist in both SceneStore and EpochSheet meshes"
    );
    assert_eq!(
        store_live.contains(&100),
        sheet_ids.contains(&100),
        "existence bit for entity 100 must match"
    );
}

#[test]
fn grab_hold_far_aim_does_not_teleport_beyond_budget() {
    let mut world = test_world();
    for _ in 0..120 {
        world.step();
    }
    let id = 14u32;
    let (bx, by, bz) = world.box_pose(4).0;
    let (ux0, uy0, uz0) = world.user_root_translation(0);
    world.apply_grab(0, true, id, (bx, by, bz));
    assert_eq!(world.grab_entity_id(0), Some(id));
    let far = (ux0 + 1e6, uy0, uz0);
    for _ in 0..10 {
        world.apply_grab(0, true, id, far);
        world.step();
    }
    let (x, y, z) = world.box_pose(4).0;
    let (ux, uy, uz) = world.user_root_translation(0);
    let dx = x - ux;
    let dy = y - uy;
    let dz = z - uz;
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    let max = crate::finite::MAX_GRAB_START_DISTANCE;
    assert!(
        dist <= 2.0 * max + 0.05,
        "box teleported too far: dist={dist} pos=({x},{y},{z}) root=({ux},{uy},{uz})"
    );
    assert!(x.is_finite() && y.is_finite() && z.is_finite());
    assert!(
        dx > 0.0,
        "far +X aim should keep box on +X side of root, dx={dx}"
    );
}

#[test]
fn grab_hold_opposite_aim_offset_clamp_keeps_two_max_budget() {
    let mut world = test_world();
    for _ in 0..120 {
        world.step();
    }
    let id = 14u32;
    let (bx, by, bz) = world.box_pose(4).0;
    let (ux, uy, uz) = world.user_root_translation(0);
    let vx = bx - ux;
    let vy = by - uy;
    let vz = bz - uz;
    let vlen = (vx * vx + vy * vy + vz * vz).sqrt();
    assert!(
        vlen > 0.05 && vlen < crate::finite::MAX_GRAB_START_DISTANCE,
        "need box inside start gate but not on root, vlen={vlen}"
    );
    let max = crate::finite::MAX_GRAB_START_DISTANCE;
    let inv = max / vlen;
    let aim0 = (ux - vx * inv, uy - vy * inv, uz - vz * inv);
    let raw_ox = bx - aim0.0;
    let raw_oy = by - aim0.1;
    let raw_oz = bz - aim0.2;
    let raw_olen = (raw_ox * raw_ox + raw_oy * raw_oy + raw_oz * raw_oz).sqrt();
    assert!(
        raw_olen > max + 0.05,
        "fixture must exercise offset clamp: raw_olen={raw_olen} max={max}"
    );
    world.apply_grab(0, true, id, aim0);
    assert_eq!(world.grab_entity_id(0), Some(id));
    let far = (ux + vx * 1e6, uy + vy * 1e6, uz + vz * 1e6);
    for _ in 0..10 {
        world.apply_grab(0, true, id, far);
        world.step();
    }
    let (x, y, z) = world.box_pose(4).0;
    let (ux1, uy1, uz1) = world.user_root_translation(0);
    let dx = x - ux1;
    let dy = y - uy1;
    let dz = z - uz1;
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    assert!(x.is_finite() && y.is_finite() && z.is_finite());
    assert!(
        dist <= 2.0 * max + 0.05,
        "offset clamp regression? dist={dist} (>2·MAX) pos=({x},{y},{z}) root=({ux1},{uy1},{uz1})"
    );
    assert!(
        dist > max,
        "expected stacked aim+offset near outer shell, dist={dist}"
    );
    let along = dx * vx + dy * vy + dz * vz;
    assert!(along > 0.0, "box should remain on the box side of root");
}

#[test]
fn huge_move_magnitude_does_not_teleport() {
    let mut world = test_world();
    let (x0, y0, z0) = world.user_root_translation(0);
    let dt = 1.0 / 60.0;
    world.apply_user_intent(0, 1e30, 0.0, 0.0, dt);
    world.step();
    let (x1, y1, z1) = world.user_root_translation(0);
    let dx = (x1 - x0).abs();
    // s-694: host clamps move_* to MAX_MOVE_MAGNITUDE (2.0), then * move_speed * dt.
    let max_step = DEFAULT_MOVE_SPEED * crate::finite::MAX_MOVE_MAGNITUDE * dt;
    assert!(
        dx < max_step * 1.1,
        "expected clamped step, dx={dx} max≈{max_step} from ({x0},{y0},{z0}) to ({x1},{y1},{z1})"
    );
    assert!(
        dx > max_step * 0.9,
        "huge intent should still apply full clamped speed, dx={dx} max≈{max_step}"
    );
}

#[test]
fn xpbd_rows_are_dynamic_for_mesh() {
    let world = test_world();
    let mesh_id = world.mesh_entity_id().unwrap();
    let row = world.entity_row(mesh_id).unwrap().row_id as usize;
    let sheet = world.snapshots().load_curr();
    assert!(sheet.readiness[row].contains(ReadinessMask::DYNAMIC));
    assert!(sheet.world_transforms[row].inv_mass > 0.0);
}

#[test]
fn tick_keeps_prev_curr_distinct_while_falling() {
    let mut world = test_world();
    let mesh_id = world.mesh_entity_id().unwrap();
    let row = world.entity_row(mesh_id).unwrap().row_id as usize;
    for _ in 0..30 {
        world.step();
    }
    let prev = world.snapshots().load_prev().world_transforms[row].position;
    let curr = world.snapshots().load_curr().world_transforms[row].position;
    assert_ne!(prev, curr, "falling mesh should publish distinct Prev/Curr");
}

#[test]
fn mesh_stays_finite_under_intent_pressure() {
    let mut world = PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 10.0);
    let mesh_id = world.mesh_entity_id().unwrap();
    let row = world.entity_row(mesh_id).unwrap().row_id as usize;
    let dt = 1.0 / 60.0;
    for i in 0..3600 {
        world.apply_user_intent(0, 1.0, 0.5, -0.25, dt);
        world.step();
        let p = world.world.curr.world_transforms[row].position;
        let d = world.world.curr.world_transforms[row].frame_delta_xyz;
        assert!(
            p.iter().all(|v| v.is_finite()) && d.iter().all(|v| v.is_finite()),
            "mesh non-finite at step {i}: pos={p:?} delta={d:?}"
        );
    }
    let (ux, uy, uz) = world.user_root_translation(0);
    assert!(ux.is_finite() && uy.is_finite() && uz.is_finite());
    assert!(
        ux.abs() > 1.0,
        "Intent must actually translate user_root, got ({ux},{uy},{uz})"
    );
}

#[test]
fn mesh_stays_finite_idle_long_run() {
    for substeps in [1u32, 4, 8] {
        let mut world = test_world();
        world.world.substeps = substeps;
        let mesh_id = world.mesh_entity_id().unwrap();
        let row = world.entity_row(mesh_id).unwrap().row_id as usize;
        let mut prev_dx = world.world.curr.world_transforms[row].frame_delta_xyz[0];
        for i in 0..600 {
            world.step();
            let p = world.world.curr.world_transforms[row].position;
            let d = world.world.curr.world_transforms[row].frame_delta_xyz;
            assert!(
                p.iter().all(|v| v.is_finite()) && d.iter().all(|v| v.is_finite()),
                "mesh non-finite at idle step {i} substeps={substeps}: pos={p:?} delta={d:?}"
            );
            // Any |dx| growth toward ×substeps is the handoff bug; allow mild noise only.
            if prev_dx.abs() > 1e-6 && d[0].abs() > 1e-6 {
                let ratio = (d[0] / prev_dx).abs();
                assert!(
                        ratio < 1.5,
                        "frame_delta amplified at step {i} substeps={substeps}: ratio={ratio} prev={prev_dx} next={}",
                        d[0]
                    );
            }
            assert!(
                p[0].abs() < 50.0 && p[2].abs() < 50.0,
                "horizontal explode step {i} substeps={substeps}: pos={p:?}"
            );
            prev_dx = d[0];
        }
    }
}

#[test]
fn sanitize_non_finite_zeros_frame_delta_not_origin_minus_start() {
    let mut world = test_world();
    let mesh_id = world.mesh_entity_id().unwrap();
    let row = world.entity_row(mesh_id).unwrap().row_id as usize;
    // Pre-explode start pose far from origin; Inf end must not become delta≈-start.
    {
        let xf = &mut world.world.curr.world_transforms[row];
        xf.position = [12.0, 3.0, -8.0];
        xf.frame_delta_xyz = [0.5, 0.0, -0.25];
        let mask = world.world.curr.readiness[row];
        world.world.curr.readiness[row] = mask.without_bits(ReadinessMask::SLEEPING);
    }
    world.world.prev.world_transforms[row] = world.world.curr.world_transforms[row];
    world.world.curr.world_transforms[row].position = [f64::INFINITY, 0.25, f64::INFINITY];
    world.step();
    let xf = &world.world.curr.world_transforms[row];
    assert!(
        xf.is_finite(),
        "sanitize must restore finite pose, got pos={:?} delta={:?}",
        xf.position,
        xf.frame_delta_xyz
    );
    assert_eq!(
        xf.frame_delta_xyz,
        [0.0, 0.0, 0.0],
        "sanitized row must keep delta 0 (not origin - start)"
    );
    assert!(
        world.sanitize_scratch.contains(&(row as u32)),
        "sanitize_scratch must record the row for write_frame_deltas"
    );
    let support = PHYS_BALL_RADIUS as f64;
    assert!(
        (xf.position[0] - 0.0).abs() < 1e-9
            && (xf.position[1] - support).abs() < 1e-9
            && (xf.position[2] - 0.0).abs() < 1e-9,
        "expected ground support at origin, got {:?}",
        xf.position
    );
    // Next tick must not re-launch from a huge handoff delta.
    world.step();
    let xf2 = &world.world.curr.world_transforms[row];
    assert!(
        xf2.is_finite(),
        "post-sanitize tick must stay finite: {:?}",
        xf2.position
    );
    assert!(
        xf2.position[0].abs() < 1.0 && xf2.position[2].abs() < 1.0,
        "post-sanitize must not fly away, got {:?}",
        xf2.position
    );
}

#[test]
fn host_body_body_contacts_separate_overlapping_boxes() {
    // P1-2 host: LBVH inequality contacts on (x00ad); boxes must not stay overlapping.
    // Uses legacy Manifest boxes (without AVBD RigidBody) so the XPBD LBVH contact path itself is exercised.
    let mut world = PhysicsWorld::from_entries(
        &legacy_demo_entries_for_test(),
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
    );
    world.world.gravity = [0.0, 0.0, 0.0];
    assert_eq!(world.backend(), SimBackendKind::EpochXpbd);

    let id0 = world.boxes.entity_ids[0];
    let id1 = world.boxes.entity_ids[1];
    let r0 = world.entity_row(id0).unwrap().row_id as usize;
    let r1 = world.entity_row(id1).unwrap().row_id as usize;
    let half = world.boxes.half_extents[0];
    for &row in &[r0, r1] {
        let mask = world.world.curr.readiness[row];
        world.world.curr.readiness[row] = mask
            .with_bits(ReadinessMask::DYNAMIC)
            .without_bits(ReadinessMask::SLEEPING | ReadinessMask::GRABBED);
        world.world.curr.world_transforms[row].inv_mass = 1.0;
        world.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
    }
    world.world.curr.world_transforms[r0].position = [-0.1, 1.0, 0.0];
    world.world.curr.world_transforms[r1].position = [0.1, 1.0, 0.0];

    for _ in 0..40 {
        world.step();
    }

    let a = world.world.curr.world_transforms[r0].position;
    let b = world.world.curr.world_transforms[r1].position;
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    let radius = (3.0_f64 * (half as f64).powi(2)).sqrt();
    let min_sep = 2.0 * radius;
    assert!(
        dist + 1e-3 >= min_sep,
        "host boxes still overlapping: dist={dist} min_sep={min_sep} a={a:?} b={b:?}"
    );
    assert!(a.iter().chain(b.iter()).all(|v| v.is_finite()));
}

fn test_world_mvcc() -> PhysicsWorld {
    let entries = demo_entries_for_test();
    let mut world = PhysicsWorld::from_entries_with_backend(
        &entries,
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        SimBackendKind::MvccXpbd,
    )
    .expect("demo scene fits one MVCC page");
    project_demo_boxes(&mut world, &entries);
    world
}

#[test]
fn dirty_survives_skipped_net_tick() {
    // x00b1: OR across skipped net ticks; pack detaches sent bits; fail restores.
    let mut world = test_world_mvcc();
    for _ in 0..20 {
        world.step();
    }
    let mut poses = Vec::new();
    let occupied = [Some("alice".into())];
    // Settle may leave unoccupied-root bits; force-clear for a clean baseline.
    let _ = world.fill_wire_dirty_poses(&occupied, 1, &mut poses);
    world.clear_all_wire_dirty_for_test();
    assert_eq!(world.wire_dirty_active_count_for_test(), 0);

    world.apply_user_intent(0, 1.0, 0.0, 0.0, 1.0 / 60.0);
    world.step();
    let after_intent = world.wire_dirty_active_count_for_test();
    assert!(after_intent > 0, "Intent + step must leave wire dirty bits");

    world.step();
    assert!(
        world.wire_dirty_active_count_for_test() >= after_intent,
        "skipped net tick must not drop accumulated dirty"
    );

    let inflight = world
        .fill_wire_dirty_poses(&occupied, 1, &mut poses)
        .expect("dirty pack should detach bits");
    assert!(
        !poses.is_empty(),
        "dirty from skipped ticks must appear on next extract"
    );
    assert!(
        poses
            .iter()
            .any(|(id, _)| *id == PhysicsWorld::user_root_entity_id(0)),
        "user_root Intent dirty must be in extract: {poses:?}"
    );
    let acc = world.wire_dirty_mask_for_test().expect("mask");
    for (a, i) in acc.iter().zip(inflight.iter()) {
        assert_eq!(
            *a & *i,
            0,
            "emitted inflight bits must be detached from acc"
        );
    }
    // Filtered leftovers (e.g. unoccupied roots) may remain — that is intentional.
    world.restore_wire_dirty_inflight_bits(std::iter::once(inflight));
    let acc2 = world.wire_dirty_mask_for_test().expect("mask");
    for (a, i) in acc2.iter().zip(inflight.iter()) {
        assert_eq!(*a & *i, *i, "empty/fail restore must OR inflight back");
    }
}

#[test]
fn epoch_backend_has_no_wire_dirty() {
    let world = test_world();
    assert!(!world.uses_wire_dirty());
    assert_eq!(world.wire_dirty_active_count_for_test(), 0);
}

#[test]
fn mvcc_backend_steps_and_rejects_nan_ingest() {
    let mut world = test_world_mvcc();
    assert_eq!(world.backend(), SimBackendKind::MvccXpbd);
    assert!(world.mvcc_page().is_some());
    assert!(world.uses_wire_dirty());

    for _ in 0..30 {
        world.step();
    }
    let (x, y, z) = world.moving_translation();
    assert!(
        x.is_finite() && y.is_finite() && z.is_finite(),
        "mvcc_xpbd mesh must stay finite ({x},{y},{z})"
    );

    let page = world.mvcc_page().unwrap();
    assert!(
        page.active_mask.iter().any(|&w| w != 0),
        "mvcc page should have active entities after step"
    );

    let nan = KinematicPoseF32::xyz_quat(f32::NAN, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0);
    assert!(
        !world.try_ingest_mvcc_kinematic_for_test(0, nan),
        "NaN kinematic ingest must be rejected"
    );
}

#[test]
fn mvcc_backend_body_body_contacts_separate_boxes() {
    // Uses legacy Manifest boxes (without AVBD RigidBody) so the MVCC XPBD LBVH contact path itself is exercised.
    let mut world = PhysicsWorld::from_entries_with_backend(
        &legacy_demo_entries_for_test(),
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        SimBackendKind::MvccXpbd,
    )
    .expect("legacy demo scene fits one MVCC page");
    world.world.gravity = [0.0, 0.0, 0.0];
    if let Some(mvcc) = world.mvcc.as_mut() {
        mvcc.adapter.set_gravity([0.0, 0.0, 0.0]);
    }

    let id0 = world.boxes.entity_ids[0];
    let id1 = world.boxes.entity_ids[1];
    let r0 = world.entity_row(id0).unwrap().row_id as usize;
    let r1 = world.entity_row(id1).unwrap().row_id as usize;
    let half = world.boxes.half_extents[0];
    for &row in &[r0, r1] {
        let mask = world.world.curr.readiness[row];
        world.world.curr.readiness[row] = mask
            .with_bits(ReadinessMask::DYNAMIC)
            .without_bits(ReadinessMask::SLEEPING | ReadinessMask::GRABBED);
        world.world.curr.world_transforms[row].inv_mass = 1.0;
        world.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
    }
    world.world.curr.world_transforms[r0].position = [-0.1, 1.0, 0.0];
    world.world.curr.world_transforms[r1].position = [0.1, 1.0, 0.0];

    for _ in 0..40 {
        world.step();
    }

    let a = world.world.curr.world_transforms[r0].position;
    let b = world.world.curr.world_transforms[r1].position;
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    let radius = (3.0_f64 * (half as f64).powi(2)).sqrt();
    let min_sep = 2.0 * radius;
    assert!(
        dist + 1e-3 >= min_sep,
        "mvcc host boxes still overlapping: dist={dist} min_sep={min_sep}"
    );
}

#[test]
fn mvcc_ground_contact_tick_zeros_frame_delta() {
    let mut world = PhysicsWorld::from_entries_with_backend(
        &demo_entries_for_test(),
        LocoMode::Walk,
        DEFAULT_MOVE_SPEED,
        SimBackendKind::MvccXpbd,
    )
    .unwrap();
    let mesh_id = world.mesh_entity_id().unwrap();
    let row = world.entity_row(mesh_id).unwrap().row_id as usize;
    let min_y = GROUND_Y + PHYS_BALL_RADIUS as f64;
    {
        let xf = &mut world.world.curr.world_transforms[row];
        xf.position = [0.0, min_y + 0.02, 0.0];
        xf.frame_delta_xyz = [0.1 * DEFAULT_DT as f32, -1.0, 0.05 * DEFAULT_DT as f32];
        let mask = world.world.curr.readiness[row];
        world.world.curr.readiness[row] = mask.without_bits(ReadinessMask::SLEEPING);
    }
    world.step();
    let y_after = world.world.curr.world_transforms[row].position[1];
    let d = world.world.curr.world_transforms[row].frame_delta_xyz;
    assert!(
        (y_after - min_y).abs() < 1e-9,
        "mvcc contact tick must clamp to ground, y_after={y_after}"
    );
    assert!(
        world.ground_scratch.contains(&(row as u32)),
        "mvcc contact tick must mark row grounded"
    );
    assert!(
        d[0].abs() <= 1e-6 && d[1].abs() <= 1e-6 && d[2].abs() <= 1e-6,
        "mvcc contact tick frame_delta must be 0, got {d:?}"
    );
}

#[test]
fn mvcc_grab_hold_follows_aim_then_drops() {
    let mut world = test_world_mvcc();
    for _ in 0..120 {
        world.step();
    }
    let id = 14u32;
    let (bx, by, bz) = world.box_pose(4).0;
    let aim0 = (bx - 0.1, by, bz - 0.2);
    world.apply_grab(0, true, id, aim0);
    assert_eq!(world.grab_entity_id(0), Some(id));
    let row = world.entity_row(id).unwrap().row_id as usize;
    world.step();
    assert_eq!(
        world.mvcc_page().unwrap().holder_at(row),
        0,
        "page holder must mirror Grab slot 0"
    );
    let aim1 = (aim0.0 + 3.0, aim0.1 + 2.5, aim0.2);
    for _ in 0..10 {
        world.apply_grab(0, true, id, aim1);
        world.step();
    }
    let (x, y, z) = world.box_pose(4).0;
    assert!(
        (x - (bx + 3.0)).abs() < 0.05 && (y - (by + 2.5)).abs() < 0.05 && (z - bz).abs() < 0.05,
        "mvcc expected grab follow, got ({x},{y},{z})"
    );
    world.apply_grab(0, false, 0, aim1);
    assert!(world.grab_entity_id(0).is_none());
    world.step();
    assert_eq!(
        world.mvcc_page().unwrap().holder_at(row),
        NO_HOLDER,
        "release must clear page holder"
    );
}

#[test]
fn mvcc_page_holder_tracks_pass_held_slot() {
    let mut world = test_world_mvcc();
    for _ in 0..60 {
        world.step();
    }
    let id = 14u32;
    let (bx, by, bz) = world.box_pose(4).0;
    let (x0, y0, z0) = world.user_root_translation(0);
    world.teleport_user_root(1, (x0 + 0.5, y0, z0));
    world.apply_grab(0, true, id, (bx, by, bz));
    let row = world.entity_row(id).unwrap().row_id as usize;
    world.step();
    assert_eq!(world.mvcc_page().unwrap().holder_at(row), 0);
    assert!(world.pass_held(0, 1));
    world.step();
    assert_eq!(
        world.mvcc_page().unwrap().holder_at(row),
        1,
        "page holder must follow pass_held to slot 1"
    );
}

fn assert_worlds_bit_equal(a: &PhysicsWorld, b: &PhysicsWorld) {
    assert_eq!(a.entity_count(), b.entity_count());
    let mut ids: Vec<u32> = a.entity_rows.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        let ra = a.entity_row(id).unwrap().row_id as usize;
        let rb = b.entity_row(id).unwrap().row_id as usize;
        let xa = &a.world.curr.world_transforms[ra];
        let xb = &b.world.curr.world_transforms[rb];
        for i in 0..3 {
            assert_eq!(
                xa.position[i].to_bits(),
                xb.position[i].to_bits(),
                "pos mismatch entity={id} axis={i}"
            );
        }
        for i in 0..4 {
            assert_eq!(
                xa.rotation[i].to_bits(),
                xb.rotation[i].to_bits(),
                "rot mismatch entity={id} axis={i}"
            );
        }
        for i in 0..3 {
            assert_eq!(
                xa.frame_delta_xyz[i].to_bits(),
                xb.frame_delta_xyz[i].to_bits(),
                "delta mismatch entity={id} axis={i}"
            );
        }
        let ma = a.world.curr.readiness[ra];
        let mb = b.world.curr.readiness[rb];
        assert_eq!(
            ma.contains(ReadinessMask::SLEEPING),
            mb.contains(ReadinessMask::SLEEPING),
            "SLEEPING mismatch entity={id}"
        );
        assert_eq!(
            ma.contains(ReadinessMask::GRABBED),
            mb.contains(ReadinessMask::GRABBED),
            "GRABBED mismatch entity={id}"
        );
    }
}

fn planned_handover_continues_for(backend: SimBackendKind) {
    let entries = demo_entries_for_test();
    let mut old = PhysicsWorld::from_entries_with_backend(
        &entries,
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        backend,
    )
    .expect("old world");
    project_demo_boxes(&mut old, &entries);
    for _ in 0..90 {
        old.step();
    }
    // Grab a box so holder survives export/import.
    let id = old.boxes.entity_ids[0];
    let (bx, by, bz) = old.box_pose(0).0;
    old.apply_grab(0, true, id, (bx, by, bz));
    // Force SLEEPING on a non-held mesh so flags→readiness restore is covered.
    if let Some(mesh_id) = old.mesh_entity_id() {
        let row = old.entity_row(mesh_id).unwrap().row_id as usize;
        let mask = old.world.curr.readiness[row];
        old.world.curr.readiness[row] = mask.with_bits(ReadinessMask::SLEEPING);
    }
    old.step();
    let sim_tick = 91u64;
    let mut exported = old.export_sim_state("local", 1, 1, sim_tick, 45);
    let snap_store = demo_store_for_entries(&entries);
    exported.scene_snapshot = Some(
        alchemy_shared_sim::RoomSnapshot::from_scene_store(&snap_store, 0, 0, [0u8; 32]).to_proto(),
    );
    assert!(!exported.entities.is_empty());
    assert!(exported.entities.iter().any(|e| e.holder == 1));

    let key = alchemy_protocol::wire_crypto::generate_signing_key();
    let mut signed = exported.clone();
    alchemy_protocol::wire_crypto::sign_sim_state(&key, &mut signed);
    let plain = signed.encode_to_vec();
    let room_key = [0x42u8; 32];
    let env = alchemy_protocol::wire_aead::seal(
        &room_key,
        "local",
        0,
        alchemy_protocol::wire_aead::AeadKind::SimState,
        &plain,
    )
    .expect("seal");
    let opened = alchemy_protocol::wire_aead::open(
        &room_key,
        "local",
        0,
        alchemy_protocol::wire_aead::AeadKind::SimState,
        &env,
    )
    .expect("open");
    let decoded =
        alchemy_protocol::decode_limits::decode_sim_state_checked(&opened).expect("decode+limits");
    alchemy_protocol::wire_crypto::verify_sim_state(
        &alchemy_protocol::wire_crypto::public_key_bytes(&key),
        &decoded,
    )
    .expect("verify");
    assert!(alchemy_protocol::wire_crypto::sim_state_entities_finite(
        &decoded
    ));

    let mut resumed = PhysicsWorld::from_sim_state_with_backend(
        &entries,
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        backend,
        &decoded,
        SimStateImportKind::Planned,
    )
    .expect("resume");
    assert_eq!(resumed.grab_entity_id(0), Some(id));

    let mut control = PhysicsWorld::from_sim_state_with_backend(
        &entries,
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        backend,
        &decoded,
        SimStateImportKind::Planned,
    )
    .expect("control twin");

    for _ in 0..60 {
        resumed.step();
        control.step();
        old.step();
    }
    assert_worlds_bit_equal(&resumed, &control);
    // Same binary: non-AVBD rows stay bit-equal against the continuously stepped old host;
    // AVBD `rigid_body_rows` do not serialize solver warm-start caches in `SimState`, so
    // allow sub-millimeter (<1e-4) warm-start drift while keeping readiness identical.
    assert_eq!(resumed.entity_count(), old.entity_count());
    let mut ids: Vec<u32> = resumed.entity_rows.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        let ra = resumed.entity_row(id).unwrap().row_id as usize;
        let rb = old.entity_row(id).unwrap().row_id as usize;
        let xa = &resumed.world.curr.world_transforms[ra];
        let xb = &old.world.curr.world_transforms[rb];
        let resumed_is_rb = resumed.rigid_body_rows.contains(&(ra as u32));
        let old_is_rb = old.rigid_body_rows.contains(&(rb as u32));
        assert_eq!(
            resumed_is_rb, old_is_rb,
            "rigid_body_rows membership mismatch entity={id}"
        );
        if resumed_is_rb {
            for i in 0..3 {
                assert!(
                    (xa.position[i] - xb.position[i]).abs() < 1e-4,
                    "avbd pos drift entity={id} axis={i}: {} vs {}",
                    xa.position[i],
                    xb.position[i]
                );
            }
            for i in 0..4 {
                assert!(
                    (xa.rotation[i] - xb.rotation[i]).abs() < 1e-4,
                    "avbd rot drift entity={id} axis={i}: {} vs {}",
                    xa.rotation[i],
                    xb.rotation[i]
                );
            }
            assert_eq!(
                resumed.world.curr.readiness[ra], old.world.curr.readiness[rb],
                "avbd readiness mismatch entity={id}"
            );
        } else {
            for i in 0..3 {
                assert_eq!(
                    xa.position[i].to_bits(),
                    xb.position[i].to_bits(),
                    "pos mismatch entity={id} axis={i}"
                );
            }
            for i in 0..4 {
                assert_eq!(
                    xa.rotation[i].to_bits(),
                    xb.rotation[i].to_bits(),
                    "rot mismatch entity={id} axis={i}"
                );
            }
            for i in 0..3 {
                assert_eq!(
                    xa.frame_delta_xyz[i].to_bits(),
                    xb.frame_delta_xyz[i].to_bits(),
                    "delta mismatch entity={id} axis={i}"
                );
            }
            assert_eq!(
                resumed.world.curr.readiness[ra], old.world.curr.readiness[rb],
                "readiness mismatch entity={id}"
            );
        }
    }
}

#[test]
fn planned_handover_continues_trajectory_epoch() {
    planned_handover_continues_for(SimBackendKind::EpochXpbd);
}

#[test]
fn planned_handover_continues_trajectory_mvcc() {
    planned_handover_continues_for(SimBackendKind::MvccXpbd);
}

#[test]
fn sim_state_flags_zero_keeps_cold_readiness() {
    let entries = demo_entries_for_test();
    let mut old = PhysicsWorld::from_entries_with_backend(
        &entries,
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        SimBackendKind::EpochXpbd,
    )
    .expect("old");
    for _ in 0..30 {
        old.step();
    }
    let mesh_id = old.mesh_entity_id().expect("mesh");
    let row_before = old.entity_row(mesh_id).unwrap().row_id as usize;
    assert!(old.world.curr.readiness[row_before].contains(ReadinessMask::ALLOCATED));
    assert!(old.world.curr.readiness[row_before].is_ready(ReadinessMask::DYNAMIC));

    let mut crash_seed = old.export_sim_state("local", 1, 1, 30, 15);
    for e in &mut crash_seed.entities {
        e.flags = 0; // crash snapshot contract
        e.dx = 0.0;
        e.dy = 0.0;
        e.dz = 0.0;
    }
    let resumed = PhysicsWorld::from_sim_state_with_backend(
        &entries,
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        SimBackendKind::EpochXpbd,
        &crash_seed,
        SimStateImportKind::CrashPoseOnly,
    )
    .expect("resume");
    let row = resumed.entity_row(mesh_id).unwrap().row_id as usize;
    assert!(
        resumed.world.curr.readiness[row].contains(ReadinessMask::ALLOCATED),
        "flags==0 must not wipe ALLOCATED"
    );
    assert!(
        resumed.world.curr.readiness[row].is_ready(ReadinessMask::DYNAMIC),
        "flags==0 must not wipe DYNAMIC"
    );
    assert!(
        PhysicsWorld::from_sim_state_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            SimBackendKind::EpochXpbd,
            &crash_seed,
            SimStateImportKind::Planned,
        )
        .is_err(),
        "planned must reject all-zero flags"
    );

    // CrashPoseOnly must ignore non-zero wire flags (keep cold mask).
    let mut sneaky = crash_seed.clone();
    for e in &mut sneaky.entities {
        e.flags = ReadinessMask::SLEEPING as u32;
    }
    let resumed2 = PhysicsWorld::from_sim_state_with_backend(
        &entries,
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        SimBackendKind::EpochXpbd,
        &sneaky,
        SimStateImportKind::CrashPoseOnly,
    )
    .expect("crash ignores flags");
    let row2 = resumed2.entity_row(mesh_id).unwrap().row_id as usize;
    assert!(
        !resumed2.world.curr.readiness[row2].contains(ReadinessMask::SLEEPING),
        "CrashPoseOnly must not apply wire SLEEPING"
    );
    assert!(resumed2.world.curr.readiness[row2].is_ready(ReadinessMask::DYNAMIC));
}

#[test]
fn sim_state_restores_sleeping_readiness_flags() {
    let entries = demo_entries_for_test();
    let mut old = PhysicsWorld::from_entries_with_backend(
        &entries,
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        SimBackendKind::EpochXpbd,
    )
    .expect("old");
    let mesh_id = old.mesh_entity_id().expect("mesh");
    let row = old.entity_row(mesh_id).unwrap().row_id as usize;
    let mask = old.world.curr.readiness[row];
    old.world.curr.readiness[row] = mask.with_bits(ReadinessMask::SLEEPING);
    let exported = old.export_sim_state("local", 1, 1, 1, 0);
    let e = exported
        .entities
        .iter()
        .find(|e| e.id == mesh_id)
        .expect("mesh entity");
    assert_ne!(e.flags & (ReadinessMask::SLEEPING as u32), 0);

    let resumed = PhysicsWorld::from_sim_state_with_backend(
        &entries,
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        SimBackendKind::EpochXpbd,
        &exported,
        SimStateImportKind::Planned,
    )
    .expect("resume");
    let row2 = resumed.entity_row(mesh_id).unwrap().row_id as usize;
    assert!(
        resumed.world.curr.readiness[row2].contains(ReadinessMask::SLEEPING),
        "SLEEPING must survive sim_state roundtrip"
    );
}

#[test]
fn mvcc_rotation_only_grab_marks_wire_dirty_and_emits_rot() {
    let mut world = test_world_mvcc();
    for _ in 0..30 {
        world.step();
    }
    let id = 10u32;
    let (bx, by, bz) = world.box_pose(0).0;
    // Move user_root near box 0 and grab without changing position.
    world.teleport_user_root(0, (bx, by, bz + 1.0));
    world.apply_grab_with_rot(0, true, id, (bx, by, bz), [0.0, 0.0, 0.0, 1.0]);
    world.step();

    let occupied = [Some("alice".into())];
    let mut poses = Vec::new();
    let _ = world.fill_wire_dirty_poses(&occupied, 1, &mut poses);
    world.clear_all_wire_dirty_for_test();
    assert_eq!(world.wire_dirty_active_count_for_test(), 0);

    // Keep aim identical (zero position change), rotate 90 deg around +Y.
    let half = std::f32::consts::FRAC_PI_4;
    let target_rot = [0.0, half.sin(), 0.0, half.cos()];
    let (bx_now, by_now, bz_now) = world.box_pose(0).0;
    world.apply_grab_with_rot(0, true, id, (bx_now, by_now, bz_now), target_rot);
    world.step();

    poses.clear();
    let inflight = world
        .fill_wire_dirty_poses(&occupied, 1, &mut poses)
        .expect("rotation-only grab update must produce wire dirty");
    assert!(
        inflight.iter().any(|&w| w != 0),
        "inflight mask must be non-zero"
    );
    let (_, pose) = poses
        .iter()
        .find(|(eid, _)| *eid == id)
        .expect("rotated entity must be emitted in wire dirty poses");
    assert!(
        (pose.qy - f64::from(target_rot[1])).abs() < 1e-4
            && (pose.qw - f64::from(target_rot[3])).abs() < 1e-4,
        "emitted wire rotation must match target_rot, got ({}, {}, {}, {})",
        pose.qx,
        pose.qy,
        pose.qz,
        pose.qw
    );
}

#[test]
fn spawn_duplicate_subtree_clones_parent_child_boxes_with_offset() {
    let entries = alchemy_shared_sim::demo::demo_scene_entries();
    let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
    project_demo_boxes(&mut world, &entries);
    let parent = world.boxes.entity_ids[0];
    let child = world.boxes.entity_ids[1];
    world.queue_live_reparent(child, parent).expect("reparent");
    world.step();

    let p_row = world.entity_row(parent).unwrap().row_id as usize;
    let c_row = world.entity_row(child).unwrap().row_id as usize;
    let orig_p_pos = world.world.curr.world_transforms[p_row].position;
    let orig_c_pos = world.world.curr.world_transforms[c_row].position;

    let mut store = alchemy_shared_sim::SceneStore::new();
    assert!(store.seed_node(parent, None));
    assert!(store.seed_node(child, Some(parent)));
    let prefab = alchemy_shared_sim::export_subtree_prefab(&store, parent).unwrap();
    let mut next_e = 500u32;
    let mut next_c = 1u64;
    let plan = alchemy_shared_sim::remap_subtree_prefab(
        &prefab,
        None,
        || {
            let id = next_e;
            next_e += 1;
            Some(id)
        },
        || {
            let cid = next_c;
            next_c += 1;
            Some(cid)
        },
        alchemy_shared_sim::ExternalRefPolicy::Keep,
        alchemy_shared_sim::OpTimestamp::new(5, 1),
    )
    .unwrap();

    // Offset far enough from the 3x3 demo grid so XPBD body-body contact does not shove them.
    let offset = [4.0, 0.25, -4.0];
    world
        .spawn_duplicate_subtree(&plan, offset)
        .expect("spawn duplicate");
    world.step();

    let new_parent = plan.remap.entity_map[0].1;
    let new_child = plan.remap.entity_map[1].1;
    let np_row = world.entity_row(new_parent).unwrap().row_id as usize;
    let nc_row = world.entity_row(new_child).unwrap().row_id as usize;
    assert_eq!(world.topo.parent_of[nc_row], np_row as u32);
    let new_p_pos = world.world.curr.world_transforms[np_row].position;
    let new_c_pos = world.world.curr.world_transforms[nc_row].position;
    assert!((new_p_pos[0] - (orig_p_pos[0] + offset[0])).abs() < 1e-2);
    assert!((new_p_pos[2] - (orig_p_pos[2] + offset[2])).abs() < 1e-2);
    assert!((new_c_pos[0] - (orig_c_pos[0] + offset[0])).abs() < 1e-2);
    assert!((new_c_pos[2] - (orig_c_pos[2] + offset[2])).abs() < 1e-2);

    // Rollback removes duplicated boxes cleanly without corrupting originals.
    world.rollback_duplicate_entities(&plan.remap.entity_map);
    assert!(world.entity_row(new_parent).is_none());
    assert!(world.entity_row(new_child).is_none());
    assert!(world.entity_row(parent).is_some());
    assert!(world.entity_row(child).is_some());
}

#[test]
fn same_tick_reparent_then_duplicate_succeeds() {
    let entries = alchemy_shared_sim::demo::demo_scene_entries();
    let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
    project_demo_boxes(&mut world, &entries);
    let parent = world.boxes.entity_ids[0];
    let child = world.boxes.entity_ids[1];
    let other = world.boxes.entity_ids[2];

    // Queue a Reparent in the same tick BEFORE Duplicate grows the sheet.
    world
        .queue_live_reparent(other, parent)
        .expect("reparent 1");

    let mut store = alchemy_shared_sim::SceneStore::new();
    assert!(store.seed_node(parent, None));
    assert!(store.seed_node(child, Some(parent)));
    let prefab = alchemy_shared_sim::export_subtree_prefab(&store, parent).unwrap();
    let mut next_e = 600u32;
    let mut next_c = 1u64;
    let plan = alchemy_shared_sim::remap_subtree_prefab(
        &prefab,
        None,
        || {
            let id = next_e;
            next_e += 1;
            Some(id)
        },
        || {
            let cid = next_c;
            next_c += 1;
            Some(cid)
        },
        alchemy_shared_sim::ExternalRefPolicy::Keep,
        alchemy_shared_sim::OpTimestamp::new(5, 1),
    )
    .unwrap();

    world
        .spawn_duplicate_subtree(&plan, [4.0, 0.0, -4.0])
        .expect("duplicate after same-tick reparent must succeed");
    world.step();

    let new_parent = plan.remap.entity_map[0].1;
    let new_child = plan.remap.entity_map[1].1;
    let np_row = world.entity_row(new_parent).unwrap().row_id as usize;
    let nc_row = world.entity_row(new_child).unwrap().row_id as usize;
    let p_row = world.entity_row(parent).unwrap().row_id as usize;
    let o_row = world.entity_row(other).unwrap().row_id as usize;
    assert_eq!(world.topo.parent_of[o_row], p_row as u32);
    assert_eq!(world.topo.parent_of[nc_row], np_row as u32);
}

#[test]
fn planned_handover_restores_duplicated_box_and_mesh_subtree_and_ledger() {
    use crate::live_edit::LiveEditLedger;

    let mesh_hex = "ab".repeat(32);
    let mut entries = vec![
        SceneEntry {
            entity_id: alchemy_protocol::USER_ROOT_ENTITY_FIRST,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            ..Default::default()
        },
        SceneEntry {
            entity_id: 10,
            half_extent: 0.3,
            flags: alchemy_protocol::SCENE_FLAG_GRABBABLE,
            x: 1.0,
            y: 1.0,
            z: 0.0,
            a: 1.0,
            r: 0.2,
            g: 0.8,
            b: 0.3,
            ..Default::default()
        },
        SceneEntry {
            entity_id: 11,
            parent_entity_id: 10,
            blake3: mesh_hex.clone(),
            x: 3.0,
            y: 1.0,
            z: 0.0,
            a: 1.0,
            r: 0.9,
            g: 0.9,
            b: 0.9,
            ..Default::default()
        },
        SceneEntry {
            entity_id: 12,
            half_extent: 0.4,
            flags: alchemy_protocol::SCENE_FLAG_GRABBABLE,
            x: -2.0,
            y: 1.0,
            z: 0.0,
            a: 1.0,
            r: 0.5,
            g: 0.5,
            b: 0.5,
            ..Default::default()
        },
    ];
    // Ensure deterministic order.
    entries.sort_by_key(|e| e.entity_id);

    let mut old_world = PhysicsWorld::from_entries_with_backend(
        &entries,
        LocoMode::Noclip,
        4.0,
        SimBackendKind::default(),
    )
    .unwrap();
    let mut old_led = LiveEditLedger::default();
    for e in &entries {
        assert!(old_led.note_spawn_entry(e));
    }
    assert!(old_led
        .apply_attach_component(10, 50, alchemy_shared_sim::ComponentKind::Light)
        .is_success());

    let plan = old_led
        .prepare_duplicate_subtree(10, 12)
        .expect("duplicate plan");
    let new_box = plan.remap.entity_map[0].1;
    let new_mesh = plan.remap.entity_map[1].1;
    old_world
        .spawn_duplicate_subtree(&plan, [3.0, 0.0, -2.0])
        .expect("spawn duplicate");
    // Live edits before handover:
    // 1) despawn canonical box 12
    assert!(matches!(
        old_led.note_live_despawn(12),
        crate::live_edit::NoteLiveDespawn::Trashed { .. }
    ));
    assert!(old_world.despawn_mesh_entity(12));
    // 2) un-parent canonical mesh 11 back to world root (0)
    assert!(old_led.apply_reparent(11, 0).is_success());
    assert!(old_world.queue_live_reparent(11, 0).is_ok());
    // 3) live-edit canonical box 10 color and clear grabbable flag
    assert!(old_led
        .apply_set_field(
            10,
            alchemy_protocol::edit_field_id::COLOR_RGBA,
            alchemy_shared_sim::PropValue::F32x4([0.9, 0.1, 0.2, 1.0]),
        )
        .is_success());
    assert!(old_led
        .apply_set_field(
            10,
            alchemy_protocol::edit_field_id::FLAGS,
            alchemy_shared_sim::PropValue::U32(0),
        )
        .is_success());
    old_world.step();

    let mut exported = old_world.export_sim_state("local", 1, old_led.tip, 1, 1);
    let mut proto_snap = old_led.room_snapshot().to_proto();
    proto_snap.duplicate_origins = old_led.export_duplicate_origins();
    exported.scene_snapshot = Some(proto_snap);

    // New host boots from canonical `entries` (duplicates not yet Saved) + `SimState`.
    let mut resumed_world = PhysicsWorld::from_sim_state_with_backend(
        &entries,
        LocoMode::Noclip,
        4.0,
        SimBackendKind::default(),
        &exported,
        SimStateImportKind::Planned,
    )
    .expect("handover resume must materialize duplicated entities");
    resumed_world.step();

    // Both duplicated box (with grabbable + half_extent) and mesh exist in resumed physics.
    assert!(resumed_world.entity_row(new_box).is_some());
    assert!(resumed_world.entity_row(new_mesh).is_some());
    // Trashed canonical box 12 must NOT resurrect in resumed physics.
    assert!(resumed_world.entity_row(12).is_none());
    let box_idx = resumed_world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == new_box)
        .expect("duplicated box materialized in boxes");
    assert!((resumed_world.boxes.half_extents[box_idx] - 0.3).abs() < 1e-6);
    assert!(resumed_world.boxes.grabbable[box_idx]);
    assert!(resumed_world.meshes.contains(&new_mesh));

    // Live-edited canonical box 10 color and cleared grabbable flag survived handover.
    let src_box_idx = resumed_world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == 10)
        .expect("canonical box 10");
    assert!(!resumed_world.boxes.grabbable[src_box_idx]);
    assert!((resumed_world.color_for(10).0 - 0.9).abs() < 1e-6);

    // Parent-child topology restored (duplicate child under duplicate box; mesh 11 at root).
    let nb_row = resumed_world.entity_row(new_box).unwrap().row_id as usize;
    let nm_row = resumed_world.entity_row(new_mesh).unwrap().row_id as usize;
    let m11_row = resumed_world.entity_row(11).unwrap().row_id as usize;
    assert_eq!(resumed_world.topo.parent_of[nm_row], nb_row as u32);
    assert_eq!(resumed_world.topo.parent_of[m11_row], u32::MAX);

    // Resumed LiveEditLedger keeps duplicate provenance, pending_despawns, and components.
    let mut resumed_led = LiveEditLedger::default();
    let canonical_ids: std::collections::HashSet<u32> =
        entries.iter().map(|e| e.entity_id).collect();
    let proto = exported.scene_snapshot.as_ref().unwrap();
    let snap = alchemy_shared_sim::RoomSnapshot::from_proto(proto);
    resumed_led.restore_from_sim_state(
        &snap,
        &proto.duplicate_origins,
        &canonical_ids,
        &exported.entities,
    );
    assert_eq!(resumed_led.duplicate_source_of(new_box), Some(10));
    assert_eq!(resumed_led.duplicate_source_of(new_mesh), Some(11));
    assert!(resumed_led.pending_despawns.contains(&12));
    assert!((resumed_led.half_extent_of(new_box) - 0.3).abs() < 1e-6);
    assert!(resumed_led
        .export_component_records()
        .iter()
        .any(|c| c.owner_entity_id == new_box));
}

#[test]
fn s14_grab_gated_refuses_fresh_start_when_disallowed_and_keeps_active_hold() {
    let mut world = test_world();
    let box_id = 14u32;
    let (bx, by, bz) = world.box_pose(4).0;
    let aim = (bx - 0.1, by, bz - 0.2);

    // Fresh grab blocked when `allow_start = false` (peer holds SoftLease).
    world.apply_grab_with_rot_gated(0, true, box_id, aim, [0.0; 4], false);
    assert_eq!(world.grab_entity_id(0), None);

    // Fresh grab succeeds when `allow_start = true`.
    world.apply_grab_with_rot_gated(0, true, box_id, aim, [0.0; 4], true);
    assert_eq!(world.grab_entity_id(0), Some(box_id));

    // Active grab continues even if `allow_start` is false on subsequent ticks.
    world.apply_grab_with_rot_gated(0, true, box_id, aim, [0.0; 4], false);
    assert_eq!(world.grab_entity_id(0), Some(box_id));

    // Explicit fail-closed release clears grab without resetting user root.
    world.release_grab_for_slot(0);
    assert_eq!(world.grab_entity_id(0), None);
}

/// s-772: ObjectRoot + Grabbable + SphereCollider promotes to Ring 2 `ColliderShape::SPHERE`,
/// tracks Radius edits, supports Grab movement, demotes cleanly on Detach, and survives
/// RoomSnapshot Late Join roundtrip.
#[test]
fn s772_sphere_collider_promotes_sphere_shape_supports_radius_edit_grab_detach_and_snapshot() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{
        ColliderShape, ComponentKind, CrdtOp, OpTimestamp, PropValue, RoomSnapshot, SceneStore,
    };

    let mut world = test_world();
    let root = 9772u32;
    let col_node = 9773u32;
    for (eid, parent) in [(root, 0u32), (col_node, root)] {
        world
            .spawn_created_node(
                eid,
                parent,
                [0.0, 1.5, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .expect("spawn empty node");
    }

    let mut store = SceneStore::new();
    assert!(store.seed_node(root, None));
    assert!(store.seed_node(col_node, Some(root)));
    for (lamport, cid, owner, kind) in [
        (1, 101u64, root, ComponentKind::ObjectRoot),
        (2, 102, root, ComponentKind::Grabbable),
        (3, 103, col_node, ComponentKind::SphereCollider),
        (4, 104, col_node, ComponentKind::SphereMesh),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(lamport, 0),
                component_id: cid,
                owner,
                kind,
            })
            .is_success());
    }

    // Initial promote: ObjectRoot becomes grabbable with Ring 2 ColliderShape::SPHERE (r = 0.5).
    world.sync_procedural_box_projection(&store);
    assert!(!world.empty_node_entity_ids().contains(&root));
    let root_row = world.entity_row(root).expect("root row").row_id as usize;
    assert_eq!(
        world.world.curr.colliders[root_row],
        ColliderShape::sphere(0.5)
    );
    let box_idx = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == root)
        .expect("ObjectRoot promoted");
    assert!(world.boxes.grabbable[box_idx]);
    assert!((world.boxes.half_extents[box_idx] - 0.5).abs() < 1e-6);

    // Edit SphereCollider Radius -> updates Ring 2 SPHERE radius, boxes.half_extents, and SimArena procedural_bounds.
    let _ = store.drain_patches();
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(5, 0),
            component_id: 103,
            prop_key: edit_field_id::SPHERE_COLLIDER_RADIUS,
            value: PropValue::F32(1.2),
        })
        .is_success());
    let patches = store.drain_patches();
    let applied = world.apply_sim_patches(&patches);
    assert!(
        applied >= 1,
        "SetProceduralBounds patch must apply to SimArena"
    );
    world.sync_procedural_box_projection(&store);
    let _ = world.step_dt(DEFAULT_DT as f32);
    assert_eq!(
        world.world.curr.colliders[root_row],
        ColliderShape::sphere(1.2)
    );
    assert!((world.boxes.half_extents[box_idx] - 1.2).abs() < 1e-6);
    let col_slot = world.entity_row(col_node).expect("col_node row").row_id;
    let (arena_he, arena_cr) = world.arena.procedural_bounds(col_slot);
    assert_eq!(arena_he, [1.2, 1.2, 1.2]);
    assert!((arena_cr - 1.2).abs() < 1e-6);

    // Grab actually moves ObjectRoot across simulation ticks.
    let (rx, ry, rz) = world.box_pose(box_idx).0;
    world.apply_grab_with_rot_gated(0, true, root, (rx, ry, rz), [0.0; 4], true);
    assert_eq!(world.grab_entity_id(0), Some(root));
    let target = (rx + 2.0, ry + 0.5, rz - 1.0);
    for _ in 0..10 {
        world.apply_grab_with_rot_gated(0, true, root, target, [0.0; 4], true);
        let _ = world.step_dt(DEFAULT_DT as f32);
    }
    let (nx, ny, nz) = world.box_pose(box_idx).0;
    assert!(
        (nx - rx) > 0.5 && (nz - rz) < -0.25,
        "Grab hold must move ObjectRoot toward target ({target:?}); before=({rx},{ry},{rz}) after=({nx},{ny},{nz})"
    );
    world.release_grab_for_slot(0);

    // RoomSnapshot roundtrip (Late Join) preserves SphereMesh + SphereCollider + Radius.
    let snap = RoomSnapshot::from_scene_store(&store, 1, 1, [0u8; 32]);
    let wire = snap.to_proto();
    let decoded = RoomSnapshot::from_proto(&wire);
    let late_store = decoded.to_scene_store();
    assert_eq!(
        alchemy_shared_sim::entity_object_root_collider_view(&late_store, root),
        Some(alchemy_shared_sim::ColliderAssetView::Sphere { radius: 1.2 })
    );
    assert_eq!(
        alchemy_shared_sim::mesh_asset_view(&late_store, 104),
        Some(alchemy_shared_sim::MeshAssetView::Sphere {
            radius: 0.5,
            segments: 24,
        })
    );

    // Detach SphereCollider -> demotes ObjectRoot back to Empty and clears Ring 2 collider.
    assert!(store
        .apply(CrdtOp::DetachComponent {
            ts: OpTimestamp::new(6, 0),
            component_id: 103,
        })
        .is_success());
    world.sync_procedural_box_projection(&store);
    assert!(world.empty_node_entity_ids().contains(&root));
    assert!(!world.boxes.entity_ids.contains(&root));
    assert_eq!(
        world.world.curr.colliders[root_row],
        ColliderShape::default()
    );
}

#[test]
fn s773_component_grab_ignores_legacy_flags_and_preserves_locked_acl_wire_compat() {
    use alchemy_protocol::{
        edit_field_id, encode_flags, scene_entry_locked, SCENE_FLAG_GRABBABLE, SCENE_FLAG_LOCKED,
    };
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

    let mut world = PhysicsWorld::from_entries(&demo_entries_for_test(), LocoMode::Noclip, 5.0);
    let mut store = SceneStore::new();
    let root = 910u32;
    let col_node = 911u32;
    assert!(world
        .spawn_created_node(
            root,
            0,
            [0.0, 1.0, 3.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .is_ok());
    assert!(world
        .spawn_created_node(
            col_node,
            root,
            [0.0, 1.0, 3.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .is_ok());
    for (seq, op) in [
        CrdtOp::SpawnNode {
            ts: OpTimestamp::new(1, 0),
            node: root,
            parent: None,
        },
        CrdtOp::SpawnNode {
            ts: OpTimestamp::new(2, 0),
            node: col_node,
            parent: Some(root),
        },
        CrdtOp::AttachComponent {
            ts: OpTimestamp::new(3, 0),
            owner: root,
            component_id: 901,
            kind: ComponentKind::ObjectRoot,
        },
        CrdtOp::AttachComponent {
            ts: OpTimestamp::new(4, 0),
            owner: root,
            component_id: 902,
            kind: ComponentKind::Grabbable,
        },
        CrdtOp::AttachComponent {
            ts: OpTimestamp::new(5, 0),
            owner: col_node,
            component_id: 903,
            kind: ComponentKind::SphereCollider,
        },
    ]
    .into_iter()
    .enumerate()
    {
        assert!(store.apply(op).is_success(), "op {seq} failed");
    }

    world.sync_procedural_box_projection(&store);
    let box_idx = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == root)
        .expect("ObjectRoot promoted");
    assert!(world.boxes.grabbable[box_idx]);
    assert_eq!(
        world.scene_flags.get(&root).copied(),
        Some(SCENE_FLAG_GRABBABLE)
    );

    // 1) Writing FLAGS = SCENE_FLAG_LOCKED (SCENE_FLAG_GRABBABLE cleared) must NOT clear
    //    component-canonical `boxes.grabbable` or break Grab, while preserving SCENE_FLAG_LOCKED
    //    and keeping wire-compat SCENE_FLAG_GRABBABLE mirrored.
    assert!(world
        .queue_live_set_field(
            root,
            edit_field_id::FLAGS,
            &encode_flags(SCENE_FLAG_LOCKED),
            &[],
        )
        .is_ok());
    let _ = world.step_dt(DEFAULT_DT as f32);
    assert!(
        world.boxes.grabbable[box_idx],
        "legacy FLAGS write must not revoke Grabbable-component authority"
    );
    let flags_after_lock = world.scene_flags.get(&root).copied().unwrap_or(0);
    assert!(scene_entry_locked(flags_after_lock));
    assert!(alchemy_shared_sim::legacy_compat::legacy_node_is_grabbable_flag(flags_after_lock));
    let (rx, ry, rz) = world.box_pose(box_idx).0;
    world.apply_grab_with_rot_gated(0, true, root, (rx, ry, rz), [0.0; 4], true);
    assert_eq!(world.grab_entity_id(0), Some(root));
    world.release_grab_for_slot(0);

    // 2) Detaching Grabbable revokes grab authority (keeping SCENE_FLAG_LOCKED intact), and
    //    writing legacy FLAGS = SCENE_FLAG_GRABBABLE | SCENE_FLAG_LOCKED cannot re-enable Grab.
    assert!(store
        .apply(CrdtOp::DetachComponent {
            ts: OpTimestamp::new(6, 0),
            component_id: 902,
        })
        .is_success());
    world.sync_procedural_box_projection(&store);
    assert!(!world.boxes.grabbable[box_idx]);
    assert_eq!(
        world.scene_flags.get(&root).copied(),
        Some(SCENE_FLAG_LOCKED)
    );

    assert!(world
        .queue_live_set_field(
            root,
            edit_field_id::FLAGS,
            &encode_flags(SCENE_FLAG_GRABBABLE | SCENE_FLAG_LOCKED),
            &[],
        )
        .is_ok());
    let _ = world.step_dt(DEFAULT_DT as f32);
    assert!(
        !world.boxes.grabbable[box_idx],
        "legacy SCENE_FLAG_GRABBABLE must not grant Grab without Grabbable component"
    );
    assert_eq!(
        world.scene_flags.get(&root).copied(),
        Some(SCENE_FLAG_LOCKED)
    );
    world.apply_grab_with_rot_gated(0, true, root, (rx, ry, rz), [0.0; 4], true);
    assert_eq!(world.grab_entity_id(0), None);

    // 3) Demoting back to Empty preserves SCENE_FLAG_LOCKED while clearing compat grabbable bit.
    assert!(store
        .apply(CrdtOp::DetachComponent {
            ts: OpTimestamp::new(7, 0),
            component_id: 903,
        })
        .is_success());
    world.sync_procedural_box_projection(&store);
    assert_eq!(
        world.scene_flags.get(&root).copied(),
        Some(SCENE_FLAG_LOCKED)
    );
}

#[test]
fn s773_edge_cases_unpromoted_object_root_legacy_box_upgrade_trash_restore_and_duplicate() {
    use alchemy_protocol::{edit_field_id, encode_flags, SCENE_FLAG_GRABBABLE, SCENE_FLAG_LOCKED};
    use alchemy_shared_sim::{
        export_subtree_prefab, remap_subtree_prefab, ComponentKind, CrdtOp, ExternalRefPolicy,
        OpTimestamp, SceneStore,
    };

    let entries = legacy_demo_entries_for_test();
    let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, 5.0);
    let mut store = SceneStore::new();

    // Seed legacy Manifest box 10 (initially grabbable via SCENE_FLAG_GRABBABLE) into SceneStore.
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(1, 0),
            node: 10,
            parent: None,
        })
        .is_success());

    // 1) Pre-promotion ObjectRoot (Empty without Collider): writing legacy FLAGS must not
    //    leave SCENE_FLAG_GRABBABLE behind, while preserving SCENE_FLAG_LOCKED.
    let pre_root = 920u32;
    assert!(world
        .spawn_created_node(
            pre_root,
            0,
            [1.0, 1.0, 3.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .is_ok());
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(2, 0),
            node: pre_root,
            parent: None,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(3, 0),
            owner: pre_root,
            component_id: 9201,
            kind: ComponentKind::ObjectRoot,
        })
        .is_success());
    world.sync_procedural_box_projection(&store);
    assert!(world
        .queue_live_set_field(
            pre_root,
            edit_field_id::FLAGS,
            &encode_flags(SCENE_FLAG_GRABBABLE | SCENE_FLAG_LOCKED),
            &[],
        )
        .is_ok());
    let _ = world.step_dt(DEFAULT_DT as f32);
    assert_eq!(
        world.scene_flags.get(&pre_root).copied(),
        Some(SCENE_FLAG_LOCKED),
        "unpromoted ObjectRoot must strip legacy SCENE_FLAG_GRABBABLE while keeping SCENE_FLAG_LOCKED"
    );

    // 2) Existing legacy Manifest Box (10) gains Material (no Grabbable/Collider):
    //    sync drops boxes.grabbable to false and subsequent legacy FLAGS cannot re-enable Grab.
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(4, 0),
            owner: 10,
            component_id: 9202,
            kind: ComponentKind::Material,
        })
        .is_success());
    world.sync_procedural_box_projection(&store);
    let box10_idx = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == 10)
        .expect("box 10 present");
    assert!(
        !world.boxes.grabbable[box10_idx],
        "attaching Material to legacy Box must revoke legacy FLAGS grab"
    );
    assert!(world
        .queue_live_set_field(
            10,
            edit_field_id::FLAGS,
            &encode_flags(SCENE_FLAG_GRABBABLE | SCENE_FLAG_LOCKED),
            &[],
        )
        .is_ok());
    let _ = world.step_dt(DEFAULT_DT as f32);
    assert!(
        !world.boxes.grabbable[box10_idx],
        "legacy FLAGS write must not re-enable Grab on component-authored Box"
    );
    assert_eq!(world.scene_flags.get(&10).copied(), Some(SCENE_FLAG_LOCKED));

    // 3) Trash Despawn -> Restore and Duplicate of a component-projected ObjectRoot (SphereCollider + Grabbable):
    //    both restored and duplicated entities retain component_projected + component_authored isolation.
    let root = 930u32;
    let col = 931u32;
    assert!(world
        .spawn_created_node(
            root,
            0,
            [2.0, 1.0, 3.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .is_ok());
    assert!(world
        .spawn_created_node(
            col,
            root,
            [2.0, 1.0, 3.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .is_ok());
    for (seq, op) in [
        CrdtOp::SpawnNode {
            ts: OpTimestamp::new(10, 0),
            node: root,
            parent: None,
        },
        CrdtOp::SpawnNode {
            ts: OpTimestamp::new(11, 0),
            node: col,
            parent: Some(root),
        },
        CrdtOp::AttachComponent {
            ts: OpTimestamp::new(12, 0),
            owner: root,
            component_id: 9301,
            kind: ComponentKind::ObjectRoot,
        },
        CrdtOp::AttachComponent {
            ts: OpTimestamp::new(13, 0),
            owner: root,
            component_id: 9302,
            kind: ComponentKind::Grabbable,
        },
        CrdtOp::AttachComponent {
            ts: OpTimestamp::new(14, 0),
            owner: col,
            component_id: 9303,
            kind: ComponentKind::SphereCollider,
        },
    ]
    .into_iter()
    .enumerate()
    {
        assert!(store.apply(op).is_success(), "setup op {seq} failed");
    }
    world.sync_procedural_box_projection(&store);

    // 3a) Trash Despawn + Restore preserves component_projected + component_authored even before next sync.
    assert!(world.despawn_entity_to_trash(root));
    assert!(world.restore_trashed_entity(root, 0).is_ok());
    assert!(world
        .queue_live_set_field(
            root,
            edit_field_id::FLAGS,
            &encode_flags(SCENE_FLAG_LOCKED),
            &[],
        )
        .is_ok());
    let _ = world.step_dt(DEFAULT_DT as f32);
    let restored_idx = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == root)
        .expect("restored ObjectRoot in boxes");
    assert!(
        world.boxes.grabbable[restored_idx],
        "restored component-projected ObjectRoot must ignore legacy FLAGS grab clear"
    );
    assert_eq!(
        world.scene_flags.get(&root).copied(),
        Some(SCENE_FLAG_LOCKED | SCENE_FLAG_GRABBABLE)
    );

    // 3b) Duplicate inherits Sphere collider + component_projected + component_authored,
    //     so FLAGS isolation and subsequent Collider Detach demote both work on the clone.
    let mut next_eid = 940u32;
    let mut next_cid = 9400u64;
    let prefab = export_subtree_prefab(&store, root).expect("export subtree prefab");
    let plan = remap_subtree_prefab(
        &prefab,
        None,
        || {
            let id = next_eid;
            next_eid += 1;
            Some(id)
        },
        || {
            let id = next_cid;
            next_cid += 1;
            Some(id)
        },
        ExternalRefPolicy::Keep,
        OpTimestamp::new(20, 0),
    )
    .expect("duplicate plan");
    let dup_root = plan.remap.root_entity_id;
    let dup_col_cid = plan
        .remap
        .component_map
        .iter()
        .find_map(|&(old_c, new_c)| (old_c == 9303).then_some(new_c))
        .expect("duplicated SphereCollider component id");
    assert!(alchemy_shared_sim::apply_duplicate_plan_sparse(
        &mut store, &plan,
    ));
    assert!(world
        .spawn_duplicate_subtree(&plan, [1.0, 0.0, 0.0])
        .is_ok());
    let dup_row = world.entity_row(dup_root).expect("dup_root row").row_id as usize;
    assert_eq!(
        world.world.curr.colliders[dup_row].shape_type,
        ColliderShape::SPHERE
    );
    // Even before calling sync_procedural_box_projection, legacy FLAGS write on dup_root must be isolated.
    assert!(world
        .queue_live_set_field(
            dup_root,
            edit_field_id::FLAGS,
            &encode_flags(SCENE_FLAG_LOCKED),
            &[],
        )
        .is_ok());
    let _ = world.step_dt(DEFAULT_DT as f32);
    let dup_idx = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == dup_root)
        .expect("dup_root in boxes");
    assert!(world.boxes.grabbable[dup_idx]);
    assert_eq!(
        world.scene_flags.get(&dup_root).copied(),
        Some(SCENE_FLAG_LOCKED | SCENE_FLAG_GRABBABLE)
    );
    // Detaching the duplicated SphereCollider demotes dup_root back to Empty while preserving SCENE_FLAG_LOCKED.
    assert!(store
        .apply(CrdtOp::DetachComponent {
            ts: OpTimestamp::new(21, 0),
            component_id: dup_col_cid,
        })
        .is_success());
    world.sync_procedural_box_projection(&store);
    assert!(world.empty_node_entity_ids().contains(&dup_root));
    assert!(!world.boxes.entity_ids.contains(&dup_root));
    assert_eq!(
        world.scene_flags.get(&dup_root).copied(),
        Some(SCENE_FLAG_LOCKED)
    );

    // 3c) rollback_duplicate_entities cleans up component_projected_boxes and component_authored_entities.
    let mut rb_eid = 945u32;
    let mut rb_cid = 9450u64;
    let rb_plan = remap_subtree_prefab(
        &prefab,
        None,
        || {
            let id = rb_eid;
            rb_eid += 1;
            Some(id)
        },
        || {
            let id = rb_cid;
            rb_cid += 1;
            Some(id)
        },
        ExternalRefPolicy::Keep,
        OpTimestamp::new(22, 0),
    )
    .expect("rollback duplicate plan");
    let rb_root = rb_plan.remap.root_entity_id;
    assert!(world
        .spawn_duplicate_subtree(&rb_plan, [2.0, 0.0, 0.0])
        .is_ok());
    assert!(world.component_projected_boxes.contains(&rb_root));
    assert!(world.component_authored_entities.contains(&rb_root));
    world.rollback_duplicate_entities(&rb_plan.remap.entity_map);
    assert!(!world.component_projected_boxes.contains(&rb_root));
    assert!(!world.component_authored_entities.contains(&rb_root));
    assert!(world.entity_row(rb_root).is_none());
}

#[test]
fn s773_handover_resume_projects_components_restores_grab_and_isolates_legacy_flags() {
    use alchemy_protocol::{edit_field_id, encode_flags, SCENE_FLAG_GRABBABLE, SCENE_FLAG_LOCKED};
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, RoomSnapshot};

    let entries = legacy_demo_entries_for_test();
    let mut old_world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, 5.0);
    let mut old_led = crate::live_edit::LiveEditLedger::default();
    for entry in &entries {
        assert!(old_led.note_spawn_entry(entry));
    }

    // 1) Component-authored ObjectRoot (950) + SphereCollider child (951), FLAGS unset (0) on 950,
    //    plus a second locked ObjectRoot (960) + SphereCollider child (961) with FLAGS = SCENE_FLAG_LOCKED.
    for (root, col, flags, base_cid, x) in [
        (950u32, 951u32, 0u32, 9500u64, 0.0f64),
        (960u32, 961u32, SCENE_FLAG_LOCKED, 9600u64, 1.5f64),
    ] {
        assert!(old_world
            .spawn_created_node(
                root,
                0,
                [x, 1.0, 3.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                flags,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .is_ok());
        assert!(old_world
            .spawn_created_node(
                col,
                root,
                [x, 1.0, 3.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .is_ok());
        assert!(old_led.note_spawn_with_parent(
            root,
            0,
            flags,
            [0.85, 0.85, 0.9, 1.0],
            String::new()
        ));
        assert!(old_led.note_spawn_with_parent(
            col,
            root,
            0,
            [0.85, 0.85, 0.9, 1.0],
            String::new()
        ));
        assert!(old_led
            .apply_attach_component(root, base_cid, ComponentKind::ObjectRoot)
            .is_success());
        assert!(old_led
            .apply_attach_component(root, base_cid + 1, ComponentKind::Grabbable)
            .is_success());
        assert!(old_led
            .apply_attach_component(col, base_cid + 2, ComponentKind::SphereCollider)
            .is_success());
    }

    // 2) Legacy Manifest Box 10 (originally SCENE_FLAG_GRABBABLE) upgraded with Material only (no Grabbable)
    //    and protected with SCENE_FLAG_LOCKED.
    assert!(old_led
        .apply_set_field(
            10,
            edit_field_id::FLAGS,
            PropValue::U32(SCENE_FLAG_GRABBABLE | SCENE_FLAG_LOCKED),
        )
        .is_success());
    assert!(old_led
        .apply_attach_component(10, 9700, ComponentKind::Material)
        .is_success());
    // Box 11 remains a pure component-less legacy Manifest box (SCENE_FLAG_GRABBABLE).

    old_world.sync_procedural_box_projection(old_led.store());
    // Actively grab component ObjectRoot 950 before Handover export.
    let idx_950 = old_world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == 950)
        .expect("950 promoted");
    let (rx, ry, rz) = old_world.box_pose(idx_950).0;
    old_world.apply_grab_with_rot_gated(0, true, 950, (rx, ry, rz), [0.0; 4], true);
    assert_eq!(old_world.grab_entity_id(0), Some(950));
    old_world.step();

    // Ensure SceneStore on 950 truly has no FLAGS property when flags==0 (mirroring CreateNode).
    let mut exported_store = old_led.store().clone();
    assert!(
        exported_store.remove_property(950, edit_field_id::FLAGS)
            || exported_store.property(950, edit_field_id::FLAGS).is_none()
    );
    assert!(exported_store
        .apply_sparse(CrdtOp::SetProperty {
            ts: OpTimestamp::new(999, 0),
            node: 960,
            prop_key: edit_field_id::FLAGS,
            value: PropValue::U32(SCENE_FLAG_LOCKED),
        })
        .is_success());

    let mut exported = old_world.export_sim_state("local", 1, old_led.tip, 1, 1);
    exported.scene_snapshot =
        Some(RoomSnapshot::from_scene_store(&exported_store, old_led.tip, 1, [0u8; 32]).to_proto());

    let mut resumed = PhysicsWorld::from_sim_state_with_backend(
        &entries,
        LocoMode::Noclip,
        5.0,
        SimBackendKind::default(),
        &exported,
        crate::sim_state::SimStateImportKind::Planned,
    )
    .expect("handover resume with component-authored entities");

    // 950 (FLAGS unset) must be promoted to SPHERE collider, grabbable, and retain active grab holder!
    let r_idx_950 = resumed
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == 950)
        .expect("950 promoted on handover resume");
    assert!(resumed.boxes.grabbable[r_idx_950]);
    assert_eq!(resumed.grab_entity_id(0), Some(950));
    let r_row_950 = resumed.entity_row(950).unwrap().row_id as usize;
    assert_eq!(
        resumed.world.curr.colliders[r_row_950].shape_type,
        ColliderShape::SPHERE
    );
    assert_eq!(
        resumed.scene_flags.get(&950).copied(),
        Some(SCENE_FLAG_GRABBABLE)
    );

    // 960 (SCENE_FLAG_LOCKED only on SceneStore) must remain grabbable + keep SCENE_FLAG_LOCKED,
    // and immediate EditSetField(FLAGS) must not clear boxes.grabbable.
    let r_idx_960 = resumed
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == 960)
        .expect("960 promoted on handover resume");
    assert!(resumed.boxes.grabbable[r_idx_960]);
    assert_eq!(
        resumed.scene_flags.get(&960).copied(),
        Some(SCENE_FLAG_LOCKED | SCENE_FLAG_GRABBABLE)
    );
    assert!(resumed
        .queue_live_set_field(
            960,
            edit_field_id::FLAGS,
            &encode_flags(SCENE_FLAG_LOCKED),
            &[],
        )
        .is_ok());
    let _ = resumed.step_dt(DEFAULT_DT as f32);
    assert!(resumed.boxes.grabbable[r_idx_960]);

    // Legacy Manifest Box 10 (upgraded with Material + SCENE_FLAG_LOCKED, no Grabbable)
    // must NOT leak SCENE_FLAG_GRABBABLE while preserving SCENE_FLAG_LOCKED!
    let r_idx_10 = resumed
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == 10)
        .expect("box 10 present");
    assert!(
        !resumed.boxes.grabbable[r_idx_10],
        "component-authored box 10 must not inherit legacy Manifest SCENE_FLAG_GRABBABLE across handover"
    );
    assert_eq!(
        resumed.scene_flags.get(&10).copied(),
        Some(SCENE_FLAG_LOCKED),
        "box 10 must preserve SCENE_FLAG_LOCKED while stripping legacy SCENE_FLAG_GRABBABLE"
    );

    // Pure legacy component-less Manifest Box 11 remains grabbable across handover.
    let r_idx_11 = resumed
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == 11)
        .expect("box 11 present");
    assert!(resumed.boxes.grabbable[r_idx_11]);
}

/// s-788: Four combinations of (`Collider`, `Grabbable`, `RigidBody`) behave independently
/// across both `EpochXpbd` and `MvccXpbd` backends:
/// 1) `Collider` only → static, not grabbable, never falls.
/// 2) `Collider + Grabbable` → static, grabbable, follows Grab and stays airborne on release.
/// 3) `Collider + RigidBody` → dynamic (`inv_mass = 1/mass`), not grabbable, falls under gravity.
/// 4) `Collider + Grabbable + RigidBody` → dynamic, grabbable, follows Grab and falls on release.
#[test]
fn s788_four_combinations_decouple_collider_grabbable_and_rigid_body() {
    use alchemy_protocol::{edit_field_id, primitive_kind};
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

    let entries = demo_entries_for_test();
    for backend in [SimBackendKind::EpochXpbd, SimBackendKind::MvccXpbd] {
        let mut world = PhysicsWorld::from_entries_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            backend,
        )
        .expect("world init");
        let mut store = SceneStore::new();
        let ts = |l: u64| OpTimestamp::new(l, 1);

        let (e_static, e_float, e_fall_only, e_fall_grab) = (100u32, 101u32, 102u32, 103u32);
        for (idx, &eid) in [e_static, e_float, e_fall_only, e_fall_grab]
            .iter()
            .enumerate()
        {
            let x = (idx as f64) * 4.0 - 6.0;
            assert!(world
                .spawn_created_node(
                    eid,
                    0,
                    [x, 3.0, 4.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                    0,
                    0.0,
                    primitive_kind::EMPTY,
                )
                .is_ok());
            assert!(store
                .apply(CrdtOp::SpawnNode {
                    ts: ts(1 + idx as u64),
                    node: eid,
                    parent: None,
                })
                .is_success());
        }

        // Attach Collider on all 4; Grabbable on e_float & e_fall_grab; RigidBody on e_fall_only & e_fall_grab.
        for (cid, owner, kind, l) in [
            (1001, e_static, ComponentKind::BoxCollider, 10),
            (1002, e_float, ComponentKind::BoxCollider, 11),
            (1003, e_float, ComponentKind::Grabbable, 12),
            (1004, e_fall_only, ComponentKind::BoxCollider, 13),
            (1005, e_fall_only, ComponentKind::RigidBody, 14),
            (1006, e_fall_grab, ComponentKind::BoxCollider, 15),
            (1007, e_fall_grab, ComponentKind::Grabbable, 16),
            (1008, e_fall_grab, ComponentKind::RigidBody, 17),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: ts(l),
                    component_id: cid,
                    owner,
                    kind,
                })
                .is_success());
        }
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(18),
                component_id: 1005,
                prop_key: edit_field_id::RIGID_BODY_MASS,
                value: PropValue::F32(2.0),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(19),
                component_id: 1008,
                prop_key: edit_field_id::RIGID_BODY_MASS,
                value: PropValue::F32(4.0),
            })
            .is_success());

        world.sync_procedural_box_projection(&store);

        let inspect = |w: &PhysicsWorld, eid: u32| -> (bool, bool, f64, f64) {
            let b_idx = w
                .boxes
                .entity_ids
                .iter()
                .position(|&id| id == eid)
                .expect("promoted box");
            let row = w.entity_rows[&eid].row_id as usize;
            (
                w.boxes.grabbable[b_idx],
                w.world.curr.readiness[row].is_ready(ReadinessMask::DYNAMIC),
                w.world.curr.world_transforms[row].inv_mass,
                w.world.curr.world_transforms[row].position[1],
            )
        };

        assert_eq!(inspect(&world, e_static), (false, false, 0.0, 3.0));
        assert_eq!(inspect(&world, e_float), (true, false, 0.0, 3.0));
        assert_eq!(inspect(&world, e_fall_only), (false, true, 0.5, 3.0));
        assert_eq!(inspect(&world, e_fall_grab), (true, true, 0.25, 3.0));

        // Refuse grabbing e_static and e_fall_only.
        world.apply_grab(0, true, e_static, (-6.0, 3.0, 4.0));
        assert_eq!(world.grab_entity_id(0), None);
        world.apply_grab(0, true, e_fall_only, (2.0, 3.0, 4.0));
        assert_eq!(world.grab_entity_id(0), None);

        // Step 40 ticks: static & float stay at y=3.0; fall_only & fall_grab drop under gravity.
        for _ in 0..40 {
            let _ = world.step_dt(DEFAULT_DT as f32);
        }
        assert!((inspect(&world, e_static).3 - 3.0).abs() < 1e-5);
        assert!((inspect(&world, e_float).3 - 3.0).abs() < 1e-5);
        assert!(
            inspect(&world, e_fall_only).3 < 2.8,
            "{backend:?}: Collider+RigidBody must fall"
        );
        assert!(
            inspect(&world, e_fall_grab).3 < 2.8,
            "{backend:?}: Collider+Grabbable+RigidBody must fall"
        );

        // Grab e_float (Collider + Grabbable, no RigidBody), move it upward, then release:
        // it must follow the Grab target and stay suspended in mid-air after release.
        world.apply_grab(0, true, e_float, (-2.0, 3.0, 4.0));
        assert_eq!(world.grab_entity_id(0), Some(e_float));
        world.apply_grab(0, true, e_float, (-1.0, 4.2, 4.0));
        for _ in 0..4 {
            let _ = world.step_dt(DEFAULT_DT as f32);
        }
        let held_y = inspect(&world, e_float).3;
        assert!(
            (held_y - 4.2).abs() < 0.05,
            "{backend:?}: static grabbable must follow Grab target; got y={held_y}"
        );
        world.apply_grab(0, false, e_float, (-1.0, 4.2, 4.0));
        assert_eq!(world.grab_entity_id(0), None);
        for _ in 0..40 {
            let _ = world.step_dt(DEFAULT_DT as f32);
        }
        let after_float_y = inspect(&world, e_float).3;
        assert!(
            (after_float_y - held_y).abs() < 1e-4,
            "{backend:?}: Collider+Grabbable must stay airborne after release; held={held_y} after={after_float_y}"
        );

        // Grab e_fall_grab, lift it to y=3.5, then release: it must fall again.
        let (_, _, _, cur_y) = inspect(&world, e_fall_grab);
        world.apply_grab(0, true, e_fall_grab, (6.0, cur_y as f32, 4.0));
        assert_eq!(world.grab_entity_id(0), Some(e_fall_grab));
        world.apply_grab(0, true, e_fall_grab, (6.0, 3.5, 4.0));
        for _ in 0..4 {
            let _ = world.step_dt(DEFAULT_DT as f32);
        }
        let lifted_y = inspect(&world, e_fall_grab).3;
        assert!(lifted_y > 3.3, "{backend:?}: lifted y={lifted_y}");
        world.apply_grab(0, false, e_fall_grab, (6.0, 3.5, 4.0));
        for _ in 0..40 {
            let _ = world.step_dt(DEFAULT_DT as f32);
        }
        assert!(
            inspect(&world, e_fall_grab).3 < lifted_y - 0.15,
            "{backend:?}: Collider+Grabbable+RigidBody must fall after release"
        );
    }
}

/// s-788: `MotionType` transitions (`Dynamic` <-> `Kinematic` <-> `Static`), `Mass` updates,
/// `SetComponentEnabled(false)`, `DetachComponent`, Trash Despawn -> Restore (Undo), Duplicate,
/// Late Join (`RoomSnapshot`), and Planned / CrashPoseOnly Handover all preserve `RigidBody`
/// as the sole dynamics authority independent of `Grabbable`.
#[test]
fn s788_motion_type_mass_enable_detach_undo_duplicate_and_handover_roundtrip() {
    use alchemy_protocol::{edit_field_id, primitive_kind};
    use alchemy_shared_sim::{
        ComponentKind, CrdtOp, OpTimestamp, PropValue, RigidBodyMotionType, RoomSnapshot,
    };

    let entries = demo_entries_for_test();
    let mut world = PhysicsWorld::from_entries_with_backend(
        &entries,
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        SimBackendKind::EpochXpbd,
    )
    .expect("world init");
    let mut led = crate::live_edit::LiveEditLedger::default();
    for entry in &entries {
        assert!(led.note_spawn_entry(entry));
    }

    let (e_dyn, e_float) = (200u32, 201u32);
    for (eid, x) in [(e_dyn, -2.0f64), (e_float, 2.0f64)] {
        assert!(world
            .spawn_created_node(
                eid,
                0,
                [x, 3.5, 4.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                primitive_kind::EMPTY,
            )
            .is_ok());
        assert!(led.note_spawn_with_parent(eid, 0, 0, [0.85, 0.85, 0.9, 1.0], String::new()));
    }
    assert!(led
        .apply_attach_component(e_dyn, 2001, ComponentKind::BoxCollider)
        .is_success());
    assert!(led
        .apply_attach_component(e_dyn, 2002, ComponentKind::RigidBody)
        .is_success());
    assert!(led
        .apply_attach_component(e_float, 2003, ComponentKind::BoxCollider)
        .is_success());
    assert!(led
        .apply_attach_component(e_float, 2004, ComponentKind::Grabbable)
        .is_success());
    world.sync_procedural_box_projection(led.store());

    let row_state = |w: &PhysicsWorld, eid: u32| -> (bool, bool, f64, f64) {
        let b_idx = w
            .boxes
            .entity_ids
            .iter()
            .position(|&id| id == eid)
            .expect("box");
        let row = w.entity_rows[&eid].row_id as usize;
        (
            w.boxes.grabbable[b_idx],
            w.world.curr.readiness[row].is_ready(ReadinessMask::DYNAMIC),
            w.world.curr.world_transforms[row].inv_mass,
            w.world.curr.world_transforms[row].position[1],
        )
    };

    // 1) Mass edit updates inv_mass = 1 / mass while DYNAMIC stays true.
    assert_eq!(row_state(&world, e_dyn), (false, true, 1.0, 3.5));
    assert!(led
        .apply_set_component_field(2002, edit_field_id::RIGID_BODY_MASS, PropValue::F32(4.0))
        .is_success());
    world.sync_procedural_box_projection(led.store());
    assert_eq!(row_state(&world, e_dyn), (false, true, 0.25, 3.5));

    // Step 10 ticks so e_dyn starts falling, then switch Dynamic -> Kinematic -> Static -> Dynamic.
    for _ in 0..10 {
        let _ = world.step_dt(DEFAULT_DT as f32);
    }
    let y_after_fall = row_state(&world, e_dyn).3;
    assert!(y_after_fall < 3.5);

    for motion in [RigidBodyMotionType::Kinematic, RigidBodyMotionType::Static] {
        assert!(led
            .apply_set_component_field(
                2002,
                edit_field_id::RIGID_BODY_MOTION_TYPE,
                PropValue::U32(motion.as_u32()),
            )
            .is_success());
        world.sync_procedural_box_projection(led.store());
        let (grab, dyn_on, inv_m, y0) = row_state(&world, e_dyn);
        assert!(!grab && !dyn_on && inv_m == 0.0);
        for _ in 0..20 {
            let _ = world.step_dt(DEFAULT_DT as f32);
        }
        assert!(
            (row_state(&world, e_dyn).3 - y0).abs() < 1e-6,
            "{motion:?} must freeze position immediately without residual Verlet drift"
        );
    }

    // Back to Dynamic with Mass = 2.0 → falls again.
    assert!(led
        .apply_set_component_field(
            2002,
            edit_field_id::RIGID_BODY_MOTION_TYPE,
            PropValue::U32(RigidBodyMotionType::Dynamic.as_u32()),
        )
        .is_success());
    assert!(led
        .apply_set_component_field(2002, edit_field_id::RIGID_BODY_MASS, PropValue::F32(2.0))
        .is_success());
    world.sync_procedural_box_projection(led.store());
    let (_, dyn_on, inv_m, y_before_resume) = row_state(&world, e_dyn);
    assert!(dyn_on && (inv_m - 0.5).abs() < 1e-9);
    for _ in 0..20 {
        let _ = world.step_dt(DEFAULT_DT as f32);
    }
    assert!(row_state(&world, e_dyn).3 < y_before_resume - 0.05);

    // 2) SetComponentEnabled(false) / (true) toggles DYNAMIC cleanly without affecting Grabbable.
    assert!(led.apply_set_component_enabled(2002, false).is_success());
    world.sync_procedural_box_projection(led.store());
    assert!(!row_state(&world, e_dyn).1 && row_state(&world, e_dyn).2 == 0.0);
    assert!(led.apply_set_component_enabled(2002, true).is_success());
    world.sync_procedural_box_projection(led.store());
    assert!(row_state(&world, e_dyn).1 && (row_state(&world, e_dyn).2 - 0.5).abs() < 1e-9);

    // 3) Trash Despawn -> Restore (Undo) preserves dynamic/inv_mass independent of grabbable,
    //    even before calling sync_procedural_box_projection again.
    assert!(world.despawn_entity_to_trash(e_dyn));
    assert!(world.despawn_entity_to_trash(e_float));
    assert!(world.restore_trashed_entity(e_dyn, 0).is_ok());
    assert!(world.restore_trashed_entity(e_float, 0).is_ok());
    let (d_grab, d_dyn, d_im, _) = row_state(&world, e_dyn);
    let (f_grab, f_dyn, f_im, _) = row_state(&world, e_float);
    assert!(!d_grab && d_dyn && (d_im - 0.5).abs() < 1e-9);
    assert!(f_grab && !f_dyn && f_im == 0.0);

    // 4) Duplicate clones dynamic/inv_mass independent of grabbable.
    let dup_dyn_plan = led
        .prepare_duplicate_subtree(e_dyn, 0)
        .expect("dup plan for e_dyn");
    let dup_dyn = dup_dyn_plan.remap.root_entity_id;
    assert!(world
        .spawn_duplicate_subtree(&dup_dyn_plan, [0.0, 0.0, -2.0])
        .is_ok());
    let (dd_grab, dd_dyn, dd_im, _) = row_state(&world, dup_dyn);
    assert!(!dd_grab && dd_dyn && (dd_im - 0.5).abs() < 1e-9);

    let dup_float_plan = led
        .prepare_duplicate_subtree(e_float, 0)
        .expect("dup plan for e_float");
    let dup_float = dup_float_plan.remap.root_entity_id;
    assert!(world
        .spawn_duplicate_subtree(&dup_float_plan, [0.0, 0.0, -2.0])
        .is_ok());
    let (df_grab, df_dyn, df_im, _) = row_state(&world, dup_float);
    assert!(df_grab && !df_dyn && df_im == 0.0);

    world.sync_procedural_box_projection(led.store());
    assert!(!row_state(&world, dup_dyn).0 && row_state(&world, dup_dyn).1);
    assert!(row_state(&world, dup_float).0 && !row_state(&world, dup_float).1);

    // 5) Late Join (RoomSnapshot) & Handover (Planned + CrashPoseOnly) roundtrip.
    let snap = RoomSnapshot::from_scene_store(led.store(), 1, 1, [0u8; 32]);
    let snap_proto = snap.to_proto();
    let late_store = RoomSnapshot::from_proto(&snap_proto).to_scene_store();
    assert_eq!(
        alchemy_shared_sim::entity_rigid_body_view(&late_store, e_dyn),
        Some(alchemy_shared_sim::RigidBodyView {
            motion_type: RigidBodyMotionType::Dynamic,
            mass: 2.0,
            gravity_scale: 1.0,
            linear_damping: 0.0,
        })
    );
    assert_eq!(
        alchemy_shared_sim::entity_rigid_body_view(&late_store, e_float),
        None
    );

    let mut exported = world.export_sim_state("r-s788", 1, 1, 100, 50);
    exported.scene_snapshot = Some(snap_proto);
    for import_kind in [
        SimStateImportKind::Planned,
        SimStateImportKind::CrashPoseOnly,
    ] {
        let resumed = PhysicsWorld::from_sim_state_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            SimBackendKind::EpochXpbd,
            &exported,
            import_kind,
        )
        .expect("handover resume");
        let (rd_g, rd_d, rd_im, _) = row_state(&resumed, e_dyn);
        let (rf_g, rf_d, rf_im, _) = row_state(&resumed, e_float);
        assert!(
            !rd_g && rd_d && (rd_im - 0.5).abs() < 1e-9,
            "{import_kind:?}: e_dyn mismatch"
        );
        assert!(
            rf_g && !rf_d && rf_im == 0.0,
            "{import_kind:?}: e_float mismatch"
        );
    }

    // 6) DetachComponent(RigidBody) returns e_dyn to static (inv_mass = 0) while leaving BoxCollider intact.
    assert!(led
        .store_mut_for_test()
        .apply(CrdtOp::DetachComponent {
            ts: OpTimestamp::new(999, 1),
            component_id: 2002,
        })
        .is_success());
    world.sync_procedural_box_projection(led.store());
    assert!(!row_state(&world, e_dyn).1);
    assert_eq!(row_state(&world, e_dyn).2, 0.0);
}

/// s-788: `RigidBody` attached on a child Slot under an `ObjectRoot` and nested `RigidBody`
/// subtrees mediate cleanly without dual `CuboidBoxes` and keep Grab aligned with body root.
#[test]
fn s788_nested_rigid_body_and_object_root_mediation_prevents_dual_cuboids() {
    use alchemy_protocol::{edit_field_id, primitive_kind};
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

    let entries: Vec<SceneEntry> = demo_entries_for_test()
        .into_iter()
        .filter(|e| alchemy_protocol::scene_entry_is_user_root(e.entity_id))
        .collect();
    let mut world = PhysicsWorld::from_entries_with_backend(
        &entries,
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        SimBackendKind::EpochXpbd,
    )
    .expect("world init");
    let mut store = SceneStore::new();
    let ts = |l: u64| OpTimestamp::new(l, 1);

    let (root, child, grandchild) = (300u32, 301u32, 302u32);
    for (eid, parent, l) in [(root, 0u32, 1u64), (child, root, 2), (grandchild, child, 3)] {
        assert!(world
            .spawn_created_node(
                eid,
                parent,
                [0.0, 2.0, 4.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                primitive_kind::EMPTY,
            )
            .is_ok());
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: ts(l),
                node: eid,
                parent: (parent != 0).then_some(parent),
            })
            .is_success());
    }
    // Start with ObjectRoot(300, Grabbable) -> child(301, BoxCollider): root(300) promotes as static.
    for (cid, owner, kind, l) in [
        (3001, root, ComponentKind::ObjectRoot, 4),
        (3002, root, ComponentKind::Grabbable, 5),
        (3003, child, ComponentKind::BoxCollider, 6),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: ts(l),
                component_id: cid,
                owner,
                kind,
            })
            .is_success());
    }
    world.sync_procedural_box_projection(&store);
    assert_eq!(world.boxes.entity_ids, vec![root]);
    assert!(world.boxes.grabbable[0]);
    let row_root = world.entity_rows[&root].row_id as usize;
    assert!(!world.world.curr.readiness[row_root].is_ready(ReadinessMask::DYNAMIC));

    // Attach RigidBody(mass=2.0) on child(301): root(300) demotes, child(301) promotes — no dual Cuboids!
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: ts(7),
            component_id: 3004,
            owner: child,
            kind: ComponentKind::RigidBody,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(8),
            component_id: 3004,
            prop_key: edit_field_id::RIGID_BODY_MASS,
            value: PropValue::F32(2.0),
        })
        .is_success());
    world.sync_procedural_box_projection(&store);
    assert_eq!(
        world.boxes.entity_ids,
        vec![child],
        "attaching child RigidBody must demote outer ObjectRoot so dual CuboidBoxes never occur"
    );
    assert!(world.empty_nodes.contains(&root));
    assert!(!world.boxes.grabbable[0]);
    let row_child = world.entity_rows[&child].row_id as usize;
    assert!(world.world.curr.readiness[row_child].is_ready(ReadinessMask::DYNAMIC));
    assert!((world.world.curr.world_transforms[row_child].inv_mass - 0.5).abs() < 1e-9);

    // Attach Grabbable on child(301) + nested RigidBody+SphereCollider on grandchild(302):
    // both 301 and 302 coexist as independent bodies; root(300) stays empty.
    for (cid, owner, kind, l) in [
        (3005, child, ComponentKind::Grabbable, 9),
        (3006, grandchild, ComponentKind::RigidBody, 10),
        (3007, grandchild, ComponentKind::SphereCollider, 11),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: ts(l),
                component_id: cid,
                owner,
                kind,
            })
            .is_success());
    }
    world.sync_procedural_box_projection(&store);
    let mut ids = world.boxes.entity_ids.clone();
    ids.sort_unstable();
    assert_eq!(ids, vec![child, grandchild]);
    let idx_child = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == child)
        .unwrap();
    let idx_gc = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == grandchild)
        .unwrap();
    assert!(world.boxes.grabbable[idx_child]);
    assert!(!world.boxes.grabbable[idx_gc]);

    // Disabling child's RigidBody demotes child(301) back to empty and falls back to ObjectRoot(300),
    // while grandchild(302) keeps its own independent RigidBody.
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: ts(12),
            component_id: 3004,
            enabled: false,
        })
        .is_success());
    world.sync_procedural_box_projection(&store);
    let mut ids2 = world.boxes.entity_ids.clone();
    ids2.sort_unstable();
    assert_eq!(ids2, vec![root, grandchild]);
    assert!(world.empty_nodes.contains(&child));
}

/// s-788: Create Box macro hierarchy (`box(ObjectRoot+Grabbable)` -> `assets{mesh,material}` +
/// `view{render(MeshRenderer+BoxCollider)}`, no `RigidBody`) stays airborne across ticks and
/// after Grab placement, and begins falling only once `RigidBody` is explicitly attached.
#[test]
fn s788_create_box_macro_hierarchy_stays_airborne_without_rigid_body() {
    use alchemy_protocol::primitive_kind;
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

    let entries: Vec<SceneEntry> = demo_entries_for_test()
        .into_iter()
        .filter(|e| alchemy_protocol::scene_entry_is_user_root(e.entity_id))
        .collect();
    let mut world = PhysicsWorld::from_entries_with_backend(
        &entries,
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        SimBackendKind::EpochXpbd,
    )
    .expect("world init");
    let mut store = SceneStore::new();
    let ts = |l: u64| OpTimestamp::new(l, 1);

    let (box_e, assets, view, mesh, mat, render) = (400u32, 401, 402, 403, 404, 405);
    for (eid, parent, l) in [
        (box_e, 0u32, 1u64),
        (assets, box_e, 2),
        (view, box_e, 3),
        (mesh, assets, 4),
        (mat, assets, 5),
        (render, view, 6),
    ] {
        assert!(world
            .spawn_created_node(
                eid,
                parent,
                [0.0, 3.0, 4.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                primitive_kind::EMPTY,
            )
            .is_ok());
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: ts(l),
                node: eid,
                parent: (parent != 0).then_some(parent),
            })
            .is_success());
    }
    for (cid, owner, kind, l) in [
        (4001, box_e, ComponentKind::ObjectRoot, 7),
        (4002, box_e, ComponentKind::Grabbable, 8),
        (4003, mesh, ComponentKind::BoxMesh, 9),
        (4004, mat, ComponentKind::Material, 10),
        (4005, render, ComponentKind::MeshRenderer, 11),
        (4006, render, ComponentKind::BoxCollider, 12),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: ts(l),
                component_id: cid,
                owner,
                kind,
            })
            .is_success());
    }
    world.sync_procedural_box_projection(&store);

    let row_box = world.entity_rows[&box_e].row_id as usize;
    assert_eq!(world.boxes.entity_ids, vec![box_e]);
    assert!(world.boxes.grabbable[0]);
    assert!(!world.world.curr.readiness[row_box].is_ready(ReadinessMask::DYNAMIC));
    assert_eq!(world.world.curr.world_transforms[row_box].inv_mass, 0.0);

    // 60 ticks elapsed right after Create Box: must not drop from y = 3.0.
    for _ in 0..60 {
        let _ = world.step_dt(DEFAULT_DT as f32);
    }
    assert!(
        (world.world.curr.world_transforms[row_box].position[1] - 3.0).abs() < 1e-6,
        "Create Box without RigidBody must stay airborne at y=3.0"
    );

    // Grab and place higher in air (y = 4.5), release, tick 60 frames: still stays at y = 4.5.
    world.apply_grab(0, true, box_e, (0.0, 3.0, 4.0));
    assert_eq!(world.grab_entity_id(0), Some(box_e));
    world.apply_grab(0, true, box_e, (0.5, 4.5, 4.0));
    for _ in 0..4 {
        let _ = world.step_dt(DEFAULT_DT as f32);
    }
    world.apply_grab(0, false, box_e, (0.5, 4.5, 4.0));
    let placed_y = world.world.curr.world_transforms[row_box].position[1];
    assert!((placed_y - 4.5).abs() < 0.05);
    for _ in 0..60 {
        let _ = world.step_dt(DEFAULT_DT as f32);
    }
    assert!(
        (world.world.curr.world_transforms[row_box].position[1] - placed_y).abs() < 1e-5,
        "Create Box placed in mid-air must remain suspended after Grab release"
    );

    // Attaching RigidBody to box_e immediately opts it into gravity.
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: ts(13),
            component_id: 4007,
            owner: box_e,
            kind: ComponentKind::RigidBody,
        })
        .is_success());
    world.sync_procedural_box_projection(&store);
    assert!(world.world.curr.readiness[row_box].is_ready(ReadinessMask::DYNAMIC));
    assert_eq!(world.world.curr.world_transforms[row_box].inv_mass, 1.0);
    for _ in 0..30 {
        let _ = world.step_dt(DEFAULT_DT as f32);
    }
    assert!(
        world.world.curr.world_transforms[row_box].position[1] < placed_y - 0.1,
        "Create Box must fall once RigidBody is attached"
    );
}

/// s-789: `RigidBody` `GravityScale` (zero-G, upward wake-from-sleep) and `LinearDamping`
/// operate identically across `EpochXpbd` and `MvccXpbd` with `hot_grows == 0`, and persist
/// through Trash/Restore, Duplicate, and Handover (`Planned` + `CrashPoseOnly`).
#[test]
fn s789_rigid_body_gravity_scale_and_linear_damping_both_backends() {
    use crate::live_edit::LiveEditLedger;
    use crate::sim_state::SimStateImportKind;
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{
        ComponentKind, PropValue, RigidBodyMotionType, RigidBodyView, RoomSnapshot,
    };

    for backend in [SimBackendKind::EpochXpbd, SimBackendKind::MvccXpbd] {
        let entries = vec![
            SceneEntry {
                entity_id: USER_ROOT_ENTITY_FIRST,
                x: 0.0,
                y: 1.6,
                z: 6.0,
                ..Default::default()
            },
            // Box 10: zero-G test
            SceneEntry {
                entity_id: 10,
                x: 0.0,
                y: 4.0,
                z: 0.0,
                half_extent: 0.25,
                a: 1.0,
                ..Default::default()
            },
            // Box 11: rests on ground, sleeps, then flips to GravityScale = -1.5 and rises
            SceneEntry {
                entity_id: 11,
                x: 4.0,
                y: 0.25,
                z: 0.0,
                half_extent: 0.25,
                a: 1.0,
                ..Default::default()
            },
            // Box 12 (undamped) vs Box 13 (damped = 0.9), both zero-G with identical +X impulse
            // on distinct Z lanes so they never collide with Box 10 at (0, 4, 0).
            SceneEntry {
                entity_id: 12,
                x: -4.0,
                y: 4.0,
                z: 4.0,
                half_extent: 0.25,
                a: 1.0,
                ..Default::default()
            },
            SceneEntry {
                entity_id: 13,
                x: -4.0,
                y: 8.0,
                z: -4.0,
                half_extent: 0.25,
                a: 1.0,
                ..Default::default()
            },
        ];

        let mut world = PhysicsWorld::from_entries_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            backend,
        )
        .expect("from_entries_with_backend");
        let mut led = LiveEditLedger::default();
        for e in &entries {
            assert!(led.note_spawn_entry(e));
        }

        // Attach RigidBody to boxes 10, 11, 12, 13.
        for (eid, cid, gs, ld) in [
            (10u32, 7010u64, 0.0_f32, 0.0_f32),
            (11, 7011, 1.0, 0.0),
            (12, 7012, 0.0, 0.0),
            (13, 7013, 0.0, 0.9),
        ] {
            assert!(led
                .apply_attach_component(eid, cid, ComponentKind::RigidBody)
                .is_success());
            assert!(led
                .apply_set_component_field(
                    cid,
                    edit_field_id::RIGID_BODY_GRAVITY_SCALE,
                    PropValue::F32(gs),
                )
                .is_success());
            assert!(led
                .apply_set_component_field(
                    cid,
                    edit_field_id::RIGID_BODY_LINEAR_DAMPING,
                    PropValue::F32(ld),
                )
                .is_success());
        }
        world.sync_procedural_box_projection(led.store());
        assert_eq!(world.row_dynamics_params_for_test(10), Some((0.0, 0.0)));
        assert_eq!(world.row_dynamics_params_for_test(11), Some((1.0, 0.0)));
        assert_eq!(world.row_dynamics_params_for_test(13), Some((0.0, 0.9)));

        // Seed identical initial horizontal Verlet delta on boxes 12 and 13.
        let row10 = world.entity_rows[&10].row_id as usize;
        let row11 = world.entity_rows[&11].row_id as usize;
        let row12 = world.entity_rows[&12].row_id as usize;
        let row13 = world.entity_rows[&13].row_id as usize;
        world.world.curr.world_transforms[row12].frame_delta_xyz = [0.1, 0.0, 0.0];
        world.world.curr.world_transforms[row13].frame_delta_xyz = [0.1, 0.0, 0.0];

        // Warmup tick + 40 steady ticks (0 hot grows after warmup).
        let _ = world.step_dt(DEFAULT_DT as f32);
        for _ in 0..40 {
            let _ = world.step_dt(DEFAULT_DT as f32);
            assert_eq!(
                world.last_tick_hot_grows_for_test(),
                0,
                "{backend:?}: steady tick must incur 0 hot grows"
            );
        }

        // Box 10 stayed at y=4.0 under zero-G.
        let y10 = world.world.curr.world_transforms[row10].position[1];
        assert!(
            (y10 - 4.0).abs() < 1e-4,
            "{backend:?}: zero-G box 10 must stay at y=4.0, got {y10}"
        );
        // Box 13 traveled strictly less than undamped Box 12.
        let dx12 = world.world.curr.world_transforms[row12].position[0] - (-4.0);
        let dx13 = world.world.curr.world_transforms[row13].position[0] - (-4.0);
        assert!(
            dx13 > 0.0 && dx13 < dx12 * 0.85,
            "{backend:?}: damped box 13 ({dx13}) must drift less than undamped box 12 ({dx12})"
        );

        // Force Box 11 into SLEEPING on the floor, then flip GravityScale = -1.5:
        // projection must wake it and next ticks must lift it above ground.
        world.world.curr.readiness[row11] =
            world.world.curr.readiness[row11].with_bits(ReadinessMask::SLEEPING);
        assert!(led
            .apply_set_component_field(
                7011,
                edit_field_id::RIGID_BODY_GRAVITY_SCALE,
                PropValue::F32(-1.5),
            )
            .is_success());
        world.sync_procedural_box_projection(led.store());
        assert!(
            !world.world.curr.readiness[row11].contains(ReadinessMask::SLEEPING),
            "{backend:?}: editing GravityScale must wake a sleeping Dynamic body"
        );
        for _ in 0..30 {
            let _ = world.step_dt(DEFAULT_DT as f32);
        }
        let y11 = world.world.curr.world_transforms[row11].position[1];
        assert!(
            y11 > 0.5,
            "{backend:?}: box 11 with GravityScale=-1.5 must rise off ground, got {y11}"
        );

        // Trash -> Restore preserves gravity_scale & linear_damping.
        assert!(world.despawn_entity_to_trash(13));
        assert!(world.restore_trashed_entity(13, 0).is_ok());
        assert_eq!(world.row_dynamics_params_for_test(13), Some((0.0, 0.9)));

        // Duplicate preserves gravity_scale & linear_damping.
        let dup_plan = led.prepare_duplicate_subtree(13, 0).expect("dup plan");
        let dup_id = dup_plan.remap.root_entity_id;
        assert!(world
            .spawn_duplicate_subtree(&dup_plan, [0.0, 0.0, -2.0])
            .is_ok());
        assert_eq!(
            world.row_dynamics_params_for_test(dup_id),
            Some((0.0, 0.9)),
            "{backend:?}: duplicated box must keep gravity_scale/linear_damping"
        );

        // Handover (Planned + CrashPoseOnly) restores gravity_scale & linear_damping from scene_snapshot.
        let snap = RoomSnapshot::from_scene_store(led.store(), 1, 1, [0u8; 32]);
        let snap_proto = snap.to_proto();
        let late_store = RoomSnapshot::from_proto(&snap_proto).to_scene_store();
        assert_eq!(
            alchemy_shared_sim::entity_rigid_body_view(&late_store, 11),
            Some(RigidBodyView {
                motion_type: RigidBodyMotionType::Dynamic,
                mass: 1.0,
                gravity_scale: -1.5,
                linear_damping: 0.0,
            })
        );
        let mut exported = world.export_sim_state("r-s789", 1, 1, 100, 50);
        exported.scene_snapshot = Some(snap_proto);
        for import_kind in [
            SimStateImportKind::Planned,
            SimStateImportKind::CrashPoseOnly,
        ] {
            let resumed = PhysicsWorld::from_sim_state_with_backend(
                &entries,
                LocoMode::Noclip,
                DEFAULT_MOVE_SPEED,
                backend,
                &exported,
                import_kind,
            )
            .expect("handover resume");
            assert_eq!(
                resumed.row_dynamics_params_for_test(11),
                Some((-1.5, 0.0)),
                "{backend:?}/{import_kind:?}: box 11 gravity_scale must restore"
            );
            assert_eq!(
                resumed.row_dynamics_params_for_test(13),
                Some((0.0, 0.9)),
                "{backend:?}/{import_kind:?}: box 13 linear_damping must restore"
            );
        }
    }
}

/// s-729: Newly created Empty entities (half_extent = 0.0, flags = 0) derive physics body
/// lifetime (promote/demote) and Grab authority strictly from Collider/Grabbable component
/// projection — never from legacy Manifest `SCENE_FLAG_GRABBABLE` or node `HALF_EXTENT`.
#[test]
fn s729_new_entity_physics_and_grab_are_component_projection_ssot_only() {
    use alchemy_protocol::{
        edit_field_id, encode_flags, SceneEntry, SCENE_FLAG_GRABBABLE, SCENE_FLAG_LOCKED,
        USER_ROOT_ENTITY_FIRST,
    };
    use alchemy_shared_sim::ComponentKind;

    let entries = vec![SceneEntry {
        entity_id: USER_ROOT_ENTITY_FIRST,
        x: 0.0,
        y: 1.6,
        z: 6.0,
        ..Default::default()
    }];
    let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
    let mut led = crate::live_edit::LiveEditLedger::default();

    // 1) Spawn a newly created Empty entity (half_extent = 0.0, flags = 0).
    let eid = 729;
    let empty_entry = SceneEntry {
        entity_id: eid,
        x: 0.0,
        y: 1.5,
        z: 0.0,
        half_extent: 0.0,
        flags: 0,
        a: 1.0,
        ..Default::default()
    };
    assert!(led.note_spawn_entry(&empty_entry));
    assert!(world
        .spawn_created_node(
            eid,
            0,
            [0.0, 1.5, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .is_ok());
    assert!(world.empty_nodes.contains(&eid));
    assert!(!world.boxes.entity_ids.contains(&eid));

    // Legacy FLAGS write and node HALF_EXTENT write before any Collider/Grabbable must not
    // promote or grant Grab.
    assert!(world
        .queue_live_set_field(
            eid,
            edit_field_id::FLAGS,
            &encode_flags(SCENE_FLAG_GRABBABLE),
            &[],
        )
        .is_ok());
    assert!(
        world
            .queue_live_set_field(eid, edit_field_id::HALF_EXTENT, &2.5f32.to_le_bytes(), &[])
            .is_err(),
        "s-729: live node HALF_EXTENT write must be rejected"
    );
    let _ = world.step_dt(DEFAULT_DT as f32);
    assert!(world.empty_nodes.contains(&eid));
    assert!(!world.boxes.entity_ids.contains(&eid));

    // 2a) Attach BoxCollider alone -> promotes solely via component projection; prior legacy
    //     SCENE_FLAG_GRABBABLE must NOT leak into boxes.grabbable.
    assert!(led
        .apply_attach_component(eid, 72901, ComponentKind::BoxCollider)
        .is_success());
    world.sync_procedural_box_projection(led.store());
    let idx = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == eid)
        .expect("BoxCollider must promote Empty to CuboidBoxes");
    assert!(!world.empty_nodes.contains(&eid));
    assert!(
        !world.boxes.grabbable[idx],
        "s-729: prior legacy SCENE_FLAG_GRABBABLE must not leak when only BoxCollider is attached"
    );
    assert_eq!(world.scene_flags.get(&eid).copied(), Some(0));
    let row = world.entity_rows[&eid].row_id as usize;
    assert!(world.world.curr.readiness[row].contains(ReadinessMask::COLLIDER));
    assert!((world.boxes.half_extents[idx] - 0.5).abs() < 1e-6);

    // 2b) Attach Grabbable -> grants Grab authority strictly via component projection.
    assert!(led
        .apply_attach_component(eid, 72902, ComponentKind::Grabbable)
        .is_success());
    world.sync_procedural_box_projection(led.store());
    assert!(world.boxes.grabbable[idx]);

    // 3) Clearing legacy SCENE_FLAG_GRABBABLE via FLAGS must NOT revoke Grabbable component authority.
    assert!(world
        .queue_live_set_field(
            eid,
            edit_field_id::FLAGS,
            &encode_flags(SCENE_FLAG_LOCKED),
            &[],
        )
        .is_ok());
    let _ = world.step_dt(DEFAULT_DT as f32);
    assert!(
        world.boxes.grabbable[idx],
        "s-729: legacy FLAGS write must not revoke Grabbable component SSoT"
    );
    assert_eq!(
        world.scene_flags.get(&eid).copied(),
        Some(SCENE_FLAG_LOCKED | SCENE_FLAG_GRABBABLE)
    );

    // 4) Detaching Grabbable revokes Grab, and writing legacy SCENE_FLAG_GRABBABLE cannot re-enable it.
    assert!(led.apply_detach_component(72902).is_success());
    world.sync_procedural_box_projection(led.store());
    assert!(!world.boxes.grabbable[idx]);
    assert!(world
        .queue_live_set_field(
            eid,
            edit_field_id::FLAGS,
            &encode_flags(SCENE_FLAG_GRABBABLE | SCENE_FLAG_LOCKED),
            &[],
        )
        .is_ok());
    let _ = world.step_dt(DEFAULT_DT as f32);
    assert!(
        !world.boxes.grabbable[idx],
        "s-729: legacy SCENE_FLAG_GRABBABLE must not grant Grab after Grabbable detach"
    );
    assert_eq!(
        world.scene_flags.get(&eid).copied(),
        Some(SCENE_FLAG_LOCKED)
    );

    // 5) Detaching BoxCollider demotes back to Empty (no lingering physics body).
    assert!(led.apply_detach_component(72901).is_success());
    world.sync_procedural_box_projection(led.store());
    assert!(world.empty_nodes.contains(&eid));
    assert!(!world.boxes.entity_ids.contains(&eid));
    assert!(!world.component_projected_boxes.contains(&eid));
    assert!(!world.world.curr.readiness[row].contains(ReadinessMask::COLLIDER));
    assert_eq!(world.scene_flags.get(&eid).copied(), Some(0));
}

/// s-790: Ring 2 Step 2 (`rigid_solver::step2_rigid`, backed by AVBD by default or optional `rapier`)
/// drives `RigidBody` + `BoxCollider` / `SphereCollider` entities with true OBB stacking,
/// rotational collision, Grab lift/drop coordination, and Late Join (`RoomSnapshot`) sync.
#[test]
fn s790_rigid_solver_obb_stacking_rotation_grab_and_late_join() {
    use alchemy_protocol::{SceneEntry, USER_ROOT_ENTITY_FIRST};
    use alchemy_shared_sim::{ComponentKind, RoomSnapshot};

    for backend in [SimBackendKind::EpochXpbd, SimBackendKind::MvccXpbd] {
        let entries = vec![SceneEntry {
            entity_id: USER_ROOT_ENTITY_FIRST,
            x: 0.0,
            y: 1.6,
            z: 6.0,
            ..Default::default()
        }];
        let mut world = PhysicsWorld::from_entries_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            backend,
        )
        .expect("world");
        let mut led = crate::live_edit::LiveEditLedger::default();

        let spawn_empty = |world: &mut PhysicsWorld,
                           led: &mut crate::live_edit::LiveEditLedger,
                           eid: u32,
                           pos: [f64; 3]| {
            let entry = SceneEntry {
                entity_id: eid,
                x: pos[0],
                y: pos[1],
                z: pos[2],
                half_extent: 0.0,
                flags: 0,
                a: 1.0,
                ..Default::default()
            };
            assert!(led.note_spawn_entry(&entry));
            assert!(world
                .spawn_created_node(
                    eid,
                    0,
                    [pos[0], pos[1], pos[2], 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0,],
                    0,
                    0.0,
                    alchemy_protocol::primitive_kind::EMPTY,
                )
                .is_ok());
        };

        // 1) Two stacked BoxCollider + RigidBody boxes (half_extent = 0.5 -> height = 1.0 each).
        spawn_empty(&mut world, &mut led, 7901, [0.0, 0.6, 0.0]);
        spawn_empty(&mut world, &mut led, 7902, [0.0, 1.8, 0.0]);
        // 2) Off-center box that hits the edge of a lower box and rotates.
        spawn_empty(&mut world, &mut led, 7903, [5.0, 0.55, 0.0]);
        spawn_empty(&mut world, &mut led, 7904, [5.8, 1.8, 0.0]);
        // 3) SphereCollider + RigidBody + Grabbable (within Grab reach of user root at (0, 1.6, 6.0)).
        spawn_empty(&mut world, &mut led, 7905, [-1.5, 2.0, 4.5]);

        for (i, eid) in [7901u32, 7902, 7903, 7904].into_iter().enumerate() {
            let base = 79000 + (i as u64) * 10;
            assert!(led
                .apply_attach_component(eid, base + 1, ComponentKind::BoxCollider)
                .is_success());
            assert!(led
                .apply_attach_component(eid, base + 2, ComponentKind::RigidBody)
                .is_success());
        }
        assert!(led
            .apply_attach_component(7905, 79051, ComponentKind::SphereCollider)
            .is_success());
        assert!(led
            .apply_attach_component(7905, 79052, ComponentKind::RigidBody)
            .is_success());
        assert!(led
            .apply_attach_component(7905, 79053, ComponentKind::Grabbable)
            .is_success());
        world.sync_procedural_box_projection(led.store());

        // Simulate 2 seconds (120 ticks @ 60Hz).
        for _ in 0..120 {
            assert!(world.step_dt(DEFAULT_DT as f32).is_ok());
        }

        // OBB stacking: bottom box at y ≈ 0.5, top box at y ≈ 1.5 (not bounding-sphere ~1.73).
        let r1 = world.entity_rows[&7901].row_id as usize;
        let r2 = world.entity_rows[&7902].row_id as usize;
        let y1 = world.world.curr.world_transforms[r1].position[1];
        let y2 = world.world.curr.world_transforms[r2].position[1];
        assert!(
            (y1 - 0.5).abs() < 0.08,
            "bottom box should rest at y≈0.5, got {y1}"
        );
        assert!(
            (y2 - 1.5).abs() < 0.12,
            "top box should stack on OBB at y≈1.5, got {y2}"
        );

        // Edge-impact box (7904) must rotate significantly (non-identity quaternion).
        let r4 = world.entity_rows[&7904].row_id as usize;
        let q4 = world.world.curr.world_transforms[r4].rotation;
        let rot_delta = q4[0].abs() + q4[1].abs() + q4[2].abs();
        assert!(
            rot_delta > 0.05,
            "off-center box should rotate on edge impact, got quat={q4:?}"
        );

        // Sphere (7905) rests on ground at y ≈ 0.5.
        let r5 = world.entity_rows[&7905].row_id as usize;
        let y5 = world.world.curr.world_transforms[r5].position[1];
        assert!(
            (y5 - 0.5).abs() < 0.1,
            "sphere should rest at y≈0.5, got {y5}"
        );

        // Grab coordination via production Grab API: lift sphere (7905), then release and verify it falls back.
        world.apply_grab(0, true, 7905, (-1.5, y5 as f32, 4.5));
        assert_eq!(world.grab_entity_id(0), Some(7905));
        world.apply_grab(0, true, 7905, (-1.5, 3.0, 4.5));
        for _ in 0..10 {
            assert!(world.step_dt(DEFAULT_DT as f32).is_ok());
        }
        assert!(
            world.world.curr.world_transforms[r5].position[1] > 2.2,
            "{backend:?}: grabbed sphere must follow grab target"
        );
        world.apply_grab(0, false, 7905, (-1.5, 3.0, 4.5));
        assert_eq!(world.grab_entity_id(0), None);
        for _ in 0..120 {
            assert!(world.step_dt(DEFAULT_DT as f32).is_ok());
        }
        let y5_after_drop = world.world.curr.world_transforms[r5].position[1];
        assert!(
            y5_after_drop < 1.0,
            "{backend:?}: released sphere must fall back to ground, got {y5_after_drop}"
        );

        // Late Join: RoomSnapshot + SimState roundtrip preserves RigidBody + Collider and rotated pose.
        let snap = RoomSnapshot::from_scene_store(led.store(), 1, 1, [0u8; 32]);
        let snap_proto = snap.to_proto();
        let late_store = RoomSnapshot::from_proto(&snap_proto).to_scene_store();
        assert!(alchemy_shared_sim::entity_rigid_body_view(&late_store, 7901).is_some());
        assert!(alchemy_shared_sim::entity_rigid_body_view(&late_store, 7905).is_some());
        let mut exported = world.export_sim_state("r-s790", 1, 1, 200, 100);
        exported.scene_snapshot = Some(snap_proto);
        let resumed = PhysicsWorld::from_sim_state_with_backend(
            &entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            backend,
            &exported,
            SimStateImportKind::Planned,
        )
        .expect("s-790 handover/late-join resume");
        let r4_resumed = resumed.entity_rows[&7904].row_id as usize;
        let q4_resumed = resumed.world.curr.world_transforms[r4_resumed].rotation;
        assert!(
            (q4_resumed[0].abs() + q4_resumed[1].abs() + q4_resumed[2].abs()) > 0.05,
            "{backend:?}: resumed box 7904 must preserve rotated quaternion"
        );
    }
}

/// s-808: Default room's 10 boxes are procedural component boxes; the 3x3 grid (10..=18)
/// is driven by AVBD `RigidBody` + `Grabbable`, while entity 19 remains a static procedural box.
#[test]
fn s808_default_room_procedural_boxes_drive_3x3_with_avbd_and_keep_box_19_static() {
    let entries = demo_entries_for_test();
    let store = demo_store_for_entries(&entries);
    let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
    world.sync_procedural_box_projection(&store);

    assert_eq!(world.boxes.len(), 10);
    // Entity 20 (Directional Light · s-810) and 21 (QuadMesh floor · s-812) remain transform-only empty nodes.
    assert_eq!(
        world.empty_node_entity_ids(),
        vec![
            alchemy_shared_sim::demo::DEMO_LIGHT_ENTITY_ID,
            alchemy_shared_sim::demo::DEMO_FLOOR_ENTITY_ID,
        ]
    );

    // All 10 boxes are component-projected procedural boxes with half_extent = 0.25.
    for eid in 10u32..=19 {
        assert!(
            world.component_projected_boxes.contains(&eid),
            "entity {eid} must be component-projected"
        );
        let idx = world
            .boxes
            .entity_ids
            .iter()
            .position(|&id| id == eid)
            .expect("demo box present");
        assert!((world.boxes.half_extents[idx] - 0.25).abs() < 1e-6);
        let row = world.entity_row(eid).unwrap().row_id;
        if eid <= 18 {
            assert!(
                world.boxes.grabbable[idx],
                "3x3 box {eid} must be grabbable"
            );
            assert!(
                world.rigid_body_rows.contains(&row),
                "3x3 box {eid} must be driven by AVBD RigidBody"
            );
            let (is_dyn, inv_mass) = world.row_dynamics_for_test(eid).unwrap();
            assert!(is_dyn && (inv_mass - 1.0).abs() < 1e-6);
        } else {
            assert!(!world.boxes.grabbable[idx], "box 19 must not be grabbable");
            assert!(
                !world.rigid_body_rows.contains(&row),
                "box 19 must remain static (no RigidBody)"
            );
            let (is_dyn, inv_mass) = world.row_dynamics_for_test(eid).unwrap();
            assert!(!is_dyn && inv_mass == 0.0);
        }
    }

    // Lift box 10 (3x3 AVBD) and box 19 (static) to y = 2.0, then simulate 120 ticks:
    // box 10 falls under AVBD gravity and settles on ground (y ≈ 0.25); box 19 stays at y = 2.0.
    let r10 = world.entity_row(10).unwrap().row_id as usize;
    let r19 = world.entity_row(19).unwrap().row_id as usize;
    world.world.curr.world_transforms[r10].position[1] = 2.0;
    world.world.prev.world_transforms[r10].position[1] = 2.0;
    world.world.curr.world_transforms[r19].position[1] = 2.0;
    world.world.prev.world_transforms[r19].position[1] = 2.0;
    for _ in 0..120 {
        world.step();
    }
    let y10 = world.world.curr.world_transforms[r10].position[1];
    let y19 = world.world.curr.world_transforms[r19].position[1];
    assert!(
        (y10 - 0.25).abs() < 0.05,
        "3x3 box 10 must fall via AVBD and settle near y=0.25, got {y10}"
    );
    assert!(
        (y19 - 2.0).abs() < 1e-6,
        "static box 19 must remain airborne at y=2.0, got {y19}"
    );

    // Grab check: 3x3 box 14 is grabbable; static box 19 is rejected.
    let (bx14, by14, bz14) = world.box_pose(4).0;
    world.apply_grab(0, true, 14, (bx14, by14, bz14));
    assert_eq!(world.grab_entity_id(0), Some(14));
    let (bx19, by19, bz19) = world.box_pose(9).0;
    world.apply_grab(1, true, 19, (bx19, by19, bz19));
    assert_eq!(world.grab_entity_id(1), None);

    // CrashPromote pose-only fallback (`scene_snapshot == None`, canonical `fallback_store` provided):
    // must project the 10 procedural boxes before `apply_sim_state_entities` so Grab on 14 survives.
    let mut crash_state = world.export_sim_state("r-s808", 1, 1, 121, 60);
    crash_state.scene_snapshot = None;
    let recovered = PhysicsWorld::from_sim_state_with_backend_and_fallback_store(
        &entries,
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        SimBackendKind::EpochXpbd,
        &crash_state,
        SimStateImportKind::CrashPoseOnly,
        Some(&store),
    )
    .expect("s-808 pose-only crash promote recovery");
    assert_eq!(recovered.boxes.len(), 10);
    assert_eq!(recovered.grab_entity_id(0), Some(14));
    let r14_rec = recovered.entity_row(14).unwrap().row_id;
    assert!(recovered.rigid_body_rows.contains(&r14_rec));
}

/// s-810: Default room's Directional Light entity (`entity_id = 20`) remains an idle
/// transform-only empty node (does not keep `has_pending_procedural_box_empties` polling)
/// and reflects live `ROT_QUAT` edits into `empty_pose_for(20)`.
#[test]
fn s810_default_room_light_entity_tracks_rot_quat_live_edit_and_stays_idle_empty() {
    let entries = demo_entries_for_test();
    let store = demo_store_for_entries(&entries);
    let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
    world.sync_procedural_box_projection(&store);

    let light_id = alchemy_shared_sim::demo::DEMO_LIGHT_ENTITY_ID;
    let floor_id = alchemy_shared_sim::demo::DEMO_FLOOR_ENTITY_ID;
    assert_eq!(world.empty_node_entity_ids(), vec![light_id, floor_id]);
    assert!(
        !world.has_pending_procedural_box_empties(&store),
        "idle Light & QuadMesh floor empty nodes must not trigger per-tick O(scene) projection polling"
    );

    let rot_z90 = [
        0.0f64,
        0.0,
        std::f64::consts::FRAC_1_SQRT_2,
        std::f64::consts::FRAC_1_SQRT_2,
    ];
    let val = alchemy_protocol::encode_quat_f64(rot_z90);
    world
        .queue_live_set_field(
            light_id,
            alchemy_protocol::edit_field_id::ROT_QUAT,
            &val,
            &[],
        )
        .expect("queue ROT_QUAT edit on Light entity");
    world.step_dt(1.0 / 60.0).expect("step_dt");

    let (_pos, rot) = world
        .empty_pose_for(light_id)
        .expect("Light entity pose present after ROT_QUAT edit");
    assert!((rot[2] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
    assert!((rot[3] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
}

/// s-883: Host projects anisotropic `BoxCollider` `Size` + `Offset` into Ring 2 `ColliderShape`
/// and `SimArena` without collapsing to a uniform cube, updates on live `BOX_COLLIDER_OFFSET` edit,
/// and supports Grab on the promoted `ObjectRoot`.
#[test]
fn s883_host_projects_anisotropic_box_collider_size_and_offset_and_grabs() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{
        ColliderShape, ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore,
    };

    let root = 900u32;
    let mut entries = demo_entries_for_test();
    entries.push(alchemy_protocol::SceneEntry {
        entity_id: root,
        x: 0.0,
        y: 1.5,
        z: 3.0,
        half_extent: 0.0,
        flags: 0,
        ..Default::default()
    });
    let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
    let mut store = SceneStore::new();
    assert!(store.seed_node(root, None));
    for (lamport, cid, kind) in [
        (1, 9001, ComponentKind::ObjectRoot),
        (2, 9002, ComponentKind::Grabbable),
        (3, 9003, ComponentKind::BoxCollider),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(lamport, 0),
                component_id: cid,
                owner: root,
                kind,
            })
            .is_success());
    }
    let size = [0.5_f32, 0.04, 0.02];
    let offset1 = [0.0_f32, 0.28, 0.0];
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(4, 0),
            component_id: 9003,
            prop_key: edit_field_id::BOX_COLLIDER_SIZE,
            value: PropValue::F32x3(size),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(5, 0),
            component_id: 9003,
            prop_key: edit_field_id::BOX_COLLIDER_OFFSET,
            value: PropValue::F32x3(offset1),
        })
        .is_success());

    let patches = store.drain_patches();
    let _ = world.apply_sim_patches(&patches);
    world.sync_procedural_box_projection(&store);

    let root_row = match world.entity_row(root) {
        Some(h) => h.row_id,
        None => panic!("expected root row"),
    };
    assert_eq!(
        world.world.curr.colliders[root_row as usize],
        ColliderShape::box_shape(size, offset1)
    );

    // Live Offset update emits SetProceduralBounds -> updates SimArena + Ring 2 ColliderShape.
    let offset2 = [0.0_f32, -0.25, 0.05];
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(6, 0),
            component_id: 9003,
            prop_key: edit_field_id::BOX_COLLIDER_OFFSET,
            value: PropValue::F32x3(offset2),
        })
        .is_success());
    let patches2 = store.drain_patches();
    assert!(world.apply_sim_patches(&patches2) >= 1);
    world.sync_procedural_box_projection(&store);
    if let Err(err) = world.step_dt(DEFAULT_DT as f32) {
        panic!("step_dt failed: {err:?}");
    }
    assert_eq!(
        world.world.curr.colliders[root_row as usize],
        ColliderShape::box_shape(size, offset2)
    );
    assert_eq!(world.arena.procedural_bounds_offset(root_row), offset2);

    // Grab moves ObjectRoot cleanly.
    world.teleport_user_root(0, (0.0, 1.5, 4.0));
    world.apply_grab_with_rot_gated(0, true, root, (0.0, 1.5, 3.0), [0.0; 4], true);
    assert_eq!(world.grab_entity_id(0), Some(root));
}
