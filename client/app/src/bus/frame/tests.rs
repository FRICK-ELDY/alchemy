use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicU64;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use alchemy_protocol::{Entity, RenderFrame, MOORE_NEIGHBORHOOD_LEN};
use alchemy_shared_sim::spatial::CellId;
use zenoh::bytes::ZBytes;

use super::apply::{apply_delta_entities, ApplyFrameOutcome};
use super::lod::{
    apply_lod_delta_entities, apply_lod_drain_frames, enter_snapshot_action, EnterSnapAction,
};
use super::sample_gate::clear_enter_pending_after_interest_snapshot;
use super::subscription::{
    aoi_periodic_prune_due, maybe_advance_interest_center, moore_cell_set, moore_lod_set,
    prune_entities_outside_moore, prune_lod_user_roots_outside, sync_moore_cell_subscribers,
    AOI_PERIODIC_PRUNE_INTERVAL,
};
use crate::scene::{EntityPose, WorldView, LOCAL_USER_ROOT_UNSET};

fn sample_entity(id: u32, x: f64) -> Entity {
    alchemy_protocol::entity_at(id, x, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0)
}

#[test]
fn gap_delta_does_not_mutate_entities_and_signals_resync() {
    let mut world = WorldView {
        last_frame_tick: Some(10),
        last_frame_from_room: true,
        cell_tick_upsert_guard: Default::default(),
        entities: [(
            1,
            EntityPose {
                x: 1.0,
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    };
    let before = world.entities.clone();

    let outcome = apply_delta_entities(&mut world, 12, &[sample_entity(1, 9.0)], &[], false, true);

    assert_eq!(outcome, ApplyFrameOutcome::NeedResync);
    assert_eq!(world.last_frame_tick, Some(10));
    assert_eq!(world.entities, before);
}

#[test]
fn consecutive_delta_applies_and_advances_tick() {
    let mut world = WorldView {
        last_frame_tick: Some(10),
        last_frame_from_room: true,
        cell_tick_upsert_guard: Default::default(),
        entities: Default::default(),
        ..Default::default()
    };

    let outcome = apply_delta_entities(&mut world, 11, &[sample_entity(7, 3.0)], &[], false, true);

    assert_eq!(outcome, ApplyFrameOutcome::Applied);
    assert_eq!(world.last_frame_tick, Some(11));
    assert!(world.last_frame_from_room);
    assert!((world.entities.get(&7).unwrap().x - 3.0).abs() < f32::EPSILON);
}

#[test]
fn delta_applies_quat_and_scale() {
    let mut world = WorldView {
        last_frame_tick: Some(1),
        last_frame_from_room: true,
        cell_tick_upsert_guard: Default::default(),
        entities: Default::default(),
        ..Default::default()
    };
    let e = alchemy_protocol::entity_trs(
        10,
        0.0,
        0.25,
        0.0,
        [0.0, 0.0, 0.70710677, 0.70710677],
        [2.0, 1.0, 0.5],
        1.0,
        1.0,
        1.0,
        1.0,
    );

    let outcome = apply_delta_entities(&mut world, 2, &[e], &[], false, true);

    assert_eq!(outcome, ApplyFrameOutcome::Applied);
    let p = world.entities.get(&10).unwrap();
    assert!((p.qw - 0.70710677).abs() < 1e-5);
    assert!((p.sx - 2.0).abs() < f32::EPSILON);
    assert!((p.sz - 0.5).abs() < f32::EPSILON);
}

#[test]
fn snapshot_replace_skips_tick_gate() {
    let mut world = WorldView {
        last_frame_tick: Some(100),
        last_frame_from_room: true,
        cell_tick_upsert_guard: Default::default(),
        entities: [(1, EntityPose::default())].into(),
        ..Default::default()
    };

    let outcome = apply_delta_entities(&mut world, 5, &[sample_entity(2, 1.5)], &[], true, true);

    assert_eq!(outcome, ApplyFrameOutcome::Applied);
    assert_eq!(world.last_frame_tick, Some(5));
    assert!(world.last_frame_from_room);
    assert!(!world.entities.contains_key(&1));
    assert!(world.entities.contains_key(&2));
}

/// Host must stamp snapshot with *last published* tick. If it wrongly used the next
/// unpublished `net_tick`, the following delta would share that tick and DropStale —
/// entity updates stall forever (x0024 regression).
#[test]
fn after_snapshot_next_published_tick_applies_same_tick_is_stale() {
    let mut world = WorldView::default();
    let snap = apply_delta_entities(&mut world, 5, &[sample_entity(1, 1.0)], &[], true, true);
    assert_eq!(snap, ApplyFrameOutcome::Applied);
    assert_eq!(world.last_frame_tick, Some(5));
    assert!(world.last_frame_from_room);

    // Wrong host: snapshot.tick == next delta.tick → DropStale, pose stuck.
    let same = apply_delta_entities(&mut world, 5, &[sample_entity(1, 9.0)], &[], false, true);
    assert_eq!(same, ApplyFrameOutcome::Dropped);
    assert!((world.entities.get(&1).unwrap().x - 1.0).abs() < f32::EPSILON);

    // Correct host: next publish is last_published+1.
    let next = apply_delta_entities(&mut world, 6, &[sample_entity(1, 9.0)], &[], false, true);
    assert_eq!(next, ApplyFrameOutcome::Applied);
    assert_eq!(world.last_frame_tick, Some(6));
    assert!((world.entities.get(&1).unwrap().x - 9.0).abs() < f32::EPSILON);
}

/// x00c2: cell-scoped removes clear entities (host exit/despawn on old cell topic).
#[test]
fn cell_removes_clear_entities() {
    let mut world = WorldView::default();
    assert_eq!(
        apply_delta_entities(
            &mut world,
            1,
            &[sample_entity(1, 1.0)],
            &[],
            false,
            /* from_room */ false,
        ),
        ApplyFrameOutcome::Applied
    );
    assert!(world.entities.contains_key(&1));
    assert_eq!(
        apply_delta_entities(&mut world, 2, &[], &[1], false, false),
        ApplyFrameOutcome::Applied
    );
    assert!(!world.entities.contains_key(&1));
    assert!(!world.last_frame_from_room);
}

/// x00c3: same-tick new-cell upsert then old-cell remove → merge; entity stays (Room 無し).
#[test]
fn cell_exit_same_tick_upsert_then_remove_merges() {
    let mut world = WorldView::default();
    assert_eq!(
        apply_delta_entities(&mut world, 4, &[sample_entity(1, 1.0)], &[], false, false),
        ApplyFrameOutcome::Applied
    );

    assert_eq!(
        apply_delta_entities(&mut world, 5, &[sample_entity(1, 32.0)], &[], false, false),
        ApplyFrameOutcome::Applied
    );
    assert!((world.entities.get(&1).unwrap().x - 32.0).abs() < f32::EPSILON);
    assert!(world.cell_tick_upsert_guard.contains(&1));

    // Old cell remove same tick merges; guarded upsert wins.
    assert_eq!(
        apply_delta_entities(&mut world, 5, &[], &[1], false, false),
        ApplyFrameOutcome::Applied
    );
    assert!(!world.last_frame_from_room);
    assert!((world.entities.get(&1).unwrap().x - 32.0).abs() < f32::EPSILON);
}

/// x00c3: reverse arrival — old-cell remove then new-cell upsert merges (Room 無し).
#[test]
fn cell_exit_same_tick_remove_then_upsert_merges() {
    let mut world = WorldView::default();
    assert_eq!(
        apply_delta_entities(&mut world, 4, &[sample_entity(1, 1.0)], &[], false, false),
        ApplyFrameOutcome::Applied
    );

    assert_eq!(
        apply_delta_entities(&mut world, 5, &[], &[1], false, false),
        ApplyFrameOutcome::Applied
    );
    assert!(!world.entities.contains_key(&1));

    assert_eq!(
        apply_delta_entities(&mut world, 5, &[sample_entity(1, 32.0)], &[], false, false),
        ApplyFrameOutcome::Applied
    );
    assert!(!world.last_frame_from_room);
    assert!((world.entities.get(&1).unwrap().x - 32.0).abs() < f32::EPSILON);
    assert!(world.cell_tick_upsert_guard.contains(&1));
}

/// x00c3: within a single cell frame, upserts∩removes stays remove-wins (host 契約).
#[test]
fn cell_same_frame_upsert_remove_intersection_remove_wins() {
    let mut world = WorldView::default();
    assert_eq!(
        apply_delta_entities(&mut world, 1, &[sample_entity(1, 8.0)], &[1], false, false,),
        ApplyFrameOutcome::Applied
    );
    assert!(!world.entities.contains_key(&1));
    assert!(!world.cell_tick_upsert_guard.contains(&1));
}

/// x00c3: mid-merge intersection still remove-wins even if id was already guarded.
#[test]
fn cell_merge_same_frame_intersection_remove_wins_over_guard() {
    let mut world = WorldView::default();
    assert_eq!(
        apply_delta_entities(&mut world, 1, &[sample_entity(1, 1.0)], &[], false, false),
        ApplyFrameOutcome::Applied
    );
    assert!(world.cell_tick_upsert_guard.contains(&1));

    // Same tick, another cell frame with upsert∩remove for the guarded id.
    assert_eq!(
        apply_delta_entities(&mut world, 1, &[sample_entity(1, 9.0)], &[1], false, false,),
        ApplyFrameOutcome::Applied
    );
    assert!(!world.entities.contains_key(&1));
    assert!(!world.cell_tick_upsert_guard.contains(&1));
}

/// x00c3/x00c5: Room same-tick override API (Room opt-out / gate regression; not cell-mainline runtime).
#[test]
fn room_overrides_same_tick_after_multi_cell_merge() {
    let mut world = WorldView::default();
    assert_eq!(
        apply_delta_entities(&mut world, 4, &[sample_entity(1, 1.0)], &[], false, false),
        ApplyFrameOutcome::Applied
    );
    assert_eq!(
        apply_delta_entities(&mut world, 5, &[sample_entity(1, 32.0)], &[], false, false),
        ApplyFrameOutcome::Applied
    );
    assert_eq!(
        apply_delta_entities(&mut world, 5, &[], &[1], false, false),
        ApplyFrameOutcome::Applied
    );
    assert!(!world.last_frame_from_room);
    assert!(world.cell_tick_upsert_guard.contains(&1));
    assert!((world.entities.get(&1).unwrap().x - 32.0).abs() < f32::EPSILON);

    assert_eq!(
        apply_delta_entities(
            &mut world,
            5,
            &[sample_entity(1, 40.0), sample_entity(2, 2.0)],
            &[],
            false,
            /* from_room */ true,
        ),
        ApplyFrameOutcome::Applied
    );
    assert!(world.last_frame_from_room);
    assert!(world.cell_tick_upsert_guard.is_empty());
    assert!((world.entities.get(&1).unwrap().x - 40.0).abs() < f32::EPSILON);
    assert!(world.entities.contains_key(&2));

    // Late cell after Room stays DropStale.
    assert_eq!(
        apply_delta_entities(&mut world, 5, &[], &[2], false, false),
        ApplyFrameOutcome::Dropped
    );
    assert!(world.entities.contains_key(&2));
}

/// x00c0/x00c5: cell partial then same-tick Room full overrides (gate regression; Room opt-out path).
#[test]
fn room_overrides_same_tick_after_partial_cell() {
    let mut world = WorldView::default();
    let cell = apply_delta_entities(
        &mut world,
        3,
        &[sample_entity(1, 1.0)],
        &[],
        false,
        /* from_room */ false,
    );
    assert_eq!(cell, ApplyFrameOutcome::Applied);
    assert!(!world.last_frame_from_room);
    assert!((world.entities.get(&1).unwrap().x - 1.0).abs() < f32::EPSILON);

    let room = apply_delta_entities(
        &mut world,
        3,
        &[sample_entity(1, 9.0), sample_entity(2, 4.0)],
        &[99],
        false,
        /* from_room */ true,
    );
    assert_eq!(room, ApplyFrameOutcome::Applied);
    assert!(world.last_frame_from_room);
    assert!((world.entities.get(&1).unwrap().x - 9.0).abs() < f32::EPSILON);
    assert!(world.entities.contains_key(&2));

    // Second Room same tick stays DropStale (x0024).
    let dup = apply_delta_entities(&mut world, 3, &[sample_entity(1, 0.0)], &[], false, true);
    assert_eq!(dup, ApplyFrameOutcome::Dropped);

    // Peer cell same tick after Room stays DropStale.
    let late_cell =
        apply_delta_entities(&mut world, 3, &[sample_entity(1, 0.0)], &[], false, false);
    assert_eq!(late_cell, ApplyFrameOutcome::Dropped);
}

// Identity / presence pin / gen-rev unit tables live in alchemy-client-trust (x0070).

/// x00c6: Moore per-key declares (≤27) must succeed on a local peer.
#[test]
fn moore_per_key_declare_subscriber_ok() {
    use alchemy_protocol::LOCAL_WIRE_CAP;
    use zenoh::Config;
    use zenoh::Wait;

    let mut config = Config::default();
    config.insert_json5("mode", r#""peer""#).expect("mode");
    config
        .insert_json5("listen/endpoints", r#"["tcp/127.0.0.1:0"]"#)
        .expect("listen");
    config
        .insert_json5("scouting/multicast/enabled", "false")
        .expect("scouting");
    let session = zenoh::open(config).wait().expect("zenoh open");
    let (tx, _rx) = mpsc::sync_channel::<ZBytes>(8);
    let dropped = Arc::new(AtomicU64::new(0));
    let mut subs = HashMap::new();
    sync_moore_cell_subscribers(
        &session,
        "local",
        LOCAL_WIRE_CAP,
        CellId([0, 0, 0]),
        &tx,
        &dropped,
        &mut subs,
    )
    .expect("declare Moore per-key");
    assert_eq!(subs.len(), MOORE_NEIGHBORHOOD_LEN);
    // Diff resub to a neighbor center must stay ≤27.
    sync_moore_cell_subscribers(
        &session,
        "local",
        LOCAL_WIRE_CAP,
        CellId([1, 0, 0]),
        &tx,
        &dropped,
        &mut subs,
    )
    .expect("resub Moore per-key");
    assert_eq!(subs.len(), MOORE_NEIGHBORHOOD_LEN);
}

/// x00c1: stay inside hysteresis; cross only past 32+2 from current center origin.
#[test]
fn interest_center_hysteresis_holds_then_snaps() {
    let origin = CellId([0, 0, 0]);
    assert_eq!(
        maybe_advance_interest_center(origin, [31.9, 0.0, 0.0]),
        origin
    );
    assert_eq!(
        maybe_advance_interest_center(origin, [34.1, 0.0, 0.0]),
        CellId([1, 0, 0])
    );
    // Far teleport: once hysteresis trips, snap to true world cell (not crawl ±1).
    assert_eq!(
        maybe_advance_interest_center(origin, [200.0, 0.0, 0.0]),
        CellId::from_world_f64(200.0, 0.0, 0.0)
    );
    // From cell 1 (origin x=64): world 34.1 → local≈-29.9 stays; world 29.9 → local≈-34.1 snaps.
    let c1 = CellId([1, 0, 0]);
    assert_eq!(maybe_advance_interest_center(c1, [34.1, 0.0, 0.0]), c1);
    assert_eq!(
        maybe_advance_interest_center(c1, [29.9, 0.0, 0.0]),
        CellId([0, 0, 0])
    );
}

/// x00c6: Moore key set changes when interest center moves.
#[test]
fn moore_set_changes_with_center() {
    let a = moore_cell_set(CellId([0, 0, 0]));
    let b = moore_cell_set(CellId([1, 0, 0]));
    assert_eq!(a.len(), MOORE_NEIGHBORHOOD_LEN);
    assert_eq!(b.len(), MOORE_NEIGHBORHOOD_LEN);
    assert!(a.contains(&[0, 0, 0]));
    assert!(b.contains(&[1, 0, 0]));
    assert_ne!(a, b);
    assert!(b.difference(&a).count() > 0);
}

/// x00c6b: exit prune drops far poses; keeps local user_root even if outside.
#[test]
fn prune_outside_moore_keeps_near_and_local_root() {
    let mut world = WorldView {
        last_frame_tick: Some(1),
        last_frame_from_room: true,
        cell_tick_upsert_guard: Default::default(),
        entities: [
            (
                1,
                EntityPose {
                    x: 1.0,
                    ..Default::default()
                },
            ),
            (
                2,
                EntityPose {
                    x: 500.0,
                    ..Default::default()
                },
            ),
            (
                99,
                EntityPose {
                    x: 999.0,
                    ..Default::default()
                },
            ),
        ]
        .into(),
        ..Default::default()
    };
    let near = moore_cell_set(CellId([0, 0, 0]));
    prune_entities_outside_moore(&mut world, &near, None, 99);
    assert!(world.entities.contains_key(&1));
    assert!(!world.entities.contains_key(&2));
    assert!(world.entities.contains_key(&99));
}

/// x0107: periodic prune due gate + AOI-invariant exterior removal.
#[test]
fn aoi_periodic_prune_clears_far_ghost_when_due() {
    let t0 = Instant::now();
    assert!(aoi_periodic_prune_due(None, t0));
    assert!(!aoi_periodic_prune_due(Some(t0), t0));
    assert!(!aoi_periodic_prune_due(
        Some(t0),
        t0 + AOI_PERIODIC_PRUNE_INTERVAL - Duration::from_millis(1)
    ));
    assert!(aoi_periodic_prune_due(
        Some(t0),
        t0 + AOI_PERIODIC_PRUNE_INTERVAL
    ));

    let mut world = WorldView {
        last_frame_tick: Some(1),
        last_frame_from_room: false,
        cell_tick_upsert_guard: Default::default(),
        entities: [
            (
                1,
                EntityPose {
                    x: 1.0,
                    ..Default::default()
                },
            ),
            (
                2,
                EntityPose {
                    x: 500.0,
                    ..Default::default()
                },
            ),
        ]
        .into(),
        ..Default::default()
    };
    let near = moore_cell_set(CellId([0, 0, 0]));
    // Same prune used by the Interest-thread periodic sweep (AOI unchanged).
    prune_entities_outside_moore(&mut world, &near, None, LOCAL_USER_ROOT_UNSET);
    assert!(world.entities.contains_key(&1));
    assert!(!world.entities.contains_key(&2));
}

/// x00c7c: near prune keeps mid-band remote user_root still inside lod Moore.
#[test]
fn prune_outside_moore_keeps_lod_user_root() {
    use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
    let mid_id = USER_ROOT_ENTITY_FIRST + 1;
    // Fine cell ~3 → LodCell 1; still inside lod Moore of center 0.
    let mid_x = 192.0_f32;
    let mut world = WorldView {
        last_frame_tick: Some(1),
        last_frame_from_room: false,
        cell_tick_upsert_guard: Default::default(),
        entities: [
            (
                mid_id,
                EntityPose {
                    x: mid_x,
                    ..Default::default()
                },
            ),
            (
                7,
                EntityPose {
                    x: mid_x,
                    ..Default::default()
                },
            ),
        ]
        .into(),
        ..Default::default()
    };
    let near = moore_cell_set(CellId([0, 0, 0]));
    let lod = moore_lod_set([0, 0, 0]);
    assert!(!near.contains(&CellId::from_world_f64(f64::from(mid_x), 0.0, 0.0).0));
    prune_entities_outside_moore(&mut world, &near, Some(&lod), LOCAL_USER_ROOT_UNSET);
    assert!(world.entities.contains_key(&mid_id));
    assert!(!world.entities.contains_key(&7));
}

/// x00c7c: lod apply skips entities whose fine cell is in near Interest.
#[test]
fn apply_lod_skips_near_and_non_user_root() {
    use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
    let mut world = WorldView {
        last_frame_tick: Some(5),
        last_frame_from_room: false,
        cell_tick_upsert_guard: Default::default(),
        entities: Default::default(),
        ..Default::default()
    };
    let near = moore_cell_set(CellId([0, 0, 0]));
    let near_root = alchemy_protocol::entity_trs(
        USER_ROOT_ENTITY_FIRST,
        0.0,
        0.0,
        0.0,
        [0.0, 0.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        1.0,
        0.0,
        0.0,
        1.0,
    );
    let mid_root = alchemy_protocol::entity_trs(
        USER_ROOT_ENTITY_FIRST + 1,
        192.0,
        0.0,
        0.0,
        [0.0, 0.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        0.0,
        1.0,
        0.0,
        1.0,
    );
    let world_ent = alchemy_protocol::entity_trs(
        42,
        192.0,
        0.0,
        0.0,
        [0.0, 0.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        1.0,
        1.0,
        1.0,
        1.0,
    );
    let mut guard = HashSet::new();
    let n = apply_lod_delta_entities(
        &mut world,
        &[near_root, mid_root, world_ent],
        &[],
        &near,
        LOCAL_USER_ROOT_UNSET,
        false,
        &mut guard,
    );
    assert_eq!(n, 1);
    assert!(!world.entities.contains_key(&USER_ROOT_ENTITY_FIRST));
    assert!(world.entities.contains_key(&(USER_ROOT_ENTITY_FIRST + 1)));
    assert!(!world.entities.contains_key(&42));
    assert_eq!(world.last_frame_tick, Some(5));
}

/// x00c7c: identical roster re-send is not applied (no redundant epoch ingest).
#[test]
fn apply_lod_skips_unchanged_roster_pose() {
    use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
    let mid_id = USER_ROOT_ENTITY_FIRST + 1;
    let mut world = WorldView {
        last_frame_tick: Some(3),
        last_frame_from_room: false,
        cell_tick_upsert_guard: Default::default(),
        entities: [(
            mid_id,
            EntityPose {
                x: 192.0,
                y: 0.0,
                z: 0.0,
                qw: 1.0,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
                r: 0.0,
                g: 1.0,
                b: 0.0,
                a: 1.0,
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    };
    let near = moore_cell_set(CellId([0, 0, 0]));
    let same = alchemy_protocol::entity_trs(
        mid_id,
        192.0,
        0.0,
        0.0,
        [0.0, 0.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        0.0,
        1.0,
        0.0,
        1.0,
    );
    let mut guard = HashSet::new();
    let n = apply_lod_delta_entities(
        &mut world,
        &[same],
        &[],
        &near,
        LOCAL_USER_ROOT_UNSET,
        false,
        &mut guard,
    );
    assert_eq!(n, 0);
    assert!(world.entities.contains_key(&mid_id));
}

/// x00c7c: lod removes clear mid-band user_roots (near / local kept).
#[test]
fn apply_lod_removes_mid_band_user_root() {
    use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
    let mid_id = USER_ROOT_ENTITY_FIRST + 1;
    let mut world = WorldView {
        last_frame_tick: Some(3),
        last_frame_from_room: false,
        cell_tick_upsert_guard: Default::default(),
        entities: [(
            mid_id,
            EntityPose {
                x: 192.0,
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    };
    let near = moore_cell_set(CellId([0, 0, 0]));
    let mut guard = HashSet::new();
    let n = apply_lod_delta_entities(
        &mut world,
        &[],
        &[mid_id],
        &near,
        LOCAL_USER_ROOT_UNSET,
        false,
        &mut guard,
    );
    assert_eq!(n, 1);
    assert!(!world.entities.contains_key(&mid_id));
}

fn lod_sample_frame(
    tick: u64,
    upserts: Vec<alchemy_protocol::Entity>,
    removes: Vec<u32>,
) -> RenderFrame {
    RenderFrame {
        tick,
        host_time_ms: tick.saturating_mul(200),
        upserts,
        removes,
        host_sig: vec![],
        sim_tick: tick,
        redundancy: 0,
        acked_intent_seq: vec![],
        scene_rev: 0,
        scene_snapshot: None,
        visual_overrides: vec![],
    }
}

/// x00c7c: same-tick new LodCell upsert then old LodCell remove → entity stays.
#[test]
fn lod_drain_same_tick_upsert_then_remove_merges() {
    use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
    let mid_id = USER_ROOT_ENTITY_FIRST + 1;
    let mut world = WorldView::default();
    let near = moore_cell_set(CellId([0, 0, 0]));
    let moved = alchemy_protocol::entity_trs(
        mid_id,
        400.0,
        0.0,
        0.0,
        [0.0, 0.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        0.0,
        1.0,
        0.0,
        1.0,
    );
    let mut frames = [
        lod_sample_frame(5, vec![moved], vec![]),
        lod_sample_frame(5, vec![], vec![mid_id]),
    ];
    let (changed, epoch_tick) =
        apply_lod_drain_frames(&mut world, &mut frames, &near, LOCAL_USER_ROOT_UNSET);
    assert!(changed >= 1);
    assert_eq!(epoch_tick, 5);
    assert!((world.entities.get(&mid_id).unwrap().x - 400.0).abs() < f32::EPSILON);
}

/// x00c7c: reverse arrival — old LodCell remove then new LodCell upsert merges.
#[test]
fn lod_drain_same_tick_remove_then_upsert_merges() {
    use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
    let mid_id = USER_ROOT_ENTITY_FIRST + 1;
    let mut world = WorldView {
        last_frame_tick: Some(4),
        last_frame_from_room: false,
        cell_tick_upsert_guard: Default::default(),
        entities: [(
            mid_id,
            EntityPose {
                x: 192.0,
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    };
    let near = moore_cell_set(CellId([0, 0, 0]));
    let moved = alchemy_protocol::entity_trs(
        mid_id,
        400.0,
        0.0,
        0.0,
        [0.0, 0.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        0.0,
        1.0,
        0.0,
        1.0,
    );
    let mut frames = [
        lod_sample_frame(5, vec![], vec![mid_id]),
        lod_sample_frame(5, vec![moved], vec![]),
    ];
    let (changed, epoch_tick) =
        apply_lod_drain_frames(&mut world, &mut frames, &near, LOCAL_USER_ROOT_UNSET);
    assert_eq!(changed, 2);
    assert_eq!(epoch_tick, 5);
    assert!((world.entities.get(&mid_id).unwrap().x - 400.0).abs() < f32::EPSILON);
}

/// x00c7c: backlog with newer tick before older — sort keeps newer authoritative.
#[test]
fn lod_drain_sorts_mixed_ticks_newer_wins() {
    use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
    let mid_id = USER_ROOT_ENTITY_FIRST + 1;
    let mut world = WorldView {
        last_frame_tick: Some(4),
        last_frame_from_room: false,
        cell_tick_upsert_guard: Default::default(),
        entities: [(
            mid_id,
            EntityPose {
                // Outside near Moore around origin (cell [3,0,0]).
                x: 192.0,
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    };
    let near = moore_cell_set(CellId([0, 0, 0]));
    let stale = alchemy_protocol::entity_trs(
        mid_id,
        250.0,
        0.0,
        0.0,
        [0.0, 0.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        0.0,
        1.0,
        0.0,
        1.0,
    );
    // Arrival order: tick 6 exit, then stale tick 5 upsert. Without ascending sort,
    // tick 5 would recreate the entity after the newer remove.
    let mut frames = [
        lod_sample_frame(6, vec![], vec![mid_id]),
        lod_sample_frame(5, vec![stale], vec![]),
    ];
    let (changed, epoch_tick) =
        apply_lod_drain_frames(&mut world, &mut frames, &near, LOCAL_USER_ROOT_UNSET);
    assert!(changed >= 1);
    assert_eq!(epoch_tick, 6);
    assert!(
        !world.entities.contains_key(&mid_id),
        "newer tick-6 remove must win over stale tick-5 upsert"
    );
}

/// x00c7c: within a single lod frame, upserts∩removes stays remove-wins.
#[test]
fn lod_same_frame_upsert_remove_intersection_remove_wins() {
    use alchemy_protocol::USER_ROOT_ENTITY_FIRST;
    let mid_id = USER_ROOT_ENTITY_FIRST + 1;
    let mut world = WorldView::default();
    let near = moore_cell_set(CellId([0, 0, 0]));
    let ent = alchemy_protocol::entity_trs(
        mid_id,
        192.0,
        0.0,
        0.0,
        [0.0, 0.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        0.0,
        1.0,
        0.0,
        1.0,
    );
    let mut frames = [lod_sample_frame(1, vec![ent], vec![mid_id])];
    let (changed, _) =
        apply_lod_drain_frames(&mut world, &mut frames, &near, LOCAL_USER_ROOT_UNSET);
    assert_eq!(changed, 1);
    assert!(!world.entities.contains_key(&mid_id));
}

/// x00c6b: enter snapshot is deferred under cooldown, never dropped.
#[test]
fn enter_snapshot_pending_waits_then_fetches() {
    let t0 = Instant::now();
    let cool = t0 + Duration::from_millis(500);
    assert_eq!(
        enter_snapshot_action(false, t0, cool),
        EnterSnapAction::Idle
    );
    assert_eq!(
        enter_snapshot_action(true, t0, cool),
        EnterSnapAction::WaitCooldown
    );
    assert_eq!(
        enter_snapshot_action(true, cool, cool),
        EnterSnapAction::FetchNow
    );
    assert_eq!(
        enter_snapshot_action(true, cool + Duration::from_millis(1), cool),
        EnterSnapAction::FetchNow
    );
}

/// x00c6b: successful interest-scoped snapshot clears enter pending (gap or enter path).
#[test]
fn gap_interest_snapshot_applied_clears_enter_pending() {
    let mut pending = true;
    clear_enter_pending_after_interest_snapshot(false, Some(&mut pending));
    assert!(pending, "failed snapshot must leave pending set");
    clear_enter_pending_after_interest_snapshot(true, Some(&mut pending));
    assert!(!pending, "applied interest snapshot satisfies enter need");
    clear_enter_pending_after_interest_snapshot(true, None);
}

/// x00c6c: NeedResync leaves world untouched — Intent/prediction are other threads
/// (`spawn_input_publisher`, surface prediction) and are not locked here.
#[test]
fn need_resync_is_pure_wrt_world_and_has_no_intent_side_effect_api() {
    let mut world = WorldView {
        last_frame_tick: Some(10),
        last_frame_from_room: false,
        cell_tick_upsert_guard: Default::default(),
        entities: [(
            1,
            EntityPose {
                x: 1.0,
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    };
    let before = world.entities.clone();
    let outcome = apply_delta_entities(&mut world, 12, &[sample_entity(1, 9.0)], &[], false, false);
    assert_eq!(outcome, ApplyFrameOutcome::NeedResync);
    assert_eq!(world.entities, before);
    assert_eq!(world.last_frame_tick, Some(10));
    // Contract anchor: this module never takes `shared.intent` / owned_prediction locks
    // on the NeedResync path (see handle_frame_sample); MoveIntent publish continues.
}

#[test]
fn entity_holders_stay_in_sync_across_upsert_remove_replace_and_prune() {
    let mut world = WorldView::default();
    let mut e1 = sample_entity(1, 1.0);
    e1.holder = alchemy_protocol::entity_holder_from_slot(0);
    let mut e2 = sample_entity(2, 500.0);
    e2.holder = alchemy_protocol::entity_holder_from_slot(2);

    assert_eq!(
        apply_delta_entities(&mut world, 1, &[e1, e2], &[], true, true),
        ApplyFrameOutcome::Applied
    );
    assert_eq!(world.entity_holders.get(&1), Some(&e1.holder));
    assert_eq!(world.entity_holders.get(&2), Some(&e2.holder));

    // AOI prune drops far entity pose and its holder together.
    let near = moore_cell_set(CellId([0, 0, 0]));
    prune_entities_outside_moore(&mut world, &near, None, LOCAL_USER_ROOT_UNSET);
    assert_eq!(world.entity_holders.get(&1), Some(&e1.holder));
    assert!(!world.entity_holders.contains_key(&2));

    // Remove clears both maps.
    assert_eq!(
        apply_delta_entities(&mut world, 2, &[], &[1], false, true),
        ApplyFrameOutcome::Applied
    );
    assert!(!world.entities.contains_key(&1));
    assert!(!world.entity_holders.contains_key(&1));

    // Snapshot replace clears stale holders before inserting new ones.
    world.entity_holders.insert(99, 7);
    let mut e3 = sample_entity(3, 0.0);
    e3.holder = alchemy_protocol::ENTITY_HOLDER_NONE;
    assert_eq!(
        apply_delta_entities(&mut world, 10, &[e3], &[], true, true),
        ApplyFrameOutcome::Applied
    );
    assert!(!world.entity_holders.contains_key(&99));
    assert_eq!(
        world.entity_holders.get(&3),
        Some(&alchemy_protocol::ENTITY_HOLDER_NONE)
    );
}

#[test]
fn entity_holders_respect_same_tick_cell_merge_and_lod_sync() {
    use alchemy_protocol::{entity_holder_from_slot, USER_ROOT_ENTITY_FIRST};

    // 1. same_tick_cell_merge: cross-cell remove skips guarded upsert + keeps its holder.
    let mut world = WorldView::default();
    let mut e1 = sample_entity(1, 32.0);
    e1.holder = entity_holder_from_slot(0);
    assert_eq!(
        apply_delta_entities(&mut world, 5, &[e1], &[], false, false),
        ApplyFrameOutcome::Applied
    );
    assert_eq!(world.entity_holders.get(&1), Some(&e1.holder));
    assert_eq!(
        apply_delta_entities(&mut world, 5, &[], &[1], false, false),
        ApplyFrameOutcome::Applied
    );
    assert!(world.entities.contains_key(&1));
    assert_eq!(world.entity_holders.get(&1), Some(&e1.holder));

    // Within-frame upsert ∩ remove: remove wins and clears entity_holders too.
    assert_eq!(
        apply_delta_entities(&mut world, 5, &[e1], &[1], false, false),
        ApplyFrameOutcome::Applied
    );
    assert!(!world.entities.contains_key(&1));
    assert!(!world.entity_holders.contains_key(&1));

    // 2. apply_lod_delta_entities: pose unchanged + holder changed still updates entity_holders,
    //    and prune_lod_user_roots_outside drops holder alongside entity.
    let mid_id = USER_ROOT_ENTITY_FIRST + 1;
    let mut lod_world = WorldView::default();
    let near = moore_cell_set(CellId([0, 0, 0]));
    let mut mid = alchemy_protocol::entity_trs(
        mid_id,
        192.0,
        0.0,
        0.0,
        [0.0, 0.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        0.0,
        1.0,
        0.0,
        1.0,
    );
    mid.holder = alchemy_protocol::ENTITY_HOLDER_NONE;
    let mut guard = HashSet::new();
    assert_eq!(
        apply_lod_delta_entities(
            &mut lod_world,
            &[mid],
            &[],
            &near,
            LOCAL_USER_ROOT_UNSET,
            false,
            &mut guard,
        ),
        1
    );
    assert_eq!(
        lod_world.entity_holders.get(&mid_id),
        Some(&alchemy_protocol::ENTITY_HOLDER_NONE)
    );
    // Same pose, different holder -> updates entity_holders without triggering a pose apply.
    mid.holder = entity_holder_from_slot(3);
    assert_eq!(
        apply_lod_delta_entities(
            &mut lod_world,
            &[mid],
            &[],
            &near,
            LOCAL_USER_ROOT_UNSET,
            false,
            &mut guard,
        ),
        0
    );
    assert_eq!(
        lod_world.entity_holders.get(&mid_id),
        Some(&entity_holder_from_slot(3))
    );
    // LOD prune outside far lod center drops both entity and holder.
    let far_lod = moore_lod_set([10, 0, 0]);
    prune_lod_user_roots_outside(&mut lod_world, &far_lod, &near, LOCAL_USER_ROOT_UNSET);
    assert!(!lod_world.entities.contains_key(&mid_id));
    assert!(!lod_world.entity_holders.contains_key(&mid_id));
}

#[test]
fn lod_plaintext_pool_reuses_slots_across_drains_and_failures() {
    use super::lod::LodPlaintextPool;

    let mut pool = LodPlaintextPool::default();
    {
        let b0 = pool.acquire();
        b0.extend_from_slice(&[1u8; 64]);
    }
    {
        let b1 = pool.acquire();
        b1.extend_from_slice(&[2u8; 32]);
    }
    assert_eq!(pool.slot_count(), 2);
    assert_eq!(pool.used_count(), 2);

    // Failed sample releases its slot immediately so the next sample reuses slot 1.
    pool.release_last();
    assert_eq!(pool.used_count(), 1);
    {
        let reused = pool.acquire();
        assert!(reused.is_empty());
        assert!(reused.capacity() >= 32);
        reused.extend_from_slice(&[3u8; 16]);
    }
    assert_eq!(pool.slot_count(), 2);
    assert_eq!(pool.used_count(), 2);
    let slices: Vec<&[u8]> = pool.active_slices().collect();
    assert_eq!(slices.len(), 2);
    assert_eq!(slices[0], &[1u8; 64]);
    assert_eq!(slices[1], &[3u8; 16]);

    // Reset keeps backing capacities for the next drain.
    pool.reset();
    assert_eq!(pool.used_count(), 0);
    assert_eq!(pool.active_slices().count(), 0);
    let b0_next = pool.acquire();
    assert!(b0_next.is_empty());
    assert!(b0_next.capacity() >= 64);
    assert_eq!(pool.slot_count(), 2);
}

#[test]
fn flatbuffers_frame_delta_applies_via_lod_delta_view_zero_copy() {
    use alchemy_protocol::frame_delta::{
        encode_signed_frame_delta_into, entity_to_pose, verify_and_decode_frame_delta,
        FlatBufferBuilder, FrameDeltaInput,
    };
    use alchemy_protocol::wire_crypto::{public_key_bytes, SigningKey};
    use alchemy_protocol::USER_ROOT_ENTITY_FIRST;

    let key = SigningKey::from_bytes(&[0x55; 32]);
    let host_pub = public_key_bytes(&key);
    let near = moore_cell_set(CellId([0, 0, 0]));
    let mid_id = USER_ROOT_ENTITY_FIRST + 2;
    let far_entity = sample_entity(mid_id, 200.0);
    let upserts = [entity_to_pose(&far_entity)];

    let mut builder = FlatBufferBuilder::with_capacity(512);
    let mut plain = Vec::with_capacity(512);
    let input = FrameDeltaInput {
        tick: 12,
        host_time_ms: 1000,
        sim_tick: 24,
        scene_rev: 1,
        redundancy: 0,
        upserts: &upserts,
        removes: &[],
        acked_intent_seq: &[],
        visual_overrides: &[],
    };
    encode_signed_frame_delta_into(&key, &mut builder, &input, &mut plain)
        .unwrap_or_else(|e| panic!("encode: {e}"));
    let delta = verify_and_decode_frame_delta(&host_pub, &plain)
        .unwrap_or_else(|e| panic!("verify/decode: {e}"));

    let mut world = WorldView::default();
    let mut frames = vec![delta];
    let (changed, epoch_tick) =
        apply_lod_drain_frames(&mut world, &mut frames, &near, LOCAL_USER_ROOT_UNSET);
    assert_eq!(changed, 1);
    assert_eq!(epoch_tick, 12);
    assert!(world.entities.contains_key(&mid_id));
}

#[test]
fn flatbuffers_frame_delta_room_and_cell_apply_roundtrip() {
    use super::apply::{apply_frame_delta, ApplyFrameOutcome};
    use crate::scene::SharedState;
    use alchemy_protocol::frame_delta::{
        encode_signed_frame_delta_into, entity_to_pose, verify_and_decode_frame_delta,
        visual_override_from_proto, FlatBufferBuilder, FrameDeltaInput,
    };
    use alchemy_protocol::wire_crypto::{public_key_bytes, SigningKey};
    use alchemy_protocol::VolatileVisualOverride;

    let key = SigningKey::from_bytes(&[0x66; 32]);
    let host_pub = public_key_bytes(&key);
    let shared = SharedState::new_for_test();
    let mut builder = FlatBufferBuilder::with_capacity(512);
    let mut plain = Vec::with_capacity(512);

    // Tick 10 (cell): upserts + acked_intent_seq + visual_overrides + scene_rev
    let e1 = sample_entity(101, 1.0);
    let e2 = sample_entity(102, 2.0);
    let upserts_t10 = [entity_to_pose(&e1), entity_to_pose(&e2)];
    let ov_t10 = [visual_override_from_proto(&VolatileVisualOverride {
        component_id: 101,
        kind: 1,
        v0: 0.5,
        v1: 0.25,
        v2: 1.0,
    })];
    let in_t10 = FrameDeltaInput {
        tick: 10,
        host_time_ms: 1000,
        sim_tick: 20,
        scene_rev: 9,
        redundancy: 0,
        upserts: &upserts_t10,
        removes: &[],
        acked_intent_seq: &[77],
        visual_overrides: &ov_t10,
    };
    encode_signed_frame_delta_into(&key, &mut builder, &in_t10, &mut plain)
        .unwrap_or_else(|e| panic!("encode t10: {e}"));
    let d10 = verify_and_decode_frame_delta(&host_pub, &plain)
        .unwrap_or_else(|e| panic!("decode t10: {e}"));
    assert_eq!(
        apply_frame_delta(&shared, &d10, false),
        ApplyFrameOutcome::Applied
    );
    // Cell mainline must not apply FrameDelta visual_overrides (s-1205 dedicated key).
    assert!(!shared
        .volatile_visual_overrides
        .snapshot()
        .light_intensity
        .contains_key(&101));

    // Tick 10 (cell same-tick merge): remove 102 (guarded by same-tick upsert) + upsert 103
    let e3 = sample_entity(103, 3.0);
    let upserts_t10b = [entity_to_pose(&e3)];
    let in_t10b = FrameDeltaInput {
        tick: 10,
        host_time_ms: 1000,
        sim_tick: 20,
        scene_rev: 9,
        redundancy: 0,
        upserts: &upserts_t10b,
        removes: &[102],
        acked_intent_seq: &[],
        visual_overrides: &[],
    };
    encode_signed_frame_delta_into(&key, &mut builder, &in_t10b, &mut plain)
        .unwrap_or_else(|e| panic!("encode t10b: {e}"));
    let d10b = verify_and_decode_frame_delta(&host_pub, &plain)
        .unwrap_or_else(|e| panic!("decode t10b: {e}"));
    assert_eq!(
        apply_frame_delta(&shared, &d10b, false),
        ApplyFrameOutcome::Applied
    );

    {
        let w = shared.world.read();
        assert_eq!(shared.world.last_frame_tick(), Some(10));
        assert!(w.pose(101).is_some());
        assert!(w.pose(102).is_some());
        assert!(w.pose(103).is_some());
    }

    // Tick 11 (cell): remove 102 succeeds on next tick.
    let in_t11 = FrameDeltaInput {
        tick: 11,
        host_time_ms: 1016,
        sim_tick: 22,
        scene_rev: 9,
        redundancy: 0,
        upserts: &[],
        removes: &[102],
        acked_intent_seq: &[],
        visual_overrides: &[],
    };
    encode_signed_frame_delta_into(&key, &mut builder, &in_t11, &mut plain)
        .unwrap_or_else(|e| panic!("encode t11: {e}"));
    let d11 = verify_and_decode_frame_delta(&host_pub, &plain)
        .unwrap_or_else(|e| panic!("decode t11: {e}"));
    assert_eq!(
        apply_frame_delta(&shared, &d11, false),
        ApplyFrameOutcome::Applied
    );
    {
        let w = shared.world.read();
        assert_eq!(shared.world.last_frame_tick(), Some(11));
        assert!(w.pose(102).is_none());
    }

    // Stale tick 9 (Room) must be dropped.
    let in_stale = FrameDeltaInput {
        tick: 9,
        ..Default::default()
    };
    encode_signed_frame_delta_into(&key, &mut builder, &in_stale, &mut plain)
        .unwrap_or_else(|e| panic!("encode stale: {e}"));
    let d_stale = verify_and_decode_frame_delta(&host_pub, &plain)
        .unwrap_or_else(|e| panic!("decode stale: {e}"));
    assert_eq!(
        apply_frame_delta(&shared, &d_stale, true),
        ApplyFrameOutcome::Dropped
    );

    // Tick gap 10 -> 15 (Room) must request resync without mutating entities.
    let e4 = sample_entity(104, 4.0);
    let upserts_gap = [entity_to_pose(&e4)];
    let in_gap = FrameDeltaInput {
        tick: 15,
        upserts: &upserts_gap,
        ..Default::default()
    };
    encode_signed_frame_delta_into(&key, &mut builder, &in_gap, &mut plain)
        .unwrap_or_else(|e| panic!("encode gap: {e}"));
    let d_gap = verify_and_decode_frame_delta(&host_pub, &plain)
        .unwrap_or_else(|e| panic!("decode gap: {e}"));
    assert_eq!(
        apply_frame_delta(&shared, &d_gap, true),
        ApplyFrameOutcome::NeedResync
    );
    assert!(shared.world.read().pose(104).is_none());
}

#[test]
fn cell_mainline_dedicated_keys_deliver_overrides_acks_and_grab() {
    use super::apply::{
        apply_frame_delta, apply_verified_frame, ApplyFrameOpts, ApplyFrameOutcome,
        VerifiedFrameMeta, WireEntityPose,
    };
    use super::cell_aux::{apply_grab_correct, apply_visual_overrides_state};
    use crate::scene::SharedState;
    use crate::sync::owned_prediction::PredictionPose;
    use alchemy_protocol::frame_delta::{
        encode_signed_frame_delta_into, entity_to_pose, verify_and_decode_frame_delta,
        visual_override_from_proto, FlatBufferBuilder, FrameDeltaInput,
    };
    use alchemy_protocol::wire_crypto::{public_key_bytes, SigningKey};
    use alchemy_protocol::{
        entity_holder_from_slot, GrabCorrect, VisualOverridesState, VolatileVisualOverride,
        ENTITY_HOLDER_NONE, USER_ROOT_ENTITY_FIRST,
    };
    use std::sync::atomic::Ordering;

    let key = SigningKey::from_bytes(&[0x77; 32]);
    let host_pub = public_key_bytes(&key);
    let shared = SharedState::new_for_test();
    shared.set_local_user_root(USER_ROOT_ENTITY_FIRST);
    let mut builder = FlatBufferBuilder::with_capacity(512);
    let mut plain = Vec::with_capacity(512);

    apply_visual_overrides_state(
        &shared,
        &VisualOverridesState {
            tick: 1,
            host_time_ms: 10,
            sim_tick: 2,
            visual_overrides: vec![VolatileVisualOverride {
                component_id: 101,
                kind: 1,
                v0: 0.5,
                v1: 0.0,
                v2: 0.0,
            }],
            acked_intent_seq: vec![9],
            host_sig: vec![],
        },
    );
    assert_eq!(
        shared
            .volatile_visual_overrides
            .snapshot()
            .light_intensity
            .get(&101)
            .copied(),
        Some(0.5)
    );
    assert_eq!(shared.last_acked_intent_seq.load(Ordering::Acquire), 9);

    let e1 = sample_entity(101, 1.0);
    let upserts = [entity_to_pose(&e1)];
    let ov_cell = [visual_override_from_proto(&VolatileVisualOverride {
        component_id: 101,
        kind: 1,
        v0: 0.1,
        v1: 0.0,
        v2: 0.0,
    })];
    let cell_a = FrameDeltaInput {
        tick: 2,
        upserts: &upserts,
        visual_overrides: &ov_cell,
        acked_intent_seq: &[],
        ..Default::default()
    };
    encode_signed_frame_delta_into(&key, &mut builder, &cell_a, &mut plain)
        .unwrap_or_else(|e| panic!("encode cell_a: {e}"));
    let d_a = verify_and_decode_frame_delta(&host_pub, &plain)
        .unwrap_or_else(|e| panic!("decode cell_a: {e}"));
    assert_eq!(
        apply_frame_delta(&shared, &d_a, false),
        ApplyFrameOutcome::Applied
    );
    let cell_b = FrameDeltaInput {
        tick: 2,
        upserts: &[],
        visual_overrides: &[],
        acked_intent_seq: &[],
        ..Default::default()
    };
    encode_signed_frame_delta_into(&key, &mut builder, &cell_b, &mut plain)
        .unwrap_or_else(|e| panic!("encode cell_b: {e}"));
    let d_b = verify_and_decode_frame_delta(&host_pub, &plain)
        .unwrap_or_else(|e| panic!("decode cell_b: {e}"));
    assert_eq!(
        apply_frame_delta(&shared, &d_b, false),
        ApplyFrameOutcome::Applied
    );
    assert_eq!(
        shared
            .volatile_visual_overrides
            .snapshot()
            .light_intensity
            .get(&101)
            .copied(),
        Some(0.5)
    );
    assert_eq!(shared.last_acked_intent_seq.load(Ordering::Acquire), 9);

    apply_visual_overrides_state(
        &shared,
        &VisualOverridesState {
            tick: 3,
            host_time_ms: 20,
            sim_tick: 6,
            visual_overrides: vec![],
            acked_intent_seq: vec![11],
            host_sig: vec![],
        },
    );
    assert!(shared
        .volatile_visual_overrides
        .snapshot()
        .light_intensity
        .is_empty());
    assert_eq!(shared.last_acked_intent_seq.load(Ordering::Acquire), 11);

    let snap_ov = [crate::scene::VisualOverrideEntry {
        component_id: 202,
        kind: 1,
        v0: 0.8,
        v1: 0.0,
        v2: 0.0,
    }];
    let snap_pose = WireEntityPose {
        id: 101,
        holder: ENTITY_HOLDER_NONE,
        x: 1.0,
        y: 0.0,
        z: 0.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    assert_eq!(
        apply_verified_frame(
            &shared,
            VerifiedFrameMeta {
                tick: 3,
                host_time_ms: 20,
                scene_rev: 0,
            },
            [snap_pose],
            std::iter::empty::<u32>(),
            [11u64],
            snap_ov,
            ApplyFrameOpts {
                replace_entities: true,
                from_room: true,
                interest_near: None,
                interest_lod: None,
            },
        ),
        ApplyFrameOutcome::Applied
    );
    assert_eq!(
        shared
            .volatile_visual_overrides
            .snapshot()
            .light_intensity
            .get(&202)
            .copied(),
        Some(0.8)
    );

    let pred = PredictionPose::xyz_quat(1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0);
    assert!(shared.begin_held_grab(101, pred));
    shared.note_grab_intent_seq(101, 1);
    let sample = GrabCorrect {
        slot: 0,
        tick: 4,
        acked_intent_seq: 1,
        entity_id: 101,
        exists: true,
        holder: entity_holder_from_slot(0),
        x: 1.0,
        y: 0.0,
        z: 0.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
        host_sig: vec![],
    };
    // Cell frames in either order must not reject; grab_correct carries tick/ack/pose/holder.
    encode_signed_frame_delta_into(
        &key,
        &mut builder,
        &FrameDeltaInput {
            tick: 4,
            upserts: &[],
            ..Default::default()
        },
        &mut plain,
    )
    .unwrap_or_else(|e| panic!("encode empty cell: {e}"));
    let d_empty = verify_and_decode_frame_delta(&host_pub, &plain)
        .unwrap_or_else(|e| panic!("decode empty cell: {e}"));
    assert_eq!(
        apply_frame_delta(&shared, &d_empty, false),
        ApplyFrameOutcome::Applied
    );
    apply_grab_correct(&shared, &sample);
    assert!(shared.has_held_grab());
    assert_eq!(shared.last_acked_intent_seq.load(Ordering::Acquire), 1);

    apply_grab_correct(&shared, &sample);
    assert_eq!(
        apply_frame_delta(&shared, &d_empty, false),
        ApplyFrameOutcome::Applied
    );
    assert!(shared.has_held_grab());

    let rejected = GrabCorrect {
        holder: entity_holder_from_slot(1),
        tick: 5,
        ..sample.clone()
    };
    apply_grab_correct(&shared, &rejected);
    assert!(!shared.has_held_grab());
    {
        let mut owned = shared
            .owned_prediction
            .lock()
            .unwrap_or_else(|e| panic!("owned_prediction lock: {e}"));
        let _ = owned.take_grab_rejected();
    }

    assert!(shared.begin_held_grab(101, pred));
    shared.note_grab_intent_seq(101, 2);
    let missing = GrabCorrect {
        exists: false,
        tick: 6,
        acked_intent_seq: 2,
        holder: ENTITY_HOLDER_NONE,
        ..sample.clone()
    };
    apply_grab_correct(&shared, &missing);
    assert!(!shared.has_held_grab());
    assert!(!shared.pending_local.any_pending());
    {
        let mut owned = shared
            .owned_prediction
            .lock()
            .unwrap_or_else(|e| panic!("owned_prediction lock: {e}"));
        let _ = owned.take_grab_rejected();
    }

    apply_visual_overrides_state(
        &shared,
        &VisualOverridesState {
            tick: 8,
            host_time_ms: 40,
            sim_tick: 16,
            visual_overrides: vec![VolatileVisualOverride {
                component_id: 303,
                kind: 1,
                v0: 0.3,
                v1: 0.0,
                v2: 0.0,
            }],
            acked_intent_seq: vec![12],
            host_sig: vec![],
        },
    );
    apply_visual_overrides_state(
        &shared,
        &VisualOverridesState {
            tick: 7,
            host_time_ms: 30,
            sim_tick: 14,
            visual_overrides: vec![],
            acked_intent_seq: vec![1],
            host_sig: vec![],
        },
    );
    assert_eq!(
        shared
            .volatile_visual_overrides
            .snapshot()
            .light_intensity
            .get(&303)
            .copied(),
        Some(0.3)
    );
    assert_eq!(
        apply_verified_frame(
            &shared,
            VerifiedFrameMeta {
                tick: 6,
                host_time_ms: 20,
                scene_rev: 0,
            },
            [snap_pose],
            std::iter::empty::<u32>(),
            [11u64],
            snap_ov,
            ApplyFrameOpts {
                replace_entities: true,
                from_room: true,
                interest_near: None,
                interest_lod: None,
            },
        ),
        ApplyFrameOutcome::Applied
    );
    assert_eq!(
        shared
            .volatile_visual_overrides
            .snapshot()
            .light_intensity
            .get(&303)
            .copied(),
        Some(0.3)
    );

    assert!(shared.begin_held_grab(101, pred));
    shared.note_grab_intent_seq(101, 3);
    let yaw180 = GrabCorrect {
        tick: 9,
        acked_intent_seq: 3,
        qw: 0.0,
        qx: 0.0,
        qy: 1.0,
        qz: 0.0,
        ..sample.clone()
    };
    apply_grab_correct(&shared, &yaw180);
    assert!(shared.has_held_grab());
    let stale_missing = GrabCorrect {
        exists: false,
        tick: 8,
        entity_id: 999,
        acked_intent_seq: 99,
        holder: ENTITY_HOLDER_NONE,
        ..sample.clone()
    };
    apply_grab_correct(&shared, &stale_missing);
    assert!(shared.has_held_grab());
    let other_missing = GrabCorrect {
        exists: false,
        tick: 10,
        entity_id: 999,
        acked_intent_seq: 3,
        holder: ENTITY_HOLDER_NONE,
        ..sample.clone()
    };
    apply_grab_correct(&shared, &other_missing);
    assert!(shared.has_held_grab());
    let before_ack = shared.last_acked_intent_seq.load(Ordering::Acquire);
    let nan_pose = GrabCorrect {
        tick: 11,
        acked_intent_seq: 50,
        x: f64::NAN,
        ..sample.clone()
    };
    apply_grab_correct(&shared, &nan_pose);
    assert_eq!(
        shared.last_acked_intent_seq.load(Ordering::Acquire),
        before_ack
    );
    assert!(shared.has_held_grab());

    // Snapshot grab reconcile must raise the grab_correct watermark so a delayed
    // older sample cannot rewind pose / holder after resync.
    let mut held_snap = snap_pose;
    held_snap.holder = entity_holder_from_slot(0);
    assert_eq!(
        apply_verified_frame(
            &shared,
            VerifiedFrameMeta {
                tick: 12,
                host_time_ms: 50,
                scene_rev: 0,
            },
            [held_snap],
            std::iter::empty::<u32>(),
            [3u64],
            snap_ov,
            ApplyFrameOpts {
                replace_entities: true,
                from_room: true,
                interest_near: None,
                interest_lod: None,
            },
        ),
        ApplyFrameOutcome::Applied
    );
    let delayed_missing = GrabCorrect {
        exists: false,
        tick: 11,
        acked_intent_seq: 3,
        holder: ENTITY_HOLDER_NONE,
        ..sample.clone()
    };
    apply_grab_correct(&shared, &delayed_missing);
    assert!(shared.has_held_grab());

    // Dedicated override tick can lead snapshot; snapshot grab reconcile must still run.
    apply_visual_overrides_state(
        &shared,
        &VisualOverridesState {
            tick: 20,
            host_time_ms: 80,
            sim_tick: 40,
            visual_overrides: vec![VolatileVisualOverride {
                component_id: 404,
                kind: 1,
                v0: 0.4,
                v1: 0.0,
                v2: 0.0,
            }],
            acked_intent_seq: vec![3],
            host_sig: vec![],
        },
    );
    assert_eq!(
        apply_verified_frame(
            &shared,
            VerifiedFrameMeta {
                tick: 13,
                host_time_ms: 55,
                scene_rev: 0,
            },
            [held_snap],
            std::iter::empty::<u32>(),
            [3u64],
            snap_ov,
            ApplyFrameOpts {
                replace_entities: true,
                from_room: true,
                interest_near: None,
                interest_lod: None,
            },
        ),
        ApplyFrameOutcome::Applied
    );
    assert_eq!(
        shared
            .volatile_visual_overrides
            .snapshot()
            .light_intensity
            .get(&404)
            .copied(),
        Some(0.4)
    );
    let delayed_after_lead = GrabCorrect {
        exists: false,
        tick: 12,
        acked_intent_seq: 3,
        holder: ENTITY_HOLDER_NONE,
        ..sample.clone()
    };
    apply_grab_correct(&shared, &delayed_after_lead);
    assert!(shared.has_held_grab());

    shared.last_intent_seq.store(3, Ordering::Release);
    shared.clear_held_grab_prediction();
    assert!(shared.begin_held_grab(101, pred));
    let stale_regrab = GrabCorrect {
        tick: 12,
        acked_intent_seq: 3,
        ..sample.clone()
    };
    apply_grab_correct(&shared, &stale_regrab);
    assert!(shared.has_held_grab());
}

#[test]
fn dedicated_keys_verify_host_sig_then_apply() {
    use super::cell_aux::{apply_grab_correct, apply_visual_overrides_state};
    use crate::scene::SharedState;
    use crate::sync::owned_prediction::PredictionPose;
    use alchemy_protocol::wire_crypto::{
        public_key_bytes, sign_grab_correct, sign_visual_overrides, verify_grab_correct,
        verify_visual_overrides, SigningKey,
    };
    use alchemy_protocol::{
        entity_holder_from_slot, GrabCorrect, VisualOverridesState, VolatileVisualOverride,
        USER_ROOT_ENTITY_FIRST,
    };
    use prost::Message;
    use std::sync::atomic::Ordering;

    let key = SigningKey::from_bytes(&[0x77; 32]);
    let host_pub = public_key_bytes(&key);
    let shared = SharedState::new_for_test();
    shared.set_local_user_root(USER_ROOT_ENTITY_FIRST);

    let mut ov = VisualOverridesState {
        tick: 1,
        host_time_ms: 10,
        sim_tick: 2,
        visual_overrides: vec![VolatileVisualOverride {
            component_id: 101,
            kind: 1,
            v0: 0.5,
            v1: 0.0,
            v2: 0.0,
        }],
        acked_intent_seq: vec![9],
        host_sig: vec![],
    };
    sign_visual_overrides(&key, &mut ov);
    let ov_plain = ov.encode_to_vec();
    let ov_decoded = VisualOverridesState::decode(ov_plain.as_slice())
        .unwrap_or_else(|e| panic!("decode overrides: {e}"));
    verify_visual_overrides(&host_pub, &ov_decoded)
        .unwrap_or_else(|e| panic!("verify overrides: {e}"));
    apply_visual_overrides_state(&shared, &ov_decoded);
    assert_eq!(
        shared
            .volatile_visual_overrides
            .snapshot()
            .light_intensity
            .get(&101)
            .copied(),
        Some(0.5)
    );
    assert_eq!(shared.last_acked_intent_seq.load(Ordering::Acquire), 9);

    let pred = PredictionPose::xyz_quat(1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0);
    assert!(shared.begin_held_grab(101, pred));
    shared.note_grab_intent_seq(101, 1);
    let mut grab = GrabCorrect {
        slot: 0,
        tick: 2,
        acked_intent_seq: 1,
        entity_id: 101,
        exists: true,
        holder: entity_holder_from_slot(0),
        x: 1.0,
        y: 0.0,
        z: 0.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
        host_sig: vec![],
    };
    sign_grab_correct(&key, &mut grab);
    let grab_plain = grab.encode_to_vec();
    let grab_decoded =
        GrabCorrect::decode(grab_plain.as_slice()).unwrap_or_else(|e| panic!("decode grab: {e}"));
    verify_grab_correct(&host_pub, &grab_decoded).unwrap_or_else(|e| panic!("verify grab: {e}"));
    apply_grab_correct(&shared, &grab_decoded);
    assert!(shared.has_held_grab());
    grab_decoded_tamper_fails(&host_pub, grab_decoded);
}

fn grab_decoded_tamper_fails(host_pub: &[u8], mut sample: alchemy_protocol::GrabCorrect) {
    use alchemy_protocol::wire_crypto::verify_grab_correct;
    sample.x = 9.0;
    assert!(verify_grab_correct(host_pub, &sample).is_err());
}
