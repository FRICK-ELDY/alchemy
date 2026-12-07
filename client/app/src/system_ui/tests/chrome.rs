//! Top / bottom chrome: login / logout buttons.

use super::*;

#[test]
fn chrome_shows_login_when_signed_out_and_logout_when_signed_in() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.shell = OnboardingShell::Step1Operator;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(chrome_has_hit(&ui, WidgetId::ChromeLoginRegister));
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLogout));
    // x0131: Login hit rect paints as G0 control (not merely any control on chrome).
    let chrome = ui.chrome_overlay().expect("chrome");
    let control = crate::spatial_lens::glass::control_payload();
    let login_hit = chrome
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::ChromeLoginRegister)
        .expect("login hit");
    let login_meta = chrome
        .paint
        .prims
        .iter()
        .zip(chrome.meta.iter())
        .find(|(p, _)| p.rect == login_hit.rect)
        .map(|(_, m)| m)
        .expect("login paint");
    assert_eq!(login_meta.rounded_payload, Some(control));

    ui.state.home_logged_in_as = Some("alice".into());
    ui.state.shell = OnboardingShell::MainHub;
    ui.rebuild();
    assert!(chrome_has_hit(&ui, WidgetId::ChromeLogout));
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLoginRegister));
    let chrome = ui.chrome_overlay().expect("chrome");
    let logout_hit = chrome
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::ChromeLogout)
        .expect("logout hit");
    let logout_meta = chrome
        .paint
        .prims
        .iter()
        .zip(chrome.meta.iter())
        .find(|(p, _)| p.rect == logout_hit.rect)
        .map(|(_, m)| m)
        .expect("logout paint");
    assert_eq!(logout_meta.rounded_payload, Some(control));
}

#[test]
fn chrome_logout_returns_auth_logout_action() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.shell = OnboardingShell::MainHub;
    ui.state.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let rect = chrome_hit_rect(&ui, WidgetId::ChromeLogout).expect("chrome logout");
    let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(action, UiAction::AuthLogout);
    assert_eq!(ui.state.shell, OnboardingShell::Step1Operator);
}
