//! Session-flow integration tests for connection-status probe fencing and retry (s-993).

use std::sync::Arc;

use crate::api::auth::OperatorIdentity;
use crate::api::operator::{
    OperatorFailureKind, PreConnectDecision, PreConnectFailure, PreConnectMismatch,
};
use crate::prefs::operator::{self, OperatorKind};
use crate::scene::{PreConnectProbeOutcome, SharedState};
use crate::system_ui::{ConnectionPhase, OperatorVerificationStatus, SystemUi};

use super::auth_poll::poll_auth_job;
use super::leave_rejoin::{apply_operator_endpoints, retry_connection_probe};
use super::room_bind::RoomBindDefer;

#[test]
fn s993_poll_auth_job_fences_delayed_probe_switch_and_retry_outcomes() {
    struct TempPrefsEnv {
        dir: std::path::PathBuf,
        prev: Option<std::ffi::OsString>,
    }
    impl Drop for TempPrefsEnv {
        fn drop(&mut self) {
            match self.prev.take() {
                Some(v) => std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", v),
                None => std::env::remove_var("ALCHEMY_CLIENT_PREFS_DIR"),
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    let _env = operator::prefs_env_lock_for_tests();
    let dir = std::env::temp_dir().join(format!(
        "alchemy_s993_session_flow_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(err) = std::fs::create_dir_all(&dir) {
        panic!("create temp dir: {err}");
    }
    let _guard = TempPrefsEnv {
        prev: std::env::var_os("ALCHEMY_CLIENT_PREFS_DIR"),
        dir: dir.clone(),
    };
    std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", &dir);

    let shared = Arc::new(SharedState::new_for_test());
    let mut ui = SystemUi::new();
    let mut zenoh: Option<zenoh::Session> = None;
    let mut auth_job = None;
    let mut affiliation_job = None;
    let mut pending = None;
    let mut painted = false;
    let mut session = super::SessionAsync::start();

    // 1. Apply endpoints for server A -> begins Checking probe.
    let ep_a = operator::expand_custom("https://s993-a.example");
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host = "https://s993-a.example".into();
    ui.state.set_custom_endpoints(&ep_a);
    apply_operator_endpoints(&mut ui, &shared, &mut zenoh, &mut session);
    let epoch_a = shared.auth_work_epoch();
    let probe_gen_a = shared.pre_connect_probe_gen();
    let status_gen_a = ui.state.connection.connection_status.generation;
    assert_eq!(
        ui.state.connection.connection_status.phase,
        ConnectionPhase::Checking
    );

    // 2. Deliver timeout failure for A -> Unreachable + Failure.
    let failure_decision = PreConnectDecision::Failure(PreConnectFailure {
        service: "auth",
        kind: OperatorFailureKind::Timeout,
    });
    shared.set_pre_connect_probe_outcome(
        epoch_a,
        probe_gen_a,
        PreConnectProbeOutcome {
            auth_url: ep_a.auth_url.clone(),
            world_url: ep_a.world_url.clone(),
            assets_url: ep_a.assets_url.clone(),
            assets_gate_gen: shared.assets_operator_gate_gen(),
            status_generation: status_gen_a,
            notice: failure_decision.notice(&ep_a.auth_url),
            decision: failure_decision,
        },
    );
    poll_auth_job(
        &mut ui,
        &shared,
        &mut auth_job,
        &mut affiliation_job,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
        || {},
    );
    assert_eq!(
        ui.state.connection.connection_status.phase,
        ConnectionPhase::Unreachable
    );
    assert!(matches!(
        ui.state.connection.connection_status.verification,
        OperatorVerificationStatus::Failure { .. }
    ));

    // 3. Explicit retry advances probe_gen and status_gen -> Retrying.
    retry_connection_probe(&mut ui, &shared);
    let probe_gen_retry = shared.pre_connect_probe_gen();
    let status_gen_retry = ui.state.connection.connection_status.generation;
    assert_ne!(probe_gen_retry, probe_gen_a);
    assert_ne!(status_gen_retry, status_gen_a);
    assert_eq!(
        ui.state.connection.connection_status.phase,
        ConnectionPhase::Retrying
    );

    // 4. Stale outcome with old probe_gen_a is rejected by SharedState.
    let stale_mismatch = PreConnectDecision::Mismatch(PreConnectMismatch::AuthWorldDisagree {
        auth_operator_id: "op-a".into(),
        world_operator_id: "op-b".into(),
    });
    shared.set_pre_connect_probe_outcome(
        epoch_a,
        probe_gen_a,
        PreConnectProbeOutcome {
            auth_url: ep_a.auth_url.clone(),
            world_url: ep_a.world_url.clone(),
            assets_url: ep_a.assets_url.clone(),
            assets_gate_gen: shared.assets_operator_gate_gen(),
            status_generation: status_gen_a,
            notice: stale_mismatch.notice(&ep_a.auth_url),
            decision: stale_mismatch,
        },
    );
    poll_auth_job(
        &mut ui,
        &shared,
        &mut auth_job,
        &mut affiliation_job,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
        || {},
    );
    assert_eq!(
        ui.state.connection.connection_status.phase,
        ConnectionPhase::Retrying
    );

    // 5. Current retry outcome succeeds -> Checked + Verified.
    let verified = PreConnectDecision::Verified {
        operator: OperatorIdentity {
            operator_id: "11111111-1111-4111-8111-111111111111".into(),
            display_name: "Server A".into(),
            handle_domain: "s993-a.example".into(),
        },
    };
    shared.set_pre_connect_probe_outcome(
        epoch_a,
        probe_gen_retry,
        PreConnectProbeOutcome {
            auth_url: ep_a.auth_url.clone(),
            world_url: ep_a.world_url.clone(),
            assets_url: ep_a.assets_url.clone(),
            assets_gate_gen: shared.assets_operator_gate_gen(),
            status_generation: status_gen_retry,
            notice: verified.notice(&ep_a.auth_url),
            decision: verified,
        },
    );
    poll_auth_job(
        &mut ui,
        &shared,
        &mut auth_job,
        &mut affiliation_job,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
        || {},
    );
    assert_eq!(
        ui.state.connection.connection_status.phase,
        ConnectionPhase::Checked
    );
    assert!(matches!(
        ui.state.connection.connection_status.verification,
        OperatorVerificationStatus::Verified { .. }
    ));

    // 6. Switch to server B: old epoch_a / ep_a cannot pollute B's status.
    let ep_b = operator::expand_custom("https://s993-b.example");
    ui.state.connection.custom_host = "https://s993-b.example".into();
    ui.state.set_custom_endpoints(&ep_b);
    apply_operator_endpoints(&mut ui, &shared, &mut zenoh, &mut session);
    let epoch_b = shared.auth_work_epoch();
    let probe_gen_b = shared.pre_connect_probe_gen();
    let status_gen_b = ui.state.connection.connection_status.generation;
    assert_ne!(epoch_b, epoch_a);
    assert_eq!(
        ui.state.connection.connection_status.phase,
        ConnectionPhase::Checking
    );

    // Even if a wrong-endpoint outcome arrives with current epoch/gen, UI rejects it.
    let wrong_ep_failure = PreConnectDecision::Failure(PreConnectFailure {
        service: "world",
        kind: OperatorFailureKind::ConnectionFailed,
    });
    shared.set_pre_connect_probe_outcome(
        epoch_b,
        probe_gen_b,
        PreConnectProbeOutcome {
            auth_url: ep_a.auth_url,
            world_url: ep_a.world_url,
            assets_url: ep_a.assets_url,
            assets_gate_gen: shared.assets_operator_gate_gen(),
            status_generation: status_gen_b,
            notice: wrong_ep_failure.notice("https://s993-a.example"),
            decision: wrong_ep_failure,
        },
    );
    poll_auth_job(
        &mut ui,
        &shared,
        &mut auth_job,
        &mut affiliation_job,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
        || {},
    );
    assert_eq!(
        ui.state.connection.connection_status.phase,
        ConnectionPhase::Checking
    );

    // 7. Late non-mismatch probe failure must not overwrite manual ToS / field errors in home_status.
    ui.state.connection.home_status = "Agree to the Terms of Service to register".into();
    let late_failure = PreConnectDecision::Failure(PreConnectFailure {
        service: "auth",
        kind: OperatorFailureKind::Timeout,
    });
    shared.set_pre_connect_probe_outcome(
        epoch_b,
        probe_gen_b,
        PreConnectProbeOutcome {
            auth_url: ep_b.auth_url.clone(),
            world_url: ep_b.world_url.clone(),
            assets_url: ep_b.assets_url.clone(),
            assets_gate_gen: shared.assets_operator_gate_gen(),
            status_generation: status_gen_b,
            notice: late_failure.notice(&ep_b.auth_url),
            decision: late_failure,
        },
    );
    poll_auth_job(
        &mut ui,
        &shared,
        &mut auth_job,
        &mut affiliation_job,
        RoomBindDefer {
            pending: &mut pending,
            painted: &mut painted,
        },
        || {},
    );
    assert_eq!(
        ui.state.connection.connection_status.phase,
        ConnectionPhase::Unreachable
    );
    assert_eq!(
        ui.state.connection.home_status,
        "Agree to the Terms of Service to register"
    );
}
