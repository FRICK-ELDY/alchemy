//! Quarantine, path traversal, gate, generation-fence, and secret non-exposure tests (s-1153).

use std::net::TcpListener;
use std::sync::{mpsc, Arc};

use anyhow::{anyhow, Result};
use glam::Vec3;

use crate::api::operator::{PreConnectDecision, PreConnectMismatch};
use crate::asset_decode_budget::AssetDecodeBudget;
use crate::scene::SharedState;

use super::super::gltf_pack::GltfPackError;
use super::super::pipeline::{
    prepare_and_classify_avatar_drop, upload_and_build_avatar_prefab, AvatarImportFence,
    AvatarImportPrepareError, AvatarImportUploadError,
};
use super::super::pose::compute_avatar_summon_pose;
use super::super::quarantine::QuarantineError;
use super::super::worker::{
    AvatarImportController, AvatarImportEvent, DropStartArgs, DropStartOutcome,
};
use super::fixtures::{
    apply_test_endpoints_no_env, build_humanoid_avatar_json_and_bin, pack_glb_bytes,
    setup_verified_shared, spawn_mock_assets_server, test_endpoints, TempTestDir,
};

#[test]
fn s1153_quarantine_rejects_oversize_corrupt_and_unsupported_ext() -> Result<()> {
    let dir = TempTestDir::new("quarantine")?;

    let txt = dir.path().join("readme.txt");
    std::fs::write(&txt, b"hello")?;
    let mut budget = AssetDecodeBudget::standard();
    assert!(matches!(
        prepare_and_classify_avatar_drop(&txt, &mut budget),
        Err(AvatarImportPrepareError::Quarantine(
            QuarantineError::UnsupportedExtension
        ))
    ));

    let bad_glb = dir.path().join("corrupt.glb");
    std::fs::write(&bad_glb, b"NOT_A_GLB_HEADER_123456")?;
    assert!(matches!(
        prepare_and_classify_avatar_drop(&bad_glb, &mut budget),
        Err(AvatarImportPrepareError::Quarantine(
            QuarantineError::InvalidGlbHeader
        ))
    ));

    let (json, bin) = build_humanoid_avatar_json_and_bin(true, false, None, None);
    let glb = pack_glb_bytes(&json, &bin);
    let big_path = dir.path().join("big.vrm");
    std::fs::write(&big_path, &glb)?;
    let mut tiny_budget = AssetDecodeBudget::for_test(64, 128, 1000, 1000, 1000);
    assert!(matches!(
        prepare_and_classify_avatar_drop(&big_path, &mut tiny_budget),
        Err(AvatarImportPrepareError::Quarantine(
            QuarantineError::FileTooLarge { .. }
        ))
    ));
    Ok(())
}

#[test]
fn s1153_gltf_rejects_path_traversal_and_remote_uris() -> Result<()> {
    let dir = TempTestDir::new("traversal")?;
    let bad_uris = [
        "../outside.bin",
        "/etc/passwd",
        "%2e%2e/secret.bin",
        "http://evil.example/a.bin",
        "https://evil.example/a.bin",
        "file:///etc/passwd",
    ];
    for (idx, bad_uri) in bad_uris.iter().enumerate() {
        let (json, _bin) = build_humanoid_avatar_json_and_bin(true, false, Some(bad_uri), None);
        let p = dir.path().join(format!("bad_{idx}.gltf"));
        std::fs::write(&p, json.as_bytes())?;
        let mut budget = AssetDecodeBudget::standard();
        let res = prepare_and_classify_avatar_drop(&p, &mut budget);
        assert!(
            matches!(
                res,
                Err(AvatarImportPrepareError::GltfPack(
                    GltfPackError::UnsafeExternalUri
                ))
            ),
            "URI `{bad_uri}` must fail closed with UnsafeExternalUri, got {res:?}"
        );
    }
    Ok(())
}

#[test]
fn s1153_gates_reject_unentered_view_only_busy_and_operator_gate_blocked() -> Result<()> {
    let dir = TempTestDir::new("gates")?;
    let (json, bin) = build_humanoid_avatar_json_and_bin(true, false, None, None);
    let glb = pack_glb_bytes(&json, &bin);
    let file_path = dir.path().join("avatar.vrm");
    std::fs::write(&file_path, &glb)?;

    let shared = setup_verified_shared("http://127.0.0.1:4002");
    let pose = compute_avatar_summon_pose(Vec3::ZERO, Vec3::NEG_Z, 0.0);

    let mut ctrl = AvatarImportController::new();
    assert!(matches!(
        ctrl.try_start_drop(DropStartArgs {
            path: file_path.clone(),
            inventory_live_allowed: false,
            can_edit_scene: true,
            zenoh: None,
            shared: &shared,
            summon_pose: pose,
        }),
        DropStartOutcome::Rejected(_)
    ));

    // view-only session (`can_edit_scene == false`) must fail closed before any room publish.
    assert!(matches!(
        ctrl.try_start_drop(DropStartArgs {
            path: file_path.clone(),
            inventory_live_allowed: true,
            can_edit_scene: false,
            zenoh: None,
            shared: &shared,
            summon_pose: pose,
        }),
        DropStartOutcome::Rejected(msg) if msg.contains("view-only")
    ));

    // Unsupported extension hover must still return its exact message on cancel so toast clears.
    let unsupported_msg = ctrl.on_hovered_file(dir.path().join("notes.txt").as_path());
    assert_eq!(ctrl.on_hovered_cancelled(), Some(unsupported_msg));
    assert_eq!(ctrl.on_hovered_cancelled(), None);

    let (_tx, rx) = mpsc::channel();
    ctrl.inject_in_flight_for_test(AvatarImportFence::capture(&shared), rx);
    assert!(ctrl.is_busy());
    assert!(matches!(
        ctrl.try_start_drop(DropStartArgs {
            path: file_path.clone(),
            inventory_live_allowed: true,
            can_edit_scene: true,
            zenoh: None,
            shared: &shared,
            summon_pose: pose,
        }),
        DropStartOutcome::Rejected(msg) if msg.contains("in progress")
    ));

    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    listener.set_nonblocking(true)?;
    let blocked_url = format!("http://{addr}");
    let blocked_shared = Arc::new(SharedState::new_for_test());
    let blocked_ep = test_endpoints(&blocked_url);
    apply_test_endpoints_no_env(&blocked_shared, &blocked_ep);
    let blocked_gen = blocked_shared.assets_operator_gate_gen();
    blocked_shared.record_assets_operator_decision(
        blocked_gen,
        &blocked_ep.auth_url,
        &blocked_ep.world_url,
        &blocked_ep.assets_url,
        &PreConnectDecision::Mismatch(PreConnectMismatch::AssetsOperatorDisagree {
            auth_world_operator_id: "op-a".to_string(),
            assets_operator_id: "op-b".to_string(),
        }),
    );
    if let Ok(mut w) = blocked_shared.wire_cap.lock() {
        *w = Some(Arc::from("cap-live"));
    }
    let mut budget = AssetDecodeBudget::standard();
    let prepared = prepare_and_classify_avatar_drop(&file_path, &mut budget)?;
    let Some((pos, rot)) = pose else {
        return Err(anyhow!("missing pose"));
    };
    let res = upload_and_build_avatar_prefab(
        &blocked_shared,
        AvatarImportFence::capture(&blocked_shared),
        &blocked_url,
        "eyJ.secret",
        "room-1",
        "user-alice",
        pos,
        rot,
        &prepared,
    );
    assert_eq!(res, Err(AvatarImportUploadError::GateBlocked));
    assert!(
        listener.accept().is_err(),
        "no TCP connection may be attempted while AssetsOperatorGate blocks"
    );
    Ok(())
}

#[test]
fn s1153_generation_fence_discards_late_results_on_leave_logout_and_gate_change() -> Result<()> {
    let shared = setup_verified_shared("http://127.0.0.1:4002");

    let mut ctrl = AvatarImportController::new();
    let (tx, rx) = mpsc::channel();
    ctrl.inject_in_flight_for_test(AvatarImportFence::capture(&shared), rx);
    let _ = tx.send(AvatarImportEvent::Summoned {
        blake3: "a".repeat(64),
        op_id: 42,
    });
    shared.bump_auth_work_epoch();
    assert!(ctrl.poll(&shared).is_empty());
    assert!(!ctrl.is_busy());

    let (tx2, rx2) = mpsc::channel();
    ctrl.inject_in_flight_for_test(AvatarImportFence::capture(&shared), rx2);
    let _ = tx2.send(AvatarImportEvent::Summoned {
        blake3: "b".repeat(64),
        op_id: 43,
    });
    shared.bump_avatar_rig_clear_epoch();
    assert!(ctrl.poll(&shared).is_empty());
    assert!(!ctrl.is_busy());

    let (tx3, rx3) = mpsc::channel();
    ctrl.inject_in_flight_for_test(AvatarImportFence::capture(&shared), rx3);
    let _ = tx3.send(AvatarImportEvent::Summoned {
        blake3: "c".repeat(64),
        op_id: 44,
    });
    apply_test_endpoints_no_env(&shared, &test_endpoints("http://127.0.0.1:4999"));
    assert!(ctrl.poll(&shared).is_empty());
    assert!(!ctrl.is_busy());
    Ok(())
}

#[test]
fn s1153_errors_and_events_never_expose_jwt_or_local_full_paths() -> Result<()> {
    let dir = TempTestDir::new("secret_leak_check")?;
    let secret_jwt = "eyJhbGciOiJFZERTQSJ9.VERY_SECRET_PAYLOAD_99999.SIGNATURE";
    let full_dir_str = dir.path().to_string_lossy().to_string();

    let bad_path = dir.path().join("broken_avatar.vrm");
    std::fs::write(&bad_path, b"not-glb")?;
    let mut budget = AssetDecodeBudget::standard();
    let prep_err = match prepare_and_classify_avatar_drop(&bad_path, &mut budget) {
        Err(e) => e.to_string(),
        Ok(_) => return Err(anyhow!("expected quarantine error")),
    };
    assert!(
        !prep_err.contains(&full_dir_str),
        "quarantine error leaked full path: {prep_err}"
    );

    let (json, bin) = build_humanoid_avatar_json_and_bin(true, false, None, None);
    let glb = pack_glb_bytes(&json, &bin);
    let ok_path = dir.path().join("ok_avatar.vrm");
    std::fs::write(&ok_path, &glb)?;
    let mut ok_budget = AssetDecodeBudget::standard();
    let prepared = prepare_and_classify_avatar_drop(&ok_path, &mut ok_budget)?;

    let (assets_url, _hits, server) = spawn_mock_assets_server(
        prepared.blake3.clone(),
        String::new(),
        413,
        Some(format!(
            r#"{{"error":"quota_exceeded","debug":"{secret_jwt}"}}"#
        )),
    )?;
    let shared = setup_verified_shared(&assets_url);
    let fence = AvatarImportFence::capture(&shared);
    let Some((pos, rot)) = compute_avatar_summon_pose(Vec3::ZERO, Vec3::NEG_Z, 0.0) else {
        return Err(anyhow!("expected valid pose"));
    };
    let upload_err = match upload_and_build_avatar_prefab(
        &shared,
        fence,
        &assets_url,
        secret_jwt,
        "room-1",
        "user-alice",
        pos,
        rot,
        &prepared,
    ) {
        Err(e) => e.to_string(),
        Ok(_) => return Err(anyhow!("expected quota_exceeded error")),
    };
    let _ = server.join();
    assert!(
        !upload_err.contains(secret_jwt) && !upload_err.contains("VERY_SECRET_PAYLOAD"),
        "upload error leaked JWT: {upload_err}"
    );
    assert!(
        upload_err.contains("quota"),
        "expected clear quota message, got: {upload_err}"
    );
    Ok(())
}

#[test]
fn decode_budget_error_reports_specific_exceeded_budget() -> Result<()> {
    let dir = TempTestDir::new("decode_budget_detail")?;
    let (json, bin) = build_humanoid_avatar_json_and_bin(true, false, None, None);
    let glb = pack_glb_bytes(&json, &bin);
    let path = dir.path().join("budget_test.vrm");
    std::fs::write(&path, &glb)?;

    let mut vert_budget = AssetDecodeBudget::standard();
    vert_budget.max_vertices = 1;
    let err = match prepare_and_classify_avatar_drop(&path, &mut vert_budget) {
        Err(e) => e.to_string(),
        Ok(_) => return Err(anyhow!("vertex cap should fail")),
    };
    assert!(
        err.contains("vertices"),
        "expected vertex budget detail in error, got: {err}"
    );

    let mut joint_budget = AssetDecodeBudget::standard();
    joint_budget.max_avatar_joints = 1;
    let err = match prepare_and_classify_avatar_drop(&path, &mut joint_budget) {
        Err(e) => e.to_string(),
        Ok(_) => return Err(anyhow!("joint cap should fail")),
    };
    assert!(
        err.contains("skin joints"),
        "expected skin joints budget detail in error, got: {err}"
    );
    Ok(())
}
