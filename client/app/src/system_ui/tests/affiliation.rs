use super::*;
use crate::api::auth::{
    AffiliatedMember, AffiliationBadge, AffiliationState, MemberId, OperatorIdentity,
};
use crate::system_ui::dash::SharedDashLogic;

fn sample_lab_affiliation() -> AffiliationState {
    let Some(operator) = OperatorIdentity::new(
        "11111111-1111-4111-8111-111111111111",
        "FRICK Lab A",
        "a.example",
    ) else {
        panic!("valid operator");
    };
    let Some(member_id) = MemberId::new(
        "11111111-1111-4111-8111-111111111111",
        "44444444-4444-4444-8444-444444444444",
    ) else {
        panic!("valid member_id");
    };
    AffiliationState::Confirmed(AffiliatedMember {
        member_id,
        username: "very_long_alice_handle".into(),
        operator,
        badge: AffiliationBadge::Lab,
    })
}

#[test]
fn home_wide_and_narrow_layouts_expose_full_affiliation_and_handle() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("very_long_alice_handle".into());
    ui.state.connection.home_affiliation = sample_lab_affiliation();

    // Wide viewport (split left profile rail + main pane).
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(page_label_contains(&ui, "FRICK Lab A (ラボ)"));
    assert!(page_label_contains(
        &ui,
        "@very_long_alice_handle@a.example"
    ));

    // Narrow viewport (left rail collapsed; main pane keeps full affiliation + handle).
    ui.state.canvas_w = 560.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(page_label_contains(&ui, "FRICK Lab A (ラボ)"));
    assert!(page_label_contains(
        &ui,
        "@very_long_alice_handle@a.example"
    ));

    // MainHub (post-login default shell) wide and narrow viewports also expose full affiliation.
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.canvas_w = 960.0;
    ui.rebuild();
    assert!(page_label_contains(&ui, "FRICK Lab A (ラボ)"));
    assert!(page_label_contains(
        &ui,
        "@very_long_alice_handle@a.example"
    ));

    ui.state.canvas_w = 560.0;
    ui.rebuild();
    assert!(page_label_contains(&ui, "FRICK Lab A (ラボ)"));
    assert!(page_label_contains(
        &ui,
        "@very_long_alice_handle@a.example"
    ));
}

#[test]
fn home_unconfirmed_affiliation_shows_label_and_endpoint_separately() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.connection.home_affiliation = AffiliationState::Unconfirmed {
        endpoint: "http://127.0.0.1:4000".into(),
    };
    ui.state.canvas_w = 560.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(page_label_contains(&ui, "所属未確認"));
    assert!(page_label_contains(&ui, "http://127.0.0.1:4000"));
}

#[test]
fn shared_dash_logic_syncs_home_affiliation_between_desktop_and_xr() {
    let mut desktop = DashState::default();
    desktop.connection.home_logged_in_as = Some("very_long_alice_handle".into());
    desktop.connection.home_affiliation = sample_lab_affiliation();

    let logic = SharedDashLogic::from_state(&desktop);
    assert!(logic.form_eq(&desktop));

    let mut xr = DashState::default();
    logic.apply_to(&mut xr);
    assert_eq!(
        xr.connection.home_affiliation,
        desktop.connection.home_affiliation
    );
    assert!(logic.form_eq(&xr));
}

#[test]
fn s965_operator_mismatch_banner_exposes_reset_action_and_syncs_desktop_xr() {
    let mismatch = AffiliationState::OperatorMismatch {
        endpoint: "https://a.example".into(),
        expected_operator_id: "11111111-1111-4111-8111-111111111111".into(),
        observed_operator_id: "99999999-9999-4999-8999-999999999999".into(),
        observed_display_name: "Impostor Lab".into(),
        observed_handle_domain: "evil.example".into(),
    };

    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.connection.home_affiliation = mismatch.clone();

    for width in [960.0_f32, 560.0_f32] {
        ui.state.connection.shell = OnboardingShell::Dash;
        ui.state.canvas_w = width;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert!(page_label_contains(&ui, AffiliationState::MISMATCH_LABEL));
        let Some(rect) = page_hit_rect(&ui, WidgetId::OperatorMismatchReset) else {
            panic!("Home width={width} must expose OperatorMismatchReset button");
        };
        assert_eq!(
            ui.on_click(rect.x + 2.0, rect.y + 2.0),
            UiAction::ResetOperatorMismatch
        );
        assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
    }

    // MainHub also exposes the mismatch banner and reset button.
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.canvas_w = 960.0;
    ui.rebuild();
    assert!(page_label_contains(&ui, AffiliationState::MISMATCH_LABEL));
    assert!(page_has_hit(&ui, WidgetId::OperatorMismatchReset));

    // Step1Operator also exposes the mismatch banner & reset button (boot / signed-out recovery).
    ui.state.connection.home_logged_in_as = None;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.rebuild();
    assert!(page_label_contains(&ui, AffiliationState::MISMATCH_LABEL));
    assert!(page_has_hit(&ui, WidgetId::OperatorMismatchReset));

    // SharedDashLogic syncs OperatorMismatch Desktop -> XR.
    let logic = SharedDashLogic::from_state(&ui.state);
    let mut xr = DashState::default();
    logic.apply_to(&mut xr);
    assert_eq!(xr.connection.home_affiliation, mismatch);
}
