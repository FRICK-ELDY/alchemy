//! Room Leave, KeyStale Rejoin, owner Kick, operator endpoint retarget, and mTLS/Zenoh reopen.
//!
//! Guarantees: Leave bumps auth epoch, hands over local host before closing Zenoh, and refreshes
//! the Worlds catalog; Rejoin leaves and re-binds cleanly; operator endpoint switch clears prior
//! cluster tokens/Zenoh; `poll_mtls_reopen` reopens rotated or closed joined sessions.
//! Non-guarantees: per-frame Waiting/stall ticks (see `session_tick.rs`).

use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use crate::api::world;
use crate::prefs;
use crate::prefs::operator::{endpoints_for, OperatorKind};
use crate::room::install_host_inventory_token;
use crate::scene::SharedState;
use crate::system_ui::{DashTab, MainHubTab, OnboardingShell, SystemUi};
use crate::{bind_room_after_join, close_zenoh, join_room_with_access, leave_room};

use super::room_bind::{apply_join_result, JoinUiOpts, RoomBindDefer};
use super::session_tick::clear_worlds_session_shell;
use super::worlds_catalog::{clear_worlds_catalog, start_worlds_catalog_refresh};
use super::worlds_host::maybe_handover_before_leave;
use crate::surface::desktop::job::{discard_auth_job, AuthJobOutcome};
use crate::surface::desktop::support::stop_supervised_host;

/// Leave the room (handover first when this client runs the local host).
pub(in crate::surface::desktop) fn worlds_leave(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    mut room_bind: RoomBindDefer<'_>,
) {
    // Invalidate in-flight Join/Host so Leave status is not overwritten by Auth busy.
    // #434: after Leave, re-fetch catalog (auth_job is free post-discard) so kicked /
    // ended rooms do not linger as joinable rows. Brief Auth busy is preferred over ghosts.
    let aborting_enter = ui.state.room.session_enter_active && !ui.state.room.worlds_in_room;
    let local_host = shared.host_supervisor.owns_local_host();
    discard_auth_job(ui, shared, auth_job);
    room_bind.clear();
    // x0080: local compute host Leave must handover (or dormant) then stop host.
    if local_host && !aborting_enter {
        maybe_handover_before_leave(shared);
    }
    leave_room(shared, zenoh);
    // Abort mid-Create/Join: stop in-flight local host.
    // Live Leave while local host: stop after handover (no longer keep host for re-Host).
    if aborting_enter || local_host {
        stop_supervised_host(shared);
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

/// KeyStale Rejoin: Leave + synchronous join, then deferred room bus bind.
pub(in crate::surface::desktop) fn worlds_rejoin(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    mut room_bind: RoomBindDefer<'_>,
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
    discard_auth_job(ui, shared, auth_job);
    room_bind.clear();
    leave_room(shared, zenoh);
    clear_worlds_session_shell(ui);
    let Some(access) = access else {
        ui.state.room.worlds_status = "Rejoin failed: not signed in".into();
        ui.state.tab = DashTab::Home;
        ui.state.connection.shell = OnboardingShell::MainHub;
        ui.state.main_hub_tab = crate::system_ui::MainHubTab::Participation;
        ui.rebuild();
        return;
    };
    if room_id.is_empty() {
        ui.state.room.worlds_status = "Rejoin failed: no room".into();
        ui.state.tab = DashTab::Home;
        ui.state.connection.shell = OnboardingShell::MainHub;
        ui.state.main_hub_tab = crate::system_ui::MainHubTab::Participation;
        ui.rebuild();
        return;
    }
    shared.set_room_id(std::sync::Arc::<str>::from(room_id));
    let epoch = shared.auth_work_epoch();
    let join = match join_room_with_access(shared, &access, epoch) {
        Ok(()) => {
            if restore_host_inventory {
                if let Err(err) = install_host_inventory_token(shared, &access) {
                    log::warn!("host inventory Token after Rejoin failed: {err:#}");
                }
            }
            Ok(())
        }
        Err(e) => Err(format!("{e:#}")),
    };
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
pub(in crate::surface::desktop) fn room_kick(ui: &mut SystemUi, shared: &SharedState) {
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
    let world_url = shared.get_world_url();
    let (tx, rx) = mpsc::channel();
    let target_job = target.clone();
    std::thread::spawn(move || {
        let result = world::kick_member(&world_url, &access, room_id.as_ref(), &target_job);
        let _ = tx.send(result);
    });
    match rx.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(Ok(())) => {
            ui.state.room_kick_status = format!("Kicked {target} (key rotated; Rejoin if needed)");
            // #405: local host must stop accepting the target immediately (Presence + key sync).
            if let Err(err) = shared.host_supervisor.request_kick_evict(&target) {
                log::warn!("KICK_EVICT after kick HTTP failed (probe fallback): {err:#}");
            }
            // Drive Rejoin via shared; tick_worlds_session_ui mirrors key_stale() each frame.
            // Do not set worlds_key_stale here — that would hide the false→true transition.
            shared.set_key_stale(true);
            ui.state.room_kick_sub.clear();
        }
        Ok(Err(err)) => {
            ui.state.room_kick_status = format!("Kick failed: {err:#}");
        }
        Err(_) => {
            ui.state.room_kick_status = "Kick timed out (5s)".into();
        }
    }
    ui.mark_dash_form_dirty();
    ui.rebuild();
}

/// Step1 / Settings Apply: retarget endpoints + drop stale Zenoh so the next join uses
/// the new cluster. When a login session exists (Settings switch · x0129), clear tokens
/// and remember-me so re-auth targets the new Auth URL (no hot-swap).
pub(in crate::surface::desktop) fn apply_operator_endpoints(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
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
    // Drop any pre-join / stale session so join opens the new endpoint.
    close_zenoh(zenoh);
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

/// x0068 / #525: while joined, reopen + rebind the room bus when mTLS PEMs rotated
/// (`mtls_reopen_pending`) **or** the held session is already closed.
///
/// Name keeps the historical mTLS entry point; closed-session recovery and Err retry
/// (pending restored after `Some(closed)` failure) share this poll. Join-time `None`
/// is not treated as dead here — deferred bind owns that slot until first open.
pub(in crate::surface::desktop) fn poll_mtls_reopen(
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
) {
    let joined = shared
        .auth
        .lock()
        .ok()
        .map(|g| g.is_joined())
        .unwrap_or(false);
    if !joined {
        return;
    }
    let mtls_pending = shared
        .mtls_reopen_pending
        .load(std::sync::atomic::Ordering::SeqCst);
    // Only `Some(closed)` — not bare `None`. Join leaves `None` until deferred bind
    // paints "Binding…"; treating None as dead would race that path every frame.
    // Failed closed-recovery restores `mtls_reopen_pending` so retry still works after
    // `close_zenoh` left None (see `bind_room_after_join`).
    let session_closed = zenoh.as_ref().is_some_and(zenoh::Session::is_closed);
    if !mtls_pending && !session_closed {
        return;
    }
    match bind_room_after_join(shared, zenoh) {
        Ok(()) => {
            if mtls_pending {
                log::info!("mTLS refresh: Zenoh reopened + room bus rebound");
            } else {
                log::info!("zenoh closed while joined: session reopened + room bus rebound");
            }
        }
        // pending restore is owned by bind_room_after_join (leave_room clears it).
        Err(err) => log::warn!("zenoh reopen while joined failed (will retry): {err:#}"),
    }
}
