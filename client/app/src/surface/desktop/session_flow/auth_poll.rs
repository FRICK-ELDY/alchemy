//! Non-blocking auth worker polling and outcome application on the UI thread.
//!
//! Guarantees: drains `EnterProgress` without disarming the job, filters stale outcomes by
//! `auth_work_epoch`, routes Inventory outcomes to `inventory_flow`, and triggers Worlds catalog
//! refresh after login/register/failed enter or tab race.
//! Non-guarantees: spawning HTTP workers (see `auth_actions`, `enter_join`, `worlds_host`).

use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;

use crate::scene::SharedState;
use crate::system_ui::{MainHubTab, OnboardingShell, SystemUi};

use super::affiliation_fetch::{poll_affiliation_job, start_affiliation_fetch, AffiliationJob};
use super::auth_actions::{
    apply_register_field_error, persist_session_prefs, sync_viewer_age_tier,
};
use super::boot_restore::poll_boot_restore;
use super::room_bind::{apply_join_result, apply_start_session_result, JoinUiOpts, RoomBindDefer};
use super::worlds_catalog::{
    clear_worlds_catalog, start_worlds_catalog_refresh, worlds_list_matches_hub_tab,
};
use crate::surface::desktop::inventory_flow::apply_inventory_job_outcome;
use crate::surface::desktop::job::AuthJobOutcome;
use crate::surface::desktop::support::publish_worlds_mirror_from_ui;
use crate::surface::desktop::tos_flow;

/// Non-blocking poll of Auth worker (x002e). Safe to call every frame.
/// Drains `EnterProgress` without clearing the job; finals clear it.
pub(in crate::surface::desktop) fn poll_auth_job(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    affiliation_job: &mut Option<AffiliationJob>,
    room_bind: RoomBindDefer<'_>,
    on_boot_restore_to_home: impl FnOnce(),
) {
    // Poll async boot Remember Me restore (s-974) before affiliation / manual notice slots.
    poll_boot_restore(
        ui,
        shared,
        auth_job,
        affiliation_job,
        on_boot_restore_to_home,
    );
    // Poll `/me` affiliation fetch independently of the main auth_job slot (s-964).
    poll_affiliation_job(ui, shared, affiliation_job);
    // Poll non-blocking pre-connect operator verification outcome (s-966 / s-993 / s-1101; never blocks manual login).
    if ui.state.connection.home_logged_in_as.is_none() {
        if let Some(outcome) = shared.take_pre_connect_probe_outcome_if_current() {
            let _ = shared.record_assets_operator_decision(
                outcome.assets_gate_gen,
                &outcome.auth_url,
                &outcome.world_url,
                &outcome.assets_url,
                &outcome.decision,
            );
            if ui.state.connection.connection_status.apply_decision(
                outcome.status_generation,
                &outcome.auth_url,
                &outcome.world_url,
                &outcome.assets_url,
                &outcome.decision,
            ) {
                if auth_job.is_none() {
                    if let Some(notice) = outcome.notice {
                        let mut forced_mismatch = false;
                        if let Some(aff) = notice.affiliation_override {
                            let is_mismatch = matches!(
                                aff,
                                crate::api::auth::AffiliationState::OperatorMismatch { .. }
                            );
                            ui.state.connection.home_affiliation = aff;
                            if is_mismatch {
                                ui.state.clear_gateway_prefs_modal();
                                ui.state.connection.shell = OnboardingShell::Step1Operator;
                                forced_mismatch = true;
                            }
                        }
                        if forced_mismatch
                            || (ui.state.connection.home_field_error.is_none()
                                && crate::system_ui::is_replaceable_home_status(
                                    &ui.state.connection.home_status,
                                ))
                        {
                            ui.state.connection.home_status = notice.status_line;
                        }
                    }
                }
                ui.mark_dash_logic_dirty();
                ui.rebuild();
            }
        }
    }
    // x014a: a prompt must not outlive its signed-in user, whatever the auth slot is doing.
    tos_flow::drop_prompt_if_signed_out(ui);
    let Some((epoch, _)) = auth_job.as_ref() else {
        // Idle slot: x014a Terms prompt upkeep (orphan recovery + Terms fetch).
        tos_flow::tick_idle(ui, shared, auth_job);
        return;
    };
    if !shared.auth_work_is_current(*epoch) {
        // Logout / Leave discarded this generation — drop without UI noise.
        *auth_job = None;
        return;
    }
    let epoch = *epoch;
    loop {
        let Some((_, rx)) = auth_job.as_ref() else {
            return;
        };
        let next = match rx.try_recv() {
            Ok(outcome) => Ok(outcome),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(()),
        };
        match next {
            Err(()) => {
                *auth_job = None;
                if ui.state.room.session_enter_active {
                    ui.state.end_session_enter();
                }
                if ui.state.room.worlds_catalog_state
                    == crate::system_ui::WorldsCatalogState::Loading
                {
                    ui.state.room.worlds_catalog_state =
                        crate::system_ui::WorldsCatalogState::Failed;
                    ui.state.room.home_resume_room = None;
                    ui.state.room.worlds_status = "Catalog failed: worker disconnected".into();
                    publish_worlds_mirror_from_ui(ui, shared);
                }
                ui.state.connection.home_status = "Auth worker disconnected".into();
                ui.mark_dash_form_dirty();
                ui.rebuild();
                log::warn!("auth worker disconnected before result");
                return;
            }
            Ok(AuthJobOutcome::EnterProgress {
                progress,
                title,
                log,
            }) => {
                if !shared.auth_work_is_current(epoch) {
                    *auth_job = None;
                    return;
                }
                ui.state
                    .apply_session_enter_progress(progress, &title, &log);
                // Mirror folded enter title (not raw job text) so status stays Tier1 (#330).
                if !title.is_empty() {
                    ui.state.mirror_session_enter_title_to_status();
                }
                ui.mark_dash_chrome_dirty();
                ui.rebuild();
                // Keep draining progress / possible final in the same frame.
            }
            Ok(outcome) if outcome.is_inventory_outcome() => {
                if !shared.auth_work_is_current(epoch) {
                    *auth_job = None;
                    return;
                }
                let clear_job = !outcome.is_mid_flight_progress();
                apply_inventory_job_outcome(ui, shared, outcome);
                if clear_job {
                    *auth_job = None;
                    return;
                }
            }
            Ok(outcome) => {
                if !shared.auth_work_is_current(epoch) {
                    *auth_job = None;
                    return;
                }
                let refresh_main_hub = matches!(
                    &outcome,
                    AuthJobOutcome::LoginOk { .. } | AuthJobOutcome::RegisterOk { .. }
                );
                // #434: failed Start/Join lands on hub with a stale worlds_rooms snapshot.
                let refresh_after_enter_attempt = matches!(
                    &outcome,
                    AuthJobOutcome::StartSession { .. } | AuthJobOutcome::JoinRoom { .. }
                );
                let worlds_list_mine = match &outcome {
                    AuthJobOutcome::WorldsList { mine_only, .. } => Some(*mine_only),
                    _ => None,
                };
                *auth_job = None;
                apply_auth_outcome(ui, shared, room_bind, outcome);
                if refresh_main_hub {
                    start_affiliation_fetch(ui, shared, affiliation_job);
                }
                let refresh_hub = refresh_main_hub
                    || (refresh_after_enter_attempt && !ui.state.session_shell_active());
                if refresh_hub {
                    start_worlds_catalog_refresh(ui, shared, auth_job);
                } else if let Some(mine_only) = worlds_list_mine {
                    // Tab switched while GET was in flight — drop mismatched payload (already
                    // ignored in apply) and load the list for the tab now visible.
                    let organizing =
                        ui.state.main_hub_tab == crate::system_ui::MainHubTab::Organizing;
                    if !worlds_list_matches_hub_tab(mine_only, organizing) {
                        start_worlds_catalog_refresh(ui, shared, auth_job);
                    }
                }
                return;
            }
        }
    }
}

pub(super) fn apply_auth_outcome(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    room_bind: RoomBindDefer<'_>,
    outcome: AuthJobOutcome,
) {
    if outcome.is_mid_flight_progress() || outcome.is_inventory_outcome() {
        // EnterProgress: poll_auth_job. Inventory*: inventory_flow via poll_auth_job.
        return;
    }
    match outcome {
        AuthJobOutcome::EnterProgress { .. }
        | AuthJobOutcome::InventoryTakeOutProgress { .. }
        | AuthJobOutcome::InventoryTakeOutDone { .. }
        | AuthJobOutcome::InventoryVcsDone { .. } => {}
        AuthJobOutcome::TosInfo(result) => tos_flow::apply_info(ui, result),
        AuthJobOutcome::TosAccepted(result) => tos_flow::apply_accepted(ui, result),
        AuthJobOutcome::LoginOk { username } => {
            ui.state.room.tos_reconsent = None; // a new sign-in is a new account / consent context
            persist_session_prefs(ui, shared, &username);
            ui.state.connection.home_logged_in_as = Some(username);
            ui.state.connection.connection_status.clear();
            sync_viewer_age_tier(ui, shared);
            ui.state.connection.home_password.clear();
            ui.state.connection.home_password_confirm.clear();
            ui.state.room.home_create_open = false;
            ui.state.clear_home_field_error();
            ui.state.clear_gateway_prefs_modal();
            ui.state.connection.shell = OnboardingShell::MainHub;
            ui.state.main_hub_tab = crate::system_ui::MainHubTab::Participation;
            ui.state.connection.home_status = "Signed in — join a public session".into();
            ui.mark_dash_logic_dirty();
            ui.rebuild();
            log::info!("auth login ok (no auto-join)");
        }
        AuthJobOutcome::RegisterOk {
            username,
            email_verified,
        } => {
            ui.state.room.tos_reconsent = None;
            persist_session_prefs(ui, shared, &username);
            ui.state.connection.home_logged_in_as = Some(username);
            ui.state.connection.connection_status.clear();
            sync_viewer_age_tier(ui, shared);
            ui.state.connection.home_password.clear();
            ui.state.connection.home_password_confirm.clear();
            ui.state.room.home_create_open = false;
            ui.state.clear_home_field_error();
            ui.state.clear_gateway_prefs_modal();
            ui.state.connection.shell = OnboardingShell::MainHub;
            ui.state.main_hub_tab = crate::system_ui::MainHubTab::Participation;
            ui.state.connection.home_status = if email_verified {
                "Account created — join a public session".into()
            } else {
                "Account created — check your email to verify, then join a public session".into()
            };
            ui.mark_dash_logic_dirty();
            ui.rebuild();
            log::info!("auth register ok (no auto-join, email_verified={email_verified})");
        }
        AuthJobOutcome::LoginFailed(err) => {
            ui.state.connection.home_status = format!("Login failed: {err}");
            ui.state.clear_home_field_error();
            ui.mark_dash_form_dirty();
            ui.rebuild();
            log::warn!("login failed: {err}");
        }
        AuthJobOutcome::RegisterFailed { message, field_key } => {
            ui.state.connection.home_status = format!("Register failed: {message}");
            apply_register_field_error(ui, &message, field_key.as_deref());
            ui.mark_dash_form_dirty();
            ui.rebuild();
            log::warn!("register failed: {message}");
        }
        AuthJobOutcome::StartSession { visibility, join } => {
            apply_start_session_result(
                ui,
                shared,
                room_bind.pending,
                room_bind.painted,
                visibility,
                join,
            );
        }
        AuthJobOutcome::JoinRoom {
            result,
            enter_waiting_shell,
            can_host_rescue_on_ok,
        } => {
            apply_join_result(
                ui,
                room_bind.pending,
                room_bind.painted,
                result,
                JoinUiOpts {
                    ok_status: "Joined — waiting for host if space is still empty",
                    ok_log: "join room ok",
                    enter_waiting_shell,
                    can_host_rescue_on_ok,
                },
            );
        }
        AuthJobOutcome::WorldsList {
            result,
            mine_only,
            federated_exhibits,
            allowed_asset_authorities,
        } => {
            // Stale completion after logout / account switch — drop payload.
            if ui.state.connection.home_logged_in_as.is_none() {
                clear_worlds_catalog(ui, shared);
                ui.mark_dash_logic_dirty();
                ui.rebuild();
                return;
            }
            let organizing = ui.state.main_hub_tab == MainHubTab::Organizing;
            if !worlds_list_matches_hub_tab(mine_only, organizing) {
                // Mismatched tab (Participation ↔ Organizing race). poll_auth_job re-refreshes.
                return;
            }
            ui.state.room.worlds_mine_only = mine_only;
            match result {
                Ok(rooms) => {
                    ui.state.room.worlds_rooms = rooms
                        .into_iter()
                        .map(crate::system_ui::WorldsCatalogRow::from_summary)
                        .collect();
                    if !mine_only {
                        ui.state.room.federated_exhibits = federated_exhibits;
                    }
                    shared.set_federated_asset_authorities(allowed_asset_authorities);
                    if ui.state.room.worlds_in_room {
                        let cur_room = shared.get_room_id();
                        if let Some(owner_sub) = ui
                            .state
                            .room
                            .worlds_rooms
                            .iter()
                            .find(|row| row.room_id.as_str() == cur_room.as_ref())
                            .map(|row| row.owner_sub.trim())
                            .filter(|s| !s.is_empty())
                        {
                            let mut auth = shared.auth.lock().unwrap_or_else(|e| e.into_inner());
                            auth.set_room_owner_sub(Some(owner_sub.to_string()));
                        }
                    }
                    if let Some(sel) = ui.state.room.worlds_selected.as_ref() {
                        if !ui
                            .state
                            .room
                            .worlds_rooms
                            .iter()
                            .any(|row| &row.room_id == sel)
                        {
                            ui.state.room.worlds_selected = None;
                        }
                    }
                    ui.state.room.worlds_catalog_state =
                        crate::system_ui::WorldsCatalogState::Ready;
                    ui.state.room.worlds_status =
                        format!("{} visible room(s)", ui.state.room.worlds_rooms.len());
                    super::resume::refresh_home_resume_room(ui, shared);
                    ui.state.clamp_worlds_catalog_scroll();
                    publish_worlds_mirror_from_ui(ui, shared);
                    ui.mark_dash_logic_dirty();
                    ui.rebuild();
                }
                Err(crate::api::world::ListRoomsError::AuthExpired) => {
                    // #434 / s-989: drop prior rows and mark auth expired so Home offers sign-in.
                    ui.state.room.worlds_rooms.clear();
                    ui.state.room.worlds_selected = None;
                    ui.state.room.worlds_catalog_scroll = 0;
                    ui.state.room.worlds_catalog_scroll_accum = 0.0;
                    ui.state.room.worlds_catalog_state =
                        crate::system_ui::WorldsCatalogState::AuthExpired;
                    ui.state.room.home_resume_room = None;
                    ui.state.room.federated_exhibits.clear();
                    ui.state.room.federation_visit_confirm = None;
                    shared.clear_federated_asset_authorities();
                    ui.state.room.worlds_status = "Sign-in expired - sign in again".into();
                    publish_worlds_mirror_from_ui(ui, shared);
                    ui.mark_dash_logic_dirty();
                    ui.rebuild();
                    log::warn!("worlds catalog rejected: sign-in expired (401)");
                }
                Err(crate::api::world::ListRoomsError::Other(err)) => {
                    // #434: do not keep prior rows after a failed GET (ghost join targets).
                    ui.state.room.worlds_rooms.clear();
                    ui.state.room.worlds_selected = None;
                    ui.state.room.worlds_catalog_scroll = 0;
                    ui.state.room.worlds_catalog_scroll_accum = 0.0;
                    ui.state.room.worlds_catalog_state =
                        crate::system_ui::WorldsCatalogState::Failed;
                    ui.state.room.home_resume_room = None;
                    ui.state.room.federated_exhibits.clear();
                    ui.state.room.federation_visit_confirm = None;
                    shared.clear_federated_asset_authorities();
                    ui.state.room.worlds_status = format!("Catalog failed: {err}");
                    publish_worlds_mirror_from_ui(ui, shared);
                    ui.mark_dash_logic_dirty();
                    ui.rebuild();
                    log::warn!("worlds catalog failed: {err}");
                }
            }
        }
    }
}
