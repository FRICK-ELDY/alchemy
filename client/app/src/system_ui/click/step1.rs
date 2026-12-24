//! Step1 operator / connection picker and Step2 back clicks.
//!
//! Each handler returns `None` (without side effects) when `hit` is not one of its widgets, so the
//! dispatcher in `click` can try handlers in order. Exhaustiveness over `WidgetId` is not
//! compiler-checked here: an unhandled id is a no-op click.

use super::super::*;

impl SystemUi {
    pub(super) fn click_step1(&mut self, hit: WidgetId) -> Option<UiAction> {
        Some(match hit {
            WidgetId::WelcomeStart => {
                // Primary Welcome CTA always applies the advertised FRICK public target.
                self.state.connection.operator = OperatorKind::Official;
                self.state.connection.step1_picker_open = false;
                self.state.connection.step1_welcome_draft = None;
                self.advance_step1_operator()
            }
            WidgetId::WelcomeOtherServer => {
                self.state.connection.step1_welcome_draft = Some(self.state.connection_draft());
                self.state.connection.step1_picker_open = true;
                self.state.connection.custom_direct_open = false;
                self.state.connection.custom_advanced_open = false;
                self.state.connection.custom_host_focus = false;
                self.state.connection.custom_endpoint_focus = None;
                self.state.connection.home_focus = None;
                self.state.connection.field_select_all = false;
                self.state.step1_scroll = 0.0;
                self.state.clear_step1_scrollbar_drag();
                self.mark_dash_logic_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorOfficial => {
                self.state.connection.operator = OperatorKind::Official;
                self.advance_step1_operator()
            }
            WidgetId::OperatorFederation => {
                self.state.connection.operator = OperatorKind::Federation;
                self.state.connection.custom_host_focus = false;
                self.state.connection.custom_endpoint_focus = None;
                self.state.connection.home_focus = None;
                self.state.connection.field_select_all = false;
                self.state.connection.shell = OnboardingShell::Step1FederationStub;
                self.mark_dash_logic_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::Step1LocaleToggle => {
                // Toggle persisted Gateway UI language (JA <-> EN; no network/endpoint changes · s-988).
                self.state.locale = self.state.locale.toggle();
                self.state.connection.custom_host_focus = false;
                self.state.connection.custom_endpoint_focus = None;
                self.state.connection.home_focus = None;
                self.state.connection.field_select_all = false;
                self.mark_dash_logic_dirty();
                self.rebuild();
                UiAction::LocaleChanged
            }
            WidgetId::OperatorCustomToggle => {
                self.state.connection.custom_direct_open =
                    !self.state.connection.custom_direct_open;
                if !self.state.connection.custom_direct_open {
                    self.state.connection.custom_host_focus = false;
                    self.state.connection.custom_endpoint_focus = None;
                    self.state.connection.custom_advanced_open = false;
                    self.state.connection.field_select_all = false;
                }
                self.state.connection.home_focus = None;
                self.state.clamp_step1_scroll();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustom => {
                self.state.connection.operator = OperatorKind::Custom;
                self.advance_step1_operator()
            }
            WidgetId::OperatorCustomHost => {
                // Edit host without leaving Step1; Enter advances (on_home_enter).
                self.state.connection.operator = OperatorKind::Custom;
                self.state.connection.custom_direct_open = true;
                self.state.focus_custom_host();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomAdvanced => {
                self.state.connection.operator = OperatorKind::Custom;
                self.state.connection.custom_direct_open = true;
                self.state.connection.custom_advanced_open =
                    !self.state.connection.custom_advanced_open;
                if self.state.connection.custom_advanced_open
                    && !self.state.connection.custom_endpoints_manual
                {
                    self.state.refresh_custom_endpoints_from_host();
                }
                if !self.state.connection.custom_advanced_open {
                    self.state.connection.custom_endpoint_focus = None;
                }
                self.state.connection.home_focus = None;
                self.state.clamp_step1_scroll();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomAuth => {
                self.state.connection.operator = OperatorKind::Custom;
                self.state.connection.custom_direct_open = true;
                self.state.connection.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::Auth);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomWorld => {
                self.state.connection.operator = OperatorKind::Custom;
                self.state.connection.custom_direct_open = true;
                self.state.connection.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::World);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomAssets => {
                self.state.connection.operator = OperatorKind::Custom;
                self.state.connection.custom_direct_open = true;
                self.state.connection.custom_advanced_open = true;
                self.state
                    .focus_custom_endpoint(CustomEndpointField::Assets);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomRelay => {
                self.state.connection.operator = OperatorKind::Custom;
                self.state.connection.custom_direct_open = true;
                self.state.connection.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::Relay);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorRecentConnect0
            | WidgetId::OperatorRecentConnect1
            | WidgetId::OperatorRecentConnect2
            | WidgetId::OperatorRecentConnect3
            | WidgetId::OperatorRecentConnect4
            | WidgetId::OperatorRecentConnect5
            | WidgetId::OperatorRecentConnect6
            | WidgetId::OperatorRecentConnect7 => {
                let slot = match hit {
                    WidgetId::OperatorRecentConnect0 => 0,
                    WidgetId::OperatorRecentConnect1 => 1,
                    WidgetId::OperatorRecentConnect2 => 2,
                    WidgetId::OperatorRecentConnect3 => 3,
                    WidgetId::OperatorRecentConnect4 => 4,
                    WidgetId::OperatorRecentConnect5 => 5,
                    WidgetId::OperatorRecentConnect6 => 6,
                    WidgetId::OperatorRecentConnect7 => 7,
                    _ => unreachable!("recent connect arm"),
                };
                let idx = self.state.step1_recent_slot_base() + slot;
                self.connect_recent_profile(idx)
            }
            WidgetId::OperatorRecentDelete0
            | WidgetId::OperatorRecentDelete1
            | WidgetId::OperatorRecentDelete2
            | WidgetId::OperatorRecentDelete3
            | WidgetId::OperatorRecentDelete4
            | WidgetId::OperatorRecentDelete5
            | WidgetId::OperatorRecentDelete6
            | WidgetId::OperatorRecentDelete7 => {
                let slot = match hit {
                    WidgetId::OperatorRecentDelete0 => 0,
                    WidgetId::OperatorRecentDelete1 => 1,
                    WidgetId::OperatorRecentDelete2 => 2,
                    WidgetId::OperatorRecentDelete3 => 3,
                    WidgetId::OperatorRecentDelete4 => 4,
                    WidgetId::OperatorRecentDelete5 => 5,
                    WidgetId::OperatorRecentDelete6 => 6,
                    WidgetId::OperatorRecentDelete7 => 7,
                    _ => unreachable!("recent delete arm"),
                };
                let idx = self.state.step1_recent_slot_base() + slot;
                self.delete_recent_profile(idx)
            }
            // NEXT removed — Connect buttons advance. Id kept for exhaustiveness.
            WidgetId::Step1Next => UiAction::None,
            WidgetId::Step1Back => {
                if self.state.step1_can_return_to_welcome() {
                    // Returning from the picker must not alter connection settings (s-976).
                    if let Some(draft) = self.state.connection.step1_welcome_draft.take() {
                        self.state.restore_connection_draft(draft);
                    }
                    self.state.connection.step1_picker_open = false;
                    self.state.connection.custom_host_focus = false;
                    self.state.connection.custom_endpoint_focus = None;
                    self.state.connection.home_focus = None;
                    self.state.connection.field_select_all = false;
                    self.state.connection.cleartext_remote_pending = None;
                    self.state.step1_scroll = 0.0;
                    self.state.clear_step1_scrollbar_drag();
                    self.mark_dash_logic_dirty();
                    self.rebuild();
                }
                UiAction::None
            }
            WidgetId::FederationStubBack => {
                self.state.connection.shell = OnboardingShell::Step1Operator;
                self.state.connection.step1_picker_open = true;
                self.state.connection.operator = OperatorKind::Official;
                self.state.connection.home_focus = None;
                self.state.connection.custom_host_focus = false;
                self.state.connection.custom_endpoint_focus = None;
                self.state.connection.custom_endpoints_manual = false;
                self.state.connection.custom_advanced_open = false;
                self.state.refresh_custom_endpoints_from_host();
                self.state.connection.field_select_all = false;
                if self.state.connection.step1_welcome_draft.is_none() {
                    self.state.connection.step1_welcome_draft = Some(self.state.connection_draft());
                }
                self.mark_dash_logic_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::Step2Back => {
                self.state.connection.shell = OnboardingShell::Step1Operator;
                self.state.connection.step1_picker_open = true;
                // Snapshot current connection so Step1Back never mutates settings if the user
                // edits fields in the picker and backs out without connecting (s-976).
                self.state.connection.step1_welcome_draft = Some(self.state.connection_draft());
                // Never carry passwords or prior-server ToS agreement across server changes (s-978).
                self.state.clear_auth_secrets();
                self.state.clear_home_field_error();
                self.state.connection.home_tos_agreed = false;
                self.state.connection.home_status = "Sign in or register to unlock rooms".into();
                self.state.auth_control_focus = None;
                self.state.auth_scroll = 0.0;
                self.state.clear_auth_scrollbar_drag();
                // Account fields are gone; only Custom URL may accept text (#362).
                self.state.connection.home_focus = None;
                self.state.connection.custom_endpoint_focus = None;
                let is_custom = self.state.connection.operator == OperatorKind::Custom;
                self.state.connection.custom_direct_open = is_custom;
                self.state.connection.custom_host_focus = is_custom;
                self.state.connection.field_select_all = is_custom;
                self.state.step1_scroll = 0.0;
                self.state.clear_step1_scrollbar_drag();
                self.mark_dash_logic_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::ConnectionStatusRetry => {
                if !self.state.room.home_session_actions_enabled {
                    self.state.connection.home_status =
                        "Connection retry is Desktop-only (use Desktop client)".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return Some(UiAction::None);
                }
                let ep = self.state.current_connection_endpoints();
                self.state.connection.connection_status.begin_probe(
                    &ep.auth_url,
                    &ep.world_url,
                    &ep.assets_url,
                    true,
                );
                self.mark_dash_logic_dirty();
                self.rebuild();
                UiAction::RetryConnectionProbe
            }
            _ => return None,
        })
    }
}
