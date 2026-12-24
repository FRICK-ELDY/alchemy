//! Tests for `AssetsOperatorGate` separation from persistent `OperatorMismatchRecord`
//! and fail-closed zero-HTTP suppression on `api/assets_fetch` (s-1101).

use std::net::TcpListener;

use super::tests_assets::{sample_info, EndpointsEnvGuard, OP_A, OP_B};
use super::*;
use crate::api::assets_fetch::{
    fetch_catalog_thumbnail_rgba_checked, load_auth_mesh_checked,
    load_auth_mesh_for_asset_uri_checked, AuthMeshLoad, ThumbnailFetchError,
};
use crate::api::refresh_vault::MemoryRefreshVault;
use crate::prefs::operator::{
    load, load_refresh_secret, persist_remember_me_for_binding, prefs_env_lock_for_tests, save,
    Endpoints, OnboardingPrefs,
};
use crate::scene::SharedState;

const SAMPLE_HASH: &str = "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";

#[test]
fn s1101_assets_only_mismatch_blocks_runtime_bearer_without_polluting_persistent_auth_halt(
) -> Result<(), Box<dyn std::error::Error>> {
    let _guard = prefs_env_lock_for_tests();
    let _env_restore = EndpointsEnvGuard::capture();

    let tmp_dir = std::env::temp_dir().join(format!(
        "alchemy_s1101_assets_mismatch_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir)?;
    std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", &tmp_dir);

    // Non-blocking TCP listener proves zero HTTP requests reach the mismatched assets server.
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let bad_assets_url = format!("http://{}", listener.local_addr()?);

    let auth_url = "https://auth.a.example";
    let world_url = "https://world.a.example";
    let good_assets_url = "https://assets.a.example";
    let vault = MemoryRefreshVault::new();

    let mut initial = OnboardingPrefs {
        operator_chosen: true,
        auth_url: auth_url.into(),
        world_url: world_url.into(),
        assets_url: bad_assets_url.clone(),
        ..Default::default()
    };
    let _ = initial.reconcile_observed_operator(auth_url, OP_A, "a.example");
    save(&initial);
    let _ = persist_remember_me_for_binding(
        auth_url,
        Some(OP_A),
        "alice",
        "secret-refresh-token",
        &vault,
        |_| {},
    );

    // Assets-only operator_id mismatch, unknown schema_version, and 3xx redirect all classify as Mismatch.
    let cases = [
        evaluate_pre_connect(
            OperatorFetchOutcome::Ok(sample_info(OP_A)),
            OperatorFetchOutcome::Ok(sample_info(OP_A)),
            OperatorFetchOutcome::Ok(sample_info(OP_B)),
            Some(OP_A),
        ),
        evaluate_pre_connect(
            OperatorFetchOutcome::Ok(sample_info(OP_A)),
            OperatorFetchOutcome::Ok(sample_info(OP_A)),
            OperatorFetchOutcome::Ok(PublicOperatorInfo {
                schema_version: 2,
                ..sample_info(OP_A)
            }),
            Some(OP_A),
        ),
        evaluate_pre_connect(
            OperatorFetchOutcome::Ok(sample_info(OP_A)),
            OperatorFetchOutcome::Ok(sample_info(OP_A)),
            OperatorFetchOutcome::RedirectRejected { status: 302 },
            Some(OP_A),
        ),
    ];

    for decision in cases {
        assert!(matches!(decision, PreConnectDecision::Mismatch(_)));
        let Some(notice) = decision.notice(auth_url) else {
            panic!("expected mismatch notice");
        };
        assert_eq!(notice.category, PreConnectCategory::Mismatch);
        assert!(
            notice.affiliation_override.is_none(),
            "assets-only mismatch must not trigger auth_url persistent AffiliationState::OperatorMismatch"
        );

        let shared = SharedState::new_for_test();
        shared.apply_endpoints(&Endpoints {
            auth_url: auth_url.into(),
            world_url: world_url.into(),
            assets_url: bad_assets_url.clone(),
            zenoh_connect: "tcp/127.0.0.1:7447".into(),
        });
        let gate_gen = shared.assets_operator_gate_gen();
        assert!(shared.record_assets_operator_decision(
            gate_gen,
            auth_url,
            world_url,
            &bad_assets_url,
            &decision,
        ));

        // Runtime Assets Bearer gate blocks mesh download, StaticMesh URI, and thumbnail fetch with zero HTTP.
        assert!(shared.check_assets_bearer_allowed(&bad_assets_url).is_err());
        let mesh_out = load_auth_mesh_checked(
            &shared.assets_operator_gate,
            &bad_assets_url,
            SAMPLE_HASH,
            "secret-bearer",
            None,
        );
        assert!(matches!(
            mesh_out,
            AuthMeshLoad::Placeholder { ref status, .. } if status.contains("blocked")
        ));
        let uri_out = load_auth_mesh_for_asset_uri_checked(
            &shared.assets_operator_gate,
            &bad_assets_url,
            &format!("alch:///blob/{SAMPLE_HASH}"),
            "secret-bearer",
            None,
        );
        assert!(matches!(
            uri_out,
            AuthMeshLoad::Placeholder { ref status, .. } if status.contains("blocked")
        ));
        let thumb_out = fetch_catalog_thumbnail_rgba_checked(
            &shared.assets_operator_gate,
            &bad_assets_url,
            &format!("alch:///blob/{SAMPLE_HASH}"),
            "secret-bearer",
        );
        assert!(matches!(
            thumb_out,
            Err(ThumbnailFetchError::OperatorGateBlocked(_))
        ));
        assert!(
            matches!(
                listener.accept(),
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
            ),
            "no TCP/HTTP connection may be attempted while AssetsOperatorGate blocks"
        );

        // Boot restore gate blocks refresh on mismatch, but does NOT write persistent auth_url halt.
        let mut prefs = load();
        let outcome = gate_boot_auto_restore(
            &mut prefs,
            auth_url,
            world_url,
            &bad_assets_url,
            &vault,
            |_, _, _, _| decision.clone(),
            |_, _| panic!("refresh must not be called on mismatch"),
        );
        assert!(matches!(
            outcome,
            BootRestoreOutcome::Blocked(ref n) if n.category == PreConnectCategory::Mismatch
        ));
        assert!(
            !load().is_auto_resend_blocked_for(auth_url),
            "assets-only mismatch must NOT pollute auth_url persistent OperatorMismatchRecord"
        );

        // Correcting assets_url immediately lifts the runtime gate with no residual persistent halt.
        shared.apply_endpoints(&Endpoints {
            auth_url: auth_url.into(),
            world_url: world_url.into(),
            assets_url: good_assets_url.into(),
            zenoh_connect: "tcp/127.0.0.1:7447".into(),
        });
        assert!(shared.check_assets_bearer_allowed(good_assets_url).is_ok());
    }

    let _ = std::fs::remove_dir_all(&tmp_dir);
    Ok(())
}

#[test]
fn s1101_saved_operator_disagree_halts_persistently_and_blocks_runtime_assets_bearer(
) -> Result<(), Box<dyn std::error::Error>> {
    let _guard = prefs_env_lock_for_tests();
    let _env_restore = EndpointsEnvGuard::capture();

    let tmp_dir = std::env::temp_dir().join(format!(
        "alchemy_s1101_saved_disagree_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir)?;
    std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", &tmp_dir);

    let auth_url = "https://auth.saved.example";
    let world_url = "https://world.saved.example";
    let assets_url = "https://assets.saved.example";
    let vault = MemoryRefreshVault::new();

    let mut initial = OnboardingPrefs {
        operator_chosen: true,
        auth_url: auth_url.into(),
        world_url: world_url.into(),
        assets_url: assets_url.into(),
        ..Default::default()
    };
    let _ = initial.reconcile_observed_operator(auth_url, OP_A, "a.example");
    save(&initial);
    let _ = persist_remember_me_for_binding(
        auth_url,
        Some(OP_A),
        "alice",
        "secret-refresh-token",
        &vault,
        |_| {},
    );

    let decision = evaluate_pre_connect(
        OperatorFetchOutcome::Ok(sample_info(OP_B)),
        OperatorFetchOutcome::Ok(sample_info(OP_B)),
        OperatorFetchOutcome::Ok(sample_info(OP_B)),
        Some(OP_A),
    );
    assert!(matches!(
        decision,
        PreConnectDecision::Mismatch(PreConnectMismatch::SavedOperatorDisagree { .. })
    ));

    let shared = SharedState::new_for_test();
    shared.apply_endpoints(&Endpoints {
        auth_url: auth_url.into(),
        world_url: world_url.into(),
        assets_url: assets_url.into(),
        zenoh_connect: "tcp/127.0.0.1:7447".into(),
    });
    let gate_gen = shared.assets_operator_gate_gen();
    assert!(shared
        .record_assets_operator_decision(gate_gen, auth_url, world_url, assets_url, &decision,));
    assert!(shared.check_assets_bearer_allowed(assets_url).is_err());

    let mut prefs = load();
    let outcome = gate_boot_auto_restore(
        &mut prefs,
        auth_url,
        world_url,
        assets_url,
        &vault,
        |_, _, _, _| decision.clone(),
        |_, _| panic!("refresh must not be called on SavedOperatorDisagree"),
    );
    assert!(matches!(
        outcome,
        BootRestoreOutcome::Blocked(ref n) if n.category == PreConnectCategory::Mismatch
    ));
    assert!(load().is_auto_resend_blocked_for(auth_url));
    assert!(load_refresh_secret(&load(), &vault).is_none());

    let _ = std::fs::remove_dir_all(&tmp_dir);
    Ok(())
}
