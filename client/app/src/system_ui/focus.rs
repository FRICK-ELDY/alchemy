//! Active Focus helpers for text / IME gating (x011a / P2-2).
//!
//! Guarantees: secret detection and IME-want are pure over Dash focus fields.
//! Non-guarantees: which widgets may become focused (SystemUi click / Tab own that).

use super::dash::{DashState, DashTab, HomeField, OnboardingShell, RoomSubTab, SettingsCategory};

/// True when Active Focus is a secret field (password) — no IME / SendInput (P0-1).
pub fn focus_is_secret(home_focus: Option<HomeField>) -> bool {
    home_focus.is_some_and(HomeField::is_secret)
}

/// True when `home_focus` just became secret (enter password).
pub fn secret_focus_entered(prev: Option<HomeField>, now: Option<HomeField>) -> bool {
    focus_is_secret(now) && !focus_is_secret(prev)
}

/// True when a focused field can accept typed / IME text (SSoT · x00fa).
pub fn accepts_text_input(state: &DashState) -> bool {
    if !state.open {
        return false;
    }
    // The report dialog (x0154) has no text field and covers the page behind it: nothing typed
    // or composed may reach a field hidden under it.
    if state.report.modal.is_some() {
        return false;
    }
    if state.shell == OnboardingShell::Step1Operator {
        // Step1 edits easy host or Advanced endpoint fields. Stale `home_focus` must not
        // accept text (#362).
        return state.custom_host_focus || state.custom_endpoint_focus.is_some();
    }
    if matches!(state.shell, OnboardingShell::Step2Auth) {
        return state.home_focus.is_some();
    }
    if state.shell != OnboardingShell::Dash {
        return false;
    }
    if state.connection_endpoint_edit_active()
        && (state.custom_host_focus || state.custom_endpoint_focus.is_some())
    {
        // Settings Connection profile edit (x0129) — same fields as Step1 Advanced.
        // Gated on the visible category: `settings_category` is surface-local, while the
        // focus flags are shared, so a peer surface may hold focus on another category.
        return true;
    }
    if allows_settings_room_edit(state) {
        return true;
    }
    // x0105: Room → Users kick sub field (same gate as Kick button).
    if state.shell == OnboardingShell::Dash
        && state.tab == DashTab::Room
        && state.room_sub_tab == RoomSubTab::Users
        && state.home_focus == Some(HomeField::KickSub)
        && state.room_kick_ui_enabled()
    {
        return true;
    }
    if state.tab != DashTab::Home {
        return false;
    }
    if state.home_logged_in_as.is_some() && !state.home_create_open {
        return false;
    }
    if state.home_logged_in_as.is_some()
        && state.home_create_open
        && state.home_focus != Some(HomeField::SessionName)
    {
        return false;
    }
    state.home_focus.is_some()
}

fn allows_settings_room_edit(state: &DashState) -> bool {
    state.shell == OnboardingShell::Dash
        && state.tab == DashTab::Settings
        && state.settings_category == SettingsCategory::Debug
        && state.home_focus == Some(HomeField::RoomId)
}

/// True when Desktop should `set_ime_allowed(true)` (any focus path · x00fa / P0-1).
pub fn wants_ime(state: &DashState) -> bool {
    accepts_text_input(state) && !focus_is_secret(state.home_focus)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system_ui::HomeMode;

    fn step2_login() -> DashState {
        DashState {
            open: true,
            shell: OnboardingShell::Step2Auth,
            home_mode: HomeMode::Login,
            home_focus: Some(HomeField::Identifier),
            ..DashState::default()
        }
    }

    #[test]
    fn secret_focus_and_wants_ime() {
        let mut s = step2_login();
        assert!(accepts_text_input(&s));
        assert!(wants_ime(&s));
        assert!(!focus_is_secret(s.home_focus));
        assert!(secret_focus_entered(
            s.home_focus,
            Some(HomeField::Password)
        ));
        s.home_focus = Some(HomeField::Password);
        assert!(focus_is_secret(s.home_focus));
        assert!(accepts_text_input(&s));
        assert!(!wants_ime(&s));
        assert!(!secret_focus_entered(
            Some(HomeField::Password),
            Some(HomeField::Password)
        ));
    }
}
