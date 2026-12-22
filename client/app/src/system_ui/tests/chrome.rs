//! Top / bottom chrome: auth no longer lives here (Home left pane).

use super::*;

#[test]
fn chrome_does_not_host_login_or_logout() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLoginRegister));
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLogout));

    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.rebuild();
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLogout));
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLoginRegister));
}

#[test]
fn mainhub_left_pane_logout_returns_auth_logout_action() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(page_has_hit(&ui, WidgetId::HomeLogout));
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLogout));
    let rect = page_hit_rect(&ui, WidgetId::HomeLogout).expect("home logout");
    let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(action, UiAction::AuthLogout);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
}

#[test]
fn signed_out_auth_omits_guest_and_friends_rail() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    // s-978: signed-out auth uses a single-column view without Guest/Friends placeholders.
    assert!(!page_has_hit(&ui, WidgetId::ChromeLoginRegister));
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLoginRegister));
    assert!(page_has_hit(&ui, WidgetId::HomeSubmit));
    assert!(page_has_hit(&ui, WidgetId::Step2Back));
    assert!(!page_label_contains(&ui, "Friends"));
    assert!(!page_label_contains(&ui, "Guest"));
    assert!(page_label_contains(&ui, "接続先: FRICK public"));
}

#[test]
fn narrow_mainhub_keeps_logout_hittable() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 480.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(page_has_hit(&ui, WidgetId::HomeLogout));
    assert!(!chrome_has_hit(&ui, WidgetId::ChromeLogout));
}

#[test]
fn mainhub_join_clears_bottom_pane_pad() {
    use super::dash::{BOTTOM_H, CHROME_EDGE, CHROME_STACK_GAP, HOME_PANE_PAD};

    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    // Join is painted even when disabled (no hit); locate via label paint.
    let page = ui.page_overlay().expect("page");
    let join_bottom = page
        .meta
        .iter()
        .zip(page.paint.prims.iter())
        .find(|(m, _)| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str() == "Join" || l.text.as_str() == "入室する")
        })
        .map(|(_, p)| p.rect[1] + p.rect[3])
        .expect("Join label");
    let board_bottom = ui.state.canvas_h - CHROME_EDGE - BOTTOM_H - CHROME_STACK_GAP;
    // Content pad sits above the board edge; Join must not eat that air.
    assert!(
        join_bottom <= board_bottom - HOME_PANE_PAD + 0.5,
        "Join bottom={join_bottom} board_bottom={board_bottom} pad={HOME_PANE_PAD}"
    );
}
