//! Keyboard focus cycling for unauthenticated Auth and ToS re-consent views (s-978).
//!
//! Guarantees:
//! - `cycle_auth_focus` walks every interactive Auth field and control in deterministic visual
//!   order and auto-scrolls the Auth body viewport to keep the newly focused stop visible.
//! - `cycle_tos_focus` walks only currently enabled ToS re-consent actions.
//!
//! Non-guarantees:
//! - Does not execute focused controls; activation is handled by `SystemUi::on_home_enter` /
//!   `on_home_space_key`.

use super::super::super::layout::WidgetId;
use super::model::DashState;
use super::navigation::{HomeField, HomeMode};

#[derive(Clone, Copy, PartialEq, Eq)]
enum AuthFocusStop {
    Field(HomeField),
    Control(WidgetId),
}

impl DashState {
    /// Cycle keyboard focus across all interactive Auth fields and controls (s-978).
    ///
    /// Preserves field order (`Identifier -> Password` / `Username -> Email -> Password ->
    /// PasswordConfirm -> Birthday`) and continues through checkboxes, Submit, mode switch,
    /// Change server / Back, and (when shown) OperatorMismatchReset.
    pub fn cycle_auth_focus(&mut self, reverse: bool) {
        if self.connection.home_logged_in_as.is_some() {
            if self.room.home_create_open {
                self.focus_home_field(HomeField::SessionName);
            }
            return;
        }
        let mut stops: Vec<AuthFocusStop> = match self.connection.home_mode {
            HomeMode::Login => vec![
                AuthFocusStop::Field(HomeField::Identifier),
                AuthFocusStop::Field(HomeField::Password),
                AuthFocusStop::Control(WidgetId::HomeRememberMe),
                AuthFocusStop::Control(WidgetId::HomeSubmit),
                AuthFocusStop::Control(WidgetId::HomeModeRegister),
                AuthFocusStop::Control(WidgetId::GatewayPrefsOpen),
                AuthFocusStop::Control(WidgetId::Step2Back),
            ],
            HomeMode::Register => vec![
                AuthFocusStop::Field(HomeField::Username),
                AuthFocusStop::Field(HomeField::Email),
                AuthFocusStop::Field(HomeField::Password),
                AuthFocusStop::Field(HomeField::PasswordConfirm),
                AuthFocusStop::Field(HomeField::Birthday),
                AuthFocusStop::Control(WidgetId::HomeRememberMe),
                AuthFocusStop::Control(WidgetId::HomeTosAgreed),
                AuthFocusStop::Control(WidgetId::HomeSubmit),
                AuthFocusStop::Control(WidgetId::HomeModeLogin),
                AuthFocusStop::Control(WidgetId::GatewayPrefsOpen),
                AuthFocusStop::Control(WidgetId::Step2Back),
            ],
        };
        if self.connection.home_affiliation.is_operator_mismatch() {
            stops.push(AuthFocusStop::Control(WidgetId::OperatorMismatchReset));
        }
        let ep = self.current_connection_endpoints();
        if self.connection.connection_status.has_visible_status()
            && self.connection.connection_status.can_retry()
            && self.connection.connection_status.matches_endpoints(
                &ep.auth_url,
                &ep.world_url,
                &ep.assets_url,
            )
        {
            stops.push(AuthFocusStop::Control(WidgetId::ConnectionStatusRetry));
        }
        let current = self
            .connection
            .home_focus
            .map(AuthFocusStop::Field)
            .or_else(|| self.auth_control_focus.map(AuthFocusStop::Control));
        let next = match current.and_then(|c| stops.iter().position(|s| *s == c)) {
            None => {
                if reverse {
                    stops.last().copied()
                } else {
                    stops.first().copied()
                }
            }
            Some(i) => {
                let n = stops.len();
                let next_i = if reverse {
                    (i + n - 1) % n
                } else {
                    (i + 1) % n
                };
                Some(stops[next_i])
            }
        };
        self.connection.custom_host_focus = false;
        self.connection.custom_endpoint_focus = None;
        match next {
            Some(AuthFocusStop::Field(field)) => {
                self.connection.home_focus = Some(field);
                self.auth_control_focus = None;
                self.connection.field_select_all = true;
            }
            Some(AuthFocusStop::Control(widget)) => {
                self.connection.home_focus = None;
                self.auth_control_focus = Some(widget);
                self.connection.field_select_all = false;
            }
            None => {
                self.connection.home_focus = None;
                self.auth_control_focus = None;
                self.connection.field_select_all = false;
            }
        }
        self.ensure_auth_focus_visible();
    }

    /// Cycle keyboard focus across ToS re-consent actions (`TosReconsentAgree` / `TosReconsentClose`).
    pub fn cycle_tos_focus(&mut self, reverse: bool) {
        let Some(prompt) = self.room.tos_reconsent.as_ref() else {
            self.tos_control_focus = None;
            return;
        };
        let stops: &[WidgetId] = if prompt.can_accept() {
            &[WidgetId::TosReconsentAgree, WidgetId::TosReconsentClose]
        } else {
            &[WidgetId::TosReconsentClose]
        };
        let next = match self
            .tos_control_focus
            .and_then(|cur| stops.iter().position(|w| *w == cur))
        {
            None => {
                if reverse {
                    stops.last().copied()
                } else {
                    stops.first().copied()
                }
            }
            Some(i) => {
                let n = stops.len();
                let next_i = if reverse {
                    (i + n - 1) % n
                } else {
                    (i + 1) % n
                };
                Some(stops[next_i])
            }
        };
        self.tos_control_focus = next;
    }

    /// Cycle keyboard focus across pre-auth display preferences controls (s-987).
    pub fn cycle_gateway_prefs_focus(&mut self, reverse: bool) {
        if !self.gateway_prefs_open {
            self.gateway_prefs_focus = None;
            return;
        }
        const STOPS: [WidgetId; 3] = [
            WidgetId::GatewayPrefsReducedMotion,
            WidgetId::GatewayPrefsLightweightDisplay,
            WidgetId::GatewayPrefsClose,
        ];
        let next = match self
            .gateway_prefs_focus
            .and_then(|cur| STOPS.iter().position(|w| *w == cur))
        {
            None => {
                if reverse {
                    STOPS.last().copied()
                } else {
                    STOPS.first().copied()
                }
            }
            Some(i) => {
                let n = STOPS.len();
                let next_i = if reverse {
                    (i + n - 1) % n
                } else {
                    (i + 1) % n
                };
                Some(STOPS[next_i])
            }
        };
        self.gateway_prefs_focus = next;
    }

    /// Clear transient pre-auth display preferences modal state and saved return focus (#1017).
    pub(crate) fn clear_gateway_prefs_modal(&mut self) {
        self.gateway_prefs_open = false;
        self.gateway_prefs_focus = None;
        self.gateway_prefs_return_focus = None;
    }
}
