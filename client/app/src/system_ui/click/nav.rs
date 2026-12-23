//! Navigation clicks: bottom tabs + top Settings gear, Room sub-tabs, speaker shortcut, exit.
//!
//! Each handler returns `None` (without side effects) when `hit` is not one of its widgets, so the
//! dispatcher in `click` can try handlers in order. Exhaustiveness over `WidgetId` is not
//! compiler-checked here: an unhandled id is a no-op click.

use super::super::*;

impl SystemUi {
    pub(super) fn click_nav(&mut self, hit: WidgetId) -> Option<UiAction> {
        if matches!(
            hit,
            WidgetId::TabHome
                | WidgetId::TabInventory
                | WidgetId::TabRoom
                | WidgetId::TabSettings
                | WidgetId::TabWorlds
                | WidgetId::TabExit
                | WidgetId::Volume
        ) {
            self.state.mic_mode_menu_open = false;
        }
        Some(match hit {
            // Retired from top chrome (x0140); keep arm for exhaustiveness.
            WidgetId::CloseSession => UiAction::None,
            // Server / Sign in: bottom nav + top Settings gear stay non-interactive; Exit only.
            WidgetId::TabHome
            | WidgetId::TabInventory
            | WidgetId::TabRoom
            | WidgetId::TabSettings
            | WidgetId::TabWorlds
                if self.state.connection.shell.locks_nav_tabs() =>
            {
                UiAction::None
            }
            WidgetId::TabExit => {
                self.clear_settings_room_focus();
                self.state.clear_settings_scrollbar_drag();
                self.state.clear_organizing_scrollbar_drag();
                self.state.clear_auth_scrollbar_drag();
                self.state.auth_control_focus = None;
                self.state.connection.shell = OnboardingShell::Dash;
                self.state.tab = DashTab::Exit;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::TabSettings => {
                // Allowed during session so Server Operator can be enabled for Host Rescue.
                self.state.connection.shell = OnboardingShell::Dash;
                self.state.tab = DashTab::Settings;
                self.state.settings_scroll = 0.0;
                self.state.clear_settings_scrollbar_drag();
                self.state.clear_organizing_scrollbar_drag();
                self.state.clear_auth_scrollbar_drag();
                self.state.auth_control_focus = None;
                // Connection profile list + Current summary (x0129) share prefs with Step1.
                self.state.reload_connection_profiles();
                self.mark_dash_chrome_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::TabWorlds => {
                // Worlds bottom tab removed - route to MainHub catalog (not during session).
                self.state.clear_settings_scrollbar_drag();
                self.state.clear_organizing_scrollbar_drag();
                self.state.clear_auth_scrollbar_drag();
                self.state.auth_control_focus = None;
                if self.block_nav_while_session("Leave session before opening Main hub") {
                    return Some(UiAction::None);
                }
                self.clear_settings_room_focus();
                self.state.room.home_create_open = false;
                self.state.connection.shell = OnboardingShell::MainHub;
                self.state.tab = DashTab::Home;
                self.state.main_hub_tab = MainHubTab::Participation;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                UiAction::WorldsRefresh
            }
            WidgetId::TabInventory => {
                self.state.clear_settings_scrollbar_drag();
                self.state.clear_organizing_scrollbar_drag();
                self.state.clear_auth_scrollbar_drag();
                self.state.auth_control_focus = None;
                if self.block_nav_while_session("Inventory is available when Live (x007f)") {
                    return Some(UiAction::None);
                }
                self.clear_settings_room_focus();
                self.state.connection.shell = OnboardingShell::Dash;
                self.state.tab = DashTab::Inventory;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                // Desktop loads Drive list + scene meshes on open (#431).
                UiAction::InventoryOpen
            }
            WidgetId::TabRoom => {
                self.state.clear_settings_scrollbar_drag();
                self.state.clear_organizing_scrollbar_drag();
                if !self.state.room_tab_allowed() {
                    self.state.room.worlds_status = "Join a room to open Room".into();
                    self.state.connection.home_status = "Join a room to open Room".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return Some(UiAction::None);
                }
                self.clear_settings_room_focus();
                self.state.connection.shell = OnboardingShell::Dash;
                self.state.tab = DashTab::Room;
                // Always land on Session sub so Leave / host CTA are visible.
                self.state.room_sub_tab = RoomSubTab::Settings;
                self.state.reset_page_scroll();
                self.mark_dash_chrome_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::RoomSubSettings => {
                self.state.room_sub_tab = RoomSubTab::Settings;
                self.state.reset_page_scroll();
                self.rebuild();
                UiAction::None
            }
            WidgetId::RoomSubUsers => {
                self.state.room_sub_tab = RoomSubTab::Users;
                self.state.reset_page_scroll();
                self.rebuild();
                UiAction::None
            }
            WidgetId::RoomSubPermissions => {
                self.state.room_sub_tab = RoomSubTab::Permissions;
                self.state.reset_page_scroll();
                self.rebuild();
                UiAction::None
            }
            WidgetId::RoomSubVoice => {
                self.state.room_sub_tab = RoomSubTab::Voice;
                self.state.reset_page_scroll();
                self.rebuild();
                UiAction::None
            }
            #[cfg(feature = "ai-experimental")]
            WidgetId::RoomSubAi => {
                self.state.room_sub_tab = RoomSubTab::Ai;
                self.state.reset_page_scroll();
                self.rebuild();
                UiAction::None
            }
            #[cfg(feature = "ai-experimental")]
            WidgetId::RoomAiToggleConsent => UiAction::RoomAiToggleConsent,
            #[cfg(feature = "ai-experimental")]
            WidgetId::RoomAiPreview => UiAction::RoomAiPreview,
            #[cfg(feature = "ai-experimental")]
            WidgetId::RoomAiConfirmSend => UiAction::RoomAiConfirmSend,
            #[cfg(feature = "ai-experimental")]
            WidgetId::RoomAiSetBoxRowAnchor => UiAction::RoomAiSetBoxRowAnchor,
            #[cfg(feature = "ai-experimental")]
            WidgetId::RoomAiPreviewBoxRow => UiAction::RoomAiPreviewBoxRow,
            #[cfg(feature = "ai-experimental")]
            WidgetId::RoomAiApproveBoxRow => UiAction::RoomAiApproveBoxRow,
            #[cfg(feature = "ai-experimental")]
            WidgetId::RoomAiDiscardBoxRow => UiAction::RoomAiDiscardBoxRow,
            // Chrome speaker icon: shortcut to Room → Voice (volume / personal space live there).
            WidgetId::Volume => {
                self.state.clear_settings_scrollbar_drag();
                self.state.clear_organizing_scrollbar_drag();
                if !self.state.room_tab_allowed() {
                    self.state.room.worlds_status = "Join a room to open Voice".into();
                    self.state.connection.home_status = "Join a room to open Voice".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return Some(UiAction::None);
                }
                self.clear_settings_room_focus();
                self.state.connection.shell = OnboardingShell::Dash;
                self.state.tab = DashTab::Room;
                self.state.room_sub_tab = RoomSubTab::Voice;
                self.state.reset_page_scroll();
                self.mark_dash_chrome_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::TabHome => {
                self.clear_settings_room_focus();
                self.state.clear_settings_scrollbar_drag();
                self.state.clear_organizing_scrollbar_drag();
                // In-room: stay on Dash Home (hint to use Room tab); do not open MainHub.
                if self.state.session_shell_active() {
                    self.state.connection.shell = OnboardingShell::Dash;
                    self.state.tab = DashTab::Home;
                    self.mark_dash_chrome_dirty();
                    self.rebuild();
                    return Some(UiAction::None);
                }
                // XR: Desktop still in session - do not push MainHub into shared chrome.
                if self.block_nav_while_session("Leave session before opening Main hub") {
                    return Some(UiAction::None);
                }
                if self.state.connection.home_logged_in_as.is_some()
                    && !self.state.room.home_create_open
                {
                    let already_hub = self.state.connection.shell == OnboardingShell::MainHub;
                    self.state.connection.shell = OnboardingShell::MainHub;
                    self.state.tab = DashTab::Home;
                    self.mark_dash_chrome_dirty();
                    self.rebuild();
                    // Refresh catalog only when entering hub, not on every Home re-click.
                    if already_hub {
                        UiAction::None
                    } else {
                        UiAction::WorldsRefresh
                    }
                } else {
                    self.state.connection.shell = OnboardingShell::Dash;
                    self.state.tab = DashTab::Home;
                    self.mark_dash_chrome_dirty();
                    self.rebuild();
                    UiAction::None
                }
            }
            WidgetId::ExitClientOnly => UiAction::ExitClientOnly,
            WidgetId::ExitClientAndHost => UiAction::ExitClientAndHost,
            _ => return None,
        })
    }
}
