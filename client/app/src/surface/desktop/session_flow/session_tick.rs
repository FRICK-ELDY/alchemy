//! Per-frame Worlds session UI tick: KeyStale, enter-wait heartbeats, Live/stall edges, and Waiting poll.
//!
//! Guarantees: advances enter-wait Manifest/Frame heartbeats, detects host alive stalls (>10s)
//! and triggers Intent+liveliness rebind, polls Waiting room summary off the UI thread, and
//! clears Worlds session shell flags consistently on teardown.
//! Non-guarantees: auth HTTP job polling (see `auth_poll.rs`).

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use crate::api::world;
use crate::scene::SharedState;
use crate::system_ui::{DashTab, OnboardingShell, SystemUi, HOST_CONNECTION_LOST_MSG};

use super::session_worker::SessionAsync;
use super::worlds_host::{start_worlds_host, HostStart, HostStartKind};
use crate::surface::desktop::inventory_flow::sync_room_save_ui;
use crate::surface::desktop::job::AuthJobOutcome;

/// Result of one background Waiting host-session GET (x0080).
pub(in crate::surface::desktop) struct WaitingSessionSnapshot {
    nominated: bool,
    can_takeover: bool,
    /// Server Operator ON + nominated + not already hosting.
    auto_start: bool,
}

/// Per-frame Worlds session UI (RedrawRequested): KeyStale, enter-wait details, Room Save
/// gate, Live / stall edges, Waiting host-session poll and nominated auto-host.
pub(in crate::surface::desktop) fn tick_worlds_session_ui(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    waiting_session_job: &mut Option<Receiver<WaitingSessionSnapshot>>,
    session: &mut SessionAsync,
) {
    let tick = shared.world.last_frame_tick();
    let now = std::time::Instant::now();
    let mut dirty = false;
    // x00d5: pending grace → hard KeyStale even when no wire sample arrives.
    let _ = shared.poll_pending_room_aead_grace();
    let stale = shared.key_stale();
    if ui.state.room.worlds_key_stale != stale {
        ui.state.room.worlds_key_stale = stale;
        if stale {
            ui.state.room.worlds_status = "Room updated — reconnect required".into();
            ui.state.tab = DashTab::Home;
            ui.state.connection.shell = OnboardingShell::Dash;
            ui.state.open = true;
        }
        dirty = true;
    }
    if poll_session_enter_wait_details(ui, shared) {
        dirty = true;
    }
    if sync_room_save_ui(ui, shared) {
        dirty = true;
    }
    if let Some(t) = tick {
        if ui.state.room.worlds_seen_frame_tick != Some(t) {
            ui.state.room.worlds_seen_frame_tick = Some(t);
            ui.state.room.worlds_last_frame_at = Some(now);
            if ui.state.room.session_enter_active
                && ui.state.room.session_enter_first_frame_at.is_none()
            {
                ui.state.room.session_enter_first_frame_at = Some(now);
            }
            if ui.state.room.worlds_waiting_host && !ui.state.room.session_enter_active {
                ui.state.room.worlds_waiting_host = false;
                ui.state.room.worlds_host_disconnect = false;
                ui.state
                    .set_enter_time_status("Live — host frames arriving");
                dirty = true;
            }
        }
    }
    if ui.state.room.session_enter_active
        && crate::surface::desktop::support::should_finish_session_enter(
            ui.state.room.session_enter_first_frame_at,
            shared.local_user_root(),
            now,
        )
    {
        ui.state.room.worlds_waiting_host = false;
        ui.state.room.worlds_host_disconnect = false;
        // Last enter-time status write (modal still up) — fold then end (#330).
        ui.state
            .set_enter_time_status("Live — host frames arriving");
        let waited = ui
            .state
            .room
            .session_enter_wait_since
            .map(|t0| now.duration_since(t0).as_secs())
            .unwrap_or(0);
        ui.state.set_session_enter_progress(1.0);
        let tick_label = ui.state.room.worlds_seen_frame_tick.unwrap_or(0);
        ui.state.push_session_enter_log(format!(
            "Live — first Frame tick={tick_label} after {waited}s"
        ));
        // Enter opened the dash; dismiss only if the user did not Esc/Menu
        // toggle in the meantime (#446).
        let close_dash = ui.state.room.session_enter_close_dash_on_live;
        ui.state.end_session_enter();
        if close_dash {
            ui.state.open = false;
        }
        dirty = true;
    }
    // Live stall / recovery: host skips empty Frame deltas without advancing
    // net_tick (x0024). Presence/Manifest keepalive must count as alive.
    const FRAME_STALL: std::time::Duration = std::time::Duration::from_secs(10);
    if ui.state.room.worlds_waiting_host
        && ui.state.room.worlds_host_disconnect
        && shared
            .last_host_alive_at()
            .is_some_and(|at| now.duration_since(at) < FRAME_STALL)
    {
        ui.state.room.worlds_waiting_host = false;
        ui.state.room.worlds_host_disconnect = false;
        ui.state.room.worlds_status = "Live — host signals arriving".into();
        ui.state.connection.home_status = "Live — host signals arriving".into();
        dirty = true;
    }
    if ui.state.room.worlds_in_room
        && !ui.state.room.worlds_waiting_host
        && ui.state.room.worlds_seen_frame_tick.is_some()
        && shared
            .last_host_alive_at()
            .is_some_and(|at| now.duration_since(at) > FRAME_STALL)
    {
        // One-shot recovery: Presence may be invisible if RX stalled; still
        // re-bind Intent + liveliness so a transient liveliness Delete can heal.
        let stall_secs = FRAME_STALL.as_secs();
        log::warn!(
            "Host connection lost: no accepted Frame/Presence/Manifest for >{stall_secs}s; requesting Intent+liveliness rebind"
        );
        shared.request_intent_rebind("host alive stall");
        ui.state.room.worlds_waiting_host = true;
        ui.state.room.worlds_host_disconnect = true;
        // Single canonical copy (#525); Room body paints it — status mirrors for Settings.
        ui.state.room.worlds_status = HOST_CONNECTION_LOST_MSG.into();
        ui.state.connection.home_status = HOST_CONNECTION_LOST_MSG.into();
        // Inventory is Live-only (x007f): stall → Waiting opens Room so
        // Leave / host CTA stay reachable (x00b6). Settings may stay.
        if matches!(
            ui.state.tab,
            DashTab::Inventory | DashTab::Home | DashTab::Worlds | DashTab::Room
        ) {
            ui.state.tab = DashTab::Room;
            ui.state.room_sub_tab = crate::system_ui::RoomSubTab::Settings;
        }
        ui.state.connection.shell = OnboardingShell::Dash;
        ui.state.open = true;
        dirty = true;
    }
    kick_waiting_host_session_poll(ui, shared, waiting_session_job, now);
    let (session_dirty, auto_nominated) =
        apply_waiting_host_session_poll(ui, shared, waiting_session_job);
    if session_dirty {
        dirty = true;
    }
    if auto_nominated && !session.leave_in_flight {
        let room_id = shared.get_room_id().to_string();
        start_worlds_host(
            ui,
            shared,
            zenoh,
            auth_job,
            session,
            HostStart {
                room_id,
                kind: HostStartKind::Nominated,
                resume: super::session_worker::ResumeEnter::HostRescue,
            },
        );
        dirty = true;
    }
    if dirty {
        ui.mark_dash_logic_dirty();
        ui.rebuild();
    }
}

/// While enter overlay waits for first Frame: Manifest detection + elapsed heartbeats.
/// Returns true when UI was updated (caller should rebuild).
fn poll_session_enter_wait_details(ui: &mut SystemUi, shared: &SharedState) -> bool {
    if !ui.state.room.session_enter_active || !ui.state.room.worlds_in_room {
        return false;
    }
    let now = std::time::Instant::now();
    let mut dirty = false;

    if ui.state.room.session_enter_wait_since.is_none() {
        ui.state.room.session_enter_wait_since = Some(now);
    }

    // Manifest accepted before first Frame (host seal/publish often dominates wait).
    if !ui.state.room.session_enter_seen_manifest {
        if let Ok(guard) = shared.manifest_gen_rev.lock() {
            if let Some(gr) = *guard {
                ui.state.room.session_enter_seen_manifest = true;
                // Typographic punct OK here — fold runs in apply / status helper (#330).
                ui.state.apply_session_enter_progress(
                    0.96,
                    "Manifest OK — waiting for Frame…",
                    &format!(
                        "Manifest accepted gen={} rev={} — waiting for first Frame",
                        gr.host_generation, gr.revision
                    ),
                );
                ui.state.room.session_enter_last_detail_at = Some(now);
                // Distinct from modal title; still enter-time status → fold (#330).
                ui.state
                    .set_enter_time_status("Manifest received — waiting for Frame…");
                dirty = true;
            }
        }
    }

    const HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(2);
    let due = ui
        .state
        .room
        .session_enter_last_detail_at
        .map(|t| now.duration_since(t) >= HEARTBEAT)
        .unwrap_or(true);
    if due {
        ui.state.room.session_enter_last_detail_at = Some(now);
        let elapsed = ui
            .state
            .room
            .session_enter_wait_since
            .map(|t| now.duration_since(t).as_secs())
            .unwrap_or(0);
        let bus = shared
            .room_bus_started
            .load(std::sync::atomic::Ordering::SeqCst);
        let host_key = shared.host_pub.lock().ok().is_some_and(|g| g.is_some());
        let phase = if ui.state.room.session_enter_first_frame_at.is_some() {
            "Frame received — waiting for Presence user_root"
        } else if ui.state.room.session_enter_seen_manifest {
            "host Frame not yet applied (tick)"
        } else if host_key {
            "host_pub set; Manifest watermark pending"
        } else if bus {
            "subscribed — waiting Manifest (host seal / Zenoh put)"
        } else {
            "room bus not started"
        };
        ui.state
            .push_session_enter_log(format!("{elapsed}s — {phase}"));
        if !ui.state.room.session_enter_seen_manifest {
            ui.state.set_session_enter_progress(0.92);
            // Title only — do not mirror. Bus-bind / Manifest distinct status stays
            // until set_enter_time_status or first Frame (#330).
            ui.state.set_session_enter_title("Waiting for Manifest…");
        } else {
            ui.state.set_session_enter_progress(0.97);
        }
        dirty = true;
    }
    dirty
}

/// Clear Worlds in-room / Waiting / stall / enter state (Leave, Logout, failed join/host).
pub(in crate::surface::desktop) fn clear_worlds_session_shell(ui: &mut SystemUi) {
    ui.state.room.worlds_waiting_host = false;
    ui.state.room.worlds_host_disconnect = false;
    ui.state.room.worlds_can_host_rescue = false;
    ui.state.room.worlds_can_takeover = false;
    ui.state.room.worlds_nominated_host = false;
    ui.state.room.worlds_session_poll_at = None;
    ui.state.room.worlds_seen_frame_tick = None;
    ui.state.room.worlds_last_frame_at = None;
    ui.state.room.worlds_in_room = false;
    ui.state.room.worlds_key_stale = false;
    ui.state.room_save_enabled = false;
    ui.state.room_save_status.clear();
    ui.state.end_session_enter();
    // Drop peer bit so Leave/Logout can push in_session=false (XR Inventory unblocks).
    ui.state.room.in_session_peer = false;
    // Room tab is in-session only (x00b6).
    if ui.state.tab == DashTab::Room {
        ui.state.tab = DashTab::Home;
        ui.state.room_sub_tab = crate::system_ui::RoomSubTab::Settings;
    }
    ui.mark_dash_chrome_dirty();
}

/// Kick a background GET when Waiting; apply via [`apply_waiting_host_session_poll`].
fn kick_waiting_host_session_poll(
    ui: &mut SystemUi,
    shared: &SharedState,
    job: &mut Option<Receiver<WaitingSessionSnapshot>>,
    now: std::time::Instant,
) {
    if !ui.state.room.worlds_in_room || !ui.state.room.worlds_waiting_host {
        *job = None;
        return;
    }
    if job.is_some() {
        return;
    }
    if shared.host_supervisor.owns_local_host() {
        return;
    }
    const PERIOD: std::time::Duration = std::time::Duration::from_secs(3);
    if ui
        .state
        .room
        .worlds_session_poll_at
        .is_some_and(|t| now.duration_since(t) < PERIOD)
    {
        return;
    }
    let access = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
    let local_sub = shared.auth.lock().ok().and_then(|g| g.local_sub.clone());
    let (Some(access), Some(local_sub)) = (access, local_sub) else {
        return;
    };
    let room_id = shared.get_room_id();
    if room_id.is_empty() {
        return;
    }
    ui.state.room.worlds_session_poll_at = Some(now);
    let world_url = shared.get_world_url();
    let (tx, rx) = mpsc::channel();
    *job = Some(rx);
    std::thread::spawn(move || {
        let Ok(summary) = world::get_room(&world_url, &access, room_id.as_ref()) else {
            return;
        };
        // x00a1 / #308: host CTA = pending nominate **or** already claimed by local.
        // Takeover only when unclaimed dormant (no candidate, no active_host_sub).
        // Never auto-accept / auto-spawn: strangers in public rooms must click Host Rescue.
        let nominated = world::waiting_should_host(&summary, local_sub.as_str());
        let can_takeover = world::waiting_can_takeover(&summary);
        let _ = tx.send(WaitingSessionSnapshot {
            nominated,
            can_takeover,
            auto_start: false,
        });
    });
}

/// Apply a finished Waiting poll. Returns `(ui_dirty, should_auto_start_nominated_host)`.
fn apply_waiting_host_session_poll(
    ui: &mut SystemUi,
    shared: &SharedState,
    job: &mut Option<Receiver<WaitingSessionSnapshot>>,
) -> (bool, bool) {
    let Some(rx) = job.as_ref() else {
        return (false, false);
    };
    match rx.try_recv() {
        Ok(snap) => {
            *job = None;
            if shared.host_supervisor.owns_local_host()
                || !ui.state.room.worlds_in_room
                || !ui.state.room.worlds_waiting_host
            {
                return (false, false);
            }
            let mut dirty = false;
            if ui.state.room.worlds_nominated_host != snap.nominated {
                ui.state.room.worlds_nominated_host = snap.nominated;
                dirty = true;
            }
            if ui.state.room.worlds_can_takeover != snap.can_takeover {
                ui.state.room.worlds_can_takeover = snap.can_takeover;
                dirty = true;
            }
            let auto_start =
                snap.auto_start && snap.nominated && !shared.host_supervisor.owns_local_host();
            if auto_start {
                ui.state.room.worlds_status = "Nominated as host — starting local host…".into();
                dirty = true;
            }
            (dirty, auto_start)
        }
        Err(TryRecvError::Empty) => (false, false),
        Err(TryRecvError::Disconnected) => {
            *job = None;
            (false, false)
        }
    }
}
