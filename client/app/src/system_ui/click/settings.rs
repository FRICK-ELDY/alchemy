//! Settings clicks: connection profile, laser / turn / hotswitch, operator, hierarchy.
//!
//! Each handler returns `None` (without side effects) when `hit` is not one of its widgets, so the
//! dispatcher in `click` can try handlers in order. Exhaustiveness over `WidgetId` is not
//! compiler-checked here: an unhandled id is a no-op click.

use super::super::dash::GatewayPrefsReturnFocus;
use super::super::*;

impl SystemUi {
    /// Open the pre-auth display preferences modal and snapshot current focus for restore (s-987).
    pub(super) fn open_gateway_prefs(&mut self) {
        if self.state.gateway_prefs_open {
            return;
        }
        self.state.gateway_prefs_return_focus = Some(GatewayPrefsReturnFocus {
            home_focus: self.state.connection.home_focus,
            auth_control_focus: self.state.auth_control_focus,
            custom_host_focus: self.state.connection.custom_host_focus,
            custom_endpoint_focus: self.state.connection.custom_endpoint_focus,
            field_select_all: self.state.connection.field_select_all,
        });
        self.clear_ime_paint();
        self.state.mic_mode_menu_open = false;
        self.state.gateway_prefs_open = true;
        self.state.gateway_prefs_focus = Some(WidgetId::GatewayPrefsReducedMotion);
        self.rebuild();
    }

    /// Close the pre-auth display preferences modal and restore prior screen & focus (s-987).
    /// Returns `true` when the modal was open and closed.
    pub fn close_gateway_prefs_panel(&mut self) -> bool {
        if !self.state.gateway_prefs_open {
            return false;
        }
        self.state.gateway_prefs_open = false;
        self.state.gateway_prefs_focus = None;
        if let Some(saved) = self.state.gateway_prefs_return_focus.take() {
            self.state.connection.home_focus = saved.home_focus;
            self.state.auth_control_focus = saved.auth_control_focus;
            self.state.connection.custom_host_focus = saved.custom_host_focus;
            self.state.connection.custom_endpoint_focus = saved.custom_endpoint_focus;
            self.state.connection.field_select_all = saved.field_select_all;
        }
        self.rebuild();
        true
    }

    pub(super) fn click_settings(&mut self, hit: WidgetId) -> Option<UiAction> {
        Some(match hit {
            WidgetId::SettingsCatLocomotion
            | WidgetId::SettingsCatInterface
            | WidgetId::SettingsCatLaser
            | WidgetId::SettingsCatVoice
            | WidgetId::SettingsCatConnection
            | WidgetId::SettingsCatServerOperator
            | WidgetId::SettingsCatSafety
            | WidgetId::SettingsCatDebug => {
                let cat = match hit {
                    WidgetId::SettingsCatLocomotion => SettingsCategory::Locomotion,
                    WidgetId::SettingsCatInterface => SettingsCategory::Interface,
                    WidgetId::SettingsCatLaser => SettingsCategory::Laser,
                    WidgetId::SettingsCatVoice => SettingsCategory::Voice,
                    WidgetId::SettingsCatConnection => SettingsCategory::Connection,
                    WidgetId::SettingsCatServerOperator => SettingsCategory::ServerOperator,
                    WidgetId::SettingsCatSafety => SettingsCategory::Safety,
                    WidgetId::SettingsCatDebug => SettingsCategory::Debug,
                    _ => unreachable!("settings category arm"),
                };
                // Leaving a category drops its text focus (incl. Connection / Debug room_id)
                // and any pending cleartext confirmation: a return starts over (same as leaving
                // the Settings tab).
                self.clear_settings_room_focus();
                self.clear_ime_paint();
                self.state.connection.cleartext_remote_pending = None;
                self.state.settings_category = cat;
                self.state.settings_narrow_detail = true;
                self.state.settings_scroll = 0.0;
                self.state.clear_settings_scrollbar_drag();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsBack => {
                self.clear_settings_room_focus();
                self.clear_ime_paint();
                self.state.connection.cleartext_remote_pending = None;
                self.state.settings_narrow_detail = false;
                self.state.settings_scroll = 0.0;
                self.state.clear_settings_scrollbar_drag();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsDesktopHudHelpToggle => {
                self.clear_settings_connection_focus();
                self.state.show_desktop_hud_help = !self.state.show_desktop_hud_help;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                log::info!(
                    "desktop hud help -> {}",
                    if self.state.show_desktop_hud_help {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                UiAction::DesktopHudHelpChanged
            }
            WidgetId::GatewayPrefsOpen => {
                self.open_gateway_prefs();
                UiAction::None
            }
            WidgetId::GatewayPrefsClose | WidgetId::GatewayPrefsBackdrop => {
                let _ = self.close_gateway_prefs_panel();
                UiAction::None
            }
            WidgetId::GatewayPrefsPanel => UiAction::None,
            WidgetId::GatewayPrefsReducedMotion => {
                self.state.reduced_motion = !self.state.reduced_motion;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                log::info!(
                    "reduced motion -> {}",
                    if self.state.reduced_motion {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                UiAction::DisplayPrefsChanged
            }
            WidgetId::SettingsReducedMotionToggle => {
                self.clear_settings_connection_focus();
                self.state.reduced_motion = !self.state.reduced_motion;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                log::info!(
                    "reduced motion -> {}",
                    if self.state.reduced_motion {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                UiAction::DisplayPrefsChanged
            }
            WidgetId::GatewayPrefsLightweightDisplay => {
                self.state.lightweight_display = !self.state.lightweight_display;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                log::info!(
                    "lightweight display -> {}",
                    if self.state.lightweight_display {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                UiAction::DisplayPrefsChanged
            }
            WidgetId::SettingsLightweightDisplayToggle => {
                self.clear_settings_connection_focus();
                self.state.lightweight_display = !self.state.lightweight_display;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                log::info!(
                    "lightweight display -> {}",
                    if self.state.lightweight_display {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                UiAction::DisplayPrefsChanged
            }
            WidgetId::SettingsShowFpsHudToggle => {
                self.clear_settings_connection_focus();
                self.state.show_fps_hud = !self.state.show_fps_hud;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                log::info!(
                    "show fps hud -> {}",
                    if self.state.show_fps_hud { "ON" } else { "OFF" }
                );
                UiAction::DisplayPrefsChanged
            }
            WidgetId::TurnModeToggle => {
                self.clear_settings_connection_focus();
                self.state.toggle_turn_mode();
                self.mark_dash_chrome_dirty();
                self.rebuild();
                log::info!("turn mode -> {}", self.state.turn.mode.label());
                UiAction::None
            }
            WidgetId::LaserShowInDesktopToggle => {
                self.clear_settings_connection_focus();
                self.state.laser.show_lasers_in_desktop_mode =
                    !self.state.laser.show_lasers_in_desktop_mode;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                log::info!(
                    "laser show_in_desktop -> {}",
                    self.state.laser.show_lasers_in_desktop_mode
                );
                UiAction::LaserConfigChanged
            }
            WidgetId::LaserResetDefaults => {
                self.clear_settings_connection_focus();
                if self.state.laser.reset_to_defaults() {
                    self.mark_dash_chrome_dirty();
                    self.rebuild();
                    log::info!("laser reset -> defaults");
                    UiAction::LaserConfigChanged
                } else {
                    UiAction::None
                }
            }
            WidgetId::LaserSmoothDec
            | WidgetId::LaserSmoothInc
            | WidgetId::LaserModStartDec
            | WidgetId::LaserModStartInc
            | WidgetId::LaserModEndDec
            | WidgetId::LaserModEndInc
            | WidgetId::LaserModExpDec
            | WidgetId::LaserModExpInc
            | WidgetId::LaserModMulDec
            | WidgetId::LaserModMulInc
            | WidgetId::LaserStickDec
            | WidgetId::LaserStickInc
            | WidgetId::LaserPrimaryMinDec
            | WidgetId::LaserPrimaryMinInc => {
                self.clear_settings_connection_focus();
                let (param, dir) = dash::laser_float_nudge(hit).expect("laser float widget");
                if self.state.laser.nudge_float(param, dir) {
                    self.mark_dash_chrome_dirty();
                    self.rebuild();
                    log::info!(
                        "laser {} -> {:.3}",
                        param.label(),
                        self.state.laser.get_float(param)
                    );
                    UiAction::LaserConfigChanged
                } else {
                    UiAction::None
                }
            }
            WidgetId::HotswitchAutoToggle => {
                self.clear_settings_connection_focus();
                // PresentationGate is SoT; surface writes Gate from UiAction.
                self.state.toggle_hotswitch_auto();
                self.rebuild();
                log::info!(
                    "hotswitch auto -> {}",
                    if self.state.hotswitch_auto {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                UiAction::HotswitchAutoChanged
            }
            WidgetId::SettingsConnSwitchFrick => self.settings_switch_frick_public(),
            WidgetId::SettingsConnRecent0
            | WidgetId::SettingsConnRecent1
            | WidgetId::SettingsConnRecent2
            | WidgetId::SettingsConnRecent3 => {
                let idx = match hit {
                    WidgetId::SettingsConnRecent0 => 0,
                    WidgetId::SettingsConnRecent1 => 1,
                    WidgetId::SettingsConnRecent2 => 2,
                    WidgetId::SettingsConnRecent3 => 3,
                    _ => unreachable!("settings recent arm"),
                };
                self.settings_switch_recent_profile(idx)
            }
            WidgetId::SettingsConnApply => {
                // Gate before mutating operator (same Leave-first / Desktop-only as Switch).
                if !self.settings_connection_change_allowed() {
                    return Some(UiAction::None);
                }
                self.state.connection.operator = OperatorKind::Custom;
                self.apply_settings_connection_profile()
            }
            WidgetId::SettingsConnHost => {
                if !self.settings_connection_change_allowed() {
                    return Some(UiAction::None);
                }
                self.state.connection.operator = OperatorKind::Custom;
                self.state.focus_custom_host();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsConnAdvanced => {
                if !self.settings_connection_change_allowed() {
                    return Some(UiAction::None);
                }
                self.state.connection.operator = OperatorKind::Custom;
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
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsConnAuth => {
                if !self.settings_connection_change_allowed() {
                    return Some(UiAction::None);
                }
                self.state.connection.operator = OperatorKind::Custom;
                self.state.connection.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::Auth);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsConnWorld => {
                if !self.settings_connection_change_allowed() {
                    return Some(UiAction::None);
                }
                self.state.connection.operator = OperatorKind::Custom;
                self.state.connection.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::World);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsConnAssets => {
                if !self.settings_connection_change_allowed() {
                    return Some(UiAction::None);
                }
                self.state.connection.operator = OperatorKind::Custom;
                self.state.connection.custom_advanced_open = true;
                self.state
                    .focus_custom_endpoint(CustomEndpointField::Assets);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsConnRelay => {
                if !self.settings_connection_change_allowed() {
                    return Some(UiAction::None);
                }
                self.state.connection.operator = OperatorKind::Custom;
                self.state.connection.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::Relay);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::ServerOperatorToggle => {
                self.clear_settings_connection_focus();
                self.state.server_operator = !self.state.server_operator;
                if !self.state.server_operator && self.state.main_hub_tab == MainHubTab::Organizing
                {
                    self.state.main_hub_tab = MainHubTab::Participation;
                    self.state.organizing_scroll = 0.0;
                }
                let msg = if self.state.server_operator {
                    if self.state.session_shell_active() {
                        "Server Operator ON - you can Host this room now"
                    } else {
                        "Server Operator ON - Organizing unlocked (loads this PC)"
                    }
                } else {
                    "Server Operator OFF - join-only"
                };
                self.state.connection.home_status = msg.into();
                self.state.room.worlds_status = msg.into();
                self.mark_dash_chrome_dirty();
                self.mark_dash_form_dirty();
                self.rebuild();
                log::info!(
                    "server operator -> {}",
                    if self.state.server_operator {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                UiAction::ServerOperatorChanged
            }
            WidgetId::SettingsRoomId => {
                if self.state.connection.home_logged_in_as.is_some() {
                    self.state.focus_home_field(HomeField::RoomId);
                } else {
                    self.clear_settings_room_focus();
                }
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            _ => return None,
        })
    }
}
