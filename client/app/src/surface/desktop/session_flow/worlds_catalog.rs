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
    ui.state.room.worlds_thumbnail_uvs.clear();
    ui.state.room.worlds_selected = None;
    ui.state.room.worlds_catalog_scroll = 0;
    ui.state.room.worlds_catalog_scroll_accum = 0.0;
    ui.state.room.worlds_status.clear();
    ui.state.room.worlds_catalog_state = crate::system_ui::WorldsCatalogState::Idle;
    ui.state.room.home_resume_room = None;
    ui.state.room.federated_exhibits.clear();
    ui.state.room.federation_visit_confirm = None;
    shared.clear_federated_asset_authorities();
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
                .any(|row| &row.room_id == room_id)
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
                .any(|row| &row.room_id == room_id)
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
        ui.state.room.worlds_rooms.clear();
        ui.state.room.worlds_selected = None;
        ui.state.room.worlds_catalog_scroll = 0;
        ui.state.room.worlds_catalog_scroll_accum = 0.0;
        ui.state.room.worlds_catalog_state = crate::system_ui::WorldsCatalogState::AuthExpired;
        ui.state.room.home_resume_room = None;
        ui.state.room.federated_exhibits.clear();
        ui.state.room.federation_visit_confirm = None;
        shared.clear_federated_asset_authorities();
        ui.state.room.worlds_status = "Sign-in expired - sign in again".into();
        publish_worlds_mirror_from_ui(ui, shared);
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
    ui.state.room.worlds_catalog_state = crate::system_ui::WorldsCatalogState::Loading;
    ui.state.room.home_resume_room = None;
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
        let result = world::list_rooms(&world_url, &access, mine).map(|mut rooms| {
            world::retain_rooms_for_tier(&mut rooms, tier);
            rooms
        });
        // s-1115: fetch site A's cached federated exhibits on Participation refresh only.
        // Failure is isolated and never disrupts the local room catalog.
        let federated_exhibits = if !mine && result.is_ok() {
            match crate::api::federation::list_federated_exhibits(&world_url, &access) {
                Ok(list) => list,
                Err(err) => {
                    log::debug!("federated exhibits fetch skipped/failed: {err}");
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        // s-1116: fetch site A's approved external Assets authority allowlist (fail-closed -> []).
        let allowed_asset_authorities = if result.is_ok() {
            match crate::api::federation::list_allowed_asset_authorities(&world_url, &access) {
                Ok(list) => list,
                Err(err) => {
                    log::debug!("allowed asset authorities fetch skipped/failed: {err}");
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        if shared_job.auth_work_is_current(epoch) {
            let _ = tx.send(AuthJobOutcome::WorldsList {
                result,
                mine_only: mine,
                federated_exhibits,
                allowed_asset_authorities,
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::world::{ListRoomsError, RoomSummary};
    use crate::surface::desktop::session_flow::{poll_auth_job, RoomBindDefer};
    use crate::system_ui::{OnboardingShell, WorldsCatalogState};

    fn test_shared() -> Arc<SharedState> {
        Arc::new(SharedState::new_for_test())
    }

    fn summary(room_id: &str, visibility: &str, role_hint: &str) -> RoomSummary {
        RoomSummary {
            room_id: room_id.into(),
            visibility: visibility.into(),
            owner_sub: "owner-1".into(),
            role_hint: role_hint.into(),
            state: "active".into(),
            active_host_sub: Some("owner-1".into()),
            handover_candidate_sub: None,
            content_rating: Some("all_ages".into()),
            display_name: None,
            description: None,
            thumbnail_uri: None,
        }
    }

    #[test]
    fn s989_missing_access_token_marks_catalog_auth_expired_and_syncs_mirror() {
        let shared = test_shared();
        let mut ui = SystemUi::new();
        ui.state.connection.shell = OnboardingShell::MainHub;
        ui.state.connection.home_logged_in_as = Some("alice".into());
        ui.state.room.worlds_rooms = vec![crate::system_ui::WorldsCatalogRow::new(
            "stale-room",
            "public",
            "joinable",
            "owner-1",
        )];
        ui.state.room.worlds_selected = Some("stale-room".into());

        let mut auth_job = None;
        start_worlds_catalog_refresh(&mut ui, &shared, &mut auth_job);

        assert!(auth_job.is_none());
        assert!(ui.state.room.worlds_rooms.is_empty());
        assert!(ui.state.room.worlds_selected.is_none());
        assert_eq!(
            ui.state.room.worlds_catalog_state,
            WorldsCatalogState::AuthExpired
        );

        let mut xr = SystemUi::new();
        assert!(xr.pull_worlds_mirror(&shared));
        assert_eq!(
            xr.state.room.worlds_catalog_state,
            WorldsCatalogState::AuthExpired
        );
        assert!(xr.state.room.worlds_rooms.is_empty());
    }

    #[test]
    fn s989_worlds_list_outcomes_classify_ready_failed_and_auth_expired() {
        let shared = test_shared();
        let mut ui = SystemUi::new();
        ui.state.connection.shell = OnboardingShell::MainHub;
        ui.state.main_hub_tab = MainHubTab::Participation;
        ui.state.connection.home_logged_in_as = Some("alice".into());
        let mut affiliation_job = None;
        let mut pending = None;
        let mut painted = false;

        // 1. Multiple rooms -> Ready
        let (tx, rx) = mpsc::channel();
        let mut auth_job = None;
        let _epoch = arm_auth_job(&shared, &mut auth_job, rx);
        let _ = tx.send(AuthJobOutcome::WorldsList {
            result: Ok(vec![
                summary("r1", "public", "joinable"),
                summary("r2", "public", "owner"),
            ]),
            mine_only: false,
            federated_exhibits: Vec::new(),
            allowed_asset_authorities: Vec::new(),
        });
        poll_auth_job(
            &mut ui,
            &shared,
            &mut auth_job,
            &mut affiliation_job,
            RoomBindDefer {
                pending: &mut pending,
                painted: &mut painted,
            },
            || {},
        );
        assert_eq!(
            ui.state.room.worlds_catalog_state,
            WorldsCatalogState::Ready
        );
        assert_eq!(ui.state.room.worlds_rooms.len(), 2);

        // 2. Network/server error -> Failed + clears stale rooms
        let (tx, rx) = mpsc::channel();
        let _epoch = arm_auth_job(&shared, &mut auth_job, rx);
        let _ = tx.send(AuthJobOutcome::WorldsList {
            result: Err(ListRoomsError::Other("503 unavailable".into())),
            mine_only: false,
            federated_exhibits: Vec::new(),
            allowed_asset_authorities: Vec::new(),
        });
        poll_auth_job(
            &mut ui,
            &shared,
            &mut auth_job,
            &mut affiliation_job,
            RoomBindDefer {
                pending: &mut pending,
                painted: &mut painted,
            },
            || {},
        );
        assert_eq!(
            ui.state.room.worlds_catalog_state,
            WorldsCatalogState::Failed
        );
        assert!(ui.state.room.worlds_status.contains("503 unavailable"));
        assert!(ui.state.room.worlds_rooms.is_empty());

        // 3. HTTP 401 -> AuthExpired + clears stale rooms + mirrors to XR
        let (tx, rx) = mpsc::channel();
        let _epoch = arm_auth_job(&shared, &mut auth_job, rx);
        let _ = tx.send(AuthJobOutcome::WorldsList {
            result: Err(ListRoomsError::AuthExpired),
            mine_only: false,
            federated_exhibits: Vec::new(),
            allowed_asset_authorities: Vec::new(),
        });
        poll_auth_job(
            &mut ui,
            &shared,
            &mut auth_job,
            &mut affiliation_job,
            RoomBindDefer {
                pending: &mut pending,
                painted: &mut painted,
            },
            || {},
        );
        assert_eq!(
            ui.state.room.worlds_catalog_state,
            WorldsCatalogState::AuthExpired
        );
        assert!(ui.state.room.worlds_rooms.is_empty());

        let mut xr = SystemUi::new();
        assert!(xr.pull_worlds_mirror(&shared));
        assert_eq!(
            xr.state.room.worlds_catalog_state,
            WorldsCatalogState::AuthExpired
        );
    }
}
