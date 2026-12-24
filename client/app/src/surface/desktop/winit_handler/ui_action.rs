//! `UiAction` dispatcher from Desktop Dash / Context / Peer surfaces to flow modules.
//!
//! Guarantees: routes each `UiAction` variant to its owning flow (`session_flow`,
//! `inventory_flow`, `hotswitch_flow`, `tos_flow`, or prefs persistence) and coordinates
//! process exit teardown on `ActiveEventLoop`.
//! Non-guarantees: implementing flow business logic directly.

use std::sync::mpsc::Receiver;
use std::sync::Arc;

use winit::event_loop::ActiveEventLoop;

use crate::gateway_scene::GardenHandoffEvent;
use crate::prefs;
use crate::scene::SharedState;
use crate::system_ui::{SystemUi, UiAction};

use crate::surface::desktop::job::AuthJobOutcome;
use crate::surface::desktop::session_flow::RoomBindDefer;
use crate::surface::desktop::{hotswitch_flow, inventory_flow, session_flow, tos_flow, App};

impl App {
    /// Dispatch a [`UiAction`] and synchronize the unified onboarding garden handoff controller (s-984).
    pub(in crate::surface::desktop) fn dispatch_ui_action(
        &mut self,
        action: UiAction,
        event_loop: &ActiveEventLoop,
    ) {
        let was_entering =
            self.ui.state.room.session_enter_active && !self.ui.state.room.worlds_in_room;
        if matches!(
            action,
            UiAction::ExitClientOnly | UiAction::ExitClientAndHost
        ) {
            self.apply_garden_handoff(GardenHandoffEvent::Shutdown);
            #[cfg(feature = "ai-experimental")]
            self.shutdown_ai_consent();
        }
        #[cfg(feature = "ai-experimental")]
        match action {
            UiAction::RoomAiToggleConsent => {
                self.handle_ai_toggle_consent();
                return;
            }
            UiAction::RoomAiPreview => {
                self.handle_ai_preview();
                return;
            }
            UiAction::RoomAiConfirmSend => {
                self.handle_ai_confirm_send();
                return;
            }
            UiAction::RoomAiSetBoxRowAnchor => {
                self.handle_ai_set_box_row_anchor();
                return;
            }
            UiAction::RoomAiPreviewBoxRow => {
                self.handle_ai_preview_box_row();
                return;
            }
            UiAction::RoomAiApproveBoxRow => {
                self.handle_ai_approve_box_row();
                return;
            }
            UiAction::RoomAiDiscardBoxRow => {
                self.handle_ai_discard_box_row();
                return;
            }
            _ => {}
        }
        handle_ui_action(
            action,
            &mut self.ui,
            &self.shared,
            &mut self.zenoh,
            &mut self.auth_job,
            RoomBindDefer {
                pending: &mut self.pending_room_bind,
                painted: &mut self.room_bind_progress_painted,
            },
            event_loop,
        );
        match action {
            UiAction::DisplayPrefsChanged => {
                let reduced = self.ui.state.reduced_motion
                    || crate::surface::desktop::run::env_reduced_motion_enabled();
                self.garden
                    .set_reduced_motion(reduced, std::time::Instant::now());
            }
            UiAction::AuthLogout
            | UiAction::ResetOperatorMismatch
            | UiAction::ApplyOperatorEndpoints => {
                self.apply_garden_handoff(GardenHandoffEvent::LoggedOutOrSwitched);
                #[cfg(feature = "ai-experimental")]
                self.on_ai_member_or_operator_switch();
            }
            UiAction::WorldsLeave | UiAction::ReportKeepAndLeave => {
                let ev = if was_entering {
                    GardenHandoffEvent::EnterCancelledOrFailed
                } else {
                    GardenHandoffEvent::RoomLeft
                };
                self.apply_garden_handoff(ev);
                #[cfg(feature = "ai-experimental")]
                self.on_ai_room_boundary();
            }
            UiAction::StartSession
            | UiAction::JoinRoom
            | UiAction::WorldsJoinGuest
            | UiAction::WorldsHostRoom
            | UiAction::WorldsHostRescue
            | UiAction::WorldsTakeover
            | UiAction::WorldsRejoin
                if self.ui.state.room.session_enter_active || self.pending_room_bind.is_some() =>
            {
                self.apply_garden_handoff(GardenHandoffEvent::EnterStarted);
                #[cfg(feature = "ai-experimental")]
                self.on_ai_room_boundary();
            }
            _ => {}
        }
        self.sync_garden_handoff();
    }
}

pub(in crate::surface::desktop) fn handle_ui_action(
    action: UiAction,
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    room_bind: RoomBindDefer<'_>,
    event_loop: &ActiveEventLoop,
) {
    match action {
        UiAction::HotswitchAutoChanged => hotswitch_flow::apply_hotswitch_auto_changed(ui, shared),
        UiAction::ServerOperatorChanged => {
            let server_operator = ui.state.server_operator;
            prefs::operator::update_prefs(|prefs| {
                prefs.server_operator = server_operator;
            });
            log::info!("server operator prefs → {server_operator}");
        }
        UiAction::DesktopHudHelpChanged => {
            let show_desktop_hud_help = ui.state.show_desktop_hud_help;
            prefs::operator::update_prefs(|prefs| {
                prefs.show_desktop_hud_help = show_desktop_hud_help;
            });
            log::info!("desktop hud help prefs → {show_desktop_hud_help}");
        }
        UiAction::DisplayPrefsChanged => {
            let reduced_motion = ui.state.reduced_motion;
            let lightweight_display = ui.state.lightweight_display;
            let show_fps_hud = ui.state.show_fps_hud;
            prefs::operator::update_prefs(|prefs| {
                prefs.reduced_motion = reduced_motion;
                prefs.lightweight_display = lightweight_display;
                prefs.show_fps_hud = show_fps_hud;
            });
            log::info!(
                "display prefs → reduced_motion={reduced_motion} lightweight_display={lightweight_display} show_fps_hud={show_fps_hud}"
            );
        }
        UiAction::LocaleChanged => {
            let locale = ui.state.locale;
            prefs::operator::update_prefs(|prefs| {
                prefs.locale = locale;
            });
            log::info!("gateway locale prefs → {}", locale.code());
        }
        UiAction::LaserConfigChanged => {
            crate::prefs::laser::save(&ui.state.laser);
            log::info!(
                "laser prefs → primary_min={:.2} stick={:.2} show_desktop={}",
                ui.state.laser.laser_show_primary_min,
                ui.state.laser.laser_stickiness,
                ui.state.laser.show_lasers_in_desktop_mode
            );
        }
        UiAction::ExitClientOnly | UiAction::ExitClientAndHost => {
            // Intentional thin glue (x00d0): host stop is session_flow; process teardown
            // needs `ActiveEventLoop` so it stays in the dispatcher (not a flow).
            // Exit Client only abolished: stop supervisor-owned host only.
            // Handover needs room + live host; stop next; then leave_room closes Zenoh
            // before GPU / JobObject teardown races bus threads.
            // Do **not** request_exit yet — `exiting` drops Desktop GPU first, then
            // signals XR so OpenXR teardown does not race companion Vulkan.
            log::info!("system_ui: exit (handover stub + stop supervised host if any)");
            shared.cancel_boot_restore();
            session_flow::exit_stop_supervised_host(shared);
            crate::leave_room(shared, zenoh);
            crate::prefs::laser::flush_blocking();
            event_loop.exit();
        }
        UiAction::ApplyOperatorEndpoints => {
            session_flow::apply_operator_endpoints(ui, shared, zenoh)
        }
        UiAction::RetryConnectionProbe => session_flow::retry_connection_probe(ui, shared),
        UiAction::AuthLogin => session_flow::auth_login(ui, shared, auth_job),
        UiAction::AuthRegister => session_flow::auth_register(ui, shared, auth_job),
        UiAction::AuthLogout => session_flow::auth_logout(ui, shared, zenoh, auth_job, room_bind),
        UiAction::ResetOperatorMismatch => {
            session_flow::reset_operator_mismatch(ui, shared, zenoh, auth_job, room_bind)
        }
        UiAction::StartSession => session_flow::start_session(ui, shared, zenoh, auth_job),
        UiAction::JoinRoom => session_flow::join_room(ui, shared, zenoh, auth_job),
        UiAction::WorldsRefresh => session_flow::start_worlds_catalog_refresh(ui, shared, auth_job),
        UiAction::TosReconsentAccept => tos_flow::accept(ui, shared, auth_job),
        UiAction::WorldsJoinGuest => session_flow::worlds_join_guest(ui, shared, zenoh, auth_job),
        UiAction::WorldsHostRoom => session_flow::worlds_host_room(ui, shared, zenoh, auth_job),
        UiAction::WorldsHostRescue => session_flow::worlds_host_rescue(ui, shared, zenoh, auth_job),
        UiAction::WorldsTakeover => session_flow::worlds_takeover(ui, shared, zenoh, auth_job),
        UiAction::WorldsLeave => session_flow::worlds_leave(ui, shared, zenoh, auth_job, room_bind),
        UiAction::WorldsRejoin => {
            session_flow::worlds_rejoin(ui, shared, zenoh, auth_job, room_bind)
        }
        UiAction::InventoryRefresh => inventory_flow::inventory_refresh(ui, shared),
        UiAction::InventoryTakeOut => {
            inventory_flow::inventory_take_out(ui, shared, zenoh, auth_job)
        }
        UiAction::InventoryOpen => inventory_flow::inventory_open(ui, shared),
        UiAction::InventoryPutBack => inventory_flow::inventory_put_back(ui, shared),
        UiAction::GrabRadialSave(_entity_id) => {
            // Desktop handles this via `App::handle_context_save` (radial status).
        }
        UiAction::GrabRadialDuplicate(_entity_id) => {
            // Desktop handles this via `App::handle_context_duplicate` (radial status).
        }
        UiAction::InventoryDespawn => inventory_flow::inventory_despawn(ui, shared, zenoh),
        UiAction::InventoryVcsPromote => {
            inventory_flow::inventory_vcs_promote(ui, shared, auth_job)
        }
        UiAction::InventoryVcsCommit => inventory_flow::inventory_vcs_commit(ui, shared, auth_job),
        UiAction::InventoryVcsPush => inventory_flow::inventory_vcs_push(ui, shared, auth_job),
        UiAction::RoomSaveChanges => inventory_flow::room_save_changes(ui, shared, zenoh),
        UiAction::RoomKick => session_flow::room_kick(ui, shared),
        UiAction::Voice(op) => ui.apply_voice_op(shared, op),
        UiAction::Report(op) => {
            let _ = ui.apply_report_op(shared, op);
        }
        UiAction::ReportKeepAndLeave => {
            // x0154: keep the explicit draft first; if nothing could be kept the user still
            // leaves (and can report without audio from the recent participants).
            let _ = ui.apply_report_op(shared, crate::system_ui::ReportOp::KeepDraft);
            session_flow::worlds_leave(ui, shared, zenoh, auth_job, room_bind);
        }
        #[cfg(feature = "ai-experimental")]
        UiAction::RoomAiToggleConsent
        | UiAction::RoomAiPreview
        | UiAction::RoomAiConfirmSend
        | UiAction::RoomAiSetBoxRowAnchor
        | UiAction::RoomAiPreviewBoxRow
        | UiAction::RoomAiApproveBoxRow
        | UiAction::RoomAiDiscardBoxRow => {}
        UiAction::None => {}
    }
}
