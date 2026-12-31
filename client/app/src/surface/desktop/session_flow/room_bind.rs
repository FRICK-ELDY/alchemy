//! Deferred room-bus bind scheduling and Start/Join outcome application.
//!
//! Guarantees: paints one "Binding room bus…" frame before the session worker runs
//! `bind_room_after_join`, rolls back local host / session shell on bind failure, and
//! surfaces 409/ToS join errors. The UI thread applies the worker result only.
//! Non-guarantees: HTTP room creation or Zenoh subscriber internals.

use std::sync::mpsc::Receiver;
use std::sync::Arc;

use crate::api::world;
use crate::scene::SharedState;
use crate::system_ui::{DashTab, OnboardingShell, SystemUi};

use super::session_tick::clear_worlds_session_shell;
use super::worlds_catalog::{clear_worlds_catalog, start_worlds_catalog_refresh};
use super::worlds_host::{apply_host_authority_conflict, is_host_authority_conflict};
use crate::surface::desktop::inventory_flow::shared_has_host_inventory_token;
use crate::surface::desktop::job::AuthJobOutcome;
use crate::surface::desktop::support::{
    catalog_owner_sub_for_room, publish_inventory_mirror_from_ui, stop_supervised_host,
};
use crate::surface::desktop::tos_flow;

/// Success UI after a deferred [`bind_room_after_join`] (one frame of enter overlay).
enum PendingBindSuccess {
    StartGuestNotOwner {
        wanted: String,
    },
    Host {
        name: String,
        wanted: String,
    },
    Join {
        ok_status: String,
        ok_log: String,
        can_host_rescue: bool,
        enter_log_detail: String,
    },
}

pub(in crate::surface::desktop) struct PendingRoomBind {
    stop_host_on_fail: bool,
    success: PendingBindSuccess,
}

#[cfg(test)]
impl PendingRoomBind {
    pub(super) fn join_ok_for_test() -> Self {
        Self {
            stop_host_on_fail: false,
            success: PendingBindSuccess::Join {
                ok_status: "joined".into(),
                ok_log: "joined".into(),
                can_host_rescue: false,
                enter_log_detail: "joined".into(),
            },
        }
    }
}

/// Mut refs for deferred bind scheduling (keeps `handle_ui_action` under clippy arity).
pub(in crate::surface::desktop) struct RoomBindDefer<'a> {
    pub(in crate::surface::desktop) pending: &'a mut Option<PendingRoomBind>,
    pub(in crate::surface::desktop) painted: &'a mut bool,
}

impl RoomBindDefer<'_> {
    pub(in crate::surface::desktop) fn clear(&mut self) {
        *self.pending = None;
        *self.painted = false;
    }
}

fn schedule_binding_room_bus(
    ui: &mut SystemUi,
    pending: &mut Option<PendingRoomBind>,
    painted: &mut bool,
    bind: PendingRoomBind,
) {
    ui.state.apply_session_enter_progress(
        0.86,
        "Binding room bus…",
        "Opening Zenoh (mTLS reopen / liveliness / subscribers)",
    );
    ui.state.mirror_session_enter_title_to_status();
    ui.state.open = true;
    ui.rebuild();
    *pending = Some(bind);
    // Always wait one successful paint for this pending (Rejoin must not inherit prior true).
    *painted = false;
}

/// Apply a session-worker bind outcome on the UI thread (no Zenoh / JWKS wait).
pub(in crate::surface::desktop) fn complete_pending_room_bind(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    pending: PendingRoomBind,
    bind: Result<(), String>,
) {
    match bind {
        Ok(()) => {
            let room_id = shared.get_room_id();
            let owner_sub = catalog_owner_sub_for_room(ui, room_id.as_ref());
            if let Ok(mut auth) = shared.auth.lock() {
                auth.set_room_owner_sub(owner_sub);
            }
            // s-990: persist minimal last-room ref strictly on confirmed member + successful bind.
            let _ = super::resume::record_last_entered_room(ui, shared, room_id.as_ref());
            match pending.success {
                PendingBindSuccess::StartGuestNotOwner { wanted } => {
                    ui.state.room.home_create_open = false;
                    // Enter modal still up until first Frame — fold enter-time status (#330).
                    ui.state.set_enter_time_status(format!(
                        "Joined as guest (not owner) — waiting for host (wanted {wanted})"
                    ));
                    ui.state.room.worlds_waiting_host = true;
                    ui.state.room.worlds_host_disconnect = false;
                    ui.state.room.worlds_can_host_rescue = false;
                    ui.state.room.worlds_can_takeover = false;
                    ui.state.room.worlds_nominated_host = false;
                    ui.state.room.worlds_seen_frame_tick = None;
                    ui.state.room.worlds_last_frame_at = None;
                    ui.state.room.worlds_in_room = true;
                    ui.state.mark_session_enter_bus_bound();
                    ui.state.push_session_enter_log(
                        "Joined existing room as guest — waiting Manifest then Frame",
                    );
                    ui.state.open = true;
                    ui.state.tab = DashTab::Home;
                    ui.state.connection.shell = OnboardingShell::Dash;
                    log::info!("start session joined existing as guest (wanted {wanted})");
                }
                PendingBindSuccess::Host { name, wanted } => {
                    ui.state.room.home_create_open = false;
                    let mut status = if name.is_empty() {
                        format!("Hosting — waiting for first frame ({wanted})")
                    } else {
                        format!("Hosting: {name} — waiting for first frame ({wanted})")
                    };
                    // Soft-fail Host/Start only: install_host_inventory_token failed after join.
                    // Owner take-out still works via guest+session / owner_sub (x0098); host Token
                    // is only needed so a non-owner compute host can re-bind as role=host.
                    if !shared_has_host_inventory_token(shared) {
                        status.push_str("; host Token missing (role=host Intent upgrade)");
                        // Inventory is gated off during enter; leave raw (not #330 home/worlds).
                        ui.state.inventory_status = "host Token missing — owner take-out OK (guest session); non-owner host edit needs re-Host".into();
                        publish_inventory_mirror_from_ui(ui, shared);
                    }
                    ui.state.set_enter_time_status(status);
                    ui.state.room.worlds_waiting_host = true;
                    ui.state.room.worlds_host_disconnect = false;
                    ui.state.room.worlds_can_host_rescue = true;
                    ui.state.room.worlds_seen_frame_tick = None;
                    ui.state.room.worlds_last_frame_at = None;
                    ui.state.room.worlds_in_room = true;
                    ui.state.mark_session_enter_bus_bound();
                    ui.state.push_session_enter_log(
                        "Local host joined — next: Manifest seal/publish, then Frame",
                    );
                    ui.state.open = true;
                    ui.state.tab = DashTab::Home;
                    ui.state.connection.shell = OnboardingShell::Dash;
                    log::info!("start/host session ok; local host up; wanted={wanted}");
                }
                PendingBindSuccess::Join {
                    ok_status,
                    ok_log,
                    can_host_rescue,
                    enter_log_detail,
                } => {
                    ui.state.room.home_create_open = false;
                    ui.state.set_enter_time_status(ok_status);
                    ui.state.room.worlds_host_disconnect = false;
                    ui.state.room.worlds_seen_frame_tick = None;
                    ui.state.room.worlds_last_frame_at = None;
                    ui.state.room.worlds_can_host_rescue = can_host_rescue;
                    ui.state.room.worlds_in_room = true;
                    ui.state.room.home_room_id = shared.get_room_id().to_string();
                    ui.state.room.worlds_waiting_host = true;
                    ui.state.tab = DashTab::Home;
                    ui.state.connection.shell = OnboardingShell::Dash;
                    ui.state.open = true;
                    ui.state.mark_session_enter_bus_bound();
                    ui.state.push_session_enter_log(enter_log_detail);
                    log::info!("{ok_log}");
                }
            }
        }
        Err(err) => {
            if pending.stop_host_on_fail {
                stop_supervised_host(shared);
            }
            clear_worlds_session_shell(ui);
            ui.state.connection.home_status = format!("Joined but room bus failed: {err}");
            log::warn!("room bus after join/start failed: {err}");
            // #434: session aborted — drop stale catalog rows via fresh GET.
            clear_worlds_catalog(ui, shared);
            start_worlds_catalog_refresh(ui, shared, auth_job);
        }
    }
    ui.mark_dash_chrome_dirty();
    ui.mark_dash_logic_dirty();
    ui.rebuild();
}

pub(super) fn resolve_session_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        crate::system_ui::DEFAULT_SESSION_NAME.to_string()
    } else {
        trimmed
            .chars()
            .take(crate::system_ui::SESSION_NAME_MAX)
            .collect()
    }
}

pub(super) fn apply_start_session_result(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    pending_room_bind: &mut Option<PendingRoomBind>,
    room_bind_progress_painted: &mut bool,
    visibility: Result<world::VisibilityEnsure, String>,
    join: Result<(), String>,
) {
    let wanted = ui.state.room.home_access_level.as_str();
    let name = resolve_session_name(&ui.state.room.home_session_name);
    match (&visibility, join) {
        (Ok(world::VisibilityEnsure::Applied), Ok(())) => {
            schedule_binding_room_bus(
                ui,
                pending_room_bind,
                room_bind_progress_painted,
                PendingRoomBind {
                    stop_host_on_fail: true,
                    success: PendingBindSuccess::Host {
                        name,
                        wanted: wanted.to_string(),
                    },
                },
            );
        }
        (Ok(world::VisibilityEnsure::LeftExisting), Ok(())) => {
            // Not owner (PUT 403/404) — never keep a local host, even if a job spawned by mistake.
            stop_supervised_host(shared);
            schedule_binding_room_bus(
                ui,
                pending_room_bind,
                room_bind_progress_painted,
                PendingRoomBind {
                    stop_host_on_fail: false,
                    success: PendingBindSuccess::StartGuestNotOwner {
                        wanted: wanted.to_string(),
                    },
                },
            );
        }
        (vis, Err(err)) => {
            // x00a1: accept/claim failure must drop nominated so Waiting does not auto-retry forever.
            ui.state.room.worlds_nominated_host = false;
            if is_host_authority_conflict(&err) {
                apply_host_authority_conflict(ui, shared, &err);
            } else {
                stop_supervised_host(shared);
                clear_worlds_session_shell(ui);
                ui.state.connection.home_status = match vis {
                    Ok(world::VisibilityEnsure::Applied) => {
                        format!("Access level applied ({wanted}) but join failed: {err}")
                    }
                    Ok(world::VisibilityEnsure::LeftExisting) => {
                        format!("Visibility unchanged (not owner); join failed: {err}")
                    }
                    Err(vis_err) => {
                        format!("Start failed: visibility={vis_err}; join={err}")
                    }
                };
                ui.state.room.worlds_status = ui.state.connection.home_status.clone();
                // x014a: world asked for Terms re-consent — open the prompt (no auto-retry).
                tos_flow::note_join_error(ui, &err);
                log::warn!("start session join failed: {err}");
            }
        }
        // StartSession worker always pairs visibility Err with join Err; keep arm for exhaustiveness.
        (Err(vis_err), Ok(())) => {
            stop_supervised_host(shared);
            clear_worlds_session_shell(ui);
            ui.state.connection.home_status =
                format!("Joined — visibility step failed ({vis_err}); existing ACL");
            ui.state.room.worlds_status = ui.state.connection.home_status.clone();
            log::warn!("unexpected visibility Err + join Ok: {vis_err}");
        }
    }
    ui.mark_dash_chrome_dirty();
    ui.mark_dash_logic_dirty();
    ui.rebuild();
}

pub(super) struct JoinUiOpts<'a> {
    pub(super) ok_status: &'a str,
    pub(super) ok_log: &'a str,
    /// Worlds / Settings Advanced Join: log wording only (enter always waits for Frame).
    pub(super) enter_waiting_shell: bool,
    pub(super) can_host_rescue_on_ok: bool,
}

pub(super) fn apply_join_result(
    ui: &mut SystemUi,
    pending_room_bind: &mut Option<PendingRoomBind>,
    room_bind_progress_painted: &mut bool,
    join: Result<(), String>,
    opts: JoinUiOpts<'_>,
) {
    match join {
        Ok(()) => {
            let enter_log_detail = if opts.enter_waiting_shell {
                "Ticket OK — waiting Manifest then Frame".to_string()
            } else {
                "Joined — waiting Manifest then Frame".to_string()
            };
            schedule_binding_room_bus(
                ui,
                pending_room_bind,
                room_bind_progress_painted,
                PendingRoomBind {
                    stop_host_on_fail: false,
                    success: PendingBindSuccess::Join {
                        ok_status: opts.ok_status.to_string(),
                        ok_log: opts.ok_log.to_string(),
                        can_host_rescue: opts.can_host_rescue_on_ok,
                        enter_log_detail,
                    },
                },
            );
        }
        Err(err) => {
            if is_host_authority_conflict(&err) {
                // Takeover race while Waiting — keep Waiting shell; access JWT stays.
                // CTA from next session poll only (pending candidate must not flash Takeover).
                ui.state.room.worlds_nominated_host = false;
                ui.state.room.worlds_can_takeover = false;
                ui.state.room.session_enter_active = false;
                ui.state.room.session_enter_close_dash_on_live = false;
                ui.state.connection.home_status =
                    "Takeover lost (409) — another host claimed; wait or retry".into();
                ui.state.room.worlds_status = ui.state.connection.home_status.clone();
                log::warn!("takeover conflict (session kept): {err}");
            } else {
                clear_worlds_session_shell(ui);
                ui.state.connection.home_status = format!("Join failed: {err}");
                ui.state.room.worlds_status = format!("Join failed: {err}");
                // x014a: world asked for Terms re-consent — open the prompt (no auto-retry).
                tos_flow::note_join_error(ui, &err);
                log::warn!("join failed (session kept): {err}");
            }
        }
    }
    ui.mark_dash_chrome_dirty();
    ui.mark_dash_logic_dirty();
    ui.rebuild();
}
