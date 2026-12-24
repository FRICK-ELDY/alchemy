//! Dash / Keyboard / Candidates pointer UV resolution, click dispatch, and `UiAction` routing.
//!
//! Guarantees: stickiness/press-lock cleared immediately after click dispatch (#556);
//! Desktop-owned HTTP/Zenoh actions hand off via `PresentationGate` and peer queues.
//! Non-guarantees: Dash panel GPU packing (see [`super::ui_pack`]).

use glam::{Quat, Vec3};

use super::super::super::input::{
    pick_open_dash_ui_board, pose_to_ray, UiBoardHitKind, LASER_TIP_GAP,
};
use super::super::grab_scale::hand_index;
use super::super::laser::{DashClickTarget, UiStickySurface};
use super::super::ui_sync::{cancel_xr_boot_restore, enqueue_inventory_peer, enqueue_worlds_peer};
use super::super::XrFrameCore;
use crate::context_radial::HandSide;
use crate::scene::SharedState;
use crate::spatial_lens::{
    canvas_uv_to_world_pos, InteractionLaserConfig, LaserCursorKind, SpatialLensCommand,
};
use crate::system_ui::{UiAction, WidgetId};

impl XrFrameCore {
    /// Resolves Dash / Keyboard / Candidates pointer UV, stickiness, press-lock, tip position,
    /// and context-sensitive cursor kind (#556).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::surface::xr::core) fn resolve_dash_pointer_step(
        &mut self,
        head_pos: Vec3,
        head_orient: Quat,
        smooth_aim_pose: Option<(Vec3, Quat)>,
        laser_hand: Option<HandSide>,
        trigger: [f32; 2],
        select_bool: bool,
        select_down_for_ui: bool,
        cfg: &InteractionLaserConfig,
        dt: f32,
    ) -> (Option<DashClickTarget>, Option<Vec3>, LaserCursorKind) {
        let dash_trigger = match laser_hand {
            Some(HandSide::Left) => trigger[0],
            Some(HandSide::Right) => trigger[1],
            None => 0.0,
        }
        .max(if select_bool { 1.0 } else { 0.0 });
        if !self.ui.state.open {
            if !self.context_radial.open {
                self.laser.clear_dash_ui_stickiness();
            }
            self.ui.clear_pointer();
            self.ui.clear_candidates_pointer();
            return (None, None, LaserCursorKind::Default);
        }
        if let Some(hand) = laser_hand {
            let other = match hand {
                HandSide::Left => HandSide::Right,
                HandSide::Right => HandSide::Left,
            };
            self.laser.clear_ui_stickiness(other);
            self.laser
                .sync_ui_trigger(other, trigger[hand_index(other)]);
        }
        let Some((aim_pos, aim_orient)) = smooth_aim_pose else {
            self.laser.clear_all_ui_stickiness();
            self.laser.sync_ui_trigger(HandSide::Left, trigger[0]);
            self.laser.sync_ui_trigger(HandSide::Right, trigger[1]);
            self.ui.clear_pointer();
            self.ui.clear_candidates_pointer();
            return (None, None, LaserCursorKind::Default);
        };
        let ray = pose_to_ray(aim_pos, aim_orient);
        let dash_vp = self.dash_viewport;
        match pick_open_dash_ui_board(
            head_pos,
            head_orient,
            ray,
            dash_vp,
            self.ui.keyboard.visible,
            self.ui.candidates.visible,
        ) {
            Some(n) if n.kind == UiBoardHitKind::Candidates => {
                if let Some(hand) = laser_hand {
                    self.laser.clear_ui_stickiness(hand);
                    self.laser.sync_ui_trigger(hand, dash_trigger);
                }
                self.ui.clear_keyboard_pointer();
                self.ui.on_candidates_pointer(n.hit.px, n.hit.py);
                let len = (n.hit.t - LASER_TIP_GAP).max(0.01);
                (
                    Some(DashClickTarget::Candidates(n.hit.px, n.hit.py)),
                    Some(ray.origin + ray.dir * len),
                    LaserCursorKind::Text,
                )
            }
            Some(n) if n.kind == UiBoardHitKind::Keyboard => {
                if let Some(hand) = laser_hand {
                    self.laser.clear_ui_stickiness(hand);
                    self.laser.sync_ui_trigger(hand, dash_trigger);
                }
                self.ui.clear_candidates_pointer();
                self.ui.on_keyboard_pointer(n.hit.px, n.hit.py);
                let len = (n.hit.t - LASER_TIP_GAP).max(0.01);
                (
                    Some(DashClickTarget::Keyboard(n.hit.px, n.hit.py)),
                    Some(ray.origin + ray.dir * len),
                    LaserCursorKind::Text,
                )
            }
            Some(n) if n.kind == UiBoardHitKind::Dash => {
                let scroll_dragging = self.ui.state.settings_scroll_drag.is_some()
                    || self.ui.state.organizing_scroll_drag.is_some();
                let raw_hit = self.ui.hit_test_with_rect(n.hit.px, n.hit.py);
                let on_slider =
                    raw_hit.is_some_and(|(id, _)| id.cursor_kind() == LaserCursorKind::Slider);
                let press_locked = laser_hand.is_some_and(|h| self.laser.is_ui_press_locked(h));
                let (visual_uv, hit_uv) = if scroll_dragging || (on_slider && !press_locked) {
                    if let Some(hand) = laser_hand {
                        self.laser.clear_ui_stickiness(hand);
                        self.laser.sync_ui_trigger(hand, dash_trigger);
                    }
                    ([n.hit.px, n.hit.py], [n.hit.px, n.hit.py])
                } else {
                    // Exclude non-interactive full-canvas sinks (Default) so blockers never steal
                    // stickiness from foreground buttons; Slider widgets are handled above.
                    let (hovered_binding, hovered_rect) = raw_hit
                        .filter(|(id, _)| id.cursor_kind() != LaserCursorKind::Default)
                        .map(|(id, r)| ((id as u32) + 1, r))
                        .unwrap_or((0, [0.0; 4]));
                    if let Some(hand) = laser_hand {
                        let res = self.laser.apply_ui_stickiness(
                            hand,
                            UiStickySurface::Dash,
                            [n.hit.px, n.hit.py],
                            hovered_binding,
                            hovered_rect,
                            dash_trigger,
                            cfg,
                            dt,
                        );
                        (res.visual_uv, res.hit_uv)
                    } else {
                        ([n.hit.px, n.hit.py], [n.hit.px, n.hit.py])
                    }
                };
                self.ui.clear_keyboard_pointer();
                self.ui.clear_candidates_pointer();
                self.ui.on_pointer(hit_uv[0], hit_uv[1], select_down_for_ui);
                let dash_header = dash_vp.header(head_pos, head_orient);
                let tip =
                    canvas_uv_to_world_pos(&dash_header, visual_uv[0], visual_uv[1], LASER_TIP_GAP);
                let cursor = if self.ui.state.settings_scroll_drag.is_some()
                    || self.ui.state.organizing_scroll_drag.is_some()
                {
                    LaserCursorKind::Slider
                } else {
                    self.ui
                        .state
                        .hover
                        .map(WidgetId::cursor_kind)
                        .unwrap_or(LaserCursorKind::Default)
                };
                (
                    Some(DashClickTarget::Dash(hit_uv[0], hit_uv[1])),
                    Some(tip),
                    cursor,
                )
            }
            _ => {
                if let Some(hand) = laser_hand {
                    self.laser.clear_ui_stickiness(hand);
                    self.laser.sync_ui_trigger(hand, dash_trigger);
                }
                self.ui.clear_pointer();
                self.ui.clear_candidates_pointer();
                (None, None, LaserCursorKind::Default)
            }
        }
    }

    pub(super) fn handle_select_click(
        &mut self,
        select_down_for_ui: bool,
        dash_click_target: Option<DashClickTarget>,
        laser_hand: Option<HandSide>,
        xr_world_ui_hit: Option<crate::world_ui::WorldUiHit>,
        shared: &SharedState,
    ) {
        // Select click (CPU UI) — reuses the stickiness / press-lock resolved UV (#556 / s-868).
        if select_down_for_ui && !self.select_was_down {
            if let Some(target) = dash_click_target {
                let action = match target {
                    DashClickTarget::Candidates(px, py) => {
                        if let Some(idx) = self.ui.on_candidates_click(px, py) {
                            cancel_xr_boot_restore(&mut self.ui, shared);
                            shared.ime_bridge.request_candidate_select(idx);
                        }
                        UiAction::None
                    }
                    DashClickTarget::Keyboard(px, py) => {
                        cancel_xr_boot_restore(&mut self.ui, shared);
                        let action = self.ui.on_keyboard_click(px, py);
                        self.ui.flush_ime_injects_to_bridge(shared);
                        self.ui.push_dash_logic(shared);
                        action
                    }
                    DashClickTarget::Dash(px, py) => {
                        cancel_xr_boot_restore(&mut self.ui, shared);
                        let action = self.ui.on_click(px, py);
                        self.ui.flush_ime_injects_to_bridge(shared);
                        action
                    }
                };
                self.dispatch_ui_action(action, shared);
                // Clear stickiness / press-lock after click dispatch so tab switches, modals,
                // or layout changes never inherit a stale sticky rect or 150ms lock (#556).
                if let Some(hand) = laser_hand {
                    self.laser.clear_ui_stickiness(hand);
                }
            } else if let Some(hit) = xr_world_ui_hit {
                let scene = shared.scene_store.load();
                let hit_tf_cid = matches!(
                    hit.kind,
                    crate::world_ui::WorldUiWidgetKind::TextField { .. }
                )
                .then_some(hit.component_id);
                if self.world_ui_volatile.text_field().is_focused()
                    && self.world_ui_volatile.text_field().focused_component() != hit_tf_cid
                {
                    if let Some(commit) = self.world_ui_volatile.blur_text_field(&scene) {
                        if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                            q.push(SpatialLensCommand::WorldUiCommit(commit));
                        }
                    }
                }
                match hit.kind {
                    crate::world_ui::WorldUiWidgetKind::Button { .. }
                    | crate::world_ui::WorldUiWidgetKind::Checkbox { .. } => {
                        if let Some(commit) =
                            crate::world_ui::WorldUiVolatileState::build_click_commit(&scene, &hit)
                        {
                            if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                                q.push(SpatialLensCommand::WorldUiCommit(commit));
                            }
                        }
                        if let Some(hand) = laser_hand {
                            self.laser.clear_ui_stickiness(hand);
                        }
                    }
                    crate::world_ui::WorldUiWidgetKind::Slider { .. } => {
                        let _ =
                            self.world_ui_volatile
                                .begin_slider_drag(&scene, &hit, hit.canvas_uv);
                    }
                    crate::world_ui::WorldUiWidgetKind::ScrollRect { .. } => {
                        let _ = self
                            .world_ui_volatile
                            .begin_scroll_drag(&hit, hit.canvas_uv);
                    }
                    crate::world_ui::WorldUiWidgetKind::TextField { .. } => {
                        if self.world_ui_volatile.text_field().focused_component()
                            != Some(hit.component_id)
                        {
                            self.world_ui_volatile.focus_text_field(
                                &scene,
                                hit.canvas_entity_id,
                                hit.entity_id,
                                hit.component_id,
                            );
                        }
                    }
                    crate::world_ui::WorldUiWidgetKind::InteractionBlock { .. }
                    | crate::world_ui::WorldUiWidgetKind::ModalBackdrop { .. } => {}
                }
            } else if self.world_ui_volatile.text_field().is_focused()
                && !self.lens_kb_hit_active
            {
                let scene = shared.scene_store.load();
                if let Some(commit) = self.world_ui_volatile.blur_text_field(&scene) {
                    if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                        q.push(SpatialLensCommand::WorldUiCommit(commit));
                    }
                }
            }
        } else if !select_down_for_ui
            && self.select_was_down
            && self.world_ui_volatile.is_dragging()
        {
            // Release of XR World UI Slider / ScrollRect drag: emit at most 1 signed EditSetField.
            if let Some(commit) = self.world_ui_volatile.end_slider_drag() {
                if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                    q.push(SpatialLensCommand::WorldUiCommit(commit));
                }
            }
            self.world_ui_volatile.end_scroll_drag();
        }
        self.select_was_down = select_down_for_ui;
    }

    fn dispatch_ui_action(&mut self, action: UiAction, shared: &SharedState) {
        match action {
            UiAction::ExitClientOnly | UiAction::ExitClientAndHost => {
                shared.cancel_boot_restore();
                self.apply_xr_garden_handoff(crate::gateway_scene::GardenHandoffEvent::Shutdown);
                log::info!("XR UI: exit (handover + stop local host via Desktop)");
                shared.presentation.request_host_shutdown();
                self.exit_requested = true;
            }
            UiAction::ApplyOperatorEndpoints | UiAction::RetryConnectionProbe => {
                shared.cancel_boot_restore();
                if matches!(action, UiAction::ApplyOperatorEndpoints) {
                    self.apply_xr_garden_handoff(
                        crate::gateway_scene::GardenHandoffEvent::LoggedOutOrSwitched,
                    );
                }
                self.ui.push_dash_logic(shared);
                if matches!(action, UiAction::ApplyOperatorEndpoints) {
                    shared.presentation.request_apply_operator_endpoints();
                    self.ui.state.connection.home_status =
                        "Applying server… (Desktop owns endpoints)".into();
                } else {
                    shared.presentation.request_retry_connection_probe();
                }
                self.ui.rebuild();
            }
            UiAction::AuthLogin => {
                shared.cancel_boot_restore();
                self.ui.push_dash_logic(shared);
                if let Ok(mut slot) = shared.xr_auth_handoff.lock() {
                    *slot = Some(crate::surface::XrAuthHandoff::Login {
                        identifier: self.ui.state.connection.home_identifier.clone(),
                        password: self.ui.state.connection.home_password.clone(),
                        remember: self.ui.state.connection.home_remember_me,
                    });
                }
                shared.presentation.request_auth_login();
                self.ui.state.connection.home_status =
                    "Signing in… (Desktop owns auth HTTP)".into();
                self.ui.rebuild();
            }
            UiAction::AuthRegister => {
                shared.cancel_boot_restore();
                self.ui.push_dash_logic(shared);
                if let Ok(mut slot) = shared.xr_auth_handoff.lock() {
                    *slot = Some(crate::surface::XrAuthHandoff::Register {
                        username: self.ui.state.connection.home_username.clone(),
                        email: self.ui.state.connection.home_email.clone(),
                        birthday: self.ui.state.connection.home_birthday.clone(),
                        password: self.ui.state.connection.home_password.clone(),
                        remember: self.ui.state.connection.home_remember_me,
                        tos_agreed: self.ui.state.connection.home_tos_agreed,
                    });
                }
                shared.presentation.request_auth_register();
                self.ui.state.connection.home_status =
                    "Registering… (Desktop owns auth HTTP)".into();
                self.ui.rebuild();
            }
            UiAction::AuthLogout | UiAction::ResetOperatorMismatch => {
                shared.cancel_boot_restore();
                self.apply_xr_garden_handoff(
                    crate::gateway_scene::GardenHandoffEvent::LoggedOutOrSwitched,
                );
                if matches!(action, UiAction::ResetOperatorMismatch) {
                    shared.presentation.request_reset_operator_mismatch();
                } else {
                    shared.presentation.request_leave();
                }
                self.tools.reset_all();
                self.tool_trigger_was_down = [false; 2];
                self.ui.state.end_session_enter();
                let r = &mut self.ui.state.room;
                (
                    r.worlds_waiting_host,
                    r.worlds_host_disconnect,
                    r.worlds_can_host_rescue,
                ) = (false, false, false);
                (r.worlds_seen_frame_tick, r.worlds_last_frame_at) = (None, None);
                (
                    r.worlds_in_room,
                    r.worlds_key_stale,
                    r.in_session_peer,
                    r.inventory_live_peer,
                ) = (false, false, false, false);
                r.worlds_rooms.clear();
                (
                    r.worlds_selected,
                    r.worlds_catalog_scroll,
                    r.worlds_catalog_scroll_accum,
                ) = (None, 0, 0.0);
                r.worlds_status.clear();
                r.worlds_catalog_state = crate::system_ui::WorldsCatalogState::Idle;
                r.home_resume_room = None;
                if self.ui.state.tab == crate::system_ui::DashTab::Room {
                    self.ui.state.tab = crate::system_ui::DashTab::Home;
                }
                self.ui.state.room_sub_tab = crate::system_ui::RoomSubTab::Settings;
                self.ui.state.connection.home_logged_in_as = None;
                self.ui.state.connection.home_affiliation =
                    crate::api::auth::AffiliationState::Pending;
                self.ui.state.room.home_create_open = false;
                self.ui.state.connection.shell = crate::system_ui::OnboardingShell::Step1Operator;
                self.ui.state.connection.home_status =
                    "Signing out… (Desktop owns Zenoh leave) — choose where to connect".into();
                self.ui.state.reload_connection_profiles();
                self.ui.mark_dash_chrome_dirty();
                self.ui.mark_dash_logic_dirty();
                self.ui.rebuild();
            }
            UiAction::WorldsLeave | UiAction::ReportKeepAndLeave => {
                // x0154: "keep audio for report and leave" keeps the explicit draft first; when
                // nothing could be kept the user still leaves (and can report without audio).
                if action == UiAction::ReportKeepAndLeave {
                    let _ = self
                        .ui
                        .apply_report_op(shared, crate::system_ui::ReportOp::KeepDraft);
                }
                shared.presentation.request_session_leave();
                self.apply_xr_garden_handoff(crate::gateway_scene::GardenHandoffEvent::RoomLeft);
                self.tools.reset_all();
                self.tool_trigger_was_down = [false; 2];
                self.ui.state.end_session_enter();
                self.ui.state.room.worlds_waiting_host = false;
                self.ui.state.room.worlds_host_disconnect = false;
                self.ui.state.room.worlds_in_room = false;
                self.ui.state.room.worlds_status = "Leaving… (Desktop owns Zenoh leave)".into();
                self.ui.state.room.in_session_peer = false;
                self.ui.state.room.inventory_live_peer = false;
                if self.ui.state.tab == crate::system_ui::DashTab::Room {
                    self.ui.state.tab = crate::system_ui::DashTab::Home;
                }
                self.ui.mark_dash_chrome_dirty();
                self.ui.mark_dash_logic_dirty();
                self.ui.rebuild();
            }
            UiAction::WorldsRejoin => {
                shared.presentation.request_rejoin();
                self.ui.state.room.worlds_status = "Rejoining… (Desktop owns HTTP/Zenoh)".into();
                self.ui.mark_dash_chrome_dirty();
                self.ui.mark_dash_form_dirty();
                self.ui.rebuild();
            }
            UiAction::StartSession => {
                // x0123: PCVR companion owns HTTP/Zenoh/HostSupervisor — pull form on Desktop.
                self.ui.push_dash_logic(shared);
                shared.presentation.request_start_session();
                self.ui.state.connection.home_status =
                    "Starting session… (Desktop owns host HTTP/Zenoh)".into();
                self.ui.mark_dash_form_dirty();
                self.ui.rebuild();
            }
            UiAction::WorldsHostRescue => {
                // x0123: push chrome so Desktop sees server_operator; rescue eligibility stays Desktop-local.
                self.ui.push_dash_logic(shared);
                shared.presentation.request_host_rescue();
                self.ui.state.room.worlds_status =
                    "Hosting… (Desktop owns Host Rescue HTTP/Zenoh)".into();
                self.ui.state.connection.home_status = self.ui.state.room.worlds_status.clone();
                self.ui.mark_dash_form_dirty();
                self.ui.rebuild();
            }
            action @ (UiAction::JoinRoom
            | UiAction::WorldsRefresh
            | UiAction::WorldsJoinGuest
            | UiAction::WorldsHostRoom
            | UiAction::WorldsTakeover
            | UiAction::RoomKick) => {
                enqueue_worlds_peer(&mut self.ui, shared, action);
            }
            action @ (UiAction::InventoryOpen
            | UiAction::InventoryRefresh
            | UiAction::InventoryTakeOut
            | UiAction::InventoryPutBack
            | UiAction::InventoryDespawn
            | UiAction::InventoryVcsPromote
            | UiAction::InventoryVcsCommit
            | UiAction::InventoryVcsPush
            | UiAction::RoomSaveChanges) => {
                enqueue_inventory_peer(&mut self.ui, shared, action);
            }
            UiAction::HotswitchAutoChanged => {
                shared
                    .presentation
                    .set_hotswitch_auto(self.ui.state.hotswitch_auto);
                if self.ui.state.hotswitch_auto {
                    shared
                        .presentation
                        .auto_suppressed
                        .store(false, std::sync::atomic::Ordering::SeqCst);
                    self.ui.state.hotswitch_suppressed = false;
                    self.ui.state.refresh_hotswitch_label();
                }
                self.ui.rebuild();
            }
            UiAction::ServerOperatorChanged
            | UiAction::DesktopHudHelpChanged
            | UiAction::DisplayPrefsChanged
            | UiAction::LocaleChanged => {
                let s = &self.ui.state;
                crate::prefs::operator::update_prefs(|p| match action {
                    UiAction::ServerOperatorChanged => p.server_operator = s.server_operator,
                    UiAction::DesktopHudHelpChanged => {
                        p.show_desktop_hud_help = s.show_desktop_hud_help
                    }
                    UiAction::DisplayPrefsChanged => {
                        (p.reduced_motion, p.lightweight_display, p.show_fps_hud) =
                            (s.reduced_motion, s.lightweight_display, s.show_fps_hud);
                    }
                    UiAction::LocaleChanged => p.locale = s.locale,
                    _ => {}
                });
            }
            UiAction::LaserConfigChanged => crate::prefs::laser::save(&self.ui.state.laser),
            UiAction::Voice(op) => self.ui.apply_voice_op(shared, op),
            UiAction::Report(op) => _ = self.ui.apply_report_op(shared, op),
            UiAction::GrabRadialSave(_)
            | UiAction::GrabRadialDuplicate(_)
            | UiAction::TosReconsentAccept
            | UiAction::None => {}
            #[cfg(feature = "ai-experimental")]
            UiAction::RoomAiToggleConsent
            | UiAction::RoomAiPreview
            | UiAction::RoomAiConfirmSend
            | UiAction::RoomAiSetBoxRowAnchor
            | UiAction::RoomAiPreviewBoxRow
            | UiAction::RoomAiApproveBoxRow
            | UiAction::RoomAiDiscardBoxRow => {}
        }
    }
}
