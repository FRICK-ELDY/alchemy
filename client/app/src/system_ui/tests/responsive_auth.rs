//! Responsive single-column authentication, keyboard-only completion, IME Enter guard,
//! secret clearing across server switches/logout, and viewport matrix tests (s-978).

use super::*;
use crate::api::auth::AffiliationState;
use crate::api::tos_gate::{TosInfo, TosPrompt};

fn step2_auth_ui(mode: HomeMode, width: f32, height: f32) -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_mode = mode;
    ui.state.focus_home_field(match mode {
        HomeMode::Login => HomeField::Identifier,
        HomeMode::Register => HomeField::Username,
    });
    ui.state.canvas_w = width;
    ui.state.canvas_h = height;
    ui.rebuild();
    ui
}

fn sample_mismatch() -> AffiliationState {
    AffiliationState::OperatorMismatch {
        endpoint: "https://lab.example".into(),
        expected_operator_id: "11111111-1111-4111-8111-111111111111".into(),
        observed_operator_id: "99999999-9999-4999-8999-999999999999".into(),
        observed_display_name: "Impostor Lab".into(),
        observed_handle_domain: "evil.example".into(),
    }
}

fn rects_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    const EPS: f32 = 0.5;
    a[0] + EPS < b[0] + b[2]
        && a[0] + a[2] > b[0] + EPS
        && a[1] + EPS < b[1] + b[3]
        && a[1] + a[3] > b[1] + EPS
}

#[test]
fn signed_out_auth_omits_guest_and_friends_and_exposes_server_controls() {
    for shell in [OnboardingShell::Step2Auth, OnboardingShell::Dash] {
        let mut ui = step2_auth_ui(HomeMode::Login, 1280.0, 720.0);
        ui.state.connection.shell = shell;
        ui.rebuild();
        assert!(!page_label_contains(&ui, "Guest"), "shell={shell:?}");
        assert!(!page_label_contains(&ui, "Friends"), "shell={shell:?}");
        assert!(
            !page_label_contains(&ui, "Friend list coming soon"),
            "shell={shell:?}"
        );
        assert!(
            page_label_contains(&ui, "Server: FRICK public"),
            "shell={shell:?}"
        );
        assert!(page_has_hit(&ui, WidgetId::Step2Back), "shell={shell:?}");
        assert!(page_has_hit(&ui, WidgetId::HomeSubmit), "shell={shell:?}");
        assert!(
            page_has_hit(&ui, WidgetId::HomeModeLogin),
            "shell={shell:?}"
        );
        assert!(
            page_has_hit(&ui, WidgetId::HomeModeRegister),
            "shell={shell:?}"
        );
    }
}

#[test]
fn keyboard_only_completes_login_register_failure_back_and_tos_reconsent() {
    // 1. Login via keyboard only (type -> Tab -> type -> Enter).
    let mut ui = step2_auth_ui(HomeMode::Login, 960.0, 540.0);
    ui.on_text_input("alice");
    ui.on_home_tab_key();
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Password));
    ui.on_text_input("secret123");
    assert_eq!(ui.on_home_enter(), UiAction::AuthLogin);

    // 2. Switch to Register via keyboard (Tab to HomeModeRegister -> Enter).
    // From Password: RememberMe -> Submit -> HomeModeRegister.
    ui.on_home_tab_key();
    assert_eq!(ui.state.auth_control_focus, Some(WidgetId::HomeRememberMe));
    ui.on_home_tab_key();
    assert_eq!(ui.state.auth_control_focus, Some(WidgetId::HomeSubmit));
    ui.on_home_tab_key();
    assert_eq!(
        ui.state.auth_control_focus,
        Some(WidgetId::HomeModeRegister)
    );
    assert_eq!(ui.on_home_enter(), UiAction::None);
    assert_eq!(ui.state.connection.home_mode, HomeMode::Register);
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Username));

    // 3. Fill Register fields with intentional password mismatch -> fail -> retry -> agree ToS -> submit.
    ui.on_text_input("alice");
    ui.on_home_tab_key();
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Email));
    ui.on_text_input("alice@example.test");
    ui.on_home_tab_key();
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Password));
    ui.on_text_input("pass1234");
    ui.on_home_tab_key();
    assert_eq!(
        ui.state.connection.home_focus,
        Some(HomeField::PasswordConfirm)
    );
    ui.on_text_input("wrong1234");
    ui.on_home_tab_key();
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Birthday));
    ui.on_text_input("2000-01-01");
    // Failure: password mismatch clears both password fields and focuses Password for retry.
    assert_eq!(ui.on_home_enter(), UiAction::None);
    assert!(ui.state.connection.home_password.is_empty());
    assert!(ui.state.connection.home_password_confirm.is_empty());
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Password));

    // Retry with matching passwords, Tab to ToS checkbox, toggle with Space, submit with Enter.
    ui.on_text_input("pass1234");
    ui.on_home_tab_key();
    assert_eq!(
        ui.state.connection.home_focus,
        Some(HomeField::PasswordConfirm)
    );
    ui.on_text_input("pass1234");
    ui.on_home_tab_key(); // Birthday
    ui.on_home_tab_key(); // RememberMe
    ui.on_home_tab_key(); // HomeTosAgreed
    assert_eq!(ui.state.auth_control_focus, Some(WidgetId::HomeTosAgreed));
    assert!(!ui.state.connection.home_tos_agreed);
    assert_eq!(ui.on_home_space_key(), UiAction::None);
    assert!(ui.state.connection.home_tos_agreed);
    ui.on_home_tab_key(); // HomeSubmit
    assert_eq!(ui.state.auth_control_focus, Some(WidgetId::HomeSubmit));
    assert_eq!(ui.on_home_enter(), UiAction::AuthRegister);

    // 4. Back to server picker via keyboard (Tab to GatewayPrefsOpen -> Step2Back -> Enter).
    ui.on_home_tab_key(); // HomeModeLogin
    ui.on_home_tab_key(); // GatewayPrefsOpen
    assert_eq!(
        ui.state.auth_control_focus,
        Some(WidgetId::GatewayPrefsOpen)
    );
    ui.on_home_tab_key(); // Step2Back
    assert_eq!(ui.state.auth_control_focus, Some(WidgetId::Step2Back));
    assert_eq!(ui.on_home_enter(), UiAction::None);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
    assert!(ui.state.connection.step1_picker_open);
    assert!(ui.state.connection.home_password.is_empty());
    assert!(ui.state.connection.home_password_confirm.is_empty());

    // 5. ToS re-consent via keyboard only (Enter agrees when Ready; Tab -> Close dismisses).
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.connection.shell = OnboardingShell::MainHub;
    let mut prompt = TosPrompt::pending();
    prompt.show_info(
        TosInfo {
            tos_version: "2026-12".into(),
            tos_url: "https://example.test/tos".into(),
        },
        "Review updated terms",
    );
    ui.state.room.tos_reconsent = Some(prompt);
    ui.rebuild();
    assert_eq!(ui.on_home_enter(), UiAction::TosReconsentAccept);
    // Tab moves to Agree -> Close, Enter dismisses without accepting.
    ui.on_home_tab_key();
    assert_eq!(
        ui.state.tos_control_focus,
        Some(WidgetId::TosReconsentAgree)
    );
    ui.on_home_tab_key();
    assert_eq!(
        ui.state.tos_control_focus,
        Some(WidgetId::TosReconsentClose)
    );
    assert_eq!(ui.on_home_enter(), UiAction::None);
    assert!(ui.state.room.tos_reconsent.is_none());
}

#[test]
fn ime_preedit_prevents_accidental_enter_submission() {
    let mut ui = step2_auth_ui(HomeMode::Login, 960.0, 540.0);
    ui.on_text_input("alice");
    ui.on_ime_preedit("にほん", Some((0, 3)));
    assert_eq!(
        ui.on_home_enter(),
        UiAction::None,
        "Enter during IME preedit must never submit Login"
    );
    ui.on_ime_commit("日本");
    assert!(ui.ime_preedit().is_empty());
    assert_eq!(ui.state.connection.home_identifier, "alice日本");
    assert_eq!(
        ui.on_home_enter(),
        UiAction::AuthLogin,
        "Enter after IME commit is complete submits normally"
    );
}

#[test]
fn secrets_clear_on_step2_back_server_switch_and_logout_with_login_mode_default() {
    // 1. Step2Back clears both password fields.
    let mut ui = step2_auth_ui(HomeMode::Register, 960.0, 540.0);
    ui.state.connection.home_password = "top-secret".into();
    ui.state.connection.home_password_confirm = "top-secret".into();
    let Some(back) = page_hit_rect(&ui, WidgetId::Step2Back) else {
        panic!("Step2Back hit");
    };
    let _ = ui.on_click(back.x + 2.0, back.y + 2.0);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
    assert!(ui.state.connection.home_password.is_empty());
    assert!(ui.state.connection.home_password_confirm.is_empty());

    // 2. Advancing from Step1 to Step2 clears any stale password fields.
    ui.state.connection.home_password = "stale-secret".into();
    ui.state.connection.home_password_confirm = "stale-secret".into();
    let Some(official) = page_hit_rect(&ui, WidgetId::OperatorOfficial) else {
        panic!("OperatorOfficial hit");
    };
    assert_eq!(
        ui.on_click(official.x + 2.0, official.y + 2.0),
        UiAction::ApplyOperatorEndpoints
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step2Auth);
    assert!(ui.state.connection.home_password.is_empty());
    assert!(ui.state.connection.home_password_confirm.is_empty());

    // 3. Logout resets mode to Login, opens Step1 picker as explicit destination, and clears secrets.
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.connection.home_mode = HomeMode::Register;
    ui.state.connection.home_password = "leftover".into();
    ui.state.connection.home_password_confirm = "leftover".into();
    ui.rebuild();
    let Some(logout) = page_hit_rect(&ui, WidgetId::HomeLogout) else {
        panic!("HomeLogout hit");
    };
    assert_eq!(
        ui.on_click(logout.x + 2.0, logout.y + 2.0),
        UiAction::AuthLogout
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
    assert!(ui.state.connection.step1_picker_open);
    assert_eq!(ui.state.connection.home_mode, HomeMode::Login);
    assert!(ui.state.connection.home_password.is_empty());
    assert!(ui.state.connection.home_password_confirm.is_empty());
}

#[test]
fn responsive_matrix_keeps_form_submit_and_affiliation_warning_non_overlapping() {
    let viewports = [
        (480.0_f32, 800.0_f32),
        (960.0, 540.0),
        (1280.0, 720.0),
        (1920.0, 1080.0),
    ];

    for (w, h) in viewports {
        for mode in [HomeMode::Login, HomeMode::Register] {
            for with_mismatch in [false, true] {
                let mut ui = step2_auth_ui(mode, w, h);
                if with_mismatch {
                    ui.state.connection.home_affiliation = sample_mismatch();
                    ui.rebuild();
                }
                let Some(overlay) = ui.page_overlay() else {
                    panic!("missing auth overlay at {w}x{h} {mode:?}");
                };
                // Pinned primary actions must always be present and unclipped.
                assert!(
                    page_has_hit(&ui, WidgetId::HomeSubmit),
                    "HomeSubmit missing at {w}x{h} {mode:?} mismatch={with_mismatch}"
                );
                assert!(
                    page_has_hit(&ui, WidgetId::Step2Back),
                    "Step2Back missing at {w}x{h} {mode:?} mismatch={with_mismatch}"
                );
                if with_mismatch {
                    assert!(
                        page_label_contains(&ui, AffiliationState::MISMATCH_LABEL),
                        "mismatch label hidden at {w}x{h} {mode:?}"
                    );
                    assert!(
                        page_has_hit(&ui, WidgetId::OperatorMismatchReset),
                        "mismatch reset hidden at {w}x{h} {mode:?}"
                    );
                }

                // Pairwise non-overlap for all non-scrollbar hits, and all hits stay inside canvas.
                let hits: Vec<_> = overlay
                    .hits
                    .iter()
                    .filter(|h| {
                        !matches!(
                            h.widget,
                            WidgetId::AuthScrollTrack | WidgetId::AuthScrollThumb
                        )
                    })
                    .collect();
                for (i, a) in hits.iter().enumerate() {
                    assert!(
                        a.rect[0] >= -0.5
                            && a.rect[1] >= -0.5
                            && a.rect[0] + a.rect[2] <= w + 0.5
                            && a.rect[1] + a.rect[3] <= h + 0.5,
                        "hit {:?} out of bounds at {w}x{h}: {:?}",
                        a.widget,
                        a.rect
                    );
                    for b in &hits[i + 1..] {
                        assert!(
                            !rects_overlap(a.rect, b.rect),
                            "hits {:?} {:?} and {:?} {:?} overlap at {w}x{h} {mode:?} mismatch={with_mismatch}",
                            a.widget,
                            a.rect,
                            b.widget,
                            b.rect
                        );
                    }
                }
            }
        }

        // ToS re-consent also stays non-overlapping and in-bounds across all four viewports.
        let mut tos_ui = SystemUi::new();
        tos_ui.state.open = true;
        tos_ui.state.connection.home_logged_in_as = Some("alice".into());
        tos_ui.state.connection.shell = OnboardingShell::MainHub;
        tos_ui.state.canvas_w = w;
        tos_ui.state.canvas_h = h;
        let mut prompt = TosPrompt::pending();
        prompt.show_info(
            TosInfo {
                tos_version: "2026-12".into(),
                tos_url: "https://example.test/tos".into(),
            },
            "Review updated terms",
        );
        tos_ui.state.room.tos_reconsent = Some(prompt);
        tos_ui.rebuild();
        let Some(agree) = page_hit_rect(&tos_ui, WidgetId::TosReconsentAgree) else {
            panic!("TosReconsentAgree missing at {w}x{h}");
        };
        let Some(close) = page_hit_rect(&tos_ui, WidgetId::TosReconsentClose) else {
            panic!("TosReconsentClose missing at {w}x{h}");
        };
        assert!(
            !rects_overlap(
                [agree.x, agree.y, agree.w, agree.h],
                [close.x, close.y, close.w, close.h]
            ),
            "ToS buttons overlap at {w}x{h}"
        );
    }
}

#[test]
fn low_viewport_register_keeps_focused_field_visible_via_auto_scroll_and_wheel() {
    let mut ui = step2_auth_ui(HomeMode::Register, 960.0, 540.0);
    assert!(ui.state.auth_max_scroll() > 0.0);
    assert!(page_has_hit(&ui, WidgetId::AuthScrollTrack));
    assert!(page_has_hit(&ui, WidgetId::AuthScrollThumb));

    // Stepping with Tab through all fields keeps every focused field hittable and in viewport.
    let expected_fields = [
        (HomeField::Username, WidgetId::HomeFieldUsername),
        (HomeField::Email, WidgetId::HomeFieldEmail),
        (HomeField::Password, WidgetId::HomeFieldPassword),
        (
            HomeField::PasswordConfirm,
            WidgetId::HomeFieldPasswordConfirm,
        ),
        (HomeField::Birthday, WidgetId::HomeFieldBirthday),
    ];
    for (idx, (field, widget)) in expected_fields.iter().enumerate() {
        if idx > 0 {
            ui.on_home_tab_key();
        }
        assert_eq!(ui.state.connection.home_focus, Some(*field));
        assert!(
            page_has_hit(&ui, *widget),
            "focused field {widget:?} must stay visible on 960x540"
        );
    }

    // Wheel scroll moves back up cleanly.
    let vp = ui.state.auth_scroll_viewport_rect();
    let scrolled_before = ui.state.auth_scroll;
    ui.on_scroll(vp.x + 20.0, vp.y + 20.0, -120.0);
    assert!(ui.state.auth_scroll < scrolled_before);
}

#[test]
fn logout_surfaces_status_in_step1_and_tos_reopen_resets_close_focus() {
    let mut ui = step2_auth_ui(HomeMode::Register, 960.0, 540.0);
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.rebuild();

    let Some(logout) = page_hit_rect(&ui, WidgetId::HomeLogout) else {
        panic!("HomeLogout hit");
    };
    assert_eq!(
        ui.on_click(logout.x + 2.0, logout.y + 2.0),
        UiAction::AuthLogout
    );
    ui.rebuild();
    assert!(
        page_label_contains(&ui, "Signed out"),
        "Step1 picker must explicitly show signed-out return guidance after logout"
    );

    // Dismissing ToS re-consent via keyboard Close must clear tos_control_focus so a reopened
    // prompt defaults Enter back to Agree instead of immediately dismissing.
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.connection.shell = OnboardingShell::MainHub;
    let make_ready = || {
        let mut p = TosPrompt::pending();
        p.show_info(
            TosInfo {
                tos_version: "2026-12".into(),
                tos_url: "https://example.test/tos".into(),
            },
            "Review updated terms",
        );
        p
    };
    ui.state.room.tos_reconsent = Some(make_ready());
    ui.rebuild();
    ui.on_home_tab_key(); // Agree
    ui.on_home_tab_key(); // Close
    assert_eq!(ui.on_home_enter(), UiAction::None);
    assert!(ui.state.room.tos_reconsent.is_none());
    assert_eq!(ui.state.tos_control_focus, None);

    ui.state.room.tos_reconsent = Some(make_ready());
    ui.rebuild();
    assert_eq!(ui.on_home_enter(), UiAction::TosReconsentAccept);
}

#[test]
fn peer_sync_sign_out_and_server_change_clear_local_secrets() {
    use crate::system_ui::dash::SharedDashLogic;

    let mut dst = DashState::default();
    dst.connection.home_logged_in_as = Some("alice".into());
    dst.connection.home_password = "secret".into();
    dst.connection.home_password_confirm = "secret".into();

    let mut src = dst.clone();
    src.connection.home_logged_in_as = None;
    let logic = SharedDashLogic::from_state(&src);
    logic.apply_form_to(&mut dst);
    assert!(dst.connection.home_password.is_empty());
    assert!(dst.connection.home_password_confirm.is_empty());

    dst.connection.home_password = "secret2".into();
    dst.connection.home_password_confirm = "secret2".into();
    src.connection.operator = OperatorKind::Custom;
    src.connection.custom_host = "other.example".into();
    let logic2 = SharedDashLogic::from_state(&src);
    logic2.apply_form_to(&mut dst);
    assert!(dst.connection.home_password.is_empty());
    assert!(dst.connection.home_password_confirm.is_empty());

    // Peer home_focus updates must clear local auth_control_focus so Enter never fires stale controls.
    dst.auth_control_focus = Some(WidgetId::Step2Back);
    src.connection.home_focus = Some(HomeField::Password);
    let logic3 = SharedDashLogic::from_state(&src);
    logic3.apply_form_to(&mut dst);
    assert_eq!(dst.connection.home_focus, Some(HomeField::Password));
    assert_eq!(dst.auth_control_focus, None);
}
