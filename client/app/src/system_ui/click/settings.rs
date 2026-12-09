//! Settings clicks: connection profile, laser / turn / hotswitch, operator, hierarchy.
//!
//! Each handler returns `None` (without side effects) when `hit` is not one of its widgets, so the
//! dispatcher in `click` can try handlers in order. Exhaustiveness over `WidgetId` is not
//! compiler-checked here: an unhandled id is a no-op click.

use super::super::*;

impl SystemUi {
    pub(super) fn click_settings(&mut self, hit: WidgetId) -> Option<UiAction> {
        Some(match hit {
            WidgetId::SettingsCatLocomotion
            | WidgetId::SettingsCatLaser
            | WidgetId::SettingsCatVoice
            | WidgetId::SettingsCatConnection
            | WidgetId::SettingsCatServerOperator
            | WidgetId::SettingsCatSafety
            | WidgetId::SettingsCatDebug => {
                let cat = match hit {
                    WidgetId::SettingsCatLocomotion => SettingsCategory::Locomotion,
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
                self.state.cleartext_remote_pending = None;
                self.state.settings_category = cat;
                self.state.settings_scroll = 0.0;
                self.state.clear_settings_scrollbar_drag();
                self.rebuild();
                UiAction::None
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
            WidgetId::OrganizingScrollUp => {
                // Same path as wheel: body scroll, then My worlds row page at the end.
                let _ = self.scroll_organizing_with_row_fallback(-48.0);
                self.rebuild();
                UiAction::None
            }
            WidgetId::OrganizingScrollDown => {
                let _ = self.scroll_organizing_with_row_fallback(48.0);
                self.rebuild();
                UiAction::None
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
                self.state.operator = OperatorKind::Custom;
                self.apply_settings_connection_profile()
            }
            WidgetId::SettingsConnHost => {
                if !self.settings_connection_change_allowed() {
                    return Some(UiAction::None);
                }
                self.state.operator = OperatorKind::Custom;
                self.state.focus_custom_host();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsConnAdvanced => {
                if !self.settings_connection_change_allowed() {
                    return Some(UiAction::None);
                }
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
            WidgetId::SettingsConnAuth => {
                if !self.settings_connection_change_allowed() {
                    return Some(UiAction::None);
                }
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::Auth);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsConnWorld => {
                if !self.settings_connection_change_allowed() {
                    return Some(UiAction::None);
                }
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::World);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsConnAssets => {
                if !self.settings_connection_change_allowed() {
                    return Some(UiAction::None);
                }
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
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
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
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
                self.state.home_status = msg.into();
                self.state.worlds_status = msg.into();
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
                if self.state.home_logged_in_as.is_some() {
                    self.state.focus_home_field(HomeField::RoomId);
                } else {
                    self.clear_settings_room_focus();
                }
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HierarchyScrollUp => {
                self.clear_settings_connection_focus();
                self.state.hierarchy_scroll = self.state.hierarchy_scroll.saturating_sub(1);
                // Surface: pull_hierarchy + pull_epoch_xray -> rebuild.
                UiAction::HierarchyRelayout
            }
            WidgetId::HierarchyScrollDown => {
                self.clear_settings_connection_focus();
                self.state.hierarchy_scroll = self.state.hierarchy_scroll.saturating_add(1);
                UiAction::HierarchyRelayout
            }
            WidgetId::HierarchyCollapse => {
                self.clear_settings_connection_focus();
                let Some(row) = self.state.hierarchy_selected else {
                    return Some(UiAction::None);
                };
                let has_children = self
                    .state
                    .hierarchy_rows
                    .iter()
                    .find(|r| r.row_id == row)
                    .is_some_and(|r| r.has_children);
                if !has_children {
                    return Some(UiAction::None);
                }
                UiAction::HierarchyCollapseToggle(row)
            }
            WidgetId::HierarchyRow0
            | WidgetId::HierarchyRow1
            | WidgetId::HierarchyRow2
            | WidgetId::HierarchyRow3
            | WidgetId::HierarchyRow4
            | WidgetId::HierarchyRow5
            | WidgetId::HierarchyRow6
            | WidgetId::HierarchyRow7 => {
                self.clear_settings_connection_focus();
                let idx = match hit {
                    WidgetId::HierarchyRow0 => 0,
                    WidgetId::HierarchyRow1 => 1,
                    WidgetId::HierarchyRow2 => 2,
                    WidgetId::HierarchyRow3 => 3,
                    WidgetId::HierarchyRow4 => 4,
                    WidgetId::HierarchyRow5 => 5,
                    WidgetId::HierarchyRow6 => 6,
                    WidgetId::HierarchyRow7 => 7,
                    _ => 0,
                };
                if let Some(row) = self.state.hierarchy_rows.get(idx) {
                    self.state.hierarchy_selected = Some(row.row_id);
                    UiAction::HierarchyRelayout
                } else {
                    UiAction::None
                }
            }
            _ => return None,
        })
    }
}
