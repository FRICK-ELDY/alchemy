//! Session-aware navigation guard and connection-profile (Step1 / Settings) actions.
//!
//! Guarantees: Connect / Apply / Switch honor the Leave-first and cleartext-confirmation gates
//! held in `DashState`. Non-guarantees: no HTTP; endpoints are applied by the surface via `UiAction`.

use super::*;

impl SystemUi {
    /// Block MainHub / Inventory while in-session (Desktop `worlds_*` or XR `in_session_peer`).
    /// Local session: keep Dash shell so Session UI stays reachable.
    pub(super) fn block_nav_while_session(&mut self, msg: &str) -> bool {
        if !self.state.inventory_blocked() {
            return false;
        }
        if self.state.session_shell_active() {
            self.state.connection.shell = OnboardingShell::Dash;
        }
        self.state.room.worlds_status = msg.into();
        self.state.connection.home_status = msg.into();
        self.mark_dash_form_dirty();
        self.rebuild();
        true
    }

    /// FRICK public / Direct connect: apply endpoints and open Step2 auth.
    pub(super) fn advance_step1_operator(&mut self) -> UiAction {
        if self.state.connection.operator == OperatorKind::Federation {
            return UiAction::None;
        }
        if !self.state.room.home_session_actions_enabled {
            self.state.connection.home_status =
                "Connection select / login is Desktop-only (use Desktop client)".into();
            self.mark_dash_form_dirty();
            self.rebuild();
            return UiAction::None;
        }
        // Individual mode is Custom-only (x0127). Leaving Custom must clear the flag
        // and re-expand Advanced fields so Step2Back display matches the next Connect.
        if self.state.connection.operator != OperatorKind::Custom {
            self.state.connection.custom_endpoints_manual = false;
            self.state.connection.custom_advanced_open = false;
            self.state.refresh_custom_endpoints_from_host();
        }
        // Remote plain http/tcp: stay on Step1 until the user confirms (P0-1).
        if self.state.block_unconfirmed_cleartext_remote() {
            self.mark_dash_form_dirty();
            self.rebuild();
            return UiAction::None;
        }
        self.state.connection.custom_host_focus = false;
        self.state.connection.custom_endpoint_focus = None;
        // Never carry secret fields or prior-server ToS agreement across operator transitions (s-978).
        self.state.clear_auth_secrets();
        self.state.clear_home_field_error();
        self.state.connection.home_tos_agreed = false;
        self.state.auth_scroll = 0.0;
        self.state.clear_auth_scrollbar_drag();
        self.state.auth_control_focus = None;
        let ep = self.state.current_connection_endpoints();
        self.state.connection.connection_status.begin_probe(
            &ep.auth_url,
            &ep.world_url,
            &ep.assets_url,
            false,
        );
        self.state.connection.shell = OnboardingShell::Step2Auth;
        self.state.tab = DashTab::Home;
        let initial_field = match self.state.connection.home_mode {
            HomeMode::Login => HomeField::Identifier,
            HomeMode::Register => HomeField::Username,
        };
        self.state.focus_home_field(initial_field);
        self.state.connection.home_status = match self.state.connection.home_mode {
            HomeMode::Login => "Sign in to continue".into(),
            HomeMode::Register => "Create an account (* required)".into(),
        };
        self.mark_dash_logic_dirty();
        self.rebuild();
        UiAction::ApplyOperatorEndpoints
    }

    /// Recent row Connect (x0128): restore stored 4 endpoints as Custom individual mode.
    pub(super) fn connect_recent_profile(&mut self, index: usize) -> UiAction {
        let Some(profile) = self
            .state
            .connection
            .connection_profiles
            .get(index)
            .cloned()
        else {
            return UiAction::None;
        };
        self.state.connection.operator = OperatorKind::Custom;
        self.state.connection.custom_endpoints_manual = true;
        self.state.connection.custom_advanced_open = false;
        // Keep Auth URL in easy-host so Step2Back / host edit cannot invent a bad expand.
        self.state.connection.custom_host = profile.auth_url.clone();
        self.state.set_custom_endpoints(&profile.endpoints());
        self.advance_step1_operator()
    }

    /// Recent row Delete (x0128): drop from prefs + Step1 list. FRICK public is not listed here.
    pub(super) fn delete_recent_profile(&mut self, index: usize) -> UiAction {
        let Some(id) = self
            .state
            .connection
            .connection_profiles
            .get(index)
            .map(|p| p.id.clone())
        else {
            return UiAction::None;
        };
        crate::prefs::operator::update_prefs(|prefs| {
            prefs.remove_profile_by_id(&id);
        });
        // Stay on the connection picker even after deleting the last recent profile (s-976),
        // and seed the Back restore draft if none was captured yet.
        self.state.connection.step1_picker_open = true;
        if self.state.connection.step1_welcome_draft.is_none() {
            self.state.connection.step1_welcome_draft = Some(self.state.connection_draft());
        }
        self.state.reload_connection_profiles();
        self.state.clamp_step1_scroll();
        self.mark_dash_logic_dirty();
        self.rebuild();
        UiAction::None
    }

    /// Gate Settings Connection profile Apply / Switch (x0129) before mutating operator.
    pub(super) fn settings_connection_change_allowed(&mut self) -> bool {
        if !self.state.room.home_session_actions_enabled {
            self.state.connection.home_status =
                "Connection change is Desktop-only (use Desktop client)".into();
            self.mark_dash_form_dirty();
            self.rebuild();
            return false;
        }
        if self.state.session_shell_active() {
            self.state.connection.home_status = "Leave the room before changing connection".into();
            self.mark_dash_form_dirty();
            self.rebuild();
            return false;
        }
        true
    }

    /// Settings Connection profile Apply / Switch (x0129).
    ///
    /// Reuses Desktop `ApplyOperatorEndpoints`. In-session: Leave first (no hot-swap).
    /// Logged-in: clear local login presentation and land on Step2 for re-auth.
    pub(super) fn apply_settings_connection_profile(&mut self) -> UiAction {
        if self.state.connection.operator == OperatorKind::Federation {
            return UiAction::None;
        }
        if !self.settings_connection_change_allowed() {
            return UiAction::None;
        }
        if self.state.connection.operator != OperatorKind::Custom {
            self.state.connection.custom_endpoints_manual = false;
            self.state.connection.custom_advanced_open = false;
            self.state.refresh_custom_endpoints_from_host();
        }
        // Remote plain http/tcp: stay on Settings until the user confirms (P0-1).
        if self.state.block_unconfirmed_cleartext_remote() {
            self.mark_dash_form_dirty();
            self.rebuild();
            return UiAction::None;
        }
        self.state.connection.custom_host_focus = false;
        self.state.connection.custom_endpoint_focus = None;
        // Never carry secret fields or Register ToS across server changes (s-978).
        self.state.clear_auth_secrets();
        self.state.clear_home_field_error();
        self.state.connection.home_mode = HomeMode::Login;
        self.state.connection.home_tos_agreed = false;
        self.state.auth_scroll = 0.0;
        self.state.clear_auth_scrollbar_drag();
        self.state.auth_control_focus = None;
        self.state.tos_control_focus = None;
        let ep = self.state.current_connection_endpoints();
        self.state.connection.connection_status.begin_probe(
            &ep.auth_url,
            &ep.world_url,
            &ep.assets_url,
            false,
        );
        let need_reauth = self.state.connection.home_logged_in_as.is_some();
        if need_reauth {
            self.state.connection.home_logged_in_as = None;
            self.state.connection.home_affiliation = crate::api::auth::AffiliationState::Pending;
            self.state.room.home_create_open = false;
        }
        self.state.connection.shell = OnboardingShell::Step2Auth;
        self.state.tab = DashTab::Home;
        self.state.focus_home_field(HomeField::Identifier);
        self.state.connection.home_status = if need_reauth {
            "Connection changed — sign in again".into()
        } else {
            "Sign in to continue".into()
        };
        self.mark_dash_logic_dirty();
        self.rebuild();
        UiAction::ApplyOperatorEndpoints
    }

    /// Settings Switch → FRICK public (x0129).
    pub(super) fn settings_switch_frick_public(&mut self) -> UiAction {
        if !self.settings_connection_change_allowed() {
            return UiAction::None;
        }
        self.state.connection.operator = OperatorKind::Official;
        self.state.connection.custom_endpoints_manual = false;
        self.state.connection.custom_advanced_open = false;
        self.state.refresh_custom_endpoints_from_host();
        self.apply_settings_connection_profile()
    }

    /// MainHub federated exhibit confirmation → switch operator endpoints (s-1115).
    ///
    /// Reuses [`Self::apply_settings_connection_profile`] so in-session Leave-first guard,
    /// remote cleartext block, secret clearing, Step2Auth transition, and Desktop
    /// `ApplyOperatorEndpoints` (`s-965` state isolation + `s-966`/`s-1101` pre-connect probe)
    /// are all enforced identically with zero site-A credentials forwarded to site B.
    pub(super) fn switch_to_federated_exhibit(
        &mut self,
        exhibit: crate::api::federation::FederatedExhibit,
    ) -> UiAction {
        if !self.settings_connection_change_allowed() {
            return UiAction::None;
        }
        let Some(endpoint) =
            crate::api::federation::validate_entry_endpoint(&exhibit.entry_endpoint)
        else {
            self.state.room.worlds_status = "Invalid partner endpoint".into();
            self.rebuild();
            return UiAction::None;
        };
        let draft = self.state.connection_draft();
        self.state.connection.operator = OperatorKind::Custom;
        self.state.connection.custom_host = endpoint;
        self.state.connection.custom_endpoints_manual = false;
        self.state.connection.custom_advanced_open = false;
        self.state.refresh_custom_endpoints_from_host();
        let action = self.apply_settings_connection_profile();
        if action == UiAction::None {
            self.state.restore_connection_draft(draft);
            self.mark_dash_form_dirty();
            self.rebuild();
        }
        action
    }

    /// Settings Switch → Recent profile (x0129).
    pub(super) fn settings_switch_recent_profile(&mut self, index: usize) -> UiAction {
        if !self.settings_connection_change_allowed() {
            return UiAction::None;
        }
        let Some(profile) = self
            .state
            .connection
            .connection_profiles
            .get(index)
            .cloned()
        else {
            return UiAction::None;
        };
        let draft = self.state.connection_draft();
        self.state.connection.operator = OperatorKind::Custom;
        self.state.connection.custom_endpoints_manual = true;
        self.state.connection.custom_advanced_open = false;
        self.state.connection.custom_host = profile.auth_url.clone();
        self.state.set_custom_endpoints(&profile.endpoints());
        let action = self.apply_settings_connection_profile();
        if action == UiAction::None {
            // Blocked (unconfirmed remote cleartext): the selection was not applied, so
            // "Current" must keep showing the real connection. Pressing Use again resolves
            // to the same endpoints and passes the gate.
            self.state.restore_connection_draft(draft);
            self.mark_dash_form_dirty();
            self.rebuild();
        }
        action
    }
}
