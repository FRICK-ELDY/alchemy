//! Worlds catalog refresh, clearing, tab-match gating, and XR Worlds peer request mapping.
//!
//! Guarantees: filters catalog rows by token age tier fail-closed, keeps XR `WorldsMirror` in
//! sync on clear/miss, and re-queues XR peer requests when dash form lock cannot be pulled.
//! Non-guarantees: room join/host execution (see `enter_join.rs` / `worlds_host.rs`).

use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use crate::api::world;
use crate::scene::SharedState;
use crate::system_ui::{MainHubTab, SystemUi, WorldsPeerRequest};

use crate::surface::desktop::job::{arm_auth_job, spawn_auth_http, AuthJobOutcome};
use crate::surface::desktop::support::publish_worlds_mirror_from_ui;

/// Drop catalog + selection (logout / XR leave). Does not touch session shell flags.
/// Publishes an empty [`WorldsMirror`] so XR drops stale rows (x0124).
pub(in crate::surface::desktop) fn clear_worlds_catalog(ui: &mut SystemUi, shared: &SharedState) {
    ui.state.room.worlds_rooms.clear();
    ui.state.room.worlds_selected = None;
    ui.state.room.worlds_catalog_scroll = 0;
    ui.state.room.worlds_catalog_scroll_accum = 0.0;
    ui.state.room.worlds_status.clear();
    publish_worlds_mirror_from_ui(ui, shared);
}

/// Apply XR Worlds payloads into Desktop Dash (no SharedState). Used by unit tests + drain.
///
/// Returns `None` when the request cannot proceed (status already set on `ui`).
pub(super) fn prepare_worlds_peer_ui(
    ui: &mut SystemUi,
    req: &WorldsPeerRequest,
) -> Option<crate::system_ui::UiAction> {
    use crate::system_ui::UiAction;
    match req {
        WorldsPeerRequest::Refresh { mine_only } => {
            ui.state.room.worlds_mine_only = *mine_only;
            ui.state.main_hub_tab = if *mine_only {
                MainHubTab::Organizing
            } else {
                MainHubTab::Participation
            };
            Some(UiAction::WorldsRefresh)
        }
        WorldsPeerRequest::JoinRoom => Some(UiAction::JoinRoom),
        WorldsPeerRequest::JoinGuest { room_id } => {
            if room_id.trim().is_empty() {
                ui.state.room.worlds_status = "Select a room first".into();
                ui.rebuild();
                return None;
            }
            if !ui
                .state
                .room
                .worlds_rooms
                .iter()
                .any(|(id, ..)| id == room_id)
            {
                ui.state.room.worlds_status =
                    "Select a room first (refresh catalog if empty)".into();
                ui.rebuild();
                return None;
            }
            ui.state.room.worlds_selected = Some(room_id.clone());
            Some(UiAction::WorldsJoinGuest)
        }
        WorldsPeerRequest::HostRoom { room_id } => {
            if room_id.trim().is_empty() {
                ui.state.room.worlds_status = "Select a room to host".into();
                ui.rebuild();
                return None;
            }
            if !ui
                .state
                .room
                .worlds_rooms
                .iter()
                .any(|(id, ..)| id == room_id)
            {
                ui.state.room.worlds_status =
                    "Select a room to host (refresh catalog if empty)".into();
                ui.rebuild();
                return None;
            }
            ui.state.room.worlds_selected = Some(room_id.clone());
            Some(UiAction::WorldsHostRoom)
        }
        WorldsPeerRequest::Takeover => Some(UiAction::WorldsTakeover),
        WorldsPeerRequest::Kick { target_sub } => {
            let target = target_sub.trim();
            if target.is_empty() {
                ui.state.room_kick_status = "Enter a target sub to kick".into();
                ui.mark_dash_form_dirty();
                ui.rebuild();
                return None;
            }
            ui.state.room_kick_sub = target.to_string();
            Some(UiAction::RoomKick)
        }
    }
}

/// Map XR Worlds peer request → Desktop `UiAction`, applying XR payloads into local state.
///
/// Returns `None` when the request cannot run (missing selection / form lock); status is set.
pub(in crate::surface::desktop) fn apply_worlds_peer_request(
    ui: &mut SystemUi,
    shared: &SharedState,
    req: &WorldsPeerRequest,
) -> Option<crate::system_ui::UiAction> {
    match req {
        WorldsPeerRequest::JoinRoom => {
            // Form (`home_room_id`) must be pulled before take — lock failure re-queues.
            if !ui.force_pull_dash_form(&shared.dash) {
                log::warn!("worlds peer: defer JoinRoom — dash lock failed (re-queued)");
                if let Ok(mut q) = shared.worlds_peer_actions.lock() {
                    q.push(WorldsPeerRequest::JoinRoom);
                }
                return None;
            }
            let _ = ui.pull_dash_store(&shared.dash);
        }
        WorldsPeerRequest::HostRoom { room_id } => {
            // server_operator lives in form; force-pull so XR toggle is not lost to Desktop dirty.
            if !ui.force_pull_dash_form(&shared.dash) {
                log::warn!("worlds peer: defer HostRoom — dash lock failed (re-queued)");
                if let Ok(mut q) = shared.worlds_peer_actions.lock() {
                    q.push(WorldsPeerRequest::HostRoom {
                        room_id: room_id.clone(),
                    });
                }
                return None;
            }
            let _ = ui.pull_dash_store(&shared.dash);
        }
        WorldsPeerRequest::Takeover => {
            if !ui.force_pull_dash_form(&shared.dash) {
                log::warn!("worlds peer: defer Takeover — dash lock failed (re-queued)");
                if let Ok(mut q) = shared.worlds_peer_actions.lock() {
                    q.push(WorldsPeerRequest::Takeover);
                }
                return None;
            }
            let _ = ui.pull_dash_store(&shared.dash);
        }
        WorldsPeerRequest::JoinGuest { .. }
        | WorldsPeerRequest::Refresh { .. }
        | WorldsPeerRequest::Kick { .. } => {}
    }
    let action = prepare_worlds_peer_ui(ui, req);
    if action.is_none() {
        // Catalog miss / empty selection — keep XR mirror in sync with Desktop status.
        match req {
            WorldsPeerRequest::JoinGuest { .. } | WorldsPeerRequest::HostRoom { .. } => {
                publish_worlds_mirror_from_ui(ui, shared);
            }
            _ => {}
        }
    }
    action
}

/// `GET /rooms` used `?mine=1` iff Organizing is showing; mismatched results must not paint.
pub(super) fn worlds_list_matches_hub_tab(mine_only: bool, organizing_tab: bool) -> bool {
    mine_only == organizing_tab
}

/// Load Worlds catalog into `ui.state.room.worlds_rooms` (MainHub Participation / Dash Worlds).
pub(in crate::surface::desktop) fn start_worlds_catalog_refresh(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
) {
    if ui.state.room.tos_reconsent.is_some() {
        // x014a: keep the auth slot free for the Terms prompt (its fetch / agree run there) and
        // do not overwrite its status; the catalog reloads on the next refresh after the prompt.
        return;
    }
    let access = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let Some(access) = access else {
        ui.state.room.worlds_status = "Sign in to load Worlds".into();
        ui.rebuild();
        return;
    };
    if auth_job.is_some() {
        ui.state.room.worlds_status = "Auth busy…".into();
        ui.rebuild();
        return;
    }
    // x0080: Participation = Public active sessions; Organizing = mine (incl. dormant).
    ui.state.room.worlds_mine_only = ui.state.main_hub_tab == MainHubTab::Organizing;
    let mine = ui.state.room.worlds_mine_only;
    let shared_job = Arc::clone(shared);
    ui.state.room.worlds_status = if mine {
        "Loading my worlds…".into()
    } else {
        "Loading public sessions…".into()
    };
    publish_worlds_mirror_from_ui(ui, shared);
    ui.rebuild();
    let (tx, rx) = mpsc::channel();
    let epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        let world_url = shared_job.get_world_url();
        // x0148: second layer after world's catalog filter (fail-closed on missing claim).
        let tier = crate::api::jwt_sub::age_tier_unverified(&access);
        let result = world::list_rooms(&world_url, &access, mine)
            .map(|mut rooms| {
                world::retain_rooms_for_tier(&mut rooms, tier);
                rooms
            })
            .map_err(|e| format!("{e:#}"));
        if shared_job.auth_work_is_current(epoch) {
            let _ = tx.send(AuthJobOutcome::WorldsList {
                result,
                mine_only: mine,
            });
        }
    });
}
