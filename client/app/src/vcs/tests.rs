//! Unit tests for `client/app/src/vcs/` (s-1105).

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use alchemy_shared_sim::{
    ComponentKind, PrefabComponent, PrefabNode, PrefabNodeTrs, PropValue, SubtreePrefab,
    SubtreePrefabDocument,
};
use alchemy_vcs_store::{
    MockRemote, NegotiateRequest, NegotiateResult, PushRequest, PushResult, Remote, VcsStoreError,
};

use super::*;
use crate::api::operator::{AssetsOperatorGate, PreConnectDecision, PreConnectMismatch};
use crate::inventory::{DriveNodeDto, TakeOutBlob, TakeOutResult};
use crate::scene::SharedState;

static TEST_DIR_SEQ: AtomicUsize = AtomicUsize::new(0);

fn temp_vcs_dir(tag: &str) -> PathBuf {
    let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "alchemy_s1105_vcs_{tag}_{}_{seq}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn sample_subtree_doc() -> SubtreePrefabDocument {
    let b3_mesh = "a".repeat(64);
    let tex_bytes = [0x42u8; 32];
    SubtreePrefabDocument {
        prefab: SubtreePrefab {
            root_entity_id: 10,
            nodes: vec![
                PrefabNode {
                    entity_id: 10,
                    parent: None,
                    props: vec![(
                        alchemy_protocol::edit_field_id::BLAKE3,
                        PropValue::Bytes(b3_mesh.into_bytes()),
                    )],
                },
                PrefabNode {
                    entity_id: 11,
                    parent: Some(10),
                    props: vec![],
                },
            ],
            components: vec![PrefabComponent {
                component_id: 2001,
                owner: 11,
                kind: ComponentKind::Texture2D,
                enabled: true,
                props: vec![(3800, PropValue::Blake3(tex_bytes))],
            }],
        },
        poses: vec![
            (10, PrefabNodeTrs::default()),
            (11, PrefabNodeTrs::default()),
        ],
        stable_uuids: Vec::new(),
    }
}

struct FailingRemote {
    err_fn: fn() -> VcsStoreError,
}

impl Remote for FailingRemote {
    fn negotiate(
        &self,
        _token: &str,
        _repo_id: &str,
        _req: &NegotiateRequest,
    ) -> Result<NegotiateResult, VcsStoreError> {
        Err((self.err_fn)())
    }

    fn upload_blob(&self, _token: &str, _bytes: &[u8]) -> Result<String, VcsStoreError> {
        Err((self.err_fn)())
    }

    fn push(
        &self,
        _token: &str,
        _repo_id: &str,
        _req: &PushRequest,
    ) -> Result<PushResult, VcsStoreError> {
        Err((self.err_fn)())
    }
}

#[test]
fn store_path_isolates_operator_and_account_and_rejects_traversal() -> Result<(), String> {
    let base = temp_vcs_dir("path");
    let p_op1_a = resolve_repo_store_path_in(&base, "op-alpha", "sub-1", "repo-1")?;
    let p_op2_a = resolve_repo_store_path_in(&base, "op-beta", "sub-1", "repo-1")?;
    let p_op1_b = resolve_repo_store_path_in(&base, "op-alpha", "sub-2", "repo-1")?;
    assert_ne!(p_op1_a, p_op2_a);
    assert_ne!(p_op1_a, p_op1_b);
    assert_ne!(p_op2_a, p_op1_b);

    assert!(resolve_repo_store_path_in(&base, "", "sub-1", "repo-1").is_err());
    assert!(resolve_repo_store_path_in(&base, "op-alpha", "   ", "repo-1").is_err());
    for bad_repo in ["../escape", "a/b", "a\\b", "repo?x=1", "repo#f", ""] {
        assert!(
            resolve_repo_store_path_in(&base, "op-alpha", "sub-1", bad_repo).is_err(),
            "expected traversal reject for {bad_repo:?}"
        );
    }
    Ok(())
}

#[test]
fn subtree_v2_conversion_is_deterministic_and_includes_inline_json_and_refs() -> Result<(), String>
{
    let doc = sample_subtree_doc();
    let c1 = build_tree_children_from_subtree(&doc)?;
    let c2 = build_tree_children_from_subtree(&doc)?;
    assert_eq!(c1.inline_blobs, c2.inline_blobs);
    assert_eq!(c1.children.len(), c2.children.len());
    for (a, b) in c1.children.iter().zip(c2.children.iter()) {
        assert_eq!(a.local_id, b.local_id);
        assert_eq!(a.blake3_hex, b.blake3_hex);
    }
    assert!(c1.children.iter().any(|c| c.local_id == "subtree_v2.json"));
    assert_eq!(c1.inline_blobs.len(), 1);
    assert!(c1.children.iter().any(|c| c.blake3_hex == "42".repeat(32)));

    // Verify sorted local_id order.
    let ids: Vec<&str> = c1.children.iter().map(|c| c.local_id.as_str()).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted);
    Ok(())
}

#[test]
fn take_out_conversion_handles_v1_and_rejects_empty() -> Result<(), String> {
    let empty = TakeOutResult {
        node: DriveNodeDto {
            node_id: "n1".into(),
            kind: "prefab".into(),
            name: "Empty".into(),
            blake3: None,
            vcs_repo_id: None,
        },
        blobs: vec![],
        spawn_ticket: None,
        subtree: None,
    };
    assert!(build_tree_children_from_take_out(&empty).is_err());

    let v1 = TakeOutResult {
        node: empty.node,
        blobs: vec![
            TakeOutBlob {
                blake3: "B".repeat(64),
                local_id: Some("z_mesh".into()),
                trs: None,
            },
            TakeOutBlob {
                blake3: "a".repeat(64),
                local_id: Some("a_mesh".into()),
                trs: None,
            },
        ],
        spawn_ticket: None,
        subtree: None,
    };
    let converted = build_tree_children_from_take_out(&v1)?;
    assert_eq!(converted.children.len(), 2);
    assert_eq!(converted.children[0].local_id, "a_mesh");
    assert_eq!(converted.children[1].local_id, "z_mesh");
    assert_eq!(converted.children[1].blake3_hex, "b".repeat(64));
    Ok(())
}

#[test]
fn job_fence_discards_stale_completion_on_logout_or_gate_retarget() {
    let shared = SharedState::new_for_test();
    shared
        .assets_operator_gate
        .retarget("https://auth.a", "https://world.a", "https://assets.a");

    let fence = VcsJobFence::capture(&shared);
    assert!(fence.is_current(&shared));

    shared.bump_auth_work_epoch();
    assert!(!fence.is_current(&shared));

    let fence2 = VcsJobFence::capture(&shared);
    assert!(fence2.is_current(&shared));

    shared
        .assets_operator_gate
        .retarget("https://auth.a", "https://world.a", "https://assets.b");
    assert!(!fence2.is_current(&shared));
}

#[test]
fn gate_blocked_unauth_and_invalid_inputs_fail_closed_before_network() -> Result<(), String> {
    let base = temp_vcs_dir("gate");
    let gate = AssetsOperatorGate::new();
    let gen = gate.retarget("https://auth.a", "https://world.a", "https://assets.a");
    let _ = gate.record_decision(
        gen,
        "https://auth.a",
        "https://world.a",
        "https://assets.a",
        &PreConnectDecision::Mismatch(PreConnectMismatch::AssetsOperatorDisagree {
            auth_world_operator_id: "op-a".into(),
            assets_operator_id: "op-evil".into(),
        }),
    );

    let remote = MockRemote::default();
    let err = run_push_repo(
        &gate,
        &remote,
        &PushRepoArgs {
            store_base_dir: &base,
            assets_url: "https://assets.a",
            access_token: Some("jwt-secret-123456"),
            operator_id: "op-a",
            account_sub: "sub-a",
            repo_id: "repo-1",
            branch: "main",
        },
    );
    match err {
        Err(VcsOpError::GateBlocked(msg)) => {
            assert!(!msg.contains("jwt-secret-123456"));
        }
        other => panic!("expected GateBlocked, got {other:?}"),
    }
    assert_eq!(*remote.negotiate_calls.borrow(), 0);

    // Lift gate; verify unauth and invalid repo/branch fail closed without network.
    let gate_ok = AssetsOperatorGate::new();
    gate_ok.retarget("https://auth.a", "https://world.a", "https://assets.a");
    assert!(matches!(
        run_push_repo(
            &gate_ok,
            &remote,
            &PushRepoArgs {
                store_base_dir: &base,
                assets_url: "https://assets.a",
                access_token: None,
                operator_id: "op-a",
                account_sub: "sub-a",
                repo_id: "repo-1",
                branch: "main",
            },
        ),
        Err(VcsOpError::Unauthenticated)
    ));
    assert!(matches!(
        run_push_repo(
            &gate_ok,
            &remote,
            &PushRepoArgs {
                store_base_dir: &base,
                assets_url: "https://assets.a",
                access_token: Some("tok"),
                operator_id: "op-a",
                account_sub: "sub-a",
                repo_id: "../bad",
                branch: "main",
            },
        ),
        Err(VcsOpError::InvalidInput(_))
    ));
    assert!(matches!(
        run_push_repo(
            &gate_ok,
            &remote,
            &PushRepoArgs {
                store_base_dir: &base,
                assets_url: "https://assets.a",
                access_token: Some("tok"),
                operator_id: "op-a",
                account_sub: "sub-a",
                repo_id: "repo-1",
                branch: "../bad",
            },
        ),
        Err(VcsOpError::InvalidInput(_))
    ));
    assert_eq!(*remote.negotiate_calls.borrow(), 0);
    let _ = std::fs::remove_dir_all(&base);
    Ok(())
}

#[test]
fn commit_and_push_end_to_end_with_mock_remote_and_error_classification() -> Result<(), String> {
    let base = temp_vcs_dir("e2e");
    let gate = AssetsOperatorGate::new();
    gate.retarget("https://auth.a", "https://world.a", "https://assets.a");

    let doc = sample_subtree_doc();
    let payload = build_tree_children_from_subtree(&doc)?;
    let committed = run_commit_local(&CommitLocalArgs {
        store_base_dir: &base,
        assets_url: "https://assets.a",
        operator_id: "op-a",
        account_sub: "sub-a",
        repo_id: "repo-e2e",
        branch: "main",
        message: "initial subtree commit",
        payload: &payload,
    })
    .map_err(|e| e.ui_message())?;

    let remote = MockRemote {
        missing_blobs: vec![payload.inline_blobs[0].0.clone()],
        ..MockRemote::default()
    };
    let pushed = run_push_repo(
        &gate,
        &remote,
        &PushRepoArgs {
            store_base_dir: &base,
            assets_url: "https://assets.a",
            access_token: Some("super-secret-jwt-value"),
            operator_id: "op-a",
            account_sub: "sub-a",
            repo_id: "repo-e2e",
            branch: "main",
        },
    )
    .map_err(|e| e.ui_message())?;

    assert_eq!(pushed.commit_hash, committed.commit_hash);
    assert_eq!(*remote.negotiate_calls.borrow(), 1);
    assert_eq!(*remote.push_calls.borrow(), 1);
    assert_eq!(remote.uploaded_blobs.borrow().len(), 1);

    // RemoteTipMismatch must be surfaced distinctly.
    let mismatch_remote = MockRemote {
        override_push_tip: Some("f".repeat(64)),
        ..MockRemote::default()
    };
    let c2 = run_commit_local(&CommitLocalArgs {
        store_base_dir: &base,
        assets_url: "https://assets.a",
        operator_id: "op-a",
        account_sub: "sub-a",
        repo_id: "repo-e2e",
        branch: "main",
        message: "second commit",
        payload: &payload,
    })
    .map_err(|e| e.ui_message())?;
    assert_ne!(c2.commit_hash, committed.commit_hash);

    let err = run_push_repo(
        &gate,
        &mismatch_remote,
        &PushRepoArgs {
            store_base_dir: &base,
            assets_url: "https://assets.a",
            access_token: Some("super-secret-jwt-value"),
            operator_id: "op-a",
            account_sub: "sub-a",
            repo_id: "repo-e2e",
            branch: "main",
        },
    );
    match err {
        Err(VcsOpError::Store(msg)) => {
            assert!(msg.contains("tip mismatch"), "got {msg}");
            assert!(!msg.contains("super-secret-jwt-value"));
        }
        other => panic!("expected tip mismatch error, got {other:?}"),
    }

    // Exercise server error propagation through FailingRemote without secret leakage.
    let failing = FailingRemote {
        err_fn: || VcsStoreError::HttpStatus {
            status: 429,
            body: "push_in_flight".into(),
        },
    };
    let busy = run_push_repo(
        &gate,
        &failing,
        &PushRepoArgs {
            store_base_dir: &base,
            assets_url: "https://assets.a",
            access_token: Some("super-secret-jwt-value"),
            operator_id: "op-a",
            account_sub: "sub-a",
            repo_id: "repo-e2e",
            branch: "main",
        },
    );
    match busy {
        Err(VcsOpError::Store(msg)) => {
            assert!(msg.contains("429 push_in_flight"), "got {msg}");
            assert!(!msg.contains("super-secret-jwt-value"));
        }
        other => panic!("expected 429 push_in_flight, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&base);
    Ok(())
}

#[test]
fn format_vcs_error_distinguishes_all_required_statuses_and_scrubs_secrets() {
    let secret = "eyJhbGciOiJFZERTQSJ9.secret-payload.sig";
    let cases: &[(VcsStoreError, &str)] = &[
        (
            VcsStoreError::HttpStatus {
                status: 429,
                body: "push_in_flight".into(),
            },
            "429 push_in_flight",
        ),
        (
            VcsStoreError::HttpStatus {
                status: 409,
                body: "cas_mismatch".into(),
            },
            "409 cas_mismatch",
        ),
        (
            VcsStoreError::HttpStatus {
                status: 409,
                body: "not_fast_forward".into(),
            },
            "409 not_fast_forward",
        ),
        (
            VcsStoreError::HttpStatus {
                status: 409,
                body: "frozen".into(),
            },
            "409 frozen",
        ),
        (
            VcsStoreError::HttpStatus {
                status: 404,
                body: "not_found".into(),
            },
            "404 not_found",
        ),
        (
            VcsStoreError::HttpStatus {
                status: 422,
                body: "author_mismatch".into(),
            },
            "422 author_mismatch",
        ),
        (
            VcsStoreError::HttpStatus {
                status: 422,
                body: "missing_blob".into(),
            },
            "422 missing_blob",
        ),
        (
            VcsStoreError::HttpStatus {
                status: 403,
                body: "ref_protected".into(),
            },
            "403 ref_protected",
        ),
        (
            VcsStoreError::HttpStatus {
                status: 403,
                body: "forbidden".into(),
            },
            "403",
        ),
        (
            VcsStoreError::HttpStatus {
                status: 413,
                body: "too_large".into(),
            },
            "413",
        ),
        (
            VcsStoreError::RemoteTipMismatch {
                expected: "a".repeat(64),
                actual: "b".repeat(64),
            },
            "tip mismatch",
        ),
        (
            VcsStoreError::TrackingUpdateFailed {
                tip: "c".repeat(64),
                detail: format!("disk full {secret}"),
            },
            "tracking update failed",
        ),
        (VcsStoreError::RedirectRejected { status: 302 }, "HTTP 302"),
        (
            VcsStoreError::RemoteTipMismatch {
                expected: "あいうえおかきくけこ".into(),
                actual: "さしすせそたちつてと".into(),
            },
            "tip mismatch",
        ),
        (
            VcsStoreError::Remote(format!("{} {secret}", "x".repeat(80))),
            "[redacted]",
        ),
    ];

    for (err, expected_substr) in cases {
        let formatted = format_vcs_error(err, Some(secret));
        assert!(
            formatted.contains(expected_substr),
            "expected {expected_substr:?} in {formatted:?}"
        );
        assert!(
            !formatted.contains(secret),
            "secret leaked in {formatted:?}"
        );
    }

    let remote_with_secret =
        VcsStoreError::Remote(format!("transport failure bearer {secret} timeout"));
    let scrubbed = format_vcs_error(&remote_with_secret, Some(secret));
    assert!(!scrubbed.contains(secret));
    assert!(scrubbed.contains("[redacted]"));
}
