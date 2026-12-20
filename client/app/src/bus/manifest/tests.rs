use std::collections::HashSet;
use std::sync::mpsc;
use std::time::Duration;

use alchemy_client_trust::DiscardReason;
use alchemy_protocol::SceneEntry;

use super::apply::{apply_manifest_entity_poses, enqueue_mesh_remount_jobs};
use super::subscriber::{ManifestGateCounters, MANIFEST_GET_TIMEOUT};
use crate::scene::{EntityPose, MeshRemountJob, WorldView};

#[test]
fn gate_counters_note_and_reset() {
    let mut c = ManifestGateCounters::default();
    c.note_discard(DiscardReason::Seal);
    c.note_discard(DiscardReason::Attest);
    c.note_discard(DiscardReason::Aead);
    assert_eq!(c.total(), 3);
    assert_eq!(c.dropped_seal, 1);
    assert_eq!(c.dropped_attest, 1);
    assert_eq!(c.dropped_aead, 1);
    c.reset();
    assert_eq!(c.total(), 0);
}

#[test]
fn manifest_get_timeout_under_default_query_timeout() {
    // Zenoh queries_default_timeout is 10s; cold GET must stay well under republish (5s).
    assert!(MANIFEST_GET_TIMEOUT < Duration::from_secs(5));
    assert_eq!(MANIFEST_GET_TIMEOUT, Duration::from_millis(500));
}

fn author_coin_entry() -> SceneEntry {
    SceneEntry {
        entity_id: 1,
        x: 0.0,
        y: 5.0,
        z: 0.0,
        a: 1.0,
        r: 1.0,
        g: 0.8,
        b: 0.2,
        ..Default::default()
    }
}

#[test]
fn vacant_seeds_author_trs_before_pose_authority() {
    let mut world = WorldView::default();
    assert!(world.last_frame_tick.is_none());
    apply_manifest_entity_poses(&mut world, &[author_coin_entry()], false);
    let pose = world.entities.get(&1).expect("cold Vacant must seed");
    assert_eq!((pose.x, pose.y, pose.z), (0.0, 5.0, 0.0));
}

#[test]
fn vacant_skips_author_trs_after_aoi_prune_when_pose_authority() {
    // #356: AOI prune cleared the live far pose; Manifest author TRS must not ghost-insert.
    let mut world = WorldView {
        last_frame_tick: Some(42),
        ..Default::default()
    };
    assert!(world.entities.is_empty());
    apply_manifest_entity_poses(&mut world, &[author_coin_entry()], false);
    assert!(
        !world.entities.contains_key(&1),
        "pose authority established → Vacant must stay empty"
    );
}

#[test]
fn host_generation_force_seeds_vacant_despite_raced_frame_tick() {
    // generation Accept: Intent RTT unlocked world; Frame may set last_frame_tick before
    // Manifest pose apply — still seed Vacant ids missing from that Frame.
    let mut world = WorldView {
        last_frame_tick: Some(99),
        ..Default::default()
    };
    apply_manifest_entity_poses(&mut world, &[author_coin_entry()], true);
    let pose = world
        .entities
        .get(&1)
        .expect("force_vacant_trs_seed must bootstrap Vacant");
    assert_eq!((pose.x, pose.y, pose.z), (0.0, 5.0, 0.0));
}

#[test]
fn enqueue_sends_distinct_blake3s_once() {
    let (tx, rx) = mpsc::sync_channel::<MeshRemountJob>(8);
    let mut last = HashSet::new();
    let hex_a = "a".repeat(64);
    let hex_b = "b".repeat(64);
    let meshes = vec![
        (1u32, hex_a.clone()),
        (100u32, hex_b.clone()),
        (101u32, hex_a.clone()), // duplicate blake3
    ];
    enqueue_mesh_remount_jobs(&tx, &meshes, false, &mut last);
    let mut got: Vec<String> = rx
        .try_iter()
        .filter_map(|r| match r {
            MeshRemountJob::LegacyBlake3(h) => Some(h),
            _ => None,
        })
        .collect();
    got.sort();
    assert_eq!(got, {
        let mut e = vec![hex_a.clone(), hex_b.clone()];
        e.sort();
        e
    });
    assert_eq!(last.len(), 2);
    // Second apply with same set: no new sends.
    enqueue_mesh_remount_jobs(&tx, &meshes, false, &mut last);
    assert!(rx.try_iter().next().is_none());
}

#[test]
fn enqueue_no_mesh_sends_err_once_then_skips() {
    let (tx, rx) = mpsc::sync_channel::<MeshRemountJob>(4);
    let mut last = HashSet::new();
    enqueue_mesh_remount_jobs(&tx, &[], false, &mut last);
    let msg = rx.try_recv().expect("no-mesh ClearMeshes");
    assert!(matches!(msg, MeshRemountJob::ClearMeshes(_)));
    assert!(last.contains(""));
    enqueue_mesh_remount_jobs(&tx, &[], false, &mut last);
    assert!(rx.try_iter().next().is_none());
}

#[test]
fn enqueue_static_mesh_only_does_not_clear_and_does_not_duplicate_static_jobs() {
    let (tx, rx) = mpsc::sync_channel::<MeshRemountJob>(4);
    let mut last = HashSet::new();
    // When only StaticMesh components exist, manifest enqueue must neither emit ClearMeshes
    // nor duplicate StaticMeshUri jobs (SharedState::enqueue_static_mesh_remounts_from_store is SSoT).
    enqueue_mesh_remount_jobs(&tx, &[], true, &mut last);
    assert!(rx.try_iter().next().is_none());
}

#[test]
fn enqueue_no_mesh_clears_prior_hexes_so_same_blake3_resends() {
    let (tx, rx) = mpsc::sync_channel::<MeshRemountJob>(4);
    let mut last = HashSet::new();
    let hex = "d".repeat(64);
    enqueue_mesh_remount_jobs(&tx, &[(1, hex.clone())], false, &mut last);
    assert_eq!(
        rx.try_recv().expect("hex"),
        MeshRemountJob::LegacyBlake3(hex.clone())
    );
    enqueue_mesh_remount_jobs(&tx, &[], false, &mut last);
    assert!(matches!(
        rx.try_recv().expect("clear"),
        MeshRemountJob::ClearMeshes(_)
    ));
    assert_eq!(last, HashSet::from([String::new()]));
    // Same blake3 returns after remounted was cleared with the ClearMeshes path.
    enqueue_mesh_remount_jobs(&tx, &[(1, hex.clone())], false, &mut last);
    assert_eq!(
        rx.try_recv().expect("resend"),
        MeshRemountJob::LegacyBlake3(hex)
    );
}

#[test]
fn enqueue_generation_clear_resends() {
    let (tx, rx) = mpsc::sync_channel::<MeshRemountJob>(4);
    let mut last = HashSet::new();
    let hex = "c".repeat(64);
    enqueue_mesh_remount_jobs(&tx, &[(1, hex.clone())], false, &mut last);
    assert_eq!(
        rx.try_recv().expect("first"),
        MeshRemountJob::LegacyBlake3(hex.clone())
    );
    last.clear(); // host_generation advanced
    enqueue_mesh_remount_jobs(&tx, &[(1, hex.clone())], false, &mut last);
    assert_eq!(
        rx.try_recv().expect("resend"),
        MeshRemountJob::LegacyBlake3(hex)
    );
}

#[test]
fn occupied_tint_only_keeps_live_pose() {
    let mut world = WorldView {
        last_frame_tick: Some(7),
        ..Default::default()
    };
    world.entities.insert(
        1,
        EntityPose {
            x: 105.19,
            y: 0.25,
            z: 52.60,
            r: 0.1,
            g: 0.1,
            b: 0.1,
            a: 1.0,
            ..Default::default()
        },
    );
    apply_manifest_entity_poses(&mut world, &[author_coin_entry()], false);
    let pose = world.entities.get(&1).expect("Occupied stays");
    assert_eq!((pose.x, pose.y, pose.z), (105.19, 0.25, 52.60));
    assert_eq!((pose.r, pose.g, pose.b, pose.a), (1.0, 0.8, 0.2, 1.0));
}
