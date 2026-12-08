//! Home / auth form, Create panel and session start / join clicks.
//!
//! Each handler returns `None` (without side effects) when `hit` is not one of its widgets, so the
//! dispatcher in `click` can try handlers in order. Exhaustiveness over `WidgetId` is not
//! compiler-checked here: an unhandled id is a no-op click.

use super::super::*;

impl SystemUi {
    pub(super) fn click_home(&mut self, hit: WidgetId) -> Option<UiAction> {
        Some(match hit {
            WidgetId::HomeFieldIdentifier => {
                self.state.focus_home_field(HomeField::Identifier);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeFieldPassword => {
                let prev_focus = self.state.home_focus;
                self.state.focus_home_field(HomeField::Password);
                // Only on transition — re-click must not re-queue CancelComposition.
                self.maybe_enter_secret_focus(prev_focus);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeFieldPasswordConfirm => {
                let prev_focus = self.state.home_focus;
                self.state.focus_home_field(HomeField::PasswordConfirm);
                self.maybe_enter_secret_focus(prev_focus);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeFieldUsername => {
                self.state.focus_home_field(HomeField::Username);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeFieldEmail => {
                self.state.focus_home_field(HomeField::Email);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeFieldBirthday => {
                self.state.focus_home_field(HomeField::Birthday);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeRememberMe => {
                self.state.home_remember_me = !self.state.home_remember_me;
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeTosAgreed => {
                self.state.home_tos_agreed = !self.state.home_tos_agreed;
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeModeLogin => {
                self.state.home_mode = HomeMode::Login;
                self.state.focus_home_field(HomeField::Identifier);
                // Do not carry Register checkbox / confirm password across mode switches.
                self.state.home_tos_agreed = false;
                self.state.home_password_confirm.clear();
                self.state.clear_home_field_error();
                self.state.home_status = "Sign in to continue".into();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeModeRegister => {
                self.state.home_mode = HomeMode::Register;
                self.state.focus_home_field(HomeField::Username);
                self.state.home_tos_agreed = false;
                self.state.home_password_confirm.clear();
                self.state.clear_home_field_error();
                // Register tab must not keep the Login prompt (#527 new-user notes).
                self.state.home_status = "Create an account (* required)".into();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeSubmit => self.home_submit_action(),
            WidgetId::ChromeLoginRegister => {
                self.clear_settings_room_focus();
                self.state.home_create_open = false;
                self.state.home_mode = HomeMode::Login;
                self.state.home_password_confirm.clear();
                self.state.tab = DashTab::Home;
                self.state.focus_home_field(HomeField::Identifier);
                if self.state.shell == OnboardingShell::Step1Operator
                    || self.state.shell == OnboardingShell::Step1FederationStub
                {
                    // Reach auth after connection pick; apply Official/Custom endpoints on Desktop.
                    if self.state.operator == OperatorKind::Federation {
                        self.state.home_status =
                            "Federation is not available yet - use FRICK public or Direct connect"
                                .into();
                        self.mark_dash_form_dirty();
                        self.rebuild();
                        return Some(UiAction::None);
                    }
                    // Same Official/Custom cleanup + Apply as Connect buttons (x0127).
                    return Some(self.advance_step1_operator());
                }
                self.state.shell = OnboardingShell::Step2Auth;
                self.state.home_status = "Sign in or create an account".into();
                self.mark_dash_logic_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeLogout | WidgetId::ChromeLogout => {
                self.state.home_create_open = false;
                self.state.shell = OnboardingShell::Step1Operator;
                self.state.home_focus = None;
                self.state.custom_host_focus = false;
                self.state.custom_endpoint_focus = None;
                self.state.field_select_all = false;
                self.state.clear_home_field_error();
                self.mark_dash_logic_dirty();
                UiAction::AuthLogout
            }
            WidgetId::HomeCreateBack => {
                self.state.home_create_open = false;
                self.state.home_focus = None;
                self.state.field_select_all = false;
                self.state.tab = DashTab::Home;
                self.state.shell = OnboardingShell::MainHub;
                self.state.main_hub_tab = if self.state.server_operator {
                    MainHubTab::Organizing
                } else {
                    MainHubTab::Participation
                };
                self.state.home_status = if self.state.server_operator {
                    "Create cancelled - organize a world or go back to Participation".into()
                } else {
                    "Create cancelled - enable Server Operator in Settings to organize".into()
                };
                self.mark_dash_chrome_dirty();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeCreateName => {
                self.state.focus_home_field(HomeField::SessionName);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeTemplateGrid => UiAction::None,
            WidgetId::HomeStartSession | WidgetId::SettingsStartSession => {
                self.clear_settings_connection_focus();
                if self.state.session_shell_active() {
                    self.state.home_status =
                        "Leave room from the Room tab before Advanced Start / Join".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    UiAction::None
                } else if !self.state.server_operator {
                    self.state.home_status =
                        "Enable Server Operator in Settings to start a host".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    UiAction::None
                } else {
                    // Desktop runs HTTP; XR (home_session_actions_enabled=false) delegates (x0123).
                    UiAction::StartSession
                }
            }
            WidgetId::HomeJoinRoom | WidgetId::SettingsJoinRoom => {
                self.clear_settings_connection_focus();
                if self.state.session_shell_active() {
                    self.state.home_status =
                        "Leave room from the Room tab before Advanced Start / Join".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    UiAction::None
                } else {
                    // Desktop runs HTTP; XR (home_session_actions_enabled=false) delegates (x0124).
                    UiAction::JoinRoom
                }
            }
            _ => return None,
        })
    }
}
