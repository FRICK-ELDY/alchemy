//! Home auth form: login / register fields, select-all, paste.

use super::*;

#[test]
fn home_tab_has_submit_and_bottom_tab() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(chrome_has_hit(&ui, WidgetId::TabHome));
    assert!(ui
        .page_overlay()
        .expect("home overlay")
        .hits
        .iter()
        .any(|hit| hit.widget == WidgetId::HomeSubmit));
    ui.state.focus_home_field(HomeField::Identifier);
    // Transition selects all on an empty field; typing still appends after clear.
    ui.state.append_home_text("alice");
    assert_eq!(ui.state.connection.home_identifier, "alice");
}

#[test]
fn register_tab_cycle_visits_confirm_between_password_and_birthday() {
    let mut ui = register_ui();
    ui.state.focus_home_field(HomeField::Password);
    ui.state.cycle_home_focus();
    assert_eq!(
        ui.state.connection.home_focus,
        Some(HomeField::PasswordConfirm)
    );
    ui.state.cycle_home_focus();
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Birthday));
}

#[test]
fn register_submit_blocked_on_password_mismatch() {
    let mut ui = register_ui();
    // Mismatch from a non-secret field must run the secret-focus IME cancel (P0-1).
    ui.state.focus_home_field(HomeField::Birthday);
    let _ = ui.drain_ime_injects();
    ui.state.connection.home_password = "abc12345".into();
    ui.state.connection.home_password_confirm = "abc1234".into();
    assert_eq!(ui.on_home_enter(), UiAction::None);
    assert!(
        ui.state.connection.home_status.contains("do not match"),
        "{}",
        ui.state.connection.home_status
    );
    assert!(
        ui.drain_ime_injects()
            .iter()
            .any(|i| matches!(i, ImeKeyInject::CancelComposition)),
        "entering Password on mismatch must queue CancelComposition"
    );
    // Both fields are cleared and focus returns to Password.
    assert!(ui.state.connection.home_password.is_empty());
    assert!(ui.state.connection.home_password_confirm.is_empty());
    assert_eq!(ui.state.connection.home_focus, Some(HomeField::Password));
    // Password set but confirm left empty is a mismatch too.
    ui.state.connection.home_password = "abc12345".into();
    assert_eq!(ui.on_home_enter(), UiAction::None);
}

#[test]
fn register_submit_click_blocked_on_password_mismatch() {
    let mut ui = register_ui();
    ui.state.connection.home_password = "abc12345".into();
    ui.state.connection.home_password_confirm = "different".into();
    let r = hit_rect(&ui, WidgetId::HomeSubmit);
    assert_eq!(
        ui.on_click(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5),
        UiAction::None
    );
    assert!(ui.state.connection.home_status.contains("do not match"));
}

#[test]
fn register_submit_allowed_when_passwords_match() {
    let mut ui = register_ui();
    ui.state.connection.home_password = "abc12345".into();
    ui.state.connection.home_password_confirm = "abc12345".into();
    assert_eq!(ui.on_home_enter(), UiAction::AuthRegister);
}

#[test]
fn login_submit_ignores_confirm_field() {
    let mut ui = register_ui();
    ui.state.connection.home_mode = HomeMode::Login;
    ui.state.connection.home_password = "abc12345".into();
    ui.state.connection.home_password_confirm.clear();
    assert_eq!(ui.on_home_enter(), UiAction::AuthLogin);
}

#[test]
fn confirm_field_is_secret_and_cleared_on_mode_switch() {
    let mut ui = register_ui();
    ui.state.focus_home_field(HomeField::PasswordConfirm);
    assert!(ui.focus_is_secret());
    ui.on_text_input("typed");
    assert_eq!(ui.state.connection.home_password_confirm, "typed");
    let r = ui
        .page_overlay()
        .expect("register overlay")
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::HomeModeLogin)
        .expect("HomeModeLogin hit")
        .rect;
    let _ = ui.on_click(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
    assert_eq!(ui.state.connection.home_mode, HomeMode::Login);
    assert!(ui.state.connection.home_password_confirm.is_empty());
}

#[test]
fn select_all_then_type_replaces_field_contents() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.connection.home_mode = HomeMode::Register;
    ui.state.focus_home_field(HomeField::Birthday);
    ui.state.connection.home_birthday = "2000-01-01".into();
    // Focus transition arms select-all; clear it to exercise Ctrl/Cmd+A alone.
    ui.state.connection.field_select_all = false;
    assert!(ui.accepts_text_input());
    ui.on_select_all();
    assert!(
        ui.state.connection.field_select_all,
        "Ctrl/Cmd+A must arm select-all from a non-selected field"
    );
    ui.on_text_input("1999-12-31");
    assert_eq!(ui.state.connection.home_birthday, "1999-12-31");
    assert!(!ui.state.connection.field_select_all);
}

#[test]
fn paste_into_password_replaces_when_select_all_armed() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.connection.home_mode = HomeMode::Login;
    ui.state.focus_home_field(HomeField::Password);
    ui.state.connection.home_password = "old-secret".into();
    assert!(ui.state.connection.field_select_all);
    assert!(ui.accepts_text_input());
    // Desktop Ctrl+V path calls on_text_input with clipboard contents (#432).
    ui.on_text_input("pasted-password");
    assert_eq!(ui.state.connection.home_password, "pasted-password");
    assert!(!ui.state.connection.field_select_all);
}

#[test]
fn paste_ignored_when_text_input_not_accepted() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.operator = OperatorKind::Custom;
    ui.state.connection.custom_host_focus = false;
    ui.state.connection.home_focus = Some(HomeField::Password);
    ui.state.connection.home_password.clear();
    assert!(
        !ui.accepts_text_input(),
        "Step1 must not accept paste via stale home_focus"
    );
    ui.on_text_input("should-not-land");
    assert!(
        ui.state.connection.home_password.is_empty(),
        "paste must not write Password when accepts_text_input is false"
    );
}

#[test]
fn reclick_same_field_does_not_rearm_select_all() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.connection.home_mode = HomeMode::Login;
    ui.state.focus_home_field(HomeField::Identifier);
    assert!(ui.state.connection.field_select_all);
    ui.state.connection.home_identifier = "alice".into();
    // Transition left select-all armed; re-click must disarm it.
    ui.state.focus_home_field(HomeField::Identifier);
    assert!(
        !ui.state.connection.field_select_all,
        "re-click must clear select-all so next key appends"
    );
    ui.on_text_input("2");
    assert_eq!(ui.state.connection.home_identifier, "alice2");
}

#[test]
fn empty_text_does_not_consume_select_all() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.focus_home_field(HomeField::Identifier);
    ui.state.connection.home_identifier = "keep".into();
    assert!(ui.state.connection.field_select_all);
    ui.on_text_input("");
    assert!(ui.state.connection.field_select_all);
    assert_eq!(ui.state.connection.home_identifier, "keep");
}

#[test]
fn default_birthday_starts_empty_for_easy_overwrite() {
    let ui = SystemUi::new();
    assert!(
        ui.state.connection.home_birthday.is_empty(),
        "Birthday must not prefill 2000-01-01 (#362)"
    );
    assert_eq!(
        ui.state.connection.home_focus, None,
        "Step1 default must not arm Identifier"
    );
}

#[test]
fn birthday_rejects_password_like_paste() {
    let mut ui = register_ui();
    ui.state.focus_home_field(HomeField::Birthday);
    ui.state.connection.home_birthday.clear();
    ui.state.connection.field_select_all = false;
    // Lagged Ctrl+V while Birthday still focused must not show a password in cleartext (#527).
    ui.on_text_input("SecretPassw0rd!");
    assert!(
        ui.state.connection.home_birthday.is_empty(),
        "non-date paste must not land in Birthday: {:?}",
        ui.state.connection.home_birthday
    );
    ui.on_text_input("2000-01-01");
    assert_eq!(ui.state.connection.home_birthday, "2000-01-01");
}

#[test]
fn birthday_rejected_paste_keeps_select_all_contents() {
    let mut ui = register_ui();
    ui.state.focus_home_field(HomeField::Birthday);
    ui.state.connection.home_birthday = "2000-01-01".into();
    ui.state.connection.field_select_all = true;
    ui.on_text_input("SecretPassw0rd!");
    assert_eq!(ui.state.connection.home_birthday, "2000-01-01");
    assert!(
        ui.state.connection.field_select_all,
        "rejected paste must not clear select-all"
    );
}

#[test]
fn register_mode_status_is_not_sign_in_prompt() {
    let mut ui = register_ui();
    let r = ui
        .page_overlay()
        .expect("register overlay")
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::HomeModeRegister)
        .expect("HomeModeRegister hit")
        .rect;
    let _ = ui.on_click(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
    assert!(
        ui.state
            .connection
            .home_status
            .to_ascii_lowercase()
            .contains("create"),
        "Register tab status should describe account creation, got {:?}",
        ui.state.connection.home_status
    );
    assert!(!ui
        .state
        .connection
        .home_status
        .to_ascii_lowercase()
        .contains("sign in"));
}

#[test]
fn register_labels_mark_required_fields() {
    let mut ui = register_ui();
    // Verify required markers remain reachable on 960x540 via focus auto-scroll (single-column s-978).
    let expected = [
        (HomeField::Username, "Username *"),
        (HomeField::Email, "Email *"),
        (HomeField::Password, "Password *"),
        (HomeField::PasswordConfirm, "Confirm password *"),
        (HomeField::Birthday, "Birthday *"),
    ];
    for (field, needle) in expected {
        ui.state.focus_home_field(field);
        ui.rebuild();
        let Some(overlay) = ui.page_overlay() else {
            panic!("register overlay");
        };
        let labels: Vec<&str> = overlay
            .meta
            .iter()
            .filter_map(|m| m.label.as_ref().map(|l| l.text.as_str()))
            .collect();
        assert!(
            labels.iter().any(|t| t.contains(needle)),
            "missing required marker {needle} in {labels:?}"
        );
    }
}

#[test]
fn field_error_clears_when_user_types() {
    let mut ui = register_ui();
    ui.state
        .set_home_field_error(HomeField::Email, "Email is required");
    ui.state.focus_home_field(HomeField::Email);
    ui.state.connection.field_select_all = false;
    ui.on_text_input("a@b.c");
    assert!(ui.state.connection.home_field_error.is_none());
    assert_eq!(ui.state.connection.home_email, "a@b.c");
}

#[test]
fn empty_unfocused_login_fields_do_not_emit_empty_labels() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.connection.home_mode = HomeMode::Login;
    ui.state.connection.home_focus = None;
    ui.state.connection.home_identifier.clear();
    ui.state.connection.home_password.clear();
    ui.rebuild();

    let overlay = ui.page_overlay().expect("login overlay");
    let empty_labels: Vec<&str> = overlay
        .meta
        .iter()
        .filter_map(|m| m.label.as_ref().map(|l| l.text.as_str()))
        .filter(|t| t.trim().is_empty())
        .collect();
    assert!(
        empty_labels.is_empty(),
        "empty unfocused fields must not emit blank labels (renders white placeholder bar): {empty_labels:?}"
    );

    // Whitespace-only unfocused input also must not emit a blank label.
    ui.state.connection.home_identifier = "   ".into();
    ui.rebuild();
    let overlay = ui.page_overlay().expect("login overlay");
    assert!(
        overlay
            .meta
            .iter()
            .filter_map(|m| m.label.as_ref())
            .all(|l| !l.text.as_str().trim().is_empty()),
        "whitespace-only unfocused field must not emit blank label"
    );

    // Focused empty field still shows the "_" caret.
    ui.state.connection.home_identifier.clear();
    ui.state.focus_home_field(HomeField::Identifier);
    ui.rebuild();
    let overlay = ui.page_overlay().expect("login overlay");
    assert!(
        overlay
            .meta
            .iter()
            .filter_map(|m| m.label.as_ref())
            .any(|l| l.text.as_str() == "_"),
        "focused empty field should still render caret"
    );
}

#[test]
fn session_name_starts_empty_so_typing_does_not_append_default() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("bob".into());
    ui.state.room.home_create_open = true;
    assert!(
        ui.state.room.home_session_name.is_empty(),
        "Create world name must not prefill default text (#362)"
    );
    // Unfocused empty SessionName renders the default placeholder (#362).
    ui.state.connection.home_focus = None;
    ui.rebuild();
    let overlay = ui.page_overlay().expect("create overlay");
    assert!(
        overlay
            .meta
            .iter()
            .filter_map(|m| m.label.as_ref())
            .any(|l| l.text.as_str() == crate::system_ui::DEFAULT_SESSION_NAME),
        "unfocused empty SessionName must show placeholder"
    );

    ui.state.focus_home_field(HomeField::SessionName);
    ui.rebuild();
    let overlay = ui.page_overlay().expect("create overlay focused");
    assert!(
        overlay
            .meta
            .iter()
            .filter_map(|m| m.label.as_ref())
            .any(|l| l.text.as_str() == "_"),
        "focused empty SessionName must show caret"
    );
    // Re-clicking the already-focused field clears select-all; typing still starts clean.
    ui.state.focus_home_field(HomeField::SessionName);
    assert!(!ui.state.connection.field_select_all);
    ui.on_text_input("My Room");
    assert_eq!(ui.state.room.home_session_name, "My Room");
}
