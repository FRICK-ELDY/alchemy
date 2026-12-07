//! Step1 operator / connection picker and Step2 back clicks.
//!
//! Each handler returns `None` (without side effects) when `hit` is not one of its widgets, so the
//! dispatcher in `click` can try handlers in order. Exhaustiveness over `WidgetId` is not
//! compiler-checked here: an unhandled id is a no-op click.

use super::super::*;

impl SystemUi {
    pub(super) fn click_step1(&mut self, hit: WidgetId) -> Option<UiAction> {
        Some(match hit {
            WidgetId::OperatorOfficial => {
                self.state.operator = OperatorKind::Official;
                self.advance_step1_operator()
            }
            WidgetId::OperatorFederation => {
                self.state.operator = OperatorKind::Federation;
                self.state.custom_host_focus = false;
                self.state.custom_endpoint_focus = None;
                self.state.home_focus = None;
                self.state.field_select_all = false;
                self.state.shell = OnboardingShell::Step1FederationStub;
                self.mark_dash_logic_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::Step1LocaleToggle => {
                // Mock only (x0138): flips EN/JA label; does not translate UI strings.
                self.state.step1_locale_ja = !self.state.step1_locale_ja;
                self.state.custom_host_focus = false;
                self.state.custom_endpoint_focus = None;
                self.state.home_focus = None;
                self.state.field_select_all = false;
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustom => {
                self.state.operator = OperatorKind::Custom;
                self.advance_step1_operator()
            }
            WidgetId::OperatorCustomHost => {
                // Edit host without leaving Step1; Enter advances (on_home_enter).
                self.state.operator = OperatorKind::Custom;
                self.state.focus_custom_host();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomAdvanced => {
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = !self.state.custom_advanced_open;
                if self.state.custom_advanced_open && !self.state.custom_endpoints_manual {
                    self.state.refresh_custom_endpoints_from_host();
                }
                if !self.state.custom_advanced_open {
                    self.state.custom_endpoint_focus = None;
                }
                self.state.home_focus = None;
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomAuth => {
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::Auth);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomWorld => {
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::World);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomAssets => {
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
                self.state
                    .focus_custom_endpoint(CustomEndpointField::Assets);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomRelay => {
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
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
                let idx = match hit {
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
                let idx = match hit {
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
                self.delete_recent_profile(idx)
            }
            // NEXT removed — Connect buttons advance. Id kept for exhaustiveness.
            WidgetId::Step1Next | WidgetId::Step1Back => UiAction::None,
            WidgetId::FederationStubBack => {
                self.state.shell = OnboardingShell::Step1Operator;
                self.state.operator = OperatorKind::Official;
                self.state.home_focus = None;
                self.state.custom_host_focus = false;
                self.state.custom_endpoint_focus = None;
                self.state.custom_endpoints_manual = false;
                self.state.custom_advanced_open = false;
                self.state.refresh_custom_endpoints_from_host();
                self.state.field_select_all = false;
                self.mark_dash_logic_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::Step2Back => {
                self.state.shell = OnboardingShell::Step1Operator;
                // Account fields are gone; only Custom URL may accept text (#362).
                self.state.home_focus = None;
                self.state.custom_endpoint_focus = None;
                self.state.custom_host_focus = self.state.operator == OperatorKind::Custom;
                self.state.field_select_all = self.state.custom_host_focus;
                self.mark_dash_logic_dirty();
                self.rebuild();
                UiAction::None
            }
            _ => return None,
        })
    }
}
