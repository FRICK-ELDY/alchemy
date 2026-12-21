use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicU64;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use alchemy_protocol::{Entity, RenderFrame, MOORE_NEIGHBORHOOD_LEN};
use alchemy_shared_sim::sim_pages::CellId;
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
        lod_sample_frame(5, vec![moved.clone()], vec![]),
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
    assert_eq!(
        shared
            .volatile_visual_overrides
            .lock()
            .unwrap_or_else(|e| panic!("overrides lock: {e}"))
            .light_intensity
            .get(&101)
            .copied(),
        Some(0.5)
    );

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
        let w = shared
            .world
            .lock()
            .unwrap_or_else(|e| panic!("world lock: {e}"));
        assert_eq!(w.last_frame_tick, Some(10));
        assert!(w.entities.contains_key(&101));
        assert!(w.entities.contains_key(&102));
        assert!(w.entities.contains_key(&103));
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
        let w = shared
            .world
            .lock()
            .unwrap_or_else(|e| panic!("world lock: {e}"));
        assert_eq!(w.last_frame_tick, Some(11));
        assert!(!w.entities.contains_key(&102));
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
    let w = shared
        .world
        .lock()
        .unwrap_or_else(|e| panic!("world lock: {e}"));
    assert!(!w.entities.contains_key(&104));
}
