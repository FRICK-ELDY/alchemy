use super::listener::parse_payload;
use super::prepare::{despawn_intent, DespawnIntent};
use super::resync::{
    fallback_to_shared_view, plan_overlay_resync, run_resync_job, settle_shared_view,
    shared_view_if_absent, ResyncJob, ResyncPlan, MAX_RESYNC_FETCH_ATTEMPTS,
};
use super::*;
use host_server::metrics::OverlayResyncTracker;
use host_server::room_token::{RoomScene, SharedHostHttpAuth};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, RwLock};
use std::thread;

fn empty_scene(revision: u64) -> RoomScene {
    RoomScene {
        revision,
        entries: vec![],
        locomotion: None,
        owner_sub: None,
        components: vec![],
        entry_meta: Default::default(),
    }
}

#[test]
fn parse_rejects_legacy_room_token_payload() {
    let legacy = br#"{"room_token":"tok","entity_id":100}"#;
    assert!(parse_payload(legacy).is_err());
    assert!(parse_payload(br#"{"entity_id":1}"#).is_err());
}

#[test]
fn apply_overlay_despawn_installs_and_reseals() {
    let shared = Arc::new(RwLock::new(empty_scene(5)));
    let force = AtomicBool::new(false);
    let ready = ReadyDespawn {
        entity_id: 100,
        prepare: DespawnPrepare::Overlay {
            scene: empty_scene(6),
        },
        edit_proposal: None,
        compensate_entry: None,
        despawn_author: None,
    };
    let mut physics_called = false;
    let out = apply_ready_despawn(ready, &shared, &force, |_id| {
        physics_called = true;
        false
    })
    .unwrap();
    assert!(out.scene_applied);
    assert!(!out.physics_ok);
    assert!(out.overlay_removed);
    assert!(physics_called);
    assert!(force.load(Ordering::SeqCst));
    assert_eq!(shared.read().unwrap().revision, 6);
}

#[test]
fn apply_canonical_hide_skips_reseal_and_scene() {
    let mut scene = empty_scene(5);
    scene.entries.push(alchemy_protocol::SceneEntry {
        entity_id: 100,
        blake3: "aa".repeat(32),
        x: 0.0,
        y: 0.0,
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
    });
    let shared = Arc::new(RwLock::new(scene));
    let force = AtomicBool::new(false);
    let ready = ReadyDespawn {
        entity_id: 100,
        prepare: DespawnPrepare::CanonicalHide,
        edit_proposal: None,
        compensate_entry: None,
        despawn_author: None,
    };
    let out = apply_ready_despawn(ready, &shared, &force, |_| true).unwrap();
    assert!(out.scene_applied);
    assert!(out.physics_ok);
    assert!(!out.overlay_removed);
    assert!(!force.load(Ordering::SeqCst));
    assert_eq!(shared.read().unwrap().entries.len(), 1);
    assert_eq!(shared.read().unwrap().revision, 5);
}

#[test]
fn apply_overlay_despawn_skips_stale_revision() {
    let shared = Arc::new(RwLock::new(empty_scene(5)));
    let force = AtomicBool::new(false);
    let ready = ReadyDespawn {
        entity_id: 100,
        prepare: DespawnPrepare::Overlay {
            scene: empty_scene(4),
        },
        edit_proposal: None,
        compensate_entry: None,
        despawn_author: None,
    };
    let mut physics_called = false;
    let out = apply_ready_despawn(ready, &shared, &force, |_id| {
        physics_called = true;
        true
    })
    .unwrap();
    assert!(!out.scene_applied);
    assert!(!out.physics_ok);
    assert!(!physics_called);
    assert!(!force.load(Ordering::SeqCst));
}

fn mesh_entry(entity_id: u32) -> alchemy_protocol::SceneEntry {
    alchemy_protocol::SceneEntry {
        entity_id,
        blake3: "aa".repeat(32),
        x: 0.0,
        y: 0.0,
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
    }
}

fn scene_with(revision: u64, ids: &[u32]) -> RoomScene {
    RoomScene {
        revision,
        entries: ids.iter().map(|&id| mesh_entry(id)).collect(),
        locomotion: None,
        owner_sub: None,
        components: vec![],
        entry_meta: Default::default(),
    }
}

/// Ledger with `id` as a live overlay entity (Scene Store row + overlay mark).
fn ledger_with_overlay(id: u32) -> crate::live_edit::SharedLiveEdit {
    let live = crate::live_edit::new_shared_live_edit();
    {
        let mut led = live.lock().unwrap();
        assert!(led.note_spawn_with_parent(id, 0, 0, [1.0; 4], String::new()));
        led.note_overlay_spawn(id);
    }
    live
}

#[test]
fn plan_overlay_resync_generation_table() {
    use ResyncPlan::*;
    // world newer/equal and lacks id
    assert_eq!(
        plan_overlay_resync(7, false, 7, true),
        Absent {
            strip_shared_row: true
        }
    );
    assert_eq!(
        plan_overlay_resync(7, false, 7, false),
        Absent {
            strip_shared_row: false
        }
    );
    // world lists id at same generation
    assert_eq!(plan_overlay_resync(7, true, 7, true), Present);
    // shared moved on: lacks → absent (never strip a newer view); lists → cannot judge
    assert_eq!(
        plan_overlay_resync(7, true, 9, false),
        Absent {
            strip_shared_row: false
        }
    );
    assert_eq!(plan_overlay_resync(7, false, 9, true), Superseded);
    // impossible after install, but must not converge on it
    assert_eq!(plan_overlay_resync(9, false, 7, true), Superseded);
}

#[test]
fn resync_after_lost_install_race_converges_scene_store_physics_and_shared() {
    // Race (P2-6): world DELETE committed at rev 6 (no id 100), but shared already sits
    // at rev 6 *with* 100 (another install won the same generation).
    let shared = Arc::new(RwLock::new(scene_with(6, &[100, 200])));
    let live = ledger_with_overlay(100);
    let force = AtomicBool::new(false);

    let ready = ReadyDespawn {
        entity_id: 100,
        prepare: DespawnPrepare::Overlay {
            scene: scene_with(6, &[200]),
        },
        edit_proposal: None,
        compensate_entry: None,
        despawn_author: None,
    };
    let mut removed_during_apply = false;
    let out = apply_ready_despawn(ready, &shared, &force, |_| {
        removed_during_apply = true;
        true
    })
    .unwrap();
    // Reject: nothing was converged by the apply path itself.
    assert!(!out.scene_applied && out.overlay_removed);
    assert!(!removed_during_apply);
    assert!(shared
        .read()
        .unwrap()
        .entries
        .iter()
        .any(|e| e.entity_id == 100));
    assert!(live.lock().unwrap().is_overlay_entity(100));

    // Resync with the re-fetched canonical scene.
    let mut physics_removed_ids = Vec::new();
    let outcome = apply_overlay_resync(scene_with(6, &[200]), 100, &shared, &live, &force, |id| {
        physics_removed_ids.push(id);
        true
    })
    .unwrap();
    assert_eq!(
        outcome,
        ResyncOutcome::Removed {
            physics_removed: true
        }
    );
    // shared view
    let ids: Vec<u32> = shared
        .read()
        .unwrap()
        .entries
        .iter()
        .map(|e| e.entity_id)
        .collect();
    assert_eq!(ids, vec![200]);
    assert_eq!(shared.read().unwrap().revision, 6);
    // Scene Store: hard-removed (SessionRecycled), no Save despawn projection
    {
        let led = live.lock().unwrap();
        assert!(!led.contains_entity(100));
        assert!(!led.is_overlay_entity(100));
        assert!(!led.pending_despawns.contains(&100));
    }
    // physics
    assert_eq!(physics_removed_ids, vec![100]);
    assert!(force.load(Ordering::SeqCst), "seal must be refreshed");
}

#[test]
fn resync_installs_newer_world_and_removes() {
    let shared = Arc::new(RwLock::new(scene_with(5, &[100])));
    let live = ledger_with_overlay(100);
    let force = AtomicBool::new(false);
    let outcome =
        apply_overlay_resync(scene_with(8, &[]), 100, &shared, &live, &force, |_| true).unwrap();
    assert!(matches!(outcome, ResyncOutcome::Removed { .. }));
    assert_eq!(shared.read().unwrap().revision, 8);
    assert!(shared.read().unwrap().entries.is_empty());
    assert!(!live.lock().unwrap().contains_entity(100));
    assert!(force.load(Ordering::SeqCst));
}

#[test]
fn resync_does_not_override_newer_shared_that_still_lists_id() {
    let shared = Arc::new(RwLock::new(scene_with(9, &[100])));
    let live = ledger_with_overlay(100);
    let force = AtomicBool::new(false);
    let mut called = false;
    let outcome = apply_overlay_resync(scene_with(6, &[]), 100, &shared, &live, &force, |_| {
        called = true;
        true
    })
    .unwrap();
    assert_eq!(outcome, ResyncOutcome::Superseded);
    assert!(!called);
    assert_eq!(shared.read().unwrap().entries.len(), 1);
    assert_eq!(shared.read().unwrap().revision, 9);
    let led = live.lock().unwrap();
    assert!(led.contains_entity(100) && led.is_overlay_entity(100));
    assert!(!force.load(Ordering::SeqCst));
}

#[test]
fn resync_newer_shared_without_id_still_converges_ledger_and_physics() {
    let shared = Arc::new(RwLock::new(scene_with(9, &[200])));
    let live = ledger_with_overlay(100);
    let force = AtomicBool::new(false);
    let mut called = false;
    let outcome = apply_overlay_resync(scene_with(6, &[100]), 100, &shared, &live, &force, |_| {
        called = true;
        true
    })
    .unwrap();
    assert!(matches!(outcome, ResyncOutcome::Removed { .. }));
    assert!(called);
    assert_eq!(shared.read().unwrap().revision, 9, "newer shared untouched");
    assert!(!live.lock().unwrap().contains_entity(100));
}

#[test]
fn resync_keeps_state_when_world_still_lists_id() {
    let shared = Arc::new(RwLock::new(scene_with(6, &[100])));
    let live = ledger_with_overlay(100);
    let force = AtomicBool::new(false);
    let mut called = false;
    let outcome = apply_overlay_resync(scene_with(6, &[100]), 100, &shared, &live, &force, |_| {
        called = true;
        true
    })
    .unwrap();
    assert_eq!(outcome, ResyncOutcome::StillListed);
    assert!(!called);
    assert_eq!(shared.read().unwrap().entries.len(), 1);
    let led = live.lock().unwrap();
    assert!(led.contains_entity(100) && led.is_overlay_entity(100));
    assert!(!force.load(Ordering::SeqCst));
}

#[test]
fn settle_shared_view_strips_only_same_generation_rows() {
    // same generation, row still listed → stripped atomically with the verdict
    let shared = Arc::new(RwLock::new(scene_with(7, &[100, 200])));
    let (plan, stripped) = settle_shared_view(&shared, 7, false, 100).unwrap();
    assert_eq!(
        plan,
        ResyncPlan::Absent {
            strip_shared_row: true
        }
    );
    assert!(stripped);
    assert_eq!(shared.read().unwrap().entries.len(), 1);

    // newer shared still listing the id is never stripped
    let shared = Arc::new(RwLock::new(scene_with(9, &[100])));
    let (plan, stripped) = settle_shared_view(&shared, 7, false, 100).unwrap();
    assert_eq!(plan, ResyncPlan::Superseded);
    assert!(!stripped);
    assert_eq!(shared.read().unwrap().entries.len(), 1);
}

#[test]
fn resync_present_after_install_requests_reseal() {
    // install advances shared (rev 8) and the world still lists the id: nothing is removed,
    // but the install itself changed the shared view, so the seal must be refreshed.
    let shared = Arc::new(RwLock::new(scene_with(5, &[100])));
    let live = ledger_with_overlay(100);
    let force = AtomicBool::new(false);
    let outcome =
        apply_overlay_resync(scene_with(8, &[100]), 100, &shared, &live, &force, |_| true).unwrap();
    assert_eq!(outcome, ResyncOutcome::StillListed);
    assert_eq!(shared.read().unwrap().revision, 8);
    assert!(force.load(Ordering::SeqCst));
}

#[test]
fn resync_never_projects_save_despawn_even_if_overlay_mark_was_lost() {
    let shared = Arc::new(RwLock::new(scene_with(6, &[100])));
    let live = ledger_with_overlay(100);
    // Concurrent Save / compensate dropped the mark; the row is still in the store.
    live.lock().unwrap().clear_overlay_entity(100);
    let force = AtomicBool::new(false);
    let outcome =
        apply_overlay_resync(scene_with(6, &[]), 100, &shared, &live, &force, |_| true).unwrap();
    assert!(matches!(outcome, ResyncOutcome::Removed { .. }));
    let led = live.lock().unwrap();
    assert!(!led.contains_entity(100));
    assert!(
        !led.pending_despawns.contains(&100),
        "world lacks the id: Save must not be asked to delete it"
    );
    assert!(shared.read().unwrap().entries.is_empty());
}

#[test]
fn next_resync_round_is_bounded() {
    assert_eq!(next_resync_round(0), Some(1));
    assert_eq!(
        next_resync_round(MAX_RESYNC_ROUNDS - 2),
        Some(MAX_RESYNC_ROUNDS - 1)
    );
    assert_eq!(next_resync_round(MAX_RESYNC_ROUNDS - 1), None);
    assert_eq!(next_resync_round(u32::MAX), None);
}

#[test]
fn apply_ready_despawn_rejects_resync_prepare() {
    let shared = Arc::new(RwLock::new(empty_scene(1)));
    let force = AtomicBool::new(false);
    let ready = ReadyDespawn {
        entity_id: 1,
        prepare: DespawnPrepare::Resync {
            world: empty_scene(2),
            round: 0,
        },
        edit_proposal: None,
        compensate_entry: None,
        despawn_author: None,
    };
    assert!(apply_ready_despawn(ready, &shared, &force, |_| true).is_err());
}

#[test]
fn shared_view_fallback_only_when_shared_lacks_id() {
    let listed = Arc::new(RwLock::new(scene_with(6, &[100])));
    assert!(shared_view_if_absent(&listed, 100).is_none());

    let absent = Arc::new(RwLock::new(scene_with(8, &[200])));
    let snap = shared_view_if_absent(&absent, 100).expect("absent in shared");
    assert_eq!(snap.revision, 8);

    // The fallback Ready converges ledger + physics via the normal Resync apply.
    let live = ledger_with_overlay(100);
    let force = AtomicBool::new(false);
    let mut removed = false;
    let out = apply_overlay_resync(snap, 100, &absent, &live, &force, |_| {
        removed = true;
        true
    })
    .unwrap();
    assert!(matches!(out, ResyncOutcome::Removed { .. }));
    assert!(removed);
    let led = live.lock().unwrap();
    assert!(!led.contains_entity(100) && !led.pending_despawns.contains(&100));
}

#[test]
fn fallback_sends_resync_only_when_shared_lacks_id() {
    let (tx, rx) = mpsc::channel();
    let tracker = OverlayResyncTracker::new_shared();
    let listed = Arc::new(RwLock::new(scene_with(6, &[100])));
    fallback_to_shared_view(&listed, &tx, 100, 1, "test", &tracker);
    assert!(
        rx.try_recv().is_err(),
        "shared still lists: keep mark, no converge"
    );
    assert!(tracker.outstanding_ids().contains(&100));

    let absent = Arc::new(RwLock::new(scene_with(8, &[200])));
    let tracker2 = OverlayResyncTracker::new_shared();
    fallback_to_shared_view(&absent, &tx, 100, 1, "test", &tracker2);
    let ready = rx.try_recv().expect("resync queued");
    assert!(matches!(
        ready.prepare,
        DespawnPrepare::Resync { round: 1, .. }
    ));
    assert!(tracker2.outstanding_ids().is_empty());
}

#[test]
fn resync_job_fetch_failure_falls_back_to_shared_view_with_round() {
    // Loopback server that drops every connection: fast deterministic failure on all
    // bounded retries, no external network and no reliance on a closed port.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    // Detached on purpose: never block the test if fewer attempts are made.
    thread::spawn(move || {
        for _ in 0..MAX_RESYNC_FETCH_ATTEMPTS {
            let _ = listener.accept();
        }
    });
    let shared = Arc::new(RwLock::new(scene_with(8, &[200])));
    let (tx, rx) = mpsc::channel();
    run_resync_job(ResyncJob {
        world_url: format!("http://{addr}"),
        room_id: "room".into(),
        http_auth: SharedHostHttpAuth::new(
            "tok".into(),
            alchemy_protocol::wire_crypto::generate_signing_key(),
            "sub".into(),
        ),
        shared_scene: Arc::clone(&shared),
        tx,
        entity_id: 100,
        round: 2,
        overlay_resync: OverlayResyncTracker::new_shared(),
    });
    let ready = rx.try_recv().expect("fallback Resync from shared view");
    assert!(matches!(
        ready.prepare,
        DespawnPrepare::Resync { round: 2, ref world } if world.revision == 8
    ));
}

#[test]
fn despawn_intent_overlay_without_shared_presence() {
    assert_eq!(
        despawn_intent(false, true).unwrap(),
        DespawnIntent::OverlayDelete
    );
    assert_eq!(
        despawn_intent(true, true).unwrap(),
        DespawnIntent::OverlayDelete
    );
    assert_eq!(
        despawn_intent(true, false).unwrap(),
        DespawnIntent::CanonicalHide
    );
    assert!(matches!(
        despawn_intent(false, false),
        Err(DespawnPrepareError::NotPresent)
    ));
}

#[test]
fn prepare_despawn_preflight_rejects_absent_sparse_before_side_effects() {
    use crate::live_edit::new_shared_live_edit;
    use std::sync::RwLock;

    let shared = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![alchemy_protocol::SceneEntry {
            entity_id: 42,
            blake3: "aa".repeat(32),
            x: 0.0,
            y: 0.0,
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
        }],
        locomotion: None,
        owner_sub: None,
        components: vec![],
        entry_meta: Default::default(),
    }));
    let live = new_shared_live_edit();
    // Present in shared but not seeded into SceneStore → preflight fails (x0110).
    let err = prepare_despawn(
        42,
        "room",
        "http://127.0.0.1:9",
        "tok",
        &alchemy_protocol::wire_crypto::generate_signing_key(),
        &shared,
        &live,
    )
    .expect_err("must reject before overlay HTTP / Ready");
    assert!(matches!(err, DespawnPrepareError::NotPresent));
    assert_eq!(shared.read().unwrap().entries.len(), 1);
}
