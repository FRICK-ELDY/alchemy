//! Connection-status, s-966 operator-verification separation, generation fencing,
//! unknown-is-not-offline, and retry / switch UX tests (s-993).

use super::*;
use crate::api::auth::OperatorIdentity;
use crate::api::operator::{
    OperatorFailureKind, PreConnectDecision, PreConnectFailure, PreConnectMismatch,
    PreConnectUnconfirmed,
};
use crate::prefs::operator::{ConnectionProfile, Endpoints, GatewayLocale, OperatorKind};
use alchemy_ui_core::StatusChipKind;

fn make_profile(index: usize, host: &str) -> ConnectionProfile {
    ConnectionProfile {
        id: format!("auth:{host}"),
        display_name: format!("Server {index}"),
        auth_url: host.to_string(),
        world_url: host.to_string(),
        assets_url: host.to_string(),
        zenoh_connect: format!("tls/relay-{index}.example.com:7447"),
        last_used: 1000 - index as u64,
        confirmed_operator_id: None,
        confirmed_handle_domain: None,
    }
}

fn picker_ui(w: f32, h: f32, locale: GatewayLocale) -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.locale = locale;
    ui.state.room.home_session_actions_enabled = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.canvas_w = w;
    ui.state.canvas_h = h;
    ui.rebuild();
    ui
}

fn verified_decision(name: &str, domain: &str) -> PreConnectDecision {
    PreConnectDecision::Verified {
        operator: OperatorIdentity {
            operator_id: "11111111-1111-4111-8111-111111111111".into(),
            display_name: name.into(),
            handle_domain: domain.into(),
        },
    }
}

#[test]
fn unknown_and_unconfirmed_are_never_classified_as_offline_or_all_systems_operational() {
    let mut state = ConnectionStatusState::default();
    assert_eq!(state.phase, ConnectionPhase::Unknown);
    assert_eq!(state.status_chip_kind(), StatusChipKind::Neutral);
    assert_ne!(state.status_chip_kind(), StatusChipKind::Offline);

    for locale in [GatewayLocale::Ja, GatewayLocale::En] {
        let chip = crate::system_ui::dash::connection_status_i18n::chip_label(locale, &state);
        assert!(
            !chip.contains("Offline") && !chip.contains("オフライン"),
            "unknown must never say offline ({locale:?}): {chip}"
        );
        assert!(
            !chip.contains("All systems operational") && !chip.contains("online"),
            "must never claim /health operational or online count ({locale:?}): {chip}"
        );
    }

    // Checking / Retrying are also Neutral (never Offline).
    let g1 = state.begin_probe(
        "https://a.example",
        "https://a.example",
        "https://a.example",
        false,
    );
    assert_eq!(state.phase, ConnectionPhase::Checking);
    assert_eq!(state.status_chip_kind(), StatusChipKind::Neutral);

    // Unconfirmed (404 / no saved operator_id) stays Neutral (not Offline).
    let accepted = state.apply_decision(
        g1,
        "https://a.example",
        "https://a.example",
        "https://a.example",
        &PreConnectDecision::Unconfirmed(PreConnectUnconfirmed::ServerNotConfigured {
            service: "auth",
        }),
    );
    assert!(accepted);
    assert_eq!(state.phase, ConnectionPhase::Checked);
    assert_eq!(state.status_chip_kind(), StatusChipKind::Neutral);
    assert!(state.can_retry());

    // Verified states operator verification rather than "/health all systems operational".
    let g2 = state.begin_probe(
        "https://a.example",
        "https://a.example",
        "https://a.example",
        true,
    );
    assert_eq!(state.phase, ConnectionPhase::Retrying);
    assert_eq!(state.status_chip_kind(), StatusChipKind::Neutral);
    assert!(state.apply_decision(
        g2,
        "https://a.example",
        "https://a.example",
        "https://a.example",
        &verified_decision("FRICK public", "frick-eldy.com"),
    ));
    assert_eq!(state.status_chip_kind(), StatusChipKind::Operational);
    for locale in [GatewayLocale::Ja, GatewayLocale::En] {
        let chip = crate::system_ui::dash::connection_status_i18n::chip_label(locale, &state);
        assert!(
            !chip.contains("All systems operational") && !chip.contains("online"),
            "verified chip must not overclaim /health ({locale:?}): {chip}"
        );
    }
}

#[test]
fn delayed_response_switch_and_retry_reject_stale_outcomes() {
    let mut state = ConnectionStatusState::default();

    // 1. Start probe for A (gen1), then switch to B (gen2).
    let gen_a = state.begin_probe(
        "https://a.example/",
        "https://a.example",
        "https://a.example",
        false,
    );
    let gen_b = state.begin_probe(
        "https://b.example",
        "https://b.example",
        "https://b.example",
        false,
    );
    assert_ne!(gen_a, gen_b);

    // Delayed response for A arrives with gen_a -> must be rejected.
    let stale_a = state.apply_decision(
        gen_a,
        "https://a.example",
        "https://a.example",
        "https://a.example",
        &PreConnectDecision::Failure(PreConnectFailure {
            service: "auth",
            kind: OperatorFailureKind::Timeout,
        }),
    );
    assert!(
        !stale_a,
        "stale probe for A must be rejected after switching to B"
    );
    assert_eq!(state.phase, ConnectionPhase::Checking);
    assert!(state.matches_endpoints(
        "https://b.example",
        "https://b.example",
        "https://b.example"
    ));

    // Wrong endpoint even with current generation -> must be rejected.
    let wrong_ep = state.apply_decision(
        gen_b,
        "https://a.example",
        "https://a.example",
        "https://a.example",
        &verified_decision("A", "a.example"),
    );
    assert!(!wrong_ep, "mismatched endpoint must be rejected");
    assert_eq!(state.phase, ConnectionPhase::Checking);

    // 2. B fails with timeout, then user clicks Retry (gen_b_retry).
    assert!(state.apply_decision(
        gen_b,
        "https://b.example",
        "https://b.example",
        "https://b.example",
        &PreConnectDecision::Failure(PreConnectFailure {
            service: "world",
            kind: OperatorFailureKind::Timeout,
        }),
    ));
    assert_eq!(state.phase, ConnectionPhase::Unreachable);
    assert_eq!(state.status_chip_kind(), StatusChipKind::Offline);

    let gen_b_retry = state.begin_probe(
        "https://b.example",
        "https://b.example",
        "https://b.example",
        true,
    );
    assert_eq!(state.phase, ConnectionPhase::Retrying);
    assert_eq!(state.retry_count, 1);

    // Late failure from prior attempt (gen_b) arrives during retry -> rejected.
    assert!(!state.apply_decision(
        gen_b,
        "https://b.example",
        "https://b.example",
        "https://b.example",
        &PreConnectDecision::Failure(PreConnectFailure {
            service: "auth",
            kind: OperatorFailureKind::ConnectionFailed,
        }),
    ));
    assert_eq!(state.phase, ConnectionPhase::Retrying);

    // 3. A -> B -> A round-trip: stale gen_a cannot land on the new A generation.
    let gen_a2 = state.begin_probe(
        "https://a.example",
        "https://a.example",
        "https://a.example",
        false,
    );
    assert!(!state.apply_decision(
        gen_a,
        "https://a.example",
        "https://a.example",
        "https://a.example",
        &PreConnectDecision::Mismatch(PreConnectMismatch::AuthWorldDisagree {
            auth_operator_id: "op-1".into(),
            world_operator_id: "op-2".into(),
        }),
    ));
    assert!(!state.apply_decision(
        gen_b_retry,
        "https://b.example",
        "https://b.example",
        "https://b.example",
        &verified_decision("B", "b.example"),
    ));
    assert!(state.apply_decision(
        gen_a2,
        "https://a.example",
        "https://a.example",
        "https://a.example",
        &verified_decision("A", "a.example"),
    ));
    assert_eq!(state.phase, ConnectionPhase::Checked);
    assert!(matches!(
        state.verification,
        OperatorVerificationStatus::Verified { .. }
    ));
}

#[test]
fn step1_separates_phase_and_operator_verification_and_only_chips_selected_target() {
    let official = Endpoints::official();
    let other_a = make_profile(1, "https://hub-a.example");
    let other_b = make_profile(2, "https://hub-b.example");

    let mut ui = picker_ui(1280.0, 720.0, GatewayLocale::Ja);
    ui.state.connection.connection_profiles = vec![other_a.clone(), other_b.clone()];
    ui.state.connection.operator = OperatorKind::Official;

    // 1. Checking state: no Retry button yet, preset shows chip, non-selected recent rows do not.
    let g1 = ui.state.connection.connection_status.begin_probe(
        &official.auth_url,
        &official.world_url,
        &official.assets_url,
        false,
    );
    ui.rebuild();
    assert!(page_label_contains(&ui, "接続状態: 接続先を確認中..."));
    assert!(page_label_contains(&ui, "運営照合: 未確認"));
    assert!(page_label_contains(&ui, "確認中..."));
    assert!(!page_has_hit(&ui, WidgetId::ConnectionStatusRetry));
    assert_overlay_hits_match_paint(&ui, "step1-checking");

    // 2. Failure (unreachable): separated phase ("応答なし") & verification ("障害（資格保持）") + Retry CTA.
    assert!(ui.state.connection.connection_status.apply_decision(
        g1,
        &official.auth_url,
        &official.world_url,
        &official.assets_url,
        &PreConnectDecision::Failure(PreConnectFailure {
            service: "auth",
            kind: OperatorFailureKind::Timeout,
        }),
    ));
    ui.rebuild();
    assert!(page_label_contains(&ui, "接続状態: 応答なし"));
    assert!(page_label_contains(&ui, "運営照合: 障害（資格保持）"));
    assert!(page_has_hit(&ui, WidgetId::ConnectionStatusRetry));
    assert!(!page_label_contains(&ui, "All systems operational"));
    assert!(!page_label_contains(&ui, "online"));
    assert_overlay_hits_match_paint(&ui, "step1-unreachable");

    // Click Retry -> advances generation, enters Retrying, emits UiAction::RetryConnectionProbe.
    let prev_gen = ui.state.connection.connection_status.generation;
    let Some(retry_r) = page_hit_rect(&ui, WidgetId::ConnectionStatusRetry) else {
        panic!("missing ConnectionStatusRetry on Step1");
    };
    let action = ui.on_click(retry_r.x + 2.0, retry_r.y + 2.0);
    assert_eq!(action, UiAction::RetryConnectionProbe);
    assert_eq!(
        ui.state.connection.connection_status.phase,
        ConnectionPhase::Retrying
    );
    assert!(ui.state.connection.connection_status.generation > prev_gen);
    assert!(page_label_contains(&ui, "接続状態: 再試行中..."));

    // 3. Switch to another server (recent profile 0) while retry is in flight -> safe switch.
    let Some(conn0) = page_hit_rect(&ui, WidgetId::OperatorRecentConnect0) else {
        panic!("missing OperatorRecentConnect0");
    };
    let switch_action = ui.on_click(conn0.x + 2.0, conn0.y + 2.0);
    assert_eq!(switch_action, UiAction::ApplyOperatorEndpoints);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert!(ui.state.connection.connection_status.matches_endpoints(
        &other_a.auth_url,
        &other_a.world_url,
        &other_a.assets_url,
    ));
    assert_eq!(
        ui.state.connection.connection_status.phase,
        ConnectionPhase::Checking
    );
}

#[test]
fn step2_auth_displays_separated_status_retry_and_switch_without_blocking_manual_login() {
    let official = Endpoints::official();
    for (w, h, locale) in [
        (480.0, 800.0, GatewayLocale::Ja),
        (960.0, 540.0, GatewayLocale::En),
        (1280.0, 720.0, GatewayLocale::Ja),
    ] {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.locale = locale;
        ui.state.room.home_session_actions_enabled = true;
        ui.state.connection.shell = OnboardingShell::Step2Auth;
        ui.state.tab = DashTab::Home;
        ui.state.canvas_w = w;
        ui.state.canvas_h = h;

        let g = ui.state.connection.connection_status.begin_probe(
            &official.auth_url,
            &official.world_url,
            &official.assets_url,
            false,
        );
        assert!(ui.state.connection.connection_status.apply_decision(
            g,
            &official.auth_url,
            &official.world_url,
            &official.assets_url,
            &PreConnectDecision::Unconfirmed(PreConnectUnconfirmed::ServerNotConfigured {
                service: "world",
            }),
        ));
        ui.rebuild();

        // Both Retry and Change server (Step2Back) are reachable alongside manual Login submit.
        assert!(
            page_has_hit(&ui, WidgetId::ConnectionStatusRetry),
            "Step2 retry missing at {w}x{h} {locale:?}"
        );
        assert!(
            page_has_hit(&ui, WidgetId::Step2Back),
            "Step2Back missing at {w}x{h} {locale:?}"
        );
        assert!(
            page_has_hit(&ui, WidgetId::HomeSubmit),
            "manual login submit must stay available at {w}x{h} {locale:?}"
        );
        assert_overlay_hits_match_paint(&ui, "step2-unconfirmed");

        // Clicking Retry transitions to Retrying without leaving Step2Auth.
        let Some(retry_r) = page_hit_rect(&ui, WidgetId::ConnectionStatusRetry) else {
            panic!("missing ConnectionStatusRetry on Step2");
        };
        assert_eq!(
            ui.on_click(retry_r.x + 2.0, retry_r.y + 2.0),
            UiAction::RetryConnectionProbe
        );
        assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
        assert_eq!(
            ui.state.connection.connection_status.phase,
            ConnectionPhase::Retrying
        );

        // Manual login still submits immediately while probe is retrying (s-966 contract).
        ui.state.connection.home_identifier = "alice".into();
        ui.state.connection.home_password = "password123".into();
        let Some(submit_r) = page_hit_rect(&ui, WidgetId::HomeSubmit) else {
            panic!("missing HomeSubmit");
        };
        assert_eq!(
            ui.on_click(submit_r.x + 2.0, submit_r.y + 2.0),
            UiAction::AuthLogin
        );
    }
}

#[test]
fn step1_banner_hides_when_direct_host_differs_and_step2_preserves_tos_and_keyboard_retry() {
    let official = Endpoints::official();
    let mut ui = picker_ui(1280.0, 720.0, GatewayLocale::Ja);
    ui.state.connection.operator = OperatorKind::Official;
    let g = ui.state.connection.connection_status.begin_probe(
        &official.auth_url,
        &official.world_url,
        &official.assets_url,
        false,
    );
    assert!(ui.state.connection.connection_status.apply_decision(
        g,
        &official.auth_url,
        &official.world_url,
        &official.assets_url,
        &PreConnectDecision::Failure(PreConnectFailure {
            service: "auth",
            kind: OperatorFailureKind::Timeout,
        }),
    ));
    ui.rebuild();
    assert!(page_has_hit(&ui, WidgetId::ConnectionStatusRetry));

    // Editing Direct connect to another host must immediately hide server A's banner (no cross-bleed).
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_direct_open = true;
    ui.state.connection.custom_host = "https://other.example".into();
    ui.state.refresh_custom_endpoints_from_host();
    ui.rebuild();
    assert!(
        !page_has_hit(&ui, WidgetId::ConnectionStatusRetry),
        "banner for Official must not show while editing another Direct host"
    );

    // Step2: ToS / manual feedback must never be overwritten by connection status,
    // and keyboard Tab + Enter reaches and activates ConnectionStatusRetry.
    ui.state.connection.operator = OperatorKind::Official;
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_mode = HomeMode::Register;
    ui.state.connection.home_status = "Agree to the Terms of Service to register".into();
    ui.rebuild();
    assert!(
        page_label_contains(&ui, "利用規約に同意"),
        "ToS guidance must not be overwritten by connection status"
    );
    assert!(page_has_hit(&ui, WidgetId::ConnectionStatusRetry));

    // Cycle Tab focus until ConnectionStatusRetry is focused, then press Enter to retry.
    let mut reached_retry = false;
    for _ in 0..16 {
        ui.on_home_tab_key();
        if ui.state.auth_control_focus == Some(WidgetId::ConnectionStatusRetry) {
            reached_retry = true;
            break;
        }
    }
    assert!(reached_retry, "Tab focus must reach ConnectionStatusRetry");
    assert_eq!(ui.on_home_enter(), UiAction::RetryConnectionProbe);
    assert_eq!(
        ui.state.connection.connection_status.phase,
        ConnectionPhase::Retrying
    );
}
