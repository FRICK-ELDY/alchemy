//! Top / bottom chrome: auth no longer lives here (Home left pane).

use super::*;

#[test]
fn chrome_does_not_host_login_or_logout() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.shell = OnboardingShell::Step1Operator;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLoginRegister));
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLogout));

    ui.state.home_logged_in_as = Some("alice".into());
    ui.state.shell = OnboardingShell::MainHub;
    ui.rebuild();
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLogout));
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLoginRegister));
}

#[test]
fn mainhub_left_pane_logout_returns_auth_logout_action() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.shell = OnboardingShell::MainHub;
    ui.state.tab = DashTab::Home;
    ui.state.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(page_has_hit(&ui, WidgetId::HomeLogout));
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLogout));
    let rect = page_hit_rect(&ui, WidgetId::HomeLogout).expect("home logout");
    let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(action, UiAction::AuthLogout);
    assert_eq!(ui.state.shell, OnboardingShell::Step1Operator);
}

#[test]
fn home_left_pane_shows_profile_stub_when_signed_out() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.shell = OnboardingShell::Step2Auth;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    // Auth form on the main board is the entry; left pane is profile + friends stub.
    assert!(!page_has_hit(&ui, WidgetId::ChromeLoginRegister));
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLoginRegister));
    assert!(page_has_hit(&ui, WidgetId::HomeSubmit));
    assert!(page_label_contains(&ui, "Friends"));
    assert!(page_label_contains(&ui, "alchemy"));
}

#[test]
fn narrow_mainhub_keeps_logout_hittable() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.shell = OnboardingShell::MainHub;
    ui.state.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 480.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(page_has_hit(&ui, WidgetId::HomeLogout));
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLogout));
}
