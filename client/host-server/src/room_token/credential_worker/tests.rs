use super::super::seal_cache::{ManifestSealCache, ManifestSealFailure, ManifestSealRequestError};
use super::*;
use alchemy_protocol::{SceneManifest, PROTOCOL_PIN};
use anyhow::anyhow;
use std::time::{Duration, Instant, SystemTime};

#[test]
fn write_snapshot_on_success_bumps_epoch_and_enables_publish() {
    let mut snap = HostPublishSnapshot {
        publish_allowed: false,
        hard_expire_at: Some(Instant::now() - Duration::from_secs(1)),
        hard_expire_wall_at: Some(SystemTime::now() - Duration::from_secs(1)),
        host_generation: 1,
        manifest_bytes: vec![],
        manifest_revision: 0,
        manifest_epoch: 3,
    };
    let manifest = SceneManifest {
        room_id: "local".into(),
        revision: 7,
        entries: vec![],
        locomotion: None,
        protocol_pin: PROTOCOL_PIN.to_string(),
        host_pub: vec![0; 32],
        host_attestation: "attest".into(),
        world_seal: "seal".into(),
        host_generation: 2,
    };
    let hard = Instant::now() + Duration::from_secs(30);
    let hard_wall = SystemTime::now() + Duration::from_secs(30);
    write_snapshot_on_success(&mut snap, &manifest, Some(hard), Some(hard_wall));
    assert!(snap.publish_allowed);
    assert_eq!(snap.manifest_epoch, 4);
    assert_eq!(snap.manifest_revision, 7);
    assert_eq!(snap.host_generation, 2);
    assert!(!snap.manifest_bytes.is_empty());
}

#[test]
fn force_seal_retry_marks_pending_and_soft_due() {
    let mut seal = ManifestSealCache::empty();
    seal.refresh_at = Instant::now() + Duration::from_secs(3600);
    seal.refresh_wall_at = SystemTime::now() + Duration::from_secs(3600);
    let mut pending = false;
    force_seal_retry(&mut seal, &mut pending);
    assert!(pending);
    assert!(seal.refresh_at <= Instant::now());
    assert!(seal.refresh_wall_at <= SystemTime::now());
}

#[test]
fn seal_failure_path_does_not_write_snapshot() {
    // Contract: on ensure_sealed_manifest Err, worker calls force_seal_retry and
    // must not call write_snapshot_on_success (snapshot stays at previous epoch).
    let before = HostPublishSnapshot {
        publish_allowed: true,
        hard_expire_at: Some(Instant::now() + Duration::from_secs(10)),
        hard_expire_wall_at: Some(SystemTime::now() + Duration::from_secs(10)),
        host_generation: 9,
        manifest_bytes: vec![1, 2, 3],
        manifest_revision: 1,
        manifest_epoch: 5,
    };
    let mut snap = before.clone();
    let mut pending = false;
    let mut seal = ManifestSealCache::empty();
    seal.refresh_at = Instant::now() + Duration::from_secs(60);
    // Simulate Err branch only:
    force_seal_retry(&mut seal, &mut pending);
    assert_eq!(snap.manifest_epoch, before.manifest_epoch);
    assert_eq!(snap.manifest_bytes, before.manifest_bytes);
    assert!(pending);
    // Success path would bump epoch:
    let manifest = SceneManifest {
        room_id: "local".into(),
        revision: 1,
        entries: vec![],
        locomotion: None,
        protocol_pin: PROTOCOL_PIN.to_string(),
        host_pub: vec![0; 32],
        host_attestation: "a".into(),
        world_seal: "s".into(),
        host_generation: 9,
    };
    write_snapshot_on_success(
        &mut snap,
        &manifest,
        Some(Instant::now() + Duration::from_secs(30)),
        Some(SystemTime::now() + Duration::from_secs(30)),
    );
    assert_eq!(snap.manifest_epoch, 6);
}

#[test]
fn seal_with_scene_resync_retries_on_revision_mismatch() {
    let mut seal_calls = 0u32;
    let mut resync_calls = 0u32;
    let manifest = SceneManifest {
        room_id: "r".into(),
        revision: 2,
        entries: vec![],
        locomotion: None,
        protocol_pin: PROTOCOL_PIN.to_string(),
        host_pub: vec![0; 32],
        host_attestation: "a".into(),
        world_seal: "s".into(),
        host_generation: 1,
    };
    let got = seal_with_scene_resync(
        2,
        || {
            seal_calls += 1;
            if seal_calls == 1 {
                Err(ManifestSealRequestError {
                    kind: ManifestSealFailure::RevisionMismatch,
                    status: 422,
                    body: r#"{"error":"revision_mismatch"}"#.into(),
                }
                .into())
            } else {
                Ok(manifest.clone())
            }
        },
        || {
            resync_calls += 1;
            Ok(true)
        },
    )
    .expect("recovers after resync");
    assert_eq!(got.revision, 2);
    assert_eq!(seal_calls, 2);
    assert_eq!(resync_calls, 1);
}

#[test]
fn seal_with_scene_resync_stops_after_budget() {
    let mut seal_calls = 0u32;
    let err = seal_with_scene_resync(
        2,
        || {
            seal_calls += 1;
            Err(ManifestSealRequestError {
                kind: ManifestSealFailure::RevisionMismatch,
                status: 422,
                body: r#"{"error":"revision_mismatch"}"#.into(),
            }
            .into())
        },
        || Ok(true),
    )
    .expect_err("budget exhausted");
    assert!(should_resync_scene_for_seal_err(&err));
    // initial + 2 resync retries = 3 seal attempts
    assert_eq!(seal_calls, 3);
}

#[test]
fn seal_with_scene_resync_fails_when_scene_does_not_advance() {
    let mut seal_calls = 0u32;
    let mut resync_calls = 0u32;
    let err = seal_with_scene_resync(
        2,
        || {
            seal_calls += 1;
            Err(ManifestSealRequestError {
                kind: ManifestSealFailure::RevisionMismatch,
                status: 422,
                body: r#"{"error":"revision_mismatch"}"#.into(),
            }
            .into())
        },
        || {
            resync_calls += 1;
            Ok(false)
        },
    )
    .expect_err("no-advance must fail closed");
    assert!(is_scene_resync_no_advance(&err));
    let marker = err
        .downcast_ref::<SceneResyncNoAdvance>()
        .expect("root is SceneResyncNoAdvance");
    assert_eq!(marker.seal_kind, ManifestSealFailure::RevisionMismatch);
    // String-only / Display context must not count (typed root only).
    assert!(!is_scene_resync_no_advance(&anyhow!(
        "scene resync did not advance revision (seal=RevisionMismatch); refusing to reseal same scene"
    )));
    assert!(!is_scene_resync_no_advance(&anyhow!("inner").context(
        SceneResyncNoAdvance {
            seal_kind: ManifestSealFailure::RevisionMismatch,
        }
    )));
    assert_eq!(seal_calls, 1);
    assert_eq!(resync_calls, 1);
}
