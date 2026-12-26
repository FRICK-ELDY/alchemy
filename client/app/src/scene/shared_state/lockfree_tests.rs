//! s-1094 lock-free `shared_state` read path: generation fail-closed, remount clear,
//! multi-thread stress, and contended vs uncontended read microbench.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;
use std::time::Instant;

use super::state::SharedState;
use crate::scene::pose_uniforms::{BoxDefs, EntityPose, VisualOverrideEntry, WorldView};

fn pose_x(x: f32) -> EntityPose {
    EntityPose {
        x,
        ..EntityPose::default()
    }
}

#[test]
fn world_read_resolves_entity_id_and_rejects_stale_generation() {
    let shared = SharedState::new_for_test();
    {
        let mut world = shared.world.write();
        world.entities.insert(7, pose_x(1.0));
        world.entity_holders.insert(7, 3);
    }
    let handle = {
        let read = shared.world.read();
        assert_eq!(read.pose(7).map(|p| p.x), Some(1.0));
        assert_eq!(read.holder(7), Some(3));
        match read.handle_for(7) {
            Some(h) => h,
            None => panic!("live entity must publish a slot handle"),
        }
    };
    {
        let mut world = shared.world.write();
        world.entities.remove(&7);
        world.entity_holders.remove(&7);
    }
    let read = shared.world.read();
    assert!(read.pose(7).is_none());
    assert!(read.pose_for_handle(handle).is_none());
}

#[test]
fn holder_only_update_is_visible_to_lockfree_readers() {
    let shared = SharedState::new_for_test();
    {
        let mut world = shared.world.write();
        world.entities.insert(4, pose_x(1.0));
        world.entity_holders.insert(4, 1);
    }
    assert_eq!(shared.world.read().holder(4), Some(1));
    {
        let mut world = shared.world.write();
        world.entity_holders.insert(4, 3);
    }
    assert_eq!(shared.world.read().holder(4), Some(3));
    assert_eq!(shared.world.read().pose(4).map(|p| p.x), Some(1.0));
}

#[test]
fn world_clear_on_leave_retires_previous_generation() {
    let shared = SharedState::new_for_test();
    {
        let mut world = shared.world.write();
        world.entities.insert(1, pose_x(4.0));
        world.last_frame_tick = Some(9);
    }
    assert_eq!(shared.world.last_frame_tick(), Some(9));
    shared.world.clear();
    let read = shared.world.read();
    assert!(read.pose(1).is_none());
    assert!(shared.world.last_frame_tick().is_none());
}

#[test]
fn box_defs_and_pending_mesh_readers_do_not_need_writer_mutex() {
    let shared = SharedState::new_for_test();
    {
        let mut defs = shared.box_defs.write();
        defs.grabbable.insert(11);
        defs.half_extents.insert(11, 0.4);
    }
    let snap = shared.box_defs_snapshot();
    assert!(snap.grabbable.contains(&11));
    {
        let mut pending = shared.pending_world_mesh.write();
        pending.clear_to_empty_shell();
    }
    let loaded = shared.pending_world_mesh.load();
    assert!(loaded.empty_shell);
    shared.pending_mesh_epoch.fetch_add(1, Ordering::SeqCst);
    let mut applied = 0;
    let Some(state) = shared.pending_mesh_if_newer(&mut applied) else {
        panic!("reader must observe a newer pending mesh snapshot without the writer mutex");
    };
    assert!(state.empty_shell);
}

#[test]
fn volatile_overrides_publish_individual_entries() {
    let shared = SharedState::new_for_test();
    shared
        .volatile_visual_overrides
        .apply_wire([VisualOverrideEntry {
            component_id: 101,
            kind: 1,
            v0: 0.5,
            v1: 0.0,
            v2: 0.0,
        }]);
    let snap = shared.volatile_visual_overrides.snapshot();
    assert_eq!(snap.light_intensity.get(&101).copied(), Some(0.5));
    shared.volatile_visual_overrides.clear();
    assert!(shared
        .volatile_visual_overrides
        .snapshot()
        .light_intensity
        .is_empty());
}

#[test]
fn concurrent_readers_writers_and_remount_clear_do_not_observe_corruption() {
    let shared = Arc::new(SharedState::new_for_test());
    {
        let mut world = shared.world.write();
        for id in 1..=32 {
            world.entities.insert(id, pose_x(id as f32));
        }
    }
    let stop = Arc::new(AtomicBool::new(false));
    let panics = Arc::new(AtomicU64::new(0));
    let barrier = Arc::new(Barrier::new(4));
    let mut joins = Vec::new();
    for reader_id in 0..2 {
        let shared = Arc::clone(&shared);
        let stop = Arc::clone(&stop);
        let panics = Arc::clone(&panics);
        let barrier = Arc::clone(&barrier);
        joins.push(thread::spawn(move || {
            barrier.wait();
            while !stop.load(Ordering::Relaxed) {
                let read = shared.world.read();
                read.for_each_pose(|id, pose| {
                    if !pose.x.is_finite() || id == 0 {
                        panics.fetch_add(1, Ordering::Relaxed);
                    }
                });
                let _ = shared.box_defs_snapshot();
                let _ = shared.volatile_visual_overrides.snapshot();
                let _ = reader_id;
            }
        }));
    }
    {
        let shared = Arc::clone(&shared);
        let stop = Arc::clone(&stop);
        let barrier = Arc::clone(&barrier);
        joins.push(thread::spawn(move || {
            barrier.wait();
            let mut tick = 1u64;
            while !stop.load(Ordering::Relaxed) {
                {
                    let mut world = shared.world.write();
                    world.last_frame_tick = Some(tick);
                    for id in 1..=32 {
                        world.entities.insert(id, pose_x(tick as f32 + id as f32));
                    }
                }
                shared
                    .volatile_visual_overrides
                    .apply_wire([VisualOverrideEntry {
                        component_id: 5,
                        kind: 1,
                        v0: (tick % 10) as f32,
                        v1: 0.0,
                        v2: 0.0,
                    }]);
                tick = tick.wrapping_add(1);
            }
        }));
    }
    {
        let shared = Arc::clone(&shared);
        let stop = Arc::clone(&stop);
        let barrier = Arc::clone(&barrier);
        joins.push(thread::spawn(move || {
            barrier.wait();
            for _ in 0..40 {
                shared.world.clear();
                {
                    let mut world = shared.world.write();
                    for id in 1..=32 {
                        world.entities.insert(id, pose_x(id as f32));
                    }
                }
                thread::yield_now();
            }
            stop.store(true, Ordering::Relaxed);
        }));
    }
    for join in joins {
        if join.join().is_err() {
            panic!("stress worker panicked");
        }
    }
    assert_eq!(panics.load(Ordering::Relaxed), 0);
    let read = shared.world.read();
    read.for_each_pose(|id, pose| {
        assert!(pose.x.is_finite(), "entity {id} pose must stay finite");
    });
    for id in 1..=32 {
        assert!(
            read.pose(id).is_some(),
            "live entity {id} must remain visible after remount-style clear"
        );
    }
}

#[test]
fn concurrent_replace_does_not_hide_live_entity() {
    let shared = Arc::new(SharedState::new_for_test());
    {
        let mut world = shared.world.write();
        world.entities.insert(7, pose_x(1.0));
    }
    let stop = Arc::new(AtomicBool::new(false));
    let misses = Arc::new(AtomicU64::new(0));
    let barrier = Arc::new(Barrier::new(2));
    let reader_shared = Arc::clone(&shared);
    let reader_stop = Arc::clone(&stop);
    let reader_misses = Arc::clone(&misses);
    let reader_barrier = Arc::clone(&barrier);
    let reader = thread::spawn(move || {
        reader_barrier.wait();
        while !reader_stop.load(Ordering::Relaxed) {
            if reader_shared.world.read().pose(7).is_none() {
                reader_misses.fetch_add(1, Ordering::Relaxed);
            }
        }
    });
    barrier.wait();
    for i in 0..2_000 {
        // One publish: entity stays live while the slab value is replaced.
        let mut world = shared.world.write();
        world.entities.remove(&7);
        world.entities.insert(7, pose_x(i as f32));
    }
    stop.store(true, Ordering::Relaxed);
    if reader.join().is_err() {
        panic!("replace reader panicked");
    }
    assert_eq!(misses.load(Ordering::Relaxed), 0);
    let stale = {
        let read = shared.world.read();
        match read.handle_for(7) {
            Some(h) => h,
            None => panic!("live entity must publish a slot handle"),
        }
    };
    shared.world.clear();
    {
        let mut world = shared.world.write();
        world.entities.insert(7, pose_x(9.0));
    }
    let read = shared.world.read();
    assert!(read.pose(7).is_some());
    assert!(read.pose_for_handle(stale).is_none());
}

#[test]
fn remount_generation_bump_does_not_clear_world_or_overrides() {
    let shared = SharedState::new_for_test();
    {
        let mut world = shared.world.write();
        world.entities.insert(3, pose_x(2.0));
    }
    shared
        .volatile_visual_overrides
        .apply_wire([VisualOverrideEntry {
            component_id: 9,
            kind: 2,
            v0: 0.1,
            v1: 0.2,
            v2: 0.3,
        }]);
    shared.remount_generation.fetch_add(1, Ordering::SeqCst);
    assert!(shared.world.read().pose(3).is_some());
    let snap = shared.volatile_visual_overrides.snapshot();
    assert_eq!(
        snap.material_emissive.get(&9).copied(),
        Some([0.1, 0.2, 0.3])
    );
    assert!(snap.emissive_rev > 0);
}

fn bench_reads(shared: &SharedState, iters: u32) -> u128 {
    let start = Instant::now();
    for _ in 0..iters {
        let read = shared.world.read();
        let _ = read.pose(1);
        let _ = shared.box_defs_snapshot();
    }
    start.elapsed().as_nanos()
}

fn bench_mutex_reads(world: &Mutex<WorldView>, box_defs: &Mutex<Arc<BoxDefs>>, iters: u32) -> u128 {
    let start = Instant::now();
    for _ in 0..iters {
        if let Ok(guard) = world.lock() {
            let _ = guard.entities.get(&1).copied();
        }
        if let Ok(guard) = box_defs.lock() {
            let _ = Arc::clone(&guard);
        }
    }
    start.elapsed().as_nanos()
}

#[test]
fn read_hot_path_microbench_records_contention_and_idle() {
    let shared = Arc::new(SharedState::new_for_test());
    {
        let mut world = shared.world.write();
        world.entities.insert(1, pose_x(1.0));
        let mut defs = shared.box_defs.write();
        defs.grabbable.insert(1);
    }
    let mutex_world = Arc::new(Mutex::new(WorldView::default()));
    let mutex_defs = Arc::new(Mutex::new(Arc::new(BoxDefs::default())));
    {
        let mut world = mutex_world
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        world.entities.insert(1, pose_x(1.0));
        let mut defs = mutex_defs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *defs = {
            let mut next = BoxDefs::default();
            next.grabbable.insert(1);
            Arc::new(next)
        };
    }
    let mutex_idle_ns = bench_mutex_reads(&mutex_world, &mutex_defs, 20_000);
    let idle_ns = bench_reads(&shared, 20_000);

    let mutex_stop = Arc::new(AtomicBool::new(false));
    let mutex_world_w = Arc::clone(&mutex_world);
    let mutex_stop_w = Arc::clone(&mutex_stop);
    let mutex_writer = thread::spawn(move || {
        let mut x = 0.0f32;
        while !mutex_stop_w.load(Ordering::Relaxed) {
            {
                let mut world = mutex_world_w
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                for id in 1..=64 {
                    world.entities.insert(id, pose_x(x + id as f32));
                }
            }
            x += 0.001;
        }
    });
    let mutex_contended_ns = bench_mutex_reads(&mutex_world, &mutex_defs, 20_000);
    mutex_stop.store(true, Ordering::Relaxed);
    if mutex_writer.join().is_err() {
        panic!("mutex bench writer panicked");
    }

    let stop = Arc::new(AtomicBool::new(false));
    let writer_shared = Arc::clone(&shared);
    let writer_stop = Arc::clone(&stop);
    let writer = thread::spawn(move || {
        let mut x = 0.0f32;
        while !writer_stop.load(Ordering::Relaxed) {
            {
                let mut world = writer_shared.world.write();
                for id in 1..=64 {
                    world.entities.insert(id, pose_x(x + id as f32));
                }
            }
            x += 0.001;
        }
    });
    let contended_ns = bench_reads(&shared, 20_000);
    stop.store(true, Ordering::Relaxed);
    if writer.join().is_err() {
        panic!("bench writer panicked");
    }
    eprintln!(
        "s-1094 read microbench: mutex_idle_ns={mutex_idle_ns} mutex_contended_ns={mutex_contended_ns} lockfree_idle_ns={idle_ns} lockfree_contended_ns={contended_ns} iters=20000"
    );
    assert!(mutex_idle_ns > 0);
    assert!(mutex_contended_ns > 0);
    assert!(idle_ns > 0);
    assert!(contended_ns > 0);
}
