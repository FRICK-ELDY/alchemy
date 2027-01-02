//! Room Leave, KeyStale Rejoin, owner Kick, and operator endpoint retarget.
//!
//! Guarantees: Leave bumps auth epoch, queues handover → Zenoh close → host stop on the
//! session worker, and refreshes the Worlds catalog; Rejoin HTTP then deferred bind;
//! operator switch clears prior cluster tokens/Zenoh (close on the session worker).
//! Non-guarantees: per-frame Waiting/stall ticks (`session_tick.rs`); mTLS reopen (`session_poll.rs`).

use std::sync::mpsc::Receiver;
use std::sync::Arc;

use crate::prefs;
use crate::prefs::operator::{endpoints_for, OperatorKind};
use crate::scene::SharedState;
use crate::system_ui::{DashTab, MainHubTab, OnboardingShell, SystemUi};

use super::logout::queue_session_leave;
use super::room_bind::{apply_join_result, JoinUiOpts, RoomBindDefer};
use super::session_tick::clear_worlds_session_shell;
use super::session_worker::{SessionAsync, SessionCmd};
use super::worlds_catalog::{clear_worlds_catalog, start_worlds_catalog_refresh};
use crate::surface::desktop::job::{discard_auth_job, AuthJobOutcome};

/// Leave the room (handover first when this client runs the local host).
pub(in crate::surface::desktop) fn worlds_leave(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    mut room_bind: RoomBindDefer<'_>,
    session: &mut SessionAsync,
) {
    // Invalidate in-flight Join/Host so Leave status is not overwritten by Auth busy.
    // #434: after Leave, re-fetch catalog (auth_job is free post-discard) so kicked /
    // ended rooms do not linger as joinable rows. Brief Auth busy is preferred over ghosts.
    let already_leaving = session.leave_in_flight || session.exit_teardown_started;
    if already_leaving {
        session.resume_enter = None;
    }
    let aborting_enter = ui.state.room.session_enter_active && !ui.state.room.worlds_in_room;
    let local_host = shared.host_supervisor.owns_local_host();
    discard_auth_job(ui, shared, auth_job);
    room_bind.clear();
    if !already_leaving {
        let handover = local_host && !aborting_enter;
        let stop_host = aborting_enter || local_host;
        let worker_holds_zenoh = session.bind_in_flight
            || session.rejoin_in_flight
            || session.reopen_in_flight
            || session.close_in_flight;
        if session.kick_in_flight {
            session.defer_leave = true;
            session.defer_leave_handover = handover;
            session.defer_leave_stop_host = stop_host;
            session.leave_in_flight = true;
        } else {
            session.invalidate();
            if worker_holds_zenoh {
                // Worker still holds Zenoh; Leave-put happens when that outcome is discarded.
                session.defer_leave = true;
                session.defer_leave_handover = handover;
                session.defer_leave_stop_host = stop_host;
                session.leave_in_flight = true;
            } else {
                // x0080: local compute host Leave must handover (or dormant) then stop host.
                // Abort mid-Create/Join: stop in-flight local host. Teardown runs on the session worker
                // so handover (≤3s), Zenoh close, and shutdown_graceful (≤10s) do not freeze paint.
                let _ = queue_session_leave(shared, zenoh, session, handover, stop_host);
            }
        }
    }
    clear_worlds_session_shell(ui);
    ui.state.connection.home_status = if aborting_enter {
        "Enter cancelled — back to Main hub".into()
    } else if local_host {
        "Left as host — session dormant".into()
    } else {
        "Left session — back to Main hub".into()
    };
    ui.state.tab = DashTab::Home;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.main_hub_tab = MainHubTab::Participation;
    ui.mark_dash_chrome_dirty();
    // Clear stale rows immediately, then replace via GET (status set by refresh helper).
    clear_worlds_catalog(ui, shared);
    start_worlds_catalog_refresh(ui, shared, auth_job);
    ui.rebuild();
}

/// KeyStale Rejoin: Leave + join HTTP on the session worker, then deferred room bus bind.
pub(in crate::surface::desktop) fn worlds_rejoin(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    mut room_bind: RoomBindDefer<'_>,
    session: &mut SessionAsync,
) {
    let room_id = shared.get_room_id().to_string();
    let (access, restore_host_inventory) = {
        let Ok(auth) = shared.auth.lock() else {
            ui.state.room.worlds_status = "Rejoin failed: auth lock".into();
            ui.rebuild();
            return;
        };
        (auth.access_token.clone(), auth.host_room_token.is_some())
    };
    if session.busy_for_new_session_op() {
        ui.state.room.worlds_status = "Session transition in progress…".into();
        ui.rebuild();
        return;
    }
    discard_auth_job(ui, shared, auth_job);
    room_bind.clear();
    session.invalidate();
    let Some(access) = access else {
        let _ = queue_session_leave(shared, zenoh, session, false, false);
        clear_worlds_session_shell(ui);
        ui.state.room.worlds_status = "Rejoin failed: not signed in".into();
        ui.state.tab = DashTab::Home;
        ui.state.connection.shell = OnboardingShell::MainHub;
        ui.state.main_hub_tab = crate::system_ui::MainHubTab::Participation;
        ui.rebuild();
        return;
    };
    if room_id.is_empty() {
        let _ = queue_session_leave(shared, zenoh, session, false, false);
        clear_worlds_session_shell(ui);
        ui.state.room.worlds_status = "Rejoin failed: no room".into();
        ui.state.tab = DashTab::Home;
        ui.state.connection.shell = OnboardingShell::MainHub;
        ui.state.main_hub_tab = crate::system_ui::MainHubTab::Participation;
        ui.rebuild();
        return;
    }
    clear_worlds_session_shell(ui);
    shared.set_room_id(std::sync::Arc::<str>::from(room_id));
    let epoch = shared.auth_work_epoch();
    session.rejoin_in_flight = true;
    let taken = zenoh.take();
    ui.state.room.worlds_status = "Rejoining…".into();
    ui.state.room.worlds_key_stale = false;
    ui.mark_dash_chrome_dirty();
    ui.rebuild();
    if let Err(SessionCmd::RejoinJoin {
        zenoh: returned, ..
    }) = session.send(SessionCmd::RejoinJoin {
        gen: session.gen,
        shared: Arc::clone(shared),
        zenoh: taken,
        access,
        restore_host_inventory,
        epoch,
    }) {
        session.rejoin_in_flight = false;
        *zenoh = returned;
        crate::leave_room(shared, zenoh);
        clear_worlds_session_shell(ui);
        ui.state.room.worlds_status = "Rejoin failed: session worker unavailable".into();
        ui.state.connection.home_status = ui.state.room.worlds_status.clone();
        ui.rebuild();
    }
}

/// Apply rejoin join HTTP result on the UI thread and schedule deferred bind on success.
pub(in crate::surface::desktop) fn apply_rejoin_join_result(
    ui: &mut SystemUi,
    room_bind: &mut RoomBindDefer<'_>,
    join: Result<(), String>,
) {
    apply_join_result(
        ui,
        room_bind.pending,
        room_bind.painted,
        join,
        JoinUiOpts {
            ok_status: "Rejoined — waiting for host frames",
            ok_log: "KeyStale rejoin ok",
            enter_waiting_shell: true,
            can_host_rescue_on_ok: false,
        },
    );
    ui.state.room.worlds_key_stale = false;
    ui.mark_dash_chrome_dirty();
    ui.rebuild();
}

/// x0105: owner kick from Room → Users (deny + rotate). Marks key stale so Rejoin refreshes Token.
pub(in crate::surface::desktop) fn room_kick(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    session: &mut SessionAsync,
) {
    if session.kick_in_flight {
        ui.state.room_kick_status = "Kick already in progress".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    if session.busy_for_new_session_op() || session.leave_in_flight {
        ui.state.room_kick_status = "Session transition in progress…".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    let target = ui.state.room_kick_sub.trim().to_string();
    if target.is_empty() {
        ui.state.room_kick_status = "Enter a target sub to kick".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    let access = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let Some(access) = access else {
        ui.state.room_kick_status = "Kick failed: not signed in".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    };
    let room_id = shared.get_room_id();
    if room_id.is_empty() {
        ui.state.room_kick_status = "Kick failed: not in a room".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
        return;
    }
    session.kick_in_flight = true;
    ui.state.room_kick_status = format!("Kicking {target}…");
    ui.mark_dash_form_dirty();
    ui.rebuild();
    if session
        .send(SessionCmd::Kick {
            gen: session.gen,
            shared: Arc::clone(shared),
            world_url: shared.get_world_url(),
            access,
            room_id: room_id.as_ref().to_string(),
            target,
        })
        .is_err()
    {
        session.kick_in_flight = false;
        ui.state.room_kick_status = "Kick failed: session worker unavailable".into();
        ui.mark_dash_form_dirty();
        ui.rebuild();
    }
}

/// Step1 / Settings Apply: retarget endpoints + drop stale Zenoh so the next join uses
/// the new cluster. When a login session exists (Settings switch · x0129), clear tokens
/// and remember-me so re-auth targets the new Auth URL (no hot-swap).
pub(in crate::surface::desktop) fn apply_operator_endpoints(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    session: &mut SessionAsync,
) {
    if ui.state.connection.operator == OperatorKind::Federation {
        return;
    }
    let had_access = shared
        .auth
        .lock()
        .ok()
        .is_some_and(|g| g.access_token.is_some());
    let custom_ep = ui.state.custom_endpoints();
    let ep = endpoints_for(
        ui.state.connection.operator,
        &ui.state.connection.custom_host,
        ui.state.connection.custom_endpoints_manual,
        &custom_ep,
    );
    shared.apply_endpoints(&ep);
    // Bump auth epoch and clear all operator/session-scoped caches so no profile, catalog,
    // inventory, room_id, permission cache, or voice policy leaks across A→B→A switches (s-965).
    shared.bump_auth_work_epoch();
    super::auth_actions::clear_operator_runtime_caches(ui, shared);
    ui.mark_dash_logic_dirty();
    ui.rebuild();
    // Drop leftover Zenoh on the session worker so Apply does not `close().wait()` on UI.
    super::session_poll::start_close_zenoh_on_worker(zenoh, session);
    shared
        .room_bus_started
        .store(false, std::sync::atomic::Ordering::SeqCst);
    if had_access {
        if let Ok(mut gate) = shared.auth.lock() {
            gate.clear_session();
        }
    }
    // Always clear persisted remember-me / vault binding on operator switch (even if signed out)
    // so the previous operator's credential never survives an A→B switch (s-965).
    let key = prefs::operator::clear_session_rmw();
    prefs::operator::delete_refresh_vault_key(key, &crate::api::refresh_vault::OsRefreshVault);
    let operator = ui.state.connection.operator;
    let custom_host = ui.state.connection.custom_host.clone();
    let custom_manual = ui.state.connection.custom_endpoints_manual;
    // RMW under prefs lock — must not resurrect a cleared refresh_vault_key.
    let (mismatch_record, expected_op) = prefs::operator::update_prefs(|prefs| {
        prefs.operator_chosen = true;
        prefs.operator = operator;
        prefs.custom_host = custom_host.clone();
        // Individual mode is Custom-only; Official must not leave the flag set (x0127).
        prefs.custom_endpoints_manual = operator == OperatorKind::Custom && custom_manual;
        prefs.apply_endpoints(&ep);
        // Recent history (x0128): Custom only; FRICK public stays a preset row.
        if operator == OperatorKind::Custom {
            let name = prefs::operator::display_name_for_connection(&custom_host, &ep);
            prefs.upsert_recent_profile(name, &ep);
        }
        // Sync active confirmed_operator_id from history for the new auth_url (never inherit old).
        prefs.sync_active_confirmed_operator_from_history(&ep.auth_url);
        let mismatch = prefs.mismatch_record_for(&ep.auth_url).cloned();
        let expected = prefs
            .expected_operator_id_for_auth_url(&ep.auth_url)
            .map(str::to_string);
        (mismatch, expected)
    });
    if let Some(rec) = mismatch_record {
        shared.assets_operator_gate.block_persisted_mismatch(
            &ep.auth_url,
            &ep.world_url,
            &ep.assets_url,
            &rec.expected_operator_id,
            &rec.observed_operator_id,
        );
        ui.state
            .connection
            .connection_status
            .set_persisted_mismatch(
                &ep.auth_url,
                &ep.world_url,
                &ep.assets_url,
                &rec.expected_operator_id,
                &rec.observed_operator_id,
            );
        ui.state.connection.home_affiliation =
            crate::api::auth::AffiliationState::OperatorMismatch {
                endpoint: rec.auth_url,
                expected_operator_id: rec.expected_operator_id,
                observed_operator_id: rec.observed_operator_id,
                observed_display_name: String::new(),
                observed_handle_domain: rec.observed_handle_domain.unwrap_or_default(),
            };
        ui.mark_dash_logic_dirty();
        ui.rebuild();
    } else {
        // s-966 / s-993 / s-1101: non-blocking pre-connect Auth + World + Assets operator probe on switch.
        // Manual login never waits on this probe; results are dropped if epoch, probe_gen,
        // status_generation, or target endpoints no longer match.
        let status_gen = ui.state.connection.connection_status.begin_probe(
            &ep.auth_url,
            &ep.world_url,
            &ep.assets_url,
            false,
        );
        spawn_connection_status_probe(
            shared,
            ep.auth_url.clone(),
            ep.world_url.clone(),
            ep.assets_url.clone(),
            expected_op,
            status_gen,
        );
        ui.mark_dash_logic_dirty();
        ui.rebuild();
    }
    ui.state.reload_connection_profiles();
    log::info!(
        "operator endpoints applied: auth={} world={} assets={} zenoh={}",
        ep.auth_url,
        ep.world_url,
        ep.assets_url,
        ep.zenoh_connect
    );
}

/// Re-run the non-blocking pre-connect Auth + World + Assets probe for the currently selected target (s-993 / s-1101).
///
/// Invalidates any earlier in-flight probe generation so delayed responses from previous attempts
/// cannot overwrite or race with this retry.
pub(in crate::surface::desktop) fn retry_connection_probe(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
) {
    if ui.state.connection.operator == OperatorKind::Federation {
        return;
    }
    shared.invalidate_pre_connect_probe();
    let ep = ui.state.current_connection_endpoints();
    let status_gen = if ui.state.connection.connection_status.matches_endpoints(
        &ep.auth_url,
        &ep.world_url,
        &ep.assets_url,
    ) && ui.state.connection.connection_status.phase
        == crate::system_ui::ConnectionPhase::Retrying
    {
        ui.state.connection.connection_status.generation
    } else {
        ui.state.connection.connection_status.begin_probe(
            &ep.auth_url,
            &ep.world_url,
            &ep.assets_url,
            true,
        )
    };
    let expected_op = prefs::operator::load()
        .expected_operator_id_for_auth_url(&ep.auth_url)
        .map(str::to_string);
    spawn_connection_status_probe(
        shared,
        ep.auth_url,
        ep.world_url,
        ep.assets_url,
        expected_op,
        status_gen,
    );
    ui.mark_dash_logic_dirty();
    ui.rebuild();
}

fn spawn_connection_status_probe(
    shared: &Arc<SharedState>,
    probe_auth: String,
    probe_world: String,
    probe_assets: String,
    expected_op: Option<String>,
    status_generation: u64,
) {
    #[cfg(not(test))]
    {
        let probe_epoch = shared.auth_work_epoch();
        let probe_gen = shared.pre_connect_probe_gen();
        let assets_gate_gen = shared.assets_operator_gate_gen();
        let probe_shared = Arc::clone(shared);
        crate::surface::desktop::job::spawn_auth_http(move || {
            let decision = crate::api::operator::verify_pre_connect(
                &probe_auth,
                &probe_world,
                &probe_assets,
                expected_op.as_deref(),
            );
            // Always update the runtime Assets Bearer gate if the 3-tuple scope/generation is still
            // current, even if manual login started in the meantime (s-1101).
            let _ = probe_shared.record_assets_operator_decision(
                assets_gate_gen,
                &probe_auth,
                &probe_world,
                &probe_assets,
                &decision,
            );
            if !probe_shared.auth_work_is_current(probe_epoch)
                || probe_shared.pre_connect_probe_gen() != probe_gen
            {
                return;
            }
            if let crate::api::operator::PreConnectDecision::Mismatch(
                crate::api::operator::PreConnectMismatch::SavedOperatorDisagree {
                    expected_operator_id,
                    observed_operator_id,
                    observed_handle_domain,
                    ..
                },
            ) = &decision
            {
                log::warn!(
                    "pre-connect probe operator_id mismatch for {probe_auth}: expected={expected_operator_id} observed={observed_operator_id}; halting auto-resend"
                );
                crate::prefs::operator::halt_auto_resend_on_mismatch(
                    &probe_auth,
                    expected_operator_id,
                    observed_operator_id,
                    Some(observed_handle_domain.as_str()),
                    &crate::api::refresh_vault::OsRefreshVault,
                );
            }
            let notice = decision.notice(&probe_auth);
            probe_shared.set_pre_connect_probe_outcome(
                probe_epoch,
                probe_gen,
                crate::scene::PreConnectProbeOutcome {
                    auth_url: probe_auth,
                    world_url: probe_world,
                    assets_url: probe_assets,
                    assets_gate_gen,
                    status_generation,
                    decision,
                    notice,
                },
            );
        });
    }
    #[cfg(test)]
    let _ = (
        shared,
        probe_auth,
        probe_world,
        probe_assets,
        expected_op,
        status_generation,
    );
}
