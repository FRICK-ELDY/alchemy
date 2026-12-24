//! Main hub, worlds catalog, inventory, scene mesh and Room-session clicks.
//!
//! Each handler returns `None` (without side effects) when `hit` is not one of its widgets, so the
//! dispatcher in `click` can try handlers in order. Exhaustiveness over `WidgetId` is not
//! compiler-checked here: an unhandled id is a no-op click.

use super::super::*;

impl SystemUi {
    pub(super) fn click_worlds(&mut self, hit: WidgetId) -> Option<UiAction> {
        Some(match hit {
            WidgetId::WorldsRefresh => UiAction::WorldsRefresh,
            // x014a: explicit consent only; the flow sends the version currently displayed.
            WidgetId::TosReconsentAgree => UiAction::TosReconsentAccept,
            WidgetId::TosReconsentClose => {
                self.state.room.tos_reconsent = None;
                self.state.tos_control_focus = None;
                let status = "Terms of Service not accepted - rooms stay locked until you agree";
                self.state.connection.home_status = status.into();
                self.state.room.worlds_status = status.into();
                self.mark_dash_chrome_dirty();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            // Catalog UI removed; filter/row ids kept for WidgetId exhaustiveness only.
            WidgetId::WorldsFilterAll | WidgetId::WorldsFilterMine => UiAction::None,
            WidgetId::WorldsCreate | WidgetId::HomeNewWorld | WidgetId::MainHubCreateWorld => {
                if !self.state.server_operator {
                    self.state.connection.home_status =
                        "Enable Server Operator in Settings to create or host".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return Some(UiAction::None);
                }
                // Mint a fresh room_id so Start creates DemoScene - do not reuse `local`
                // (existing rooms keep take-out/despawn history in world DB).
                self.state.room.home_room_id = dash::fresh_create_room_id();
                // x0148: each Create starts at the safest band; adults opt up explicitly.
                self.state.room.home_content_rating = ContentRating::AllAges;
                self.state.room.home_create_open = true;
                self.state.reset_page_scroll();
                self.state.tab = DashTab::Home;
                self.state.connection.shell = OnboardingShell::Dash;
                self.state
                    .focus_home_field(crate::system_ui::HomeField::SessionName);
                self.state.connection.home_status = format!(
                    "New room_id={} - pick access, then Start (DemoScene)",
                    self.state.room.home_room_id
                );
                self.mark_dash_chrome_dirty();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeOpenWorlds => {
                if self.block_nav_while_session("Leave session before opening Main hub") {
                    return Some(UiAction::None);
                }
                self.clear_settings_room_focus();
                self.state.room.home_create_open = false;
                self.state.tab = DashTab::Home;
                self.state.connection.shell = OnboardingShell::MainHub;
                self.state.main_hub_tab = MainHubTab::Participation;
                self.state.connection.home_status =
                    "Main hub - join a session or organize a world".into();
                self.mark_dash_chrome_dirty();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::WorldsRefresh
            }
            WidgetId::WorldsJoinGuest => UiAction::WorldsJoinGuest,
            WidgetId::WorldsHostRoom => {
                if !self.state.server_operator {
                    self.state.connection.home_status =
                        "Enable Server Operator in Settings to host".into();
                    self.state.room.worlds_status = self.state.connection.home_status.clone();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    UiAction::None
                } else {
                    UiAction::WorldsHostRoom
                }
            }
            WidgetId::WorldsHostRescue => {
                if !self.state.server_operator {
                    self.state.room.worlds_status =
                        "Enable Server Operator in Settings to host this room".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    UiAction::None
                } else {
                    UiAction::WorldsHostRescue
                }
            }
            WidgetId::WorldsTakeover => {
                if !self.state.server_operator {
                    self.state.room.worlds_status =
                        "Enable Server Operator in Settings to take over host".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    UiAction::None
                } else {
                    UiAction::WorldsTakeover
                }
            }
            WidgetId::WorldsLeave | WidgetId::SessionEnterCancel => UiAction::WorldsLeave,
            WidgetId::SessionEnterBlocker => UiAction::None,
            WidgetId::WorldsRejoin => UiAction::WorldsRejoin,
            // Catalog UI removed; row ids kept for WidgetId exhaustiveness only.
            WidgetId::WorldsRow0
            | WidgetId::WorldsRow1
            | WidgetId::WorldsRow2
            | WidgetId::WorldsRow3
            | WidgetId::WorldsRow4
            | WidgetId::WorldsRow5
            | WidgetId::WorldsRow6
            | WidgetId::WorldsRow7 => UiAction::None,
            WidgetId::InventoryRefresh => UiAction::InventoryRefresh,
            WidgetId::InventoryTakeOut => UiAction::InventoryTakeOut,
            WidgetId::InventoryPutBack => UiAction::InventoryPutBack,
            WidgetId::InventoryDespawn => UiAction::InventoryDespawn,
            WidgetId::InventoryVcsPromote => UiAction::InventoryVcsPromote,
            WidgetId::InventoryVcsBranchField => {
                self.state.focus_home_field(HomeField::VcsBranch);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::InventoryVcsMessageField => {
                self.state.focus_home_field(HomeField::VcsMessage);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::InventoryVcsCommit => UiAction::InventoryVcsCommit,
            WidgetId::InventoryVcsPush => UiAction::InventoryVcsPush,
            WidgetId::RoomSaveChanges => UiAction::RoomSaveChanges,
            WidgetId::RoomKickSubField => {
                if self.state.room_kick_ui_enabled() {
                    self.state.focus_home_field(HomeField::KickSub);
                    self.mark_dash_form_dirty();
                    self.rebuild();
                }
                UiAction::None
            }
            WidgetId::RoomKickSubmit => {
                if !self.state.room_kick_ui_enabled() {
                    return Some(UiAction::None);
                }
                if self.state.room_kick_sub.trim().is_empty() {
                    self.state.room_kick_status = "Enter a target sub to kick".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return Some(UiAction::None);
                }
                UiAction::RoomKick
            }
            WidgetId::InventoryRow0
            | WidgetId::InventoryRow1
            | WidgetId::InventoryRow2
            | WidgetId::InventoryRow3
            | WidgetId::InventoryRow4
            | WidgetId::InventoryRow5
            | WidgetId::InventoryRow6
            | WidgetId::InventoryRow7 => {
                let idx = match hit {
                    WidgetId::InventoryRow0 => 0,
                    WidgetId::InventoryRow1 => 1,
                    WidgetId::InventoryRow2 => 2,
                    WidgetId::InventoryRow3 => 3,
                    WidgetId::InventoryRow4 => 4,
                    WidgetId::InventoryRow5 => 5,
                    WidgetId::InventoryRow6 => 6,
                    WidgetId::InventoryRow7 => 7,
                    _ => 0,
                };
                if idx < self.state.inventory_nodes.len() {
                    self.state.inventory_selected = Some(idx);
                    self.state.scene_selected.clear();
                    self.rebuild();
                }
                UiAction::None
            }
            WidgetId::SceneMeshRow0
            | WidgetId::SceneMeshRow1
            | WidgetId::SceneMeshRow2
            | WidgetId::SceneMeshRow3 => {
                let idx = match hit {
                    WidgetId::SceneMeshRow0 => 0,
                    WidgetId::SceneMeshRow1 => 1,
                    WidgetId::SceneMeshRow2 => 2,
                    WidgetId::SceneMeshRow3 => 3,
                    _ => 0,
                };
                if idx < self.state.scene_meshes.len() {
                    // Toggle multi-select for put-back (x007f).
                    if let Some(pos) = self.state.scene_selected.iter().position(|&i| i == idx) {
                        self.state.scene_selected.remove(pos);
                    } else {
                        self.state.scene_selected.push(idx);
                        self.state.scene_selected.sort_unstable();
                    }
                    self.state.inventory_selected = None;
                    self.rebuild();
                }
                UiAction::None
            }
            WidgetId::MainTabParticipation => {
                let switched = self.state.main_hub_tab != MainHubTab::Participation;
                if switched {
                    self.state.organizing_scroll = 0.0;
                    self.state.clear_organizing_scrollbar_drag();
                }
                self.state.main_hub_tab = MainHubTab::Participation;
                self.state.connection.home_status = "Participation - join a public session".into();
                self.mark_dash_form_dirty();
                self.rebuild();
                // Catalog refresh only when entering Participation (Refresh button otherwise).
                if switched {
                    UiAction::WorldsRefresh
                } else {
                    UiAction::None
                }
            }
            WidgetId::MainTabOrganizing => {
                if !self.state.server_operator {
                    self.state.connection.home_status =
                        "Enable Server Operator in Settings to organize worlds".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return Some(UiAction::None);
                }
                let switched = self.state.main_hub_tab != MainHubTab::Organizing;
                if switched {
                    self.state.organizing_scroll = 0.0;
                    self.state.clear_organizing_scrollbar_drag();
                }
                self.state.main_hub_tab = MainHubTab::Organizing;
                self.state.connection.home_status = "Organizing - create or host a world".into();
                self.mark_dash_form_dirty();
                self.rebuild();
                // x0080: mine=1 catalog on enter (symmetric with Participation refresh).
                if switched {
                    UiAction::WorldsRefresh
                } else {
                    UiAction::None
                }
            }
            WidgetId::MainHubRefresh | WidgetId::MainHubRetry => UiAction::WorldsRefresh,
            WidgetId::MainHubTryGarden => {
                if self.state.session_shell_active() {
                    return Some(UiAction::None);
                }
                if self.state.open {
                    self.toggle();
                }
                UiAction::None
            }
            WidgetId::MainHubSignInAgain => {
                // Same full session reset as HomeLogout; Desktop/XR AuthLogout clears tokens and caches.
                self.state.reset_auth_to_step1_login();
                self.state.connection.home_status = "Signed out — choose where to connect".into();
                self.mark_dash_logic_dirty();
                UiAction::AuthLogout
            }
            WidgetId::MainHubResumeRoom => {
                // Explicit resume join (s-990): fail-closed unless signed in, operator confirmed,
                // pre-room, catalog is Ready, and the resume room still exists in the live catalog.
                let Some(room_id) = dash::active_resume_room(&self.state).map(str::to_string)
                else {
                    return Some(UiAction::None);
                };
                self.state.room.worlds_selected = Some(room_id);
                UiAction::WorldsJoinGuest
            }
            WidgetId::MainHubJoin => UiAction::WorldsJoinGuest,
            WidgetId::MainHubHostWorld => UiAction::WorldsHostRoom,
            WidgetId::MainPublicRow0
            | WidgetId::MainPublicRow1
            | WidgetId::MainPublicRow2
            | WidgetId::MainPublicRow3
            | WidgetId::MainPublicRow4
            | WidgetId::MainPublicRow5
            | WidgetId::MainPublicRow6
            | WidgetId::MainPublicRow7 => {
                let vis = match hit {
                    WidgetId::MainPublicRow0 => 0,
                    WidgetId::MainPublicRow1 => 1,
                    WidgetId::MainPublicRow2 => 2,
                    WidgetId::MainPublicRow3 => 3,
                    WidgetId::MainPublicRow4 => 4,
                    WidgetId::MainPublicRow5 => 5,
                    WidgetId::MainPublicRow6 => 6,
                    WidgetId::MainPublicRow7 => 7,
                    _ => 0,
                };
                let list_h = self.state.worlds_catalog_list_h();
                let visible = DashState::worlds_catalog_visible_rows(list_h);
                let max_scroll = self.state.room.worlds_rooms.len().saturating_sub(visible);
                let start = self.state.room.worlds_catalog_scroll.min(max_scroll);
                let idx = start + vis;
                if let Some(row) = self.state.room.worlds_rooms.get(idx) {
                    self.state.room.worlds_selected = Some(row.room_id.clone());
                    self.rebuild();
                }
                UiAction::None
            }
            WidgetId::MainMyWorldRow0
            | WidgetId::MainMyWorldRow1
            | WidgetId::MainMyWorldRow2
            | WidgetId::MainMyWorldRow3
            | WidgetId::MainMyWorldRow4
            | WidgetId::MainMyWorldRow5
            | WidgetId::MainMyWorldRow6
            | WidgetId::MainMyWorldRow7 => {
                let vis = match hit {
                    WidgetId::MainMyWorldRow0 => 0,
                    WidgetId::MainMyWorldRow1 => 1,
                    WidgetId::MainMyWorldRow2 => 2,
                    WidgetId::MainMyWorldRow3 => 3,
                    WidgetId::MainMyWorldRow4 => 4,
                    WidgetId::MainMyWorldRow5 => 5,
                    WidgetId::MainMyWorldRow6 => 6,
                    WidgetId::MainMyWorldRow7 => 7,
                    _ => 0,
                };
                let visible = DashState::WORLDS_ORGANIZING_VISIBLE_ROWS;
                let max_scroll = self.state.room.worlds_rooms.len().saturating_sub(visible);
                let start = self.state.room.worlds_catalog_scroll.min(max_scroll);
                let idx = start + vis;
                if let Some(row) = self.state.room.worlds_rooms.get(idx) {
                    self.state.room.worlds_selected = Some(row.room_id.clone());
                    self.rebuild();
                }
                UiAction::None
            }
            WidgetId::MainHubFedRow0
            | WidgetId::MainHubFedRow1
            | WidgetId::MainHubFedRow2
            | WidgetId::MainHubFedRow3 => {
                let idx = match hit {
                    WidgetId::MainHubFedRow0 => 0,
                    WidgetId::MainHubFedRow1 => 1,
                    WidgetId::MainHubFedRow2 => 2,
                    WidgetId::MainHubFedRow3 => 3,
                    _ => 0,
                };
                if let Some(exhibit) = self.state.room.federated_exhibits.get(idx).cloned() {
                    self.state.room.federation_visit_confirm = Some(exhibit);
                    self.rebuild();
                }
                UiAction::None
            }
            WidgetId::FederationVisitCancel | WidgetId::FederationVisitBlocker => {
                if self.state.room.federation_visit_confirm.take().is_some() {
                    self.rebuild();
                }
                UiAction::None
            }
            WidgetId::FederationVisitConfirm => {
                let Some(exhibit) = self.state.room.federation_visit_confirm.take() else {
                    return Some(UiAction::None);
                };
                self.switch_to_federated_exhibit(exhibit)
            }
            _ => return None,
        })
    }
}
