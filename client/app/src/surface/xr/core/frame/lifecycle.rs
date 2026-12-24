//! [`XrFrameCore`] construction, pre-frame sync, hotswitch yield/resume, locomotion,
//! menu edge, and per-hand controller grip Grab state machine.
//!
//! Guarantees: deterministic hotswitch yield cleanup, fail-closed Context Save timeout,
//! and strict grip-only world Grab transitions (#560).
//! Non-guarantees: full per-frame orchestration (see [`super::step`]).

use alchemy_protocol::DEFAULT_MOVE_SPEED;
use glam::Quat;

use super::super::super::loco::{
    combine_turn_axes, intent_from_sticks, stage_move_to_world, STICK_DEADZONE,
};
use super::super::super::sample::XrInputSample;
use super::super::grab_scale::{
    hand_index, mask_locomotion_sticks, select_grab_gate, update_grip_hysteresis, GrabGate,
    HeldGrabState,
};
use super::super::laser::XrLaserHands;
use super::super::ui_sync::sync_xr_hotswitch_ui;
use super::super::{XrFrameCore, CONTEXT_SAVE_TIMEOUT, UI_CANVAS_H, UI_CANVAS_W};
use crate::context_radial::{ContextRadialState, ContextRadialUix, HandSide};
use crate::scene::{MoveIntent, SharedState};
use crate::spatial_lens::SpatialLensController;
use crate::system_ui::dash_panel::{DashPanelPack, XrDashViewport};
use crate::system_ui::paint::AdaptedLayout;
use crate::system_ui::SystemUi;
use crate::turn::{update_turn_yaw, TURN_DEADZONE};
use crate::virtual_keyboard::VirtualKeyboardState;

impl XrFrameCore {
    /// Construct an XR frame core hydrated from persisted operator and laser prefs.
    pub fn new(shared: &SharedState) -> Self {
        let prefs = crate::prefs::operator::load();
        let laser = crate::prefs::laser::load();
        Self::new_with_prefs(shared, &prefs, laser)
    }

    /// Hermetic test constructor using default prefs (immune to disk prefs and parallel env mutations).
    #[cfg(test)]
    pub(crate) fn new_for_test(shared: &SharedState) -> Self {
        Self::new_with_prefs(
            shared,
            &crate::prefs::operator::OnboardingPrefs::default(),
            crate::spatial_lens::InteractionLaserConfig::default(),
        )
    }

    /// Construct an XR frame core with explicit prefs (no disk or env I/O).
    pub(crate) fn new_with_prefs(
        shared: &SharedState,
        prefs: &crate::prefs::operator::OnboardingPrefs,
        laser: crate::spatial_lens::InteractionLaserConfig,
    ) -> Self {
        let mut ui = SystemUi::new();
        // false: Desktop authors session shell / Inventory Live peers (x007f / x0123).
        // Start/HostRescue still emit UiAction; this surface delegates via PresentationGate.
        ui.state.room.home_session_actions_enabled = false;
        ui.vr_keyboard_enabled = true;
        ui.state.room.home_room_id = shared.get_room_id().to_string();
        ui.state.hotswitch_available = false;
        ui.state.hotswitch_auto = shared
            .presentation
            .hotswitch_auto
            .load(std::sync::atomic::Ordering::SeqCst);
        ui.state.hotswitch_suppressed = shared
            .presentation
            .auto_suppressed
            .load(std::sync::atomic::Ordering::SeqCst);
        ui.state.refresh_hotswitch_label();
        ui.state.server_operator = prefs.server_operator;
        ui.state.show_desktop_hud_help = prefs.show_desktop_hud_help;
        ui.state.reduced_motion = prefs.reduced_motion;
        ui.state.lightweight_display = prefs.lightweight_display;
        ui.state.show_fps_hud = prefs.show_fps_hud;
        ui.state.locale = prefs.locale;
        ui.state.connection.connection_profiles = prefs.recent_profiles();
        ui.state.laser = laser;
        if shared.overlay_asset_home_status(&mut ui.state.connection.home_status) {
            ui.state.open = true;
            ui.state.tab = crate::system_ui::DashTab::Home;
            ui.mark_dash_logic_dirty();
        }
        ui.pull_dash_logic(shared);
        let dash_viewport = XrDashViewport::default();
        let _ = ui.set_density(alchemy_ui_core::Density::Vr);
        let _ =
            ui.set_logical_canvas_size(dash_viewport.logical_w_dmm, dash_viewport.logical_h_dmm);

        let mut context_radial = ContextRadialState::default();
        context_radial.canvas_w = UI_CANVAS_W as f32;
        context_radial.canvas_h = UI_CANVAS_H as f32;

        let initial_room_id = shared.get_room_id().to_string();
        let initial_room_save_live = ui.state.room_save_live();
        Self {
            ui,
            dash_viewport,
            dash_pack: DashPanelPack::default(),
            nameplate_cache: crate::nameplate::NameplateCache::default(),
            world_ui: crate::world_ui::UixEngine::new(),
            world_ui_hover: crate::world_ui::WorldUiHoverState::default(),
            world_ui_volatile: crate::world_ui::WorldUiVolatileState::new(),
            ui_upload_headers: Vec::new(),
            ui_upload_prims: Vec::new(),
            menu_was_down: false,
            select_was_down: false,
            context_was_down_l: false,
            context_was_down_r: false,
            context_radial,
            context_uix: ContextRadialUix::new(),
            context_sync: crate::context_radial::ContextRadialSyncTracker::new(),
            context_board: None,
            context_leave_miss: 0,
            context_pending_anchor: None,
            context_save_pending: false,
            context_save_correlation: None,
            context_save_corr_seq: 0,
            context_save_owner: None,
            context_save_started_at: None,
            held_grab: None,
            ref_grab_hand: None,
            dual_editor: crate::dual_editor::DualEditorInteraction::new(),
            node_browser: crate::node_browser::NodeBrowserController::new(),
            dual_editor_trigger_was_down: [false; 2],
            grip_held: [false; 2],
            tools: crate::tools::PerHandToolEquipState::new(),
            tool_trigger_was_down: [false; 2],
            last_room_id: initial_room_id,
            was_room_save_live: initial_room_save_live,
            view_yaw: 0.0,
            snap_armed: true,
            was_vr_active: true,
            laser: XrLaserHands::default(),
            logged_box_count: None,
            pending_resume_snap: false,
            lens: SpatialLensController::new(),
            lens_keyboard: VirtualKeyboardState::default(),
            lens_keyboard_view: AdaptedLayout::default(),
            lens_kb_primary_was_down: false,
            lens_kb_hit_active: false,
            xr_text_apply_seq: 0,
            last_xr_apply_clear_epoch: shared.avatar_rig_clear_epoch(),
            pending_formula_publish: Vec::new(),
            pending_shader_publish: Vec::new(),
            catalog_thumbnails: crate::system_ui::catalog_thumbnails::CatalogThumbnailCache::new(),
            last_thumb_scope: None,
            last_grab_scale_scrub: None,
            user_scale_start_dist: None,
            user_scale_base: 1.0,
            garden: crate::gateway_scene::GardenInteractionState::default(),
            garden_handoff: crate::gateway_scene::GardenHandoffController::new(),
            garden_scenery: crate::gateway_scene::GardenSceneryController::new(),
            xr_garden_input: crate::gateway_scene::XrGardenInputController::default(),
            garden_gpu_release_pending: false,
            garden_gpu_shutdown_pending: false,
            exit_requested: false,
        }
    }

    /// Update the physical-dimensions-based XR Dash viewport and relayout Dash if logical dmm changed (s-994).
    ///
    /// Keeps layout, GPU panel packing, and ray hit-testing synchronized to the same board.
    /// Returns `true` when the viewport changed (including same-ratio physical/distance changes).
    // 公開API (s-994): XR Dash の物理寸法・距離変更時のビューポート更新境界
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_dash_viewport(&mut self, viewport: XrDashViewport) -> bool {
        if self.dash_viewport == viewport {
            return false;
        }
        self.dash_viewport = viewport;
        let _ = self
            .ui
            .set_logical_canvas_size(viewport.logical_w_dmm, viewport.logical_h_dmm);
        true
    }

    /// Dash / IME / KeyStale / inventory / Context Save settle (runs even when session not focused).
    pub fn pre_frame(&mut self, shared: &SharedState) {
        self.ui.pull_dash_logic(shared);
        self.ui.flush_ime_injects_to_bridge(shared);
        let _ = self.ui.pull_ime_snapshot(shared);
        let _ = shared.poll_pending_room_aead_grace();
        let stale = shared.key_stale();
        if self.ui.state.room.worlds_key_stale != stale {
            self.ui.state.room.worlds_key_stale = stale;
            if stale {
                self.ui.state.room.worlds_status = "Room updated — reconnect required".into();
                self.ui.state.open = true;
                self.ui.state.tab = crate::system_ui::DashTab::Home;
                self.ui.state.connection.shell = crate::system_ui::OnboardingShell::Dash;
            }
            self.ui.mark_dash_chrome_dirty();
            self.ui.rebuild();
        }
        let voice = self.ui.pull_voice(shared);
        let (mirror_dirty, put_back) = self.ui.pull_inventory_mirror(shared);
        let worlds_mirror_dirty = self.ui.pull_worlds_mirror(shared);
        let mut inventory_ui_dirty = mirror_dirty || worlds_mirror_dirty || voice;
        if self.ui.state.tab == crate::system_ui::DashTab::Inventory {
            inventory_ui_dirty |= self.ui.sync_inventory_scene_meshes(shared);
        }
        if inventory_ui_dirty {
            self.ui.rebuild();
        }
        if self.context_save_pending {
            let mut settled = false;
            if let Some((ok, corr)) = put_back {
                if corr == self.context_save_correlation {
                    settled = true;
                    self.context_save_pending = false;
                    self.context_save_correlation = None;
                    self.context_save_started_at = None;
                    if ok {
                        self.held_grab = None;
                        self.last_grab_scale_scrub = None;
                        shared.clear_held_grab_prediction();
                        self.context_radial.close();
                        self.context_board = None;
                        self.context_leave_miss = 0;
                    } else {
                        if !self.context_radial.open {
                            let hand = self.context_save_owner.unwrap_or(HandSide::Right);
                            let _ = self.context_radial.toggle_or_reanchor(hand);
                            self.context_board = None;
                            self.context_leave_miss = 0;
                        }
                        let st = self.ui.state.inventory_status.clone();
                        self.context_radial.set_status(if st.is_empty() {
                            "put_back failed".into()
                        } else {
                            st
                        });
                    }
                    self.context_save_owner = None;
                }
            }
            if !settled
                && self
                    .context_save_started_at
                    .is_some_and(|t| t.elapsed() >= CONTEXT_SAVE_TIMEOUT)
            {
                self.context_save_pending = false;
                self.context_save_correlation = None;
                self.context_save_started_at = None;
                if !self.context_radial.open {
                    let hand = self.context_save_owner.unwrap_or(HandSide::Right);
                    let _ = self.context_radial.toggle_or_reanchor(hand);
                    self.context_board = None;
                    self.context_leave_miss = 0;
                }
                self.context_radial
                    .set_status("Save timed out (Desktop busy?)");
                self.context_save_owner = None;
            }
        }
        sync_xr_hotswitch_ui(&mut self.ui, shared);
        let cur_room_id = shared.get_room_id();
        let cur_room_save_live = self.ui.state.room_save_live();
        let cur_clear_epoch = shared.avatar_rig_clear_epoch();
        if cur_room_id.as_ref() != self.last_room_id.as_str()
            || (self.was_room_save_live && !cur_room_save_live)
            || cur_clear_epoch != self.last_xr_apply_clear_epoch
        {
            self.last_xr_apply_clear_epoch = cur_clear_epoch;
            self.pending_formula_publish.clear();
            self.pending_shader_publish.clear();
        }
        if cur_room_id.as_ref() != self.last_room_id.as_str()
            || (self.was_room_save_live && !cur_room_save_live)
        {
            self.tools.reset_all();
            self.node_browser.reset();
            self.tool_trigger_was_down = [false; 2];
        }
        self.drain_xr_text_apply_results_and_commits(shared);
        if cur_room_id.as_ref() != self.last_room_id.as_str() {
            self.last_room_id.clear();
            self.last_room_id.push_str(cur_room_id.as_ref());
            self.dual_editor.clear_pending_pull_wires();
        }
        self.was_room_save_live = cur_room_save_live;
        let scene_now = shared.scene_store.load();
        self.tools.sync_from_scene(&scene_now);
        self.dual_editor.sync_from_scene(&scene_now);
    }

    pub fn push_dash_logic(&mut self, shared: &SharedState) {
        self.ui.push_dash_logic(shared);
    }

    /// Hotswitch yield/resume edge. Call **before** `frame_wait.wait` (same as pre-x0120).
    pub fn apply_vr_active_edge(&mut self, shared: &SharedState, vr_active: bool) {
        let resuming_vr = !self.was_vr_active && vr_active;
        if self.was_vr_active && !vr_active {
            self.held_grab = None;
            self.ref_grab_hand = None;
            self.lens.release_held_ref();
            self.grip_held = [false; 2];
            self.tool_trigger_was_down = [false; 2];
            self.last_grab_scale_scrub = None;
            self.xr_garden_input.clear_all_inputs(&mut self.garden);
            shared.clear_held_grab_prediction();
            shared.clear_move_intent();
            shared.set_local_xr_avatar_anchors(None);
            self.laser.clear_had();
            self.laser.empty_streak = 0;
            log::info!("hotswitch: XR cleared Intent / yielded to Desktop");
        }
        self.was_vr_active = vr_active;
        // Snap on the next rendered frame only (not empty compositor blanks).
        if resuming_vr {
            self.pending_resume_snap = true;
        }
    }

    /// Empty present path after wait/begin (`!vr_active || !should_render`).
    pub fn on_empty_compositor_frame(&mut self, shared: &SharedState, should_render: bool) {
        if !should_render {
            self.laser.note_empty_frame();
        }
        self.ui.push_dash_logic(shared);
    }

    /// Computes this frame's locomotion `MoveIntent` and advances `self.view_yaw`
    /// using the already-resolved `ui.state.open`, `held_grab`, and `context_radial.open`.
    pub(in crate::surface::xr::core) fn compute_locomotion_intent(
        &mut self,
        input: &XrInputSample,
        dt: f32,
        user_scale: f32,
    ) -> MoveIntent {
        let left_ori = input.aim[0].map(|(_, o)| o).unwrap_or(Quat::IDENTITY);
        let right_ori = input.aim[1].map(|(_, o)| o).unwrap_or(Quat::IDENTITY);
        let dash_open = self.ui.state.open;
        let max_speed = self.ui.state.max_speed;
        let turn_settings = self.ui.state.turn;
        let mut intent = MoveIntent {
            suppress: dash_open,
            ..Default::default()
        };
        if !dash_open {
            let loco_sticks = mask_locomotion_sticks(
                input.stick,
                self.held_grab.map(|g| g.hand),
                self.context_radial.open,
            );
            let turn_axis = combine_turn_axes(loco_sticks[0].x, loco_sticks[1].x);
            self.view_yaw = update_turn_yaw(
                self.view_yaw,
                turn_axis,
                turn_settings,
                dt,
                &mut self.snap_armed,
                TURN_DEADZONE,
            );
            let stage_move = intent_from_sticks(
                left_ori,
                (loco_sticks[0].x, loco_sticks[0].y),
                right_ori,
                (loco_sticks[1].x, loco_sticks[1].y),
                max_speed,
                DEFAULT_MOVE_SPEED,
                STICK_DEADZONE,
            );
            let v = stage_move_to_world(stage_move, self.view_yaw, user_scale);
            intent.move_x = v.x;
            intent.move_y = v.y;
            intent.move_z = v.z;
        }
        intent
    }

    /// Writes `MoveIntent` from thumbsticks + aim pose (or suppresses when Dash is open).
    pub fn apply_locomotion(&mut self, input: &XrInputSample, dt: f32, shared: &SharedState) {
        let intent = self.compute_locomotion_intent(input, dt, shared.user_scale_uniform());
        if let Ok(mut slot) = shared.intent.lock() {
            *slot = intent;
        }
    }

    /// Menu rising edge → dash toggle (closes Context when opening).
    pub fn apply_menu_edge(&mut self, menu_down: bool) {
        if menu_down && !self.menu_was_down {
            self.ui.toggle();
            if self.ui.state.open {
                self.context_radial.close();
                self.context_board = None;
                self.context_leave_miss = 0;
                self.context_pending_anchor = None;
            }
            log::info!("XR menu → system_ui open={}", self.ui.state.open);
        }
        self.menu_was_down = menu_down;
    }

    /// Per-hand controller grip state machine for world Grab (#560).
    ///
    /// - World Grab is driven strictly by `input.grab` (controller grip), never by
    ///   Primary trigger or `select`.
    /// - Starting a grab requires a rising edge on that hand's grip while its ray
    ///   hits a grabbable box (holding grip across a box or across Dash/Context
    ///   transitions will not auto-grab).
    /// - Releasing the owning hand's grip immediately drops `held_grab` regardless
    ///   of the opposite hand's grip state.
    pub(in crate::surface::xr::core) fn apply_grab_hold(
        &mut self,
        grip_analog: [f32; 2],
        world_hits: [Option<HeldGrabState>; 2],
        gate: GrabGate,
    ) -> Option<HeldGrabState> {
        let prev = self.grip_held;
        let next = [
            update_grip_hysteresis(prev[0], grip_analog[0]),
            update_grip_hysteresis(prev[1], grip_analog[1]),
        ];
        self.grip_held = next;

        match gate {
            GrabGate::Blocked => {
                if let Some(released) = self.held_grab.take() {
                    log::info!("XR Grab hold release (blocked)");
                    return Some(released);
                }
            }
            GrabGate::Frozen => {}
            GrabGate::Active => {
                if let Some(held) = self.held_grab {
                    if !next[hand_index(held.hand)] {
                        self.held_grab = None;
                        log::info!("XR Grab hold release hand={:?}", held.hand);
                        return Some(held);
                    }
                    return None;
                }
                for hand in [HandSide::Right, HandSide::Left] {
                    let idx = hand_index(hand);
                    if next[idx] && !prev[idx] {
                        if let Some(candidate) = world_hits[idx] {
                            self.held_grab = Some(candidate);
                            log::info!(
                                "XR Grab hold begin hand={:?} entity={} dist={:.2}",
                                hand,
                                candidate.entity_id,
                                candidate.distance
                            );
                            return None;
                        }
                    }
                }
            }
        }
        None
    }

    /// Applies world Grab state directly from an [`XrInputSample`], ensuring only
    /// `input.grab` drives Grab (never `input.trigger` or `input.select`) and honoring
    /// Dash / Context / hotswitch-resume gates (#560).
    /// Returns the released [`HeldGrabState`] when a hold ends (#565).
    pub(in crate::surface::xr::core) fn apply_grab_from_sample(
        &mut self,
        input: &XrInputSample,
        world_hits: [Option<HeldGrabState>; 2],
        resuming_from_yield: bool,
    ) -> Option<HeldGrabState> {
        let gate = select_grab_gate(
            self.ui.state.open,
            self.context_radial.open,
            resuming_from_yield,
        );
        self.apply_grab_hold(input.grab, world_hits, gate)
    }

    #[cfg(test)]
    pub fn held_grab(&self) -> Option<u32> {
        self.held_grab.map(|g| g.entity_id)
    }

    #[cfg(test)]
    pub fn held_grab_hand(&self) -> Option<HandSide> {
        self.held_grab.map(|g| g.hand)
    }
}
