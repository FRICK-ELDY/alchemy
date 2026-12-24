//! Dash form field focus, text input/backspace, inline validation errors, and Tab focus cycling.

use super::model::DashState;
use super::navigation::{
    CustomEndpointField, DashTab, HomeField, HomeMode, OnboardingShell, CUSTOM_ENDPOINT_FIELD_MAX,
    HOME_ACCOUNT_FIELD_MAX, SESSION_NAME_MAX,
};

impl DashState {
    /// Focus Step1 / Settings easy host field (clears Advanced field focus).
    pub fn focus_custom_host(&mut self) {
        let newly = !self.connection.custom_host_focus;
        self.connection.custom_host_focus = true;
        self.connection.custom_endpoint_focus = None;
        self.connection.home_focus = None;
        self.connection.field_select_all = newly;
    }

    /// Focus one Advanced endpoint field (clears easy-host focus).
    pub fn focus_custom_endpoint(&mut self, field: CustomEndpointField) {
        let newly = self.connection.custom_endpoint_focus != Some(field);
        self.connection.custom_endpoint_focus = Some(field);
        self.connection.custom_host_focus = false;
        self.connection.home_focus = None;
        self.connection.field_select_all = newly;
    }

    fn custom_endpoint_target_mut(&mut self, field: CustomEndpointField) -> &mut String {
        match field {
            CustomEndpointField::Auth => &mut self.connection.custom_auth_url,
            CustomEndpointField::World => &mut self.connection.custom_world_url,
            CustomEndpointField::Assets => &mut self.connection.custom_assets_url,
            CustomEndpointField::Relay => &mut self.connection.custom_zenoh_connect,
        }
    }

    /// Mark the active editable field as fully selected (replace on next edit · #362).
    pub fn select_all_focused_field(&mut self) -> bool {
        if self.connection_endpoint_edit_active()
            && (self.connection.custom_host_focus
                || self.connection.custom_endpoint_focus.is_some())
        {
            self.connection.field_select_all = true;
            return true;
        }
        if self.home_field_edit_allowed() && self.connection.home_focus.is_some() {
            self.connection.field_select_all = true;
            return true;
        }
        false
    }

    /// Clear all secret auth inputs (`home_password`, `home_password_confirm`; s-978).
    pub fn clear_auth_secrets(&mut self) {
        self.connection.home_password.clear();
        self.connection.home_password_confirm.clear();
    }

    /// Reset signed-out Auth state and return explicitly to the Step1 picker with Login selected (s-978).
    pub fn reset_auth_to_step1_login(&mut self) {
        self.room.home_create_open = false;
        self.connection.shell = OnboardingShell::Step1Operator;
        self.connection.step1_picker_open = true;
        self.connection.home_mode = HomeMode::Login;
        self.connection.home_tos_agreed = false;
        self.clear_auth_secrets();
        self.connection.home_focus = None;
        self.auth_control_focus = None;
        self.tos_control_focus = None;
        self.auth_scroll = 0.0;
        self.clear_auth_scrollbar_drag();
        self.connection.custom_host_focus = false;
        self.connection.custom_endpoint_focus = None;
        self.connection.field_select_all = false;
        self.clear_home_field_error();
    }

    /// True when the signed-out Auth page (`Step2Auth` or signed-out `DashTab::Home | Worlds`) is visible.
    ///
    /// Matches [`crate::system_ui::dash::page_overlay_kind`] gating so scroll/keyboard and paint agree.
    pub fn auth_view_active(&self) -> bool {
        self.open
            && !self.room.session_enter_active
            && self.report.modal.is_none()
            && !self.session_shell_active()
            && self.connection.home_logged_in_as.is_none()
            && (self.connection.shell == OnboardingShell::Step2Auth
                || (self.connection.shell == OnboardingShell::Dash
                    && matches!(self.tab, DashTab::Home | DashTab::Worlds)))
    }

    /// True when the ToS re-consent dialog owns the page body.
    pub fn tos_reconsent_active(&self) -> bool {
        self.open
            && !self.room.session_enter_active
            && self.report.modal.is_none()
            && self.room.tos_reconsent.is_some()
            && self.connection.home_logged_in_as.is_some()
            && !matches!(self.tab, DashTab::Settings | DashTab::Exit)
    }

    /// Focus an account / hub field. Select-all only on focus *transition* (#362).
    /// Re-clicking the same field clears selection so the next key appends.
    pub fn focus_home_field(&mut self, field: HomeField) {
        let same_field = self.connection.home_focus == Some(field)
            && !self.connection.custom_host_focus
            && self.connection.custom_endpoint_focus.is_none();
        self.connection.home_focus = Some(field);
        self.auth_control_focus = None;
        self.connection.custom_host_focus = false;
        self.connection.custom_endpoint_focus = None;
        self.connection.field_select_all = !same_field;
        self.ensure_auth_focus_visible();
    }

    pub fn set_home_field_error(&mut self, field: HomeField, message: impl Into<String>) {
        self.connection.home_field_error = Some((field, message.into()));
    }

    pub fn clear_home_field_error(&mut self) {
        self.connection.home_field_error = None;
    }

    pub fn home_field_error_for(&self, field: HomeField) -> Option<&str> {
        self.connection
            .home_field_error
            .as_ref()
            .filter(|(f, _)| *f == field)
            .map(|(_, msg)| msg.as_str())
    }

    pub fn append_home_text(&mut self, text: &str) {
        let has_insert = text.chars().any(|ch| !ch.is_control());
        if self.connection_endpoint_edit_active() && self.connection.custom_host_focus {
            // Empty Commit must not wipe a select-all selection / exit individual mode.
            if !has_insert {
                return;
            }
            if self.connection.field_select_all {
                self.connection.custom_host.clear();
                self.connection.field_select_all = false;
            }
            for ch in text.chars() {
                if !ch.is_control()
                    && self.connection.custom_host.chars().count() < CUSTOM_ENDPOINT_FIELD_MAX
                {
                    self.connection.custom_host.push(ch);
                }
            }
            // Easy edit re-expands Advanced preview and exits individual mode (x0127).
            self.refresh_custom_endpoints_from_host();
            return;
        }
        if self.connection_endpoint_edit_active() {
            if let Some(field) = self.connection.custom_endpoint_focus {
                // Empty Commit must not flip individual mode.
                if !has_insert {
                    return;
                }
                let clear_first = self.connection.field_select_all;
                if clear_first {
                    self.connection.field_select_all = false;
                }
                {
                    let target = self.custom_endpoint_target_mut(field);
                    if clear_first {
                        target.clear();
                    }
                    for ch in text.chars() {
                        if !ch.is_control() && target.chars().count() < CUSTOM_ENDPOINT_FIELD_MAX {
                            target.push(ch);
                        }
                    }
                }
                self.connection.custom_endpoints_manual = true;
                self.connection.cleartext_remote_pending = None;
                return;
            }
        }
        if !self.home_field_edit_allowed() {
            return;
        }
        let Some(field) = self.connection.home_focus else {
            return;
        };
        // Birthday only accepts date digits/hyphens. Any other character in the
        // insert (typical of a lagged password Ctrl+V) rejects the whole write so
        // digits inside a password cannot appear in cleartext (#527 / related #362).
        // Checked before select-all clear so a rejected paste is side-effect free.
        // Limit: digit/hyphen-only secrets can still land; letters in a password are the
        // common case this blocks. IME preedit paint is separate and not a clipboard path.
        if matches!(field, HomeField::Birthday) && has_insert {
            let dirty = text
                .chars()
                .any(|ch| !ch.is_control() && !ch.is_ascii_digit() && ch != '-');
            if dirty {
                return;
            }
        }
        let target = match field {
            HomeField::Identifier => &mut self.connection.home_identifier,
            HomeField::Password => &mut self.connection.home_password,
            HomeField::PasswordConfirm => &mut self.connection.home_password_confirm,
            HomeField::Username => &mut self.connection.home_username,
            HomeField::Email => &mut self.connection.home_email,
            HomeField::Birthday => &mut self.connection.home_birthday,
            HomeField::SessionName => &mut self.room.home_session_name,
            HomeField::RoomId => &mut self.room.home_room_id,
            HomeField::KickSub => &mut self.room_kick_sub,
            HomeField::VcsBranch => &mut self.inventory_vcs.branch,
            HomeField::VcsMessage => &mut self.inventory_vcs.message,
        };
        if self.connection.field_select_all && has_insert {
            target.clear();
            self.connection.field_select_all = false;
        }
        let max = match field {
            HomeField::SessionName => SESSION_NAME_MAX,
            HomeField::Birthday => 10,
            HomeField::RoomId | HomeField::KickSub | HomeField::VcsBranch => HOME_ACCOUNT_FIELD_MAX,
            HomeField::VcsMessage => 256,
            _ => HOME_ACCOUNT_FIELD_MAX,
        };
        for ch in text.chars() {
            // Count Unicode scalars (same unit as desktop `.chars().take(SESSION_NAME_MAX)`).
            if !ch.is_control() && target.chars().count() < max {
                target.push(ch);
            }
        }
        if self
            .connection
            .home_field_error
            .as_ref()
            .is_some_and(|(f, _)| *f == field)
        {
            self.clear_home_field_error();
        }
    }

    pub fn home_backspace(&mut self) {
        if self.connection_endpoint_edit_active() && self.connection.custom_host_focus {
            let mut changed = false;
            if self.connection.field_select_all {
                self.connection.field_select_all = false;
                if !self.connection.custom_host.is_empty() {
                    self.connection.custom_host.clear();
                    changed = true;
                }
            } else if self.connection.custom_host.pop().is_some() {
                changed = true;
            }
            if changed {
                self.refresh_custom_endpoints_from_host();
            }
            return;
        }
        if self.connection_endpoint_edit_active() {
            if let Some(field) = self.connection.custom_endpoint_focus {
                let clear_all = self.connection.field_select_all;
                if clear_all {
                    self.connection.field_select_all = false;
                }
                let mut changed = false;
                {
                    let target = self.custom_endpoint_target_mut(field);
                    if clear_all {
                        if !target.is_empty() {
                            target.clear();
                            changed = true;
                        }
                    } else if target.pop().is_some() {
                        changed = true;
                    }
                }
                if changed {
                    self.connection.custom_endpoints_manual = true;
                    self.connection.cleartext_remote_pending = None;
                }
                return;
            }
        }
        if !self.home_field_edit_allowed() {
            return;
        }
        let Some(field) = self.connection.home_focus else {
            return;
        };
        let err_field = field;
        let target = match field {
            HomeField::Identifier => &mut self.connection.home_identifier,
            HomeField::Password => &mut self.connection.home_password,
            HomeField::PasswordConfirm => &mut self.connection.home_password_confirm,
            HomeField::Username => &mut self.connection.home_username,
            HomeField::Email => &mut self.connection.home_email,
            HomeField::Birthday => &mut self.connection.home_birthday,
            HomeField::SessionName => &mut self.room.home_session_name,
            HomeField::RoomId => &mut self.room.home_room_id,
            HomeField::KickSub => &mut self.room_kick_sub,
            HomeField::VcsBranch => &mut self.inventory_vcs.branch,
            HomeField::VcsMessage => &mut self.inventory_vcs.message,
        };
        if self.connection.field_select_all {
            target.clear();
            self.connection.field_select_all = false;
        } else {
            target.pop();
        }
        if self
            .connection
            .home_field_error
            .as_ref()
            .is_some_and(|(f, _)| *f == err_field)
        {
            self.clear_home_field_error();
        }
    }

    /// x0105 / x0124: Kick control — in-room owner (catalog `role_hint`).
    /// XR (`home_session_actions_enabled=false`) still shows Kick; surface delegates HTTP.
    /// Catalog miss (Advanced ROOM_ID) leaves enablement to the server (`owner_only`).
    pub fn room_kick_ui_enabled(&self) -> bool {
        if self.connection.home_logged_in_as.is_none() || !self.room.worlds_in_room {
            return false;
        }
        match self
            .room
            .worlds_rooms
            .iter()
            .find(|row| row.room_id == self.room.home_room_id)
        {
            Some(row) => row.role_hint == "owner",
            None => true,
        }
    }

    /// Defense in depth for hub / create / RoomId (SystemUi still gates Settings tab).
    fn home_field_edit_allowed(&self) -> bool {
        let Some(field) = self.connection.home_focus else {
            return false;
        };
        if self.connection.home_logged_in_as.is_none() {
            return !matches!(
                field,
                HomeField::SessionName
                    | HomeField::RoomId
                    | HomeField::KickSub
                    | HomeField::VcsBranch
                    | HomeField::VcsMessage
            );
        }
        match field {
            HomeField::SessionName => self.room.home_create_open,
            // RoomId / KickSub / VCS fields: DashState cannot see tab; SystemUi gates the tab.
            HomeField::RoomId
            | HomeField::KickSub
            | HomeField::VcsBranch
            | HomeField::VcsMessage => !self.room.home_create_open,
            // Logged-in hub has no account fields.
            HomeField::Identifier
            | HomeField::Password
            | HomeField::PasswordConfirm
            | HomeField::Username
            | HomeField::Email
            | HomeField::Birthday => false,
        }
    }

    pub fn cycle_home_focus(&mut self) {
        if self.connection.home_logged_in_as.is_some() {
            if self.room.home_create_open {
                self.focus_home_field(HomeField::SessionName);
            }
            // Hub: no focus cycle (would walk invisible login fields).
            return;
        }
        let fields: &[HomeField] = match self.connection.home_mode {
            HomeMode::Login => &[HomeField::Identifier, HomeField::Password],
            HomeMode::Register => &[
                HomeField::Username,
                HomeField::Email,
                HomeField::Password,
                HomeField::PasswordConfirm,
                HomeField::Birthday,
            ],
        };
        let next = match self.connection.home_focus {
            None => fields.first().copied(),
            Some(cur) => {
                let i = fields.iter().position(|f| *f == cur).unwrap_or(0);
                Some(fields[(i + 1) % fields.len()])
            }
        };
        self.connection.home_focus = next;
        self.auth_control_focus = None;
        self.connection.custom_host_focus = false;
        self.connection.custom_endpoint_focus = None;
        // Tab into a field selects contents so typing replaces (#362).
        self.connection.field_select_all = next.is_some();
        self.ensure_auth_focus_visible();
    }
}
