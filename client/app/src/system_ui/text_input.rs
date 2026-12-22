//! Text input, Desktop IME hooks, select-all / backspace / Tab / Enter for Home and Step1 fields.
//!
//! Guarantees: secret fields reject IME preedit / commit; text lands only on the focused field.
//! Non-guarantees: no clipboard access; the surface owns paste.

use super::*;

impl SystemUi {
    pub(super) fn clear_settings_connection_focus(&mut self) {
        if self.state.connection.custom_host_focus
            || self.state.connection.custom_endpoint_focus.is_some()
        {
            self.state.connection.custom_host_focus = false;
            self.state.connection.custom_endpoint_focus = None;
            self.state.connection.field_select_all = false;
            self.mark_dash_form_dirty();
        }
    }

    pub(super) fn clear_settings_room_focus(&mut self) {
        let mut dirty = false;
        if self.state.connection.home_focus == Some(HomeField::RoomId) {
            self.state.connection.home_focus = None;
            dirty = true;
        }
        // Leaving Settings must not leave connection-edit focus accepting text (x0129).
        if self.state.connection.custom_host_focus
            || self.state.connection.custom_endpoint_focus.is_some()
        {
            self.state.connection.custom_host_focus = false;
            self.state.connection.custom_endpoint_focus = None;
            dirty = true;
        }
        if dirty {
            self.state.connection.field_select_all = false;
            self.mark_dash_form_dirty();
        }
    }

    /// Settings Advanced room_id field is editable only while the Debug category is shown.
    pub(super) fn allows_settings_room_edit(&self) -> bool {
        self.state.connection.shell == OnboardingShell::Dash
            && self.state.tab == DashTab::Settings
            && self.state.settings_category == SettingsCategory::Debug
            && self.state.connection.home_focus == Some(HomeField::RoomId)
    }

    /// True when a focused field can accept typed / IME text (SSoT · x00fa).
    ///
    /// [`wants_ime`] and [`on_text_input`] both use this so IME allow and accept stay aligned.
    pub fn accepts_text_input(&self) -> bool {
        focus::accepts_text_input(&self.state)
    }

    /// True when Desktop should `set_ime_allowed(true)` (any focus path · x00fa / P0-1).
    ///
    /// Secret fields stay IME-off so credentials never enter OS composition / SendInput.
    pub fn wants_ime(&self) -> bool {
        focus::wants_ime(&self.state)
    }

    /// Current IME preedit string (empty when idle). Underline paint is non-guarantee.
    pub fn ime_preedit(&self) -> &str {
        &self.ime_preedit
    }

    /// winit `Ime::Preedit` — keep composition text; `_cursor` reserved for caret.
    ///
    /// Secret focus rejects composition entirely (late Preedit after Cancel · P0-1).
    pub fn on_ime_preedit(&mut self, text: &str, _cursor: Option<(usize, usize)>) {
        if !self.accepts_text_input() || self.focus_is_secret() {
            let had_paint = !self.ime_preedit.is_empty()
                || !self.state.connection.ime_preedit_paint.is_empty()
                || self.candidates.visible;
            self.clear_ime_paint();
            if had_paint {
                self.rebuild();
            }
            return;
        }
        if self.ime_preedit != text {
            self.ime_preedit = text.to_string();
            self.rebuild();
        }
    }

    /// winit `Ime::Commit` — clear preedit and append to the focused field.
    ///
    /// Secret focus drops Commit without writing (race after Cancel / Tab · P0-1).
    pub fn on_ime_commit(&mut self, text: &str) {
        self.ime_preedit.clear();
        self.candidates.clear();
        self.candidates_view.clear();
        if text.is_empty() || !self.accepts_text_input() || self.focus_is_secret() {
            self.rebuild();
            return;
        }
        self.on_text_input(text);
    }

    /// winit `Ime::Disabled` / focus lost — drop composition without committing.
    pub fn on_ime_disabled(&mut self) {
        let had_paint = !self.ime_preedit.is_empty()
            || !self.state.connection.ime_preedit_paint.is_empty()
            || self.candidates.visible;
        self.ime_preedit.clear();
        self.state.connection.ime_preedit_paint.clear();
        self.candidates.clear();
        self.candidates_view.clear();
        if had_paint {
            self.rebuild();
        }
    }

    /// Desktop text into focused Home / onboarding field (ignored when not editable).
    pub fn on_text_input(&mut self, text: &str) {
        if !self.accepts_text_input() {
            return;
        }
        self.state.append_home_text(text);
        self.mark_dash_form_dirty();
        self.rebuild();
    }

    /// Ctrl/Cmd+A — select the active editable field for replace-on-type (#362).
    pub fn on_select_all(&mut self) {
        if !self.accepts_text_input() {
            return;
        }
        if self.state.select_all_focused_field() {
            self.mark_dash_form_dirty();
            self.rebuild();
        }
    }

    pub fn on_home_backspace(&mut self) {
        if !self.accepts_text_input() {
            return;
        }
        // RoomId must not be edited from Home (invisible) even if focus leaked.
        if self.state.connection.home_focus == Some(HomeField::RoomId)
            && !self.allows_settings_room_edit()
        {
            return;
        }
        if self.state.connection.home_focus == Some(HomeField::KickSub)
            && !(self.state.connection.shell == OnboardingShell::Dash
                && self.state.tab == DashTab::Room
                && self.state.room_sub_tab == RoomSubTab::Users)
        {
            return;
        }
        self.state.home_backspace();
        self.mark_dash_form_dirty();
        self.rebuild();
    }

    pub fn on_home_tab_key(&mut self) {
        self.on_home_tab_key_dir(false);
    }

    /// Shift+Tab reverse keyboard focus cycle for Auth and ToS re-consent dialogs (s-978).
    pub fn on_home_shift_tab_key(&mut self) {
        self.on_home_tab_key_dir(true);
    }

    fn on_home_tab_key_dir(&mut self, reverse: bool) {
        if !self.state.open || self.state.report.modal.is_some() {
            return;
        }
        if self.state.gateway_prefs_open {
            self.state.cycle_gateway_prefs_focus(reverse);
            self.rebuild();
            return;
        }
        if self.state.tos_reconsent_active() {
            self.state.cycle_tos_focus(reverse);
            self.rebuild();
            return;
        }
        if self.state.auth_view_active() {
            let prev_focus = self.state.connection.home_focus;
            self.state.cycle_auth_focus(reverse);
            // Tab → Password must cancel composition just like Password click (P0-1).
            self.maybe_enter_secret_focus(prev_focus);
            self.mark_dash_form_dirty();
            self.rebuild();
            return;
        }
        if !matches!(
            self.state.connection.shell,
            OnboardingShell::Step2Auth | OnboardingShell::Dash
        ) || (self.state.connection.shell == OnboardingShell::Dash
            && self.state.tab != DashTab::Home)
        {
            return;
        }
        // Hub: cycle is a no-op (see DashState::cycle_home_focus).
        let prev_focus = self.state.connection.home_focus;
        self.state.cycle_home_focus();
        // Tab → Password must cancel composition just like Password click (P0-1).
        self.maybe_enter_secret_focus(prev_focus);
        self.mark_dash_form_dirty();
        self.rebuild();
    }

    /// True when pressing Space will activate a focused non-text Auth/ToS control (s-978).
    pub fn has_space_activatable_focus(&self) -> bool {
        if !self.state.open
            || self.state.report.modal.is_some()
            || !self.ime_preedit.is_empty()
            || self.accepts_text_input()
        {
            return false;
        }
        if self.state.gateway_prefs_open {
            return true;
        }
        if self.state.tos_reconsent_active() {
            return true;
        }
        self.state.auth_view_active() && self.state.auth_control_focus.is_some()
    }

    /// Space key on focused non-text controls (Auth checkboxes/buttons, ToS dialog; s-978).
    /// Ignored while editing a text field or composing with IME.
    pub fn on_home_space_key(&mut self) -> UiAction {
        if !self.has_space_activatable_focus() {
            return UiAction::None;
        }
        if self.state.gateway_prefs_open {
            return self.activate_gateway_prefs_focus();
        }
        if self.state.tos_reconsent_active() {
            return self.activate_tos_keyboard_focus();
        }
        if self.state.auth_view_active() {
            if let Some(widget) = self.state.auth_control_focus {
                return self.activate_auth_control(widget);
            }
        }
        UiAction::None
    }

    fn activate_tos_keyboard_focus(&mut self) -> UiAction {
        let can_accept = self
            .state
            .room
            .tos_reconsent
            .as_ref()
            .is_some_and(|p| p.can_accept());
        match self.state.tos_control_focus {
            Some(WidgetId::TosReconsentClose) => {
                self.dispatch_widget_click(WidgetId::TosReconsentClose)
            }
            Some(WidgetId::TosReconsentAgree) | None => {
                if can_accept {
                    UiAction::TosReconsentAccept
                } else {
                    UiAction::None
                }
            }
            _ => UiAction::None,
        }
    }

    fn activate_gateway_prefs_focus(&mut self) -> UiAction {
        match self.state.gateway_prefs_focus {
            Some(
                id @ (WidgetId::GatewayPrefsReducedMotion
                | WidgetId::GatewayPrefsLightweightDisplay
                | WidgetId::GatewayPrefsClose),
            ) => self.dispatch_widget_click(id),
            _ => self.dispatch_widget_click(WidgetId::GatewayPrefsClose),
        }
    }

    fn activate_auth_control(&mut self, widget: WidgetId) -> UiAction {
        match widget {
            WidgetId::Step2Back
            | WidgetId::GatewayPrefsOpen
            | WidgetId::HomeRememberMe
            | WidgetId::HomeTosAgreed
            | WidgetId::HomeSubmit
            | WidgetId::HomeModeLogin
            | WidgetId::HomeModeRegister
            | WidgetId::OperatorMismatchReset
            | WidgetId::ConnectionStatusRetry => self.dispatch_widget_click(widget),
            _ => UiAction::None,
        }
    }

    /// Enter on Home/Step2/ToS: never submits while IME preedit is active (s-978).
    pub fn on_home_enter(&mut self) -> UiAction {
        // Enter must not fire a page action hidden under the report dialog (x0154)
        // or while an OS IME composition is active (s-978).
        if !self.state.open || self.state.report.modal.is_some() || !self.ime_preedit.is_empty() {
            return UiAction::None;
        }
        if self.state.gateway_prefs_open {
            return self.activate_gateway_prefs_focus();
        }
        if self.state.tos_reconsent_active() {
            return self.activate_tos_keyboard_focus();
        }
        if self.state.step1_shows_welcome() {
            // Welcome Enter must match the primary "はじめる" CTA (FRICK public, never stale localhost).
            self.state.connection.operator = OperatorKind::Official;
            self.state.connection.step1_welcome_draft = None;
            return self.advance_step1_operator();
        }
        if self.state.connection.shell == OnboardingShell::Step1Operator
            && self.state.connection.operator != OperatorKind::Federation
        {
            // While Direct connect is collapsed, never silently submit a hidden dev/custom host (s-977).
            if self.state.connection.operator == OperatorKind::Custom
                && !self.state.connection.custom_direct_open
            {
                return UiAction::None;
            }
            // Same Official/Custom cleanup + Apply as Connect buttons (x0127).
            return self.advance_step1_operator();
        }
        if self.state.auth_view_active() {
            if let Some(widget) = self.state.auth_control_focus {
                return self.activate_auth_control(widget);
            }
            return self.home_submit_action();
        }
        if !matches!(
            self.state.connection.shell,
            OnboardingShell::Step2Auth | OnboardingShell::Dash
        ) || (self.state.connection.shell == OnboardingShell::Dash
            && self.state.tab != DashTab::Home)
        {
            return UiAction::None;
        }
        if self.state.connection.home_logged_in_as.is_some() {
            if self.state.room.home_create_open {
                if !self.state.server_operator {
                    self.state.connection.home_status =
                        "Enable Server Operator in Settings to start a host".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return UiAction::None;
                }
                // Desktop runs HTTP; XR delegates via PresentationGate (x0123).
                return UiAction::StartSession;
            }
            return UiAction::None;
        }
        UiAction::None
    }

    /// Signed-out Submit / Enter: Login, or Register once both password fields agree (#503).
    ///
    /// Checked here, not in Desktop `auth_register`: `home_password_confirm` is per-surface,
    /// so on an XR hand-off Desktop's confirm is empty and would reject every valid register.
    /// Both-empty counts as equal; an empty password is rejected by the auth server.
    /// On mismatch both fields are cleared (masked, so the user cannot tell which is wrong)
    /// and focus returns to Password.
    pub(super) fn home_submit_action(&mut self) -> UiAction {
        match self.state.connection.home_mode {
            HomeMode::Login => {
                self.state.clear_home_field_error();
                UiAction::AuthLogin
            }
            HomeMode::Register => {
                if self.state.connection.home_password
                    == self.state.connection.home_password_confirm
                {
                    UiAction::AuthRegister
                } else {
                    self.state.connection.home_password.clear();
                    self.state.connection.home_password_confirm.clear();
                    let prev_focus = self.state.connection.home_focus;
                    // Set error before focusing so auto-scroll accounts for the extra error line.
                    self.state.set_home_field_error(
                        HomeField::Password,
                        "Passwords do not match".to_string(),
                    );
                    self.state.focus_home_field(HomeField::Password);
                    self.maybe_enter_secret_focus(prev_focus);
                    self.state.connection.home_status =
                        "Passwords do not match - enter both password fields again".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    UiAction::None
                }
            }
        }
    }
}
