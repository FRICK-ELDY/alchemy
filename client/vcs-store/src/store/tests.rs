use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use super::local::{blake3_hex_of, cas_parts, validate_branch_name};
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

fn cas_path(root: &std::path::Path, kind: &str, hash: &str) -> PathBuf {
    root.join(kind).join(&hash[..2]).join(&hash[2..])
}

fn prepared_push_store(
    label: &str,
    mesh: &[u8],
) -> Result<(PathBuf, Store, String, CommitResult), VcsStoreError> {
    let root = temp_root(label);
    let mut store = Store::init(&root)?;
    store.set_remote("http://127.0.0.1:9", "repo-test")?;
    let mesh_hex = blake3_hex_of(mesh);
    store.put_blob(&mesh_hex, mesh)?;
    let commit = store.commit(CommitRequest {
        children: vec![TreeChildSpec {
            local_id: "c0".into(),
            blake3_hex: mesh_hex.clone(),
        }],
        message: "c1".into(),
        author_sub: author(),
        created_at_ms: Some(1),
    })?;
    Ok((root, store, mesh_hex, commit))
}

#[test]
fn cas_parts_rejects_non_hex() {
    let ok = "ab".to_string() + &"cd".repeat(31);
    match cas_parts(&ok) {
        Ok(parts) => assert_eq!(parts, ("ab", &ok[2..])),
        Err(err) => panic!("expected hex digest to split, got {err}"),
    }

    let mut traversal = String::from("..");
    traversal.push_str(&"a".repeat(62));
    assert!(matches!(
        cas_parts(&traversal),
        Err(VcsStoreError::InvalidHash(_))
    ));

    let non_hex = "g".repeat(64);
    assert!(matches!(
        cas_parts(&non_hex),
        Err(VcsStoreError::InvalidHash(_))
    ));

    let slash = format!("aa/{}", "b".repeat(61));
    assert_eq!(slash.len(), 64);
    assert!(matches!(
        cas_parts(&slash),
        Err(VcsStoreError::InvalidHash(_))
    ));

    let backslash = format!("aa\\{}", "b".repeat(61));
    assert_eq!(backslash.len(), 64);
    assert!(matches!(
        cas_parts(&backslash),
        Err(VcsStoreError::InvalidHash(_))
    ));
}

#[test]
fn cas_write_is_atomic_and_leaves_no_temp() {
    let root = temp_root("atomic-cas");
    let store = match Store::init(&root) {
        Ok(store) => store,
        Err(err) => panic!("init: {err}"),
    };
    let bytes = b"atomic-cas-bytes";
    let hash = blake3_hex_of(bytes);
    if let Err(err) = store.put_blob(&hash, bytes) {
        panic!("put: {err}");
    }
    let path = cas_path(&root, "blobs", &hash);
    match fs::read(&path) {
        Ok(got) => assert_eq!(got, bytes),
        Err(err) => panic!("read: {err}"),
    }
    let dir = match path.parent() {
        Some(dir) => dir,
        None => panic!("cas path has no parent"),
    };
    let leftovers: Vec<_> = match fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp"))
            .collect(),
        Err(err) => panic!("readdir: {err}"),
    };
    assert!(leftovers.is_empty(), "temp leftovers: {leftovers:?}");
    if let Err(err) = store.put_blob(&hash, bytes) {
        panic!("idempotent put: {err}");
    }
    if let Err(err) = fs::write(&path, b"tampered-existing-cas") {
        panic!("tamper dest: {err}");
    }
    match store.put_blob(&hash, bytes) {
        Err(VcsStoreError::HashMismatch { .. }) => {}
        other => panic!("expected HashMismatch for dest content mismatch, got {other:?}"),
    }
    let _ = fs::remove_dir_all(root);
}

#[test]
fn cas_write_retries_when_temp_name_exists() {
    let root = temp_root("tmp-collision");
    let store = match Store::init(&root) {
        Ok(store) => store,
        Err(err) => panic!("init: {err}"),
    };
    let bytes = b"cas-tmp-retry-bytes";
    let hash = blake3_hex_of(bytes);
    let dir = root.join("blobs").join(&hash[..2]);
    if let Err(err) = fs::create_dir_all(&dir) {
        panic!("mkdir: {err}");
    }
    let leftover = dir.join(format!("{}.tmp", &hash[2..]));
    if let Err(err) = fs::write(&leftover, b"stale-temp") {
        panic!("leftover: {err}");
    }
    if let Err(err) = store.put_blob(&hash, bytes) {
        panic!("put after leftover temp: {err}");
    }
    match fs::read(cas_path(&root, "blobs", &hash)) {
        Ok(got) => assert_eq!(got, bytes),
        Err(err) => panic!("read: {err}"),
    }
    match fs::read(&leftover) {
        Ok(got) => assert_eq!(got, b"stale-temp"),
        Err(err) => panic!("leftover should remain untouched: {err}"),
    }
    let _ = fs::remove_dir_all(root);
}

#[test]
fn head_and_remote_tip_reject_invalid_hash() {
    let root = temp_root("bad-ref-hash");
    let store = match Store::init(&root) {
        Ok(store) => store,
        Err(err) => panic!("init: {err}"),
    };
    let head_ref = root.join("refs").join("heads").join("main");
    if let Err(err) = fs::write(&head_ref, "not-a-hash\n") {
        panic!("write head: {err}");
    }
    match store.head() {
        Err(VcsStoreError::InvalidHash(_)) => {}
        other => panic!("expected InvalidHash from head, got {other:?}"),
    }
    let remote_ref = root
        .join("refs")
        .join("remotes")
        .join("origin")
        .join("main");
    match remote_ref.parent() {
        Some(parent) => {
            if let Err(err) = fs::create_dir_all(parent) {
                panic!("mkdir remote: {err}");
            }
        }
        None => panic!("remote tip path has no parent"),
    }
    if let Err(err) = fs::write(&remote_ref, format!("{}\\evil\n", "a".repeat(59))) {
        panic!("write remote tip: {err}");
    }
    match store.remote_tip("main") {
        Err(VcsStoreError::InvalidHash(_)) => {}
        other => panic!("expected InvalidHash from remote_tip, got {other:?}"),
    }
    let _ = fs::remove_dir_all(root);
}

#[test]
fn push_rejects_unrequested_negotiate_hash_without_upload() {
    let mesh = b"mesh-unrequested";
    let (root, store, mesh_hex, commit) = match prepared_push_store("unrequested", mesh) {
        Ok(v) => v,
        Err(err) => panic!("setup: {err}"),
    };
    let extra = b"local-but-unrequested-blob";
    let extra_hex = blake3_hex_of(extra);
    if let Err(err) = store.put_blob(&extra_hex, extra) {
        panic!("extra blob: {err}");
    }

    let remote = MockRemote {
        missing_objects: vec![commit.tree_hash.clone(), commit.commit_hash.clone()],
        missing_blobs: vec![mesh_hex, extra_hex.clone()],
        ..MockRemote::default()
    };
    match store.push(&remote, "token") {
        Err(VcsStoreError::UnexpectedNegotiateHash { hash }) => assert_eq!(hash, extra_hex),
        other => panic!("expected UnexpectedNegotiateHash, got {other:?}"),
    }
    assert!(remote.uploaded_blobs.borrow().is_empty());
    assert_eq!(*remote.push_calls.borrow(), 0);

    let foreign_object = "ab".to_string() + &"cd".repeat(31);
    let remote_objects = MockRemote {
        missing_objects: vec![
            commit.tree_hash.clone(),
            commit.commit_hash.clone(),
            foreign_object.clone(),
        ],
        missing_blobs: vec![blake3_hex_of(mesh)],
        ..MockRemote::default()
    };
    match store.push(&remote_objects, "token") {
        Err(VcsStoreError::UnexpectedNegotiateHash { hash }) => {
            assert_eq!(hash, foreign_object)
        }
        other => panic!("expected UnexpectedNegotiateHash for object, got {other:?}"),
    }
    assert!(remote_objects.uploaded_blobs.borrow().is_empty());
    assert_eq!(*remote_objects.push_calls.borrow(), 0);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn push_does_not_upload_corrupt_local_blob() {
    let mesh = b"mesh-corrupt-blob";
    let (root, store, mesh_hex, commit) = match prepared_push_store("corrupt-blob", mesh) {
        Ok(v) => v,
        Err(err) => panic!("setup: {err}"),
    };
    if let Err(err) = fs::write(cas_path(&root, "blobs", &mesh_hex), b"tampered-blob") {
        panic!("tamper: {err}");
    }

    let remote = MockRemote {
        missing_objects: vec![commit.tree_hash.clone(), commit.commit_hash.clone()],
        missing_blobs: vec![mesh_hex],
        ..MockRemote::default()
    };
    match store.push(&remote, "token") {
        Err(VcsStoreError::HashMismatch { .. }) => {}
        other => panic!("expected HashMismatch, got {other:?}"),
    }
    assert!(remote.uploaded_blobs.borrow().is_empty());
    assert_eq!(*remote.push_calls.borrow(), 0);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn push_does_not_upload_corrupt_local_object() {
    let mesh = b"mesh-corrupt-object";
    let (root, store, mesh_hex, commit) = match prepared_push_store("corrupt-object", mesh) {
        Ok(v) => v,
        Err(err) => panic!("setup: {err}"),
    };
    if let Err(err) = fs::write(
        cas_path(&root, "objects", &commit.commit_hash),
        b"tampered-object",
    ) {
        panic!("tamper: {err}");
    }

    let remote = MockRemote {
        missing_objects: vec![commit.tree_hash.clone(), commit.commit_hash.clone()],
        missing_blobs: vec![mesh_hex],
        ..MockRemote::default()
    };
    match store.push(&remote, "token") {
        Err(VcsStoreError::HashMismatch { .. }) => {}
        other => panic!("expected HashMismatch, got {other:?}"),
    }
    assert!(remote.uploaded_blobs.borrow().is_empty());
    assert_eq!(*remote.push_calls.borrow(), 0);
    assert_eq!(*remote.negotiate_calls.borrow(), 0);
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
