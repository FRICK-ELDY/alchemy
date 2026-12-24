use super::listener::parse_payload;
use super::*;
use alchemy_protocol::SceneEntry;
use host_server::room_token::RoomScene;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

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
    let legacy = br#"{"room_token":"t","blake3":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;
    assert!(parse_payload(legacy).is_err());
}

#[test]
fn parse_rejects_bad_blake3_and_non_positive_scale() {
    let good_b3 = "a".repeat(64);
    let short_b3 = br#"{"session_pub":"x","control_seq":1,"control_sig":"y","blake3":"abcd"}"#;
    assert!(parse_payload(short_b3).is_err());
    let bad_scale = format!(
        r#"{{"session_pub":"x","control_seq":1,"control_sig":"y","blake3":"{good_b3}","sx":0.0}}"#
    );
    assert!(parse_payload(bad_scale.as_bytes()).is_err());
    let ok = format!(
        r#"{{"session_pub":"x","control_seq":1,"control_sig":"y","blake3":"{good_b3}","spawn_ticket":"t.jwt"}}"#
    );
    assert!(parse_payload(ok.as_bytes()).is_ok());
    let missing_ticket =
        format!(r#"{{"session_pub":"x","control_seq":1,"control_sig":"y","blake3":"{good_b3}"}}"#);
    // Deserializes; apply path rejects empty spawn_ticket before Dual-auth / rate / seq.
    assert!(parse_payload(missing_ticket.as_bytes()).is_ok());
}

#[test]
fn apply_ready_spawn_monotonic() {
    let shared = Arc::new(RwLock::new(empty_scene(5)));
    let force = AtomicBool::new(false);
    let ready = ReadySpawn {
        entry: SceneEntry {
            entity_id: 9,
            blake3: "aa".repeat(32),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            half_extent: 0.5,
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
        },
        scene: empty_scene(4),
        edit_proposal: None,
    };
    let out = apply_ready_spawn(ready, &shared, &force, |_| true).unwrap();
    assert!(!out.scene_applied);
    assert!(!force.load(Ordering::SeqCst));
}

#[test]
fn apply_ready_spawn_installs_newer_revision() {
    let shared = Arc::new(RwLock::new(empty_scene(5)));
    let force = AtomicBool::new(false);
    let mut newer = empty_scene(6);
    newer.entries.push(SceneEntry {
        entity_id: 9,
        blake3: "aa".repeat(32),
        x: 0.0,
        y: 0.0,
        z: 0.0,
        half_extent: 0.5,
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
    let entry = newer.entries[0].clone();
    let ready = ReadySpawn {
        entry,
        scene: newer,
        edit_proposal: None,
    };
    let out = apply_ready_spawn(ready, &shared, &force, |_| true).unwrap();
    assert!(out.scene_applied);
    assert!(out.physics_ok);
    assert!(force.load(Ordering::SeqCst));
    assert_eq!(shared.read().unwrap().revision, 6);
    assert_eq!(shared.read().unwrap().entries.len(), 1);
}

#[test]
fn stale_spawn_followup_and_clear_overlay_gate() {
    assert_eq!(stale_spawn_followup(true), StaleSpawnFollowup::PhysicsOnly);
    assert_eq!(
        stale_spawn_followup(false),
        StaleSpawnFollowup::CompensateDelete
    );
    assert!(should_clear_overlay_after_compensate(false));
    assert!(!should_clear_overlay_after_compensate(true));
}
