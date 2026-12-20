use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use super::local::{blake3_hex_of, validate_branch_name};
use super::*;
use crate::error::VcsStoreError;
use crate::remote::MockRemote;

fn temp_root(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("alchemy-vcs-store-{label}-{nanos}"));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn author() -> String {
    "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into()
}

fn commit_mesh(store: &Store, mesh_hex: &str, message: &str, ms: u64) -> CommitResult {
    store
        .commit(CommitRequest {
            children: vec![TreeChildSpec {
                local_id: "c0".into(),
                blake3_hex: mesh_hex.to_string(),
            }],
            message: message.into(),
            author_sub: author(),
            created_at_ms: Some(ms),
        })
        .expect("commit")
}

#[test]
fn multi_commit_push_uses_remote_tracking_old() {
    let root = temp_root("multi");
    let mut store = Store::init(&root).expect("init");
    store
        .set_remote("http://127.0.0.1:9", "repo-test")
        .expect("remote");

    let mesh = b"mesh-bytes-for-push";
    let mesh_hex = blake3_hex_of(mesh);
    store.put_blob(&mesh_hex, mesh).expect("blob");

    let c1 = commit_mesh(&store, &mesh_hex, "c1", 1_700_000_000_000);
    let remote = MockRemote {
        missing_objects: vec![c1.tree_hash.clone(), c1.commit_hash.clone()],
        missing_blobs: vec![mesh_hex.clone()],
        ..MockRemote::default()
    };
    store.push(&remote, "token").expect("push1");
    let p1 = remote.last_push.borrow().clone().expect("p1");
    assert_eq!(p1.old_commit_hash, None);
    assert_eq!(p1.new_commit_hash, c1.commit_hash);
    assert_eq!(
        store.remote_tip("main").unwrap().as_deref(),
        Some(c1.commit_hash.as_str())
    );

    let c2 = commit_mesh(&store, &mesh_hex, "c2", 1_700_000_000_001);
    let c3 = commit_mesh(&store, &mesh_hex, "c3", 1_700_000_000_002);
    let remote2 = MockRemote {
        missing_objects: vec![
            c2.tree_hash.clone(),
            c2.commit_hash.clone(),
            c3.tree_hash.clone(),
            c3.commit_hash.clone(),
        ],
        missing_blobs: vec![],
        ..MockRemote::default()
    };
    store.push(&remote2, "token").expect("push2");
    let p2 = remote2.last_push.borrow().clone().expect("p2");
    assert_eq!(p2.old_commit_hash.as_deref(), Some(c1.commit_hash.as_str()));
    assert_eq!(p2.new_commit_hash, c3.commit_hash);
    assert_eq!(p2.ref_name, "main");
    // Joining delta: c2+c3 commits (+ shared tree). c1 excluded by remote tip.
    assert_eq!(p2.objects.len(), 3);
    assert_eq!(
        store.remote_tip("main").unwrap().as_deref(),
        Some(c3.commit_hash.as_str())
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn put_object_rejects_hash_mismatch() {
    let root = temp_root("mismatch");
    let store = Store::init(&root).expect("init");
    let err = store
        .put_object(&"00".repeat(32), b"nope")
        .expect_err("mismatch");
    assert!(matches!(err, VcsStoreError::HashMismatch { .. }));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn rejects_path_traversal_branch_name() {
    assert!(matches!(
        validate_branch_name("../evil"),
        Err(VcsStoreError::InvalidBranch(_))
    ));
    assert!(matches!(validate_branch_name("main"), Ok(())));
}

#[test]
fn set_head_rejects_invalid_hash() {
    let root = temp_root("bad-head");
    let store = Store::init(&root).expect("init");
    let err = store.set_head("short").expect_err("bad hash");
    assert!(matches!(err, VcsStoreError::InvalidHash(_)));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn push_remote_tip_mismatch_does_not_update_tracking() {
    let root = temp_root("tip-mismatch");
    let mut store = Store::init(&root).expect("init");
    store
        .set_remote("http://127.0.0.1:9", "repo-test")
        .expect("remote");
    let mesh = b"mesh-mismatch";
    let mesh_hex = blake3_hex_of(mesh);
    store.put_blob(&mesh_hex, mesh).expect("blob");
    let c1 = commit_mesh(&store, &mesh_hex, "c1", 1);
    let fake_tip = "ff".repeat(32);
    let remote = MockRemote {
        missing_objects: vec![c1.tree_hash.clone(), c1.commit_hash.clone()],
        missing_blobs: vec![mesh_hex.clone()],
        override_push_tip: Some(fake_tip.clone()),
        ..MockRemote::default()
    };
    let err = store.push(&remote, "token").expect_err("mismatch");
    let msg = err.to_string();
    assert!(msg.contains("Some(expected)"));
    assert!(msg.contains("do not trust response tip"));
    assert!(msg.contains(&fake_tip));
    match err {
        VcsStoreError::RemoteTipMismatch { expected, actual } => {
            assert_eq!(expected, c1.commit_hash);
            assert_eq!(actual, fake_tip);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(store.remote_tip("main").unwrap().is_none());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn push_tracking_update_failed_reports_server_tip() {
    let root = temp_root("track-fail");
    let mut store = Store::init(&root).expect("init");
    store
        .set_remote("http://127.0.0.1:9", "repo-test")
        .expect("remote");
    let mesh = b"mesh-track-fail";
    let mesh_hex = blake3_hex_of(mesh);
    store.put_blob(&mesh_hex, mesh).expect("blob");
    let c1 = commit_mesh(&store, &mesh_hex, "c1", 1);

    // Turn remotes/origin into a file so set_remote_tip cannot mkdir.
    let origin = root.join("refs").join("remotes").join("origin");
    let _ = fs::remove_dir_all(&origin);
    fs::write(&origin, b"not-a-directory").expect("file");

    let remote = MockRemote {
        missing_objects: vec![c1.tree_hash.clone(), c1.commit_hash.clone()],
        missing_blobs: vec![mesh_hex.clone()],
        ..MockRemote::default()
    };
    let err = store.push(&remote, "token").expect_err("tracking");
    match err {
        VcsStoreError::TrackingUpdateFailed { tip, .. } => {
            assert_eq!(tip, c1.commit_hash);
        }
        other => panic!("unexpected {other:?}"),
    }
    let _ = fs::remove_dir_all(root);
}

#[test]
fn base64_padding_roundtrip_for_elixir() {
    let samples: &[&[u8]] = &[b"", b"a", b"ab", b"abc", b"mesh-bytes-for-push"];
    for s in samples {
        let enc = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, s);
        let dec = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &enc)
            .expect("decode");
        assert_eq!(&dec, s);
        assert_eq!(enc.len() % 4, 0);
    }
}
