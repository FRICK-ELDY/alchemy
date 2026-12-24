//! Active Focus helpers for text / IME gating (x011a / P2-2).
//!
//! Guarantees: secret detection and IME-want are pure over Dash focus fields.
//! Non-guarantees: which widgets may become focused (SystemUi click / Tab own that).

use super::dash::{
    CustomEndpointField, DashState, DashTab, HomeField, OnboardingShell, RoomSubTab,
    SettingsCategory,
};
use super::layout::WidgetId;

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
    // The report dialog (x0154) and pre-auth display preferences modal (s-987) have no text field
    // and cover the page behind them: nothing typed or composed may reach a hidden field.
    if state.report.modal.is_some() || state.gateway_prefs_open {
        return false;
    }
    if state.step1_shows_welcome() {
        // Welcome has no editable text fields; hidden picker inputs must not accept text (s-976).
        return false;
    }
    if state.connection.shell == OnboardingShell::Step1Operator {
        // Step1 edits easy host or Advanced endpoint fields only while Direct connect is open.
        // Stale `home_focus` or collapsed Direct/Advanced fields must not accept text (#362 / s-977).
        if !state.connection.custom_direct_open {
            return false;
        }
        return state.connection.custom_host_focus
            || (state.connection.custom_advanced_open
                && state.connection.custom_endpoint_focus.is_some());
    }
    if matches!(state.connection.shell, OnboardingShell::Step2Auth) {
        return state.connection.home_focus.is_some();
    }
    if state.connection.shell != OnboardingShell::Dash {
        return false;
    }
    if state.connection_endpoint_edit_active()
        && (state.connection.custom_host_focus || state.connection.custom_endpoint_focus.is_some())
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
    if state.connection.shell == OnboardingShell::Dash
        && state.tab == DashTab::Room
        && state.room_sub_tab == RoomSubTab::Users
        && state.connection.home_focus == Some(HomeField::KickSub)
        && state.room_kick_ui_enabled()
    {
        return true;
    }
    // s-1105: Inventory Spatial VCS branch / commit message fields.
    if state.connection.shell == OnboardingShell::Dash
        && state.tab == DashTab::Inventory
        && matches!(
            state.connection.home_focus,
            Some(HomeField::VcsBranch | HomeField::VcsMessage)
        )
        && state.connection.home_logged_in_as.is_some()
    {
        return true;
    }
    if state.tab != DashTab::Home {
        return false;
    }
    if state.connection.home_logged_in_as.is_some() && !state.room.home_create_open {
        return false;
    }
    if state.connection.home_logged_in_as.is_some()
        && state.room.home_create_open
        && state.connection.home_focus != Some(HomeField::SessionName)
    {
        return false;
    }
    state.connection.home_focus.is_some()
}

fn allows_settings_room_edit(state: &DashState) -> bool {
    state.connection.shell == OnboardingShell::Dash
        && state.tab == DashTab::Settings
        && state.settings_category == SettingsCategory::Debug
        && state.connection.home_focus == Some(HomeField::RoomId)
}

/// True when Desktop should `set_ime_allowed(true)` (any focus path · x00fa / P0-1).
pub fn wants_ime(state: &DashState) -> bool {
    accepts_text_input(state) && !focus_is_secret(state.connection.home_focus)
}

/// Active non-secret text widget for OS IME cursor area positioning (s-975).
pub fn focused_ime_widget(state: &DashState) -> Option<WidgetId> {
    if !wants_ime(state) || state.step1_shows_welcome() {
        return None;
    }
    if state.connection.shell == OnboardingShell::Step1Operator {
        if !state.connection.custom_direct_open {
            return None;
        }
        if state.connection.custom_host_focus {
            return Some(WidgetId::OperatorCustomHost);
        }
        if state.connection.custom_advanced_open {
            return state
                .connection
                .custom_endpoint_focus
                .map(CustomEndpointField::widget_id);
        }
        return None;
    }
    if state.connection.shell == OnboardingShell::Dash && state.connection_endpoint_edit_active() {
        if state.connection.custom_host_focus {
            return Some(WidgetId::SettingsConnHost);
        }
        if let Some(f) = state.connection.custom_endpoint_focus {
            return Some(f.settings_widget_id());
        }
    }
    match state.connection.home_focus? {
        HomeField::Identifier => Some(WidgetId::HomeFieldIdentifier),
        HomeField::Username => Some(WidgetId::HomeFieldUsername),
        HomeField::Email => Some(WidgetId::HomeFieldEmail),
        HomeField::Birthday => Some(WidgetId::HomeFieldBirthday),
        HomeField::SessionName => Some(WidgetId::HomeCreateName),
        HomeField::RoomId => Some(WidgetId::SettingsRoomId),
        HomeField::KickSub => Some(WidgetId::RoomKickSubField),
        HomeField::VcsBranch => Some(WidgetId::InventoryVcsBranchField),
        HomeField::VcsMessage => Some(WidgetId::InventoryVcsMessageField),
        HomeField::Password | HomeField::PasswordConfirm => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system_ui::{ConnectionEdit, HomeMode};

    fn step2_login() -> DashState {
        DashState {
            open: true,
            connection: ConnectionEdit {
                shell: OnboardingShell::Step2Auth,
                home_mode: HomeMode::Login,
                home_focus: Some(HomeField::Identifier),
                ..Default::default()
            },
            ..DashState::default()
        }
    }

    #[test]
    fn secret_focus_and_wants_ime() {
        let mut s = step2_login();
        assert!(accepts_text_input(&s));
        assert!(wants_ime(&s));
        assert!(!focus_is_secret(s.connection.home_focus));
        assert!(secret_focus_entered(
            s.connection.home_focus,
            Some(HomeField::Password)
        ));
        s.connection.home_focus = Some(HomeField::Password);
        assert!(focus_is_secret(s.connection.home_focus));
        assert!(accepts_text_input(&s));
        assert!(!wants_ime(&s));
        assert!(!secret_focus_entered(
            Some(HomeField::Password),
            Some(HomeField::Password)
        ));
    }
}
