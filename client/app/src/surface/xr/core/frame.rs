//! Per-frame [`XrFrameCore`] execution: Dash, Context Radial, Spatial Lens, Virtual Keyboard,
//! Grab / bimanual scale, locomotion, and laser beam assembly (x0120).
//!
//! Guarantees: one deterministic frame step from `XrInputSample` to `XrFrameDraw`.
//! Non-guarantees: GPU rendering or OpenXR session lifecycle.

use std::time::{Duration, Instant};

use alchemy_protocol::DEFAULT_MOVE_SPEED;
use glam::{Mat4, Quat, Vec3};

use super::super::input::{
    classify_context_board_ray, dash_hit_header, laser_length_context_board,
    laser_length_from_world_hit, pick_open_dash_ui_board, pose_to_ray, ray_hit_keyboard_board,
    ContextBoardRayHit, UiBoardHitKind, LASER_TIP_GAP, OPEN_AIR_LASER_LENGTH, QUAD_DISTANCE,
};
use super::super::loco::{
    combine_turn_axes, intent_from_sticks, stage_move_to_world, STICK_DEADZONE,
};
use super::super::sample::XrInputSample;
use super::super::wgpu_overlays::{LaserBeamDraw, LASER_BEAM_SLOTS};
use crate::context_radial::{self, ContextEvent, ContextItemId, ContextRadialState, HandSide};
use crate::scene::{MoveIntent, SharedState};
use crate::spatial_lens::{
    canvas_uv_to_world_pos, FrameViewPair, GpuPanelHeader, InteractionLaserConfig, LaserCursorKind,
    QuadraticBezier3, SpatialLensCommand, SpatialLensController, SpatialLensPointerInput,
};
use crate::system_ui::dash_panel::{
    context_board_world_matrix, DashPanelPack, QUAD_HEIGHT, QUAD_WIDTH,
};
use crate::system_ui::paint::AdaptedLayout;
use crate::system_ui::{InventoryPeerRequest, SystemUi, UiAction, WidgetId};
use crate::turn::{update_turn_yaw, TURN_DEADZONE};
use crate::virtual_keyboard::{
    apply_keyboard_hover_colors, build_keyboard_view, KeyboardEvent, PaintDirty, PressResult,
    VirtualKeyboardState,
};
use crate::world_hit::{ray_hit_grabbable_boxes_with_extents, BoxHit};

use super::grab_scale::{
    apply_stick_grab_manipulate, build_held_grab_state, grab_anchor_stage_pos, hand_index,
    mask_locomotion_sticks, opposite_hand, resolve_active_aim_pose, resolve_held_grab_world_aim,
    select_grab_gate, update_grip_hysteresis, write_grab_intent, xr_bimanual_grab_scale_active,
    xr_bimanual_latch_update, xr_bimanual_uniform_scale_from_hand_dist,
    xr_floor_model_from_user_root, xr_grab_release_scale_command, xr_user_scale_gate,
    xr_user_scale_uniform_from_hand_dist, GrabGate, HeldGrabState, XR_BIMANUAL_MIN_HAND_DIST,
};
use super::laser::{
    ray_to_world, select_laser_hand, snap_and_freeze_context, xr_laser_draw_hands, DashClickTarget,
    UiStickySurface, XrLaserDrawHandsInput, XrLaserHands,
};
use super::ui_sync::{enqueue_inventory_peer, enqueue_worlds_peer, sync_xr_hotswitch_ui};
use super::{
    XrFrameCore, XrFrameDraw, CONTEXT_AIM_PENDING_FRAMES, CONTEXT_SAVE_TIMEOUT,
    PRIMARY_TRIGGER_THRESHOLD, UI_CANVAS_H, UI_CANVAS_W,
};

impl XrFrameCore {
    pub fn new(shared: &SharedState) -> Self {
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
        {
            let prefs = crate::prefs::operator::load();
            ui.state.server_operator = prefs.server_operator;
            ui.state.show_desktop_hud_help = prefs.show_desktop_hud_help;
            ui.state.connection.connection_profiles = prefs.recent_profiles();
        }
        ui.state.laser = crate::prefs::laser::load();
        if shared.overlay_asset_home_status(&mut ui.state.connection.home_status) {
            ui.state.open = true;
            ui.state.tab = crate::system_ui::DashTab::Home;
            ui.mark_dash_logic_dirty();
        }
        ui.pull_dash_logic(shared);
        ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
        ui.rebuild();

        let mut context_radial = ContextRadialState::default();
        context_radial.canvas_w = UI_CANVAS_W as f32;
        context_radial.canvas_h = UI_CANVAS_H as f32;

        Self {
            ui,
            dash_pack: DashPanelPack::default(),
            nameplate_cache: crate::nameplate::NameplateCache::default(),
            world_ui: crate::world_ui::WorldUiCache::new(),
            world_ui_hover: crate::world_ui::WorldUiHoverState::default(),
            ui_upload_headers: Vec::new(),
            ui_upload_prims: Vec::new(),
            menu_was_down: false,
            select_was_down: false,
            context_was_down_l: false,
            context_was_down_r: false,
            context_radial,
            context_view: AdaptedLayout::default(),
            context_board: None,
            context_leave_miss: 0,
            context_pending_anchor: None,
            context_save_pending: false,
            context_save_correlation: None,
            context_save_corr_seq: 0,
            context_save_owner: None,
            context_save_started_at: None,
            held_grab: None,
            grip_held: [false; 2],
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
            last_grab_scale_scrub: None,
            user_scale_start_dist: None,
            user_scale_base: 1.0,
            exit_requested: false,
        }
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
    }

    pub fn push_dash_logic(&mut self, shared: &SharedState) {
        self.ui.push_dash_logic(shared);
    }

    /// Hotswitch yield/resume edge. Call **before** `frame_wait.wait` (same as pre-x0120).
    pub fn apply_vr_active_edge(&mut self, shared: &SharedState, vr_active: bool) {
        let resuming_vr = !self.was_vr_active && vr_active;
        if self.was_vr_active && !vr_active {
            self.held_grab = None;
            self.grip_held = [false; 2];
            self.last_grab_scale_scrub = None;
            shared.clear_held_grab_prediction();
            shared.clear_move_intent();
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
    pub(super) fn compute_locomotion_intent(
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
    pub(super) fn apply_grab_hold(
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
    pub(super) fn apply_grab_from_sample(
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

    /// Full active-frame logic. Caller must only invoke this when
    /// `vr_active && should_render` after wait/begin, with a freshly filled `input`.
    ///
    /// `_targets` is reserved for x0121 GPU-in-core; P0 leaves GPU draw to the session.
    pub fn step(
        &mut self,
        input: &XrInputSample,
        dt: f32,
        shared: &SharedState,
        _targets: Option<super::super::backend::EyeTargets<'_>>,
    ) -> XrFrameDraw {
        debug_assert!(
            input.vr_active && input.should_render,
            "step requires active present; use on_empty_compositor_frame otherwise"
        );
        self.laser.note_rendered_frame();
        let resuming_from_yield = self.pending_resume_snap;
        if self.pending_resume_snap {
            self.laser.clear_had();
            self.pending_resume_snap = false;
        }

        let box_defs = shared.box_defs_snapshot();
        shared.begin_display_frame();
        let user_root = shared.user_root_pose();
        let user_root_xyz = Vec3::new(user_root.x, user_root.y, user_root.z);
        let make_floor_model = |view_yaw: f32| {
            xr_floor_model_from_user_root(user_root_xyz, view_yaw, shared.user_scale_uniform())
        };
        let pick_floor_model = make_floor_model(self.view_yaw);
        let (grabbable_boxes, _) = shared.grabbable_display_poses();
        let draw_box_count = shared
            .world
            .lock()
            .ok()
            .map(|w| {
                w.entities
                    .keys()
                    .filter(|id| box_defs.half_extents.contains_key(id))
                    .count()
            })
            .unwrap_or(0);
        if self.logged_box_count != Some(draw_box_count) {
            if draw_box_count == 0 {
                log::warn!("XR: no Manifest boxes in entity map yet (waiting for host frame)");
            } else if let Some((_, p0)) = grabbable_boxes.first() {
                log::info!(
                    "XR boxes ready: draw={} grab={} first=({:.2},{:.2},{:.2})",
                    draw_box_count,
                    grabbable_boxes.len(),
                    p0.x,
                    p0.y,
                    p0.z
                );
            } else {
                log::info!(
                    "XR boxes ready: draw={} grab=0 (non-grabbable cuboids only)",
                    draw_box_count
                );
            }
            self.logged_box_count = Some(draw_box_count);
        }

        let (head_pos, head_orient) = input.head;
        let aim_left_pose = input.aim[0];
        let aim_right_pose = input.aim[1];
        let laser_cfg = self.ui.state.laser;
        let mut smooth_left = self
            .laser
            .smooth_hand(HandSide::Left, aim_left_pose, &laser_cfg, dt);
        let mut smooth_right =
            self.laser
                .smooth_hand(HandSide::Right, aim_right_pose, &laser_cfg, dt);

        self.apply_menu_edge(input.menu);

        let ctx_l = input.context[0];
        let ctx_r = input.context[1];
        // Safe Mode panic chord (x0152 Phase 3): both context buttons while Dash is closed —
        // works without opening Dash. Edge on becoming both-held; skips radial open this frame.
        // Hold PTT is suppressed while the left button is held and on the chord frame. A brief
        // window remains if the right button is pressed first (PTT until left joins); exit/chord
        // still force mic OFF.
        let both_context = ctx_l && ctx_r;
        let was_both_context = self.context_was_down_l && self.context_was_down_r;
        let safe_mode_chord = !self.ui.state.open && both_context && !was_both_context;
        // Hold-to-talk on the right context button (x0152 Phase 2). When Hold is active the
        // right button is reserved for PTT and does not open the context radial. Edge-trigger
        // so switching into Hold while context is already down cannot start send without a
        // fresh press. Left held / panic chord suppress PTT (Safe Mode territory).
        let hold_talk = shared.voice.control.talk_mode() == crate::voice::control::TalkMode::Hold;
        if hold_talk {
            if ctx_l || safe_mode_chord {
                shared.voice.control.release_ptt();
            } else if ctx_r && !self.context_was_down_r {
                shared.voice.control.set_ptt_held(true);
            } else if !ctx_r {
                shared.voice.control.release_ptt();
            }
        }
        if safe_mode_chord {
            use crate::system_ui::voice_ui::{self, VoiceUiOp};
            voice_ui::apply_op(&shared.voice.control, VoiceUiOp::ToggleSafeMode, None);
        }
        if !self.ui.state.open && !safe_mode_chord {
            if ctx_l && !self.context_was_down_l {
                let same_hand_close =
                    self.context_radial.open && self.context_radial.owner == Some(HandSide::Left);
                if same_hand_close {
                    self.context_pending_anchor = None;
                    let _ = self.context_radial.toggle_or_reanchor(HandSide::Left);
                    self.context_board = None;
                    self.context_leave_miss = 0;
                } else if let Some(raw) = aim_left_pose {
                    self.context_pending_anchor = None;
                    let _ = self.context_radial.toggle_or_reanchor(HandSide::Left);
                    let (board, snapped) =
                        snap_and_freeze_context(&mut self.laser, HandSide::Left, raw, head_orient);
                    smooth_left = Some(snapped);
                    self.context_board = Some(board);
                    self.context_leave_miss = 0;
                } else {
                    self.context_pending_anchor =
                        Some((HandSide::Left, CONTEXT_AIM_PENDING_FRAMES));
                }
            }
            if ctx_r && !self.context_was_down_r && !hold_talk {
                let same_hand_close =
                    self.context_radial.open && self.context_radial.owner == Some(HandSide::Right);
                if same_hand_close {
                    self.context_pending_anchor = None;
                    let _ = self.context_radial.toggle_or_reanchor(HandSide::Right);
                    self.context_board = None;
                    self.context_leave_miss = 0;
                } else if let Some(raw) = aim_right_pose {
                    self.context_pending_anchor = None;
                    let _ = self.context_radial.toggle_or_reanchor(HandSide::Right);
                    let (board, snapped) =
                        snap_and_freeze_context(&mut self.laser, HandSide::Right, raw, head_orient);
                    smooth_right = Some(snapped);
                    self.context_board = Some(board);
                    self.context_leave_miss = 0;
                } else {
                    self.context_pending_anchor =
                        Some((HandSide::Right, CONTEXT_AIM_PENDING_FRAMES));
                }
            }

            if let Some((hand, frames_left)) = self.context_pending_anchor {
                let aim = match hand {
                    HandSide::Left => aim_left_pose,
                    HandSide::Right => aim_right_pose,
                };
                if let Some(raw) = aim {
                    let same_hand_close =
                        self.context_radial.open && self.context_radial.owner == Some(hand);
                    if !same_hand_close {
                        let _ = self.context_radial.toggle_or_reanchor(hand);
                        let (board, snapped) =
                            snap_and_freeze_context(&mut self.laser, hand, raw, head_orient);
                        match hand {
                            HandSide::Left => smooth_left = Some(snapped),
                            HandSide::Right => smooth_right = Some(snapped),
                        }
                        self.context_board = Some(board);
                        self.context_leave_miss = 0;
                    }
                    self.context_pending_anchor = None;
                } else if frames_left == 0 {
                    self.context_pending_anchor = None;
                } else {
                    self.context_pending_anchor = Some((hand, frames_left - 1));
                }
            }
        } else {
            self.context_pending_anchor = None;
        }
        self.context_was_down_l = ctx_l;
        self.context_was_down_r = ctx_r;

        let mut smooth_aim_pose = smooth_right.or(smooth_left);
        let mut smooth_owner_aim = match self.context_radial.owner {
            Some(HandSide::Left) => smooth_left,
            Some(HandSide::Right) => smooth_right,
            None => smooth_aim_pose,
        };
        let pick_hand_world_hit = |hand: HandSide, pose: Option<(Vec3, Quat)>, fm: Mat4| {
            let (aim_pos, aim_orient) = pose?;
            let stage_ray = pose_to_ray(aim_pos, aim_orient);
            let world_ray = ray_to_world(stage_ray, fm);
            ray_hit_grabbable_boxes_with_extents(world_ray, &grabbable_boxes, |id| {
                box_defs.grab_half_extent(id)
            })
            .and_then(|hit| {
                // Prefer ObjectRoot Frame pose; seed from hit when Frame lacks the move target.
                let move_pose = shared.grab_begin_display_pose(hit.entity_id, &grabbable_boxes)?;
                Some((
                    hit,
                    build_held_grab_state(hit, hand, world_ray, Some(move_pose)),
                ))
            })
        };
        let lens_blocks_world =
            self.lens.is_visible() && (self.lens.hit_t().is_some() || self.lens_kb_hit_active);
        let mut world_hit_pairs: [Option<(BoxHit, HeldGrabState)>; 2] = if !self.ui.state.open
            && !self.context_radial.open
            && !lens_blocks_world
            && self.held_grab.is_none()
            && !resuming_from_yield
        {
            [
                pick_hand_world_hit(HandSide::Left, smooth_left, pick_floor_model),
                pick_hand_world_hit(HandSide::Right, smooth_right, pick_floor_model),
            ]
        } else {
            [None, None]
        };

        let select_bool = input.select;
        let trigger_l = input.trigger[0];
        let trigger_r = input.trigger[1];
        let trigger_down =
            trigger_l >= PRIMARY_TRIGGER_THRESHOLD || trigger_r >= PRIMARY_TRIGGER_THRESHOLD;
        let select_down_for_ui = select_bool || trigger_down;
        if shared.overlay_asset_home_status(&mut self.ui.state.connection.home_status) {
            self.ui.state.open = true;
            self.ui.state.tab = crate::system_ui::DashTab::Home;
            self.ui.mark_dash_logic_dirty();
            self.ui.rebuild();
        }
        if self.ui.state.open {
            self.context_radial.close();
            self.context_board = None;
            self.context_leave_miss = 0;
            self.context_pending_anchor = None;
        }
        // S14: when Spatial Lens has a selection and both grips are held (using the same
        // hysteresis state machine as world Grab) or a 3D Gizmo drag/hover owns the pointer,
        // defer world physical Grab so two-hand scale/rotate & Gizmo never conflict.
        let next_grip_left = update_grip_hysteresis(self.grip_held[0], input.grab[0]);
        let next_grip_right = update_grip_hysteresis(self.grip_held[1], input.grab[1]);
        let both_grips_for_manip = self.lens.is_visible()
            && self.lens.state.selected_entity_id.is_some()
            && next_grip_left
            && next_grip_right;
        let suppress_world_grab = self.lens.is_visible()
            && (self.lens.gizmo.captures_pointer()
                || both_grips_for_manip
                || self.lens.state.is_ref_bind_pending());
        let grab_candidates = if suppress_world_grab {
            [None, None]
        } else {
            [
                world_hit_pairs[0].map(|(_, state)| state),
                world_hit_pairs[1].map(|(_, state)| state),
            ]
        };
        let prev_held_id = self.held_grab.map(|h| h.entity_id);
        let grab_release = if both_grips_for_manip && self.held_grab.is_some() {
            // Cleanly release a 1-frame-early single-hand Grab through the normal commit/Undo path
            // before starting two-hand manipulation on the next frame.
            self.apply_grab_hold(input.grab, [None, None], GrabGate::Blocked)
        } else {
            self.apply_grab_from_sample(input, grab_candidates, resuming_from_yield)
        };
        let grab_released_this_frame = grab_release.is_some();
        let mut grab_scale_cmds: Vec<SpatialLensCommand> = Vec::new();
        if let Some(released) = grab_release {
            self.last_grab_scale_scrub = None;
            if !resuming_from_yield {
                let scale_cmd = xr_grab_release_scale_command(&released);
                let host_confirmed = shared.take_held_grab_host_confirmed(released.entity_id);
                if host_confirmed {
                    if scale_cmd.is_some() {
                        if let Ok(mut owned) = shared.owned_prediction.lock() {
                            owned.stash_released_scale(released.entity_id, released.current_scale);
                        }
                    }
                    if let Some(end_xyz) = crate::spatial_lens::extract::world_pos_xyz_for_entity(
                        &shared.epoch,
                        released.entity_id,
                    ) {
                        shared.queue_grab_release_commit(
                            released.entity_id,
                            released.start_xyz,
                            end_xyz,
                        );
                    }
                    if let Some(cmd) = scale_cmd {
                        grab_scale_cmds.push(cmd);
                    }
                }
            } else {
                shared.clear_held_grab_prediction();
            }
        } else if prev_held_id.is_none() {
            if let Some(started) = self.held_grab.as_mut() {
                if let Some(epoch_xyz) = crate::spatial_lens::extract::world_pos_xyz_for_entity(
                    &shared.epoch,
                    started.entity_id,
                ) {
                    started.start_xyz = epoch_xyz;
                }
                if let Some(trs) = crate::spatial_lens::extract::world_trs_for_entities(
                    &shared.epoch,
                    &[started.entity_id],
                )
                .into_iter()
                .next()
                {
                    if trs.scale.iter().all(|v| v.is_finite() && *v > 0.0) {
                        started.start_scale = [
                            f64::from(trs.scale[0]),
                            f64::from(trs.scale[1]),
                            f64::from(trs.scale[2]),
                        ];
                        started.current_scale = trs.scale;
                        started.bimanual_base_scale = trs.scale;
                    }
                }
                let aim = started.last_world_aim;
                let rot = started.world_rot;
                let pred = crate::sync::owned_prediction::PredictionPose::xyz_quat(
                    aim.x, aim.y, aim.z, rot.x, rot.y, rot.z, rot.w,
                );
                let entity_id = started.entity_id;
                if !shared.begin_held_grab(entity_id, pred) {
                    // Keep physical grip_held: no rising edge until the user releases.
                    // Swallow reject latch so Intent does not resurrect GRAB.
                    let _ = shared
                        .owned_prediction
                        .lock()
                        .ok()
                        .map(|mut o| o.take_grab_rejected());
                    self.held_grab = None;
                }
                self.last_grab_scale_scrub = None;
            }
        }
        if !self.ui.state.open && !self.context_radial.open && !resuming_from_yield {
            if let Some(held) = self.held_grab.as_mut() {
                apply_stick_grab_manipulate(held, input.stick[hand_index(held.hand)], dt);
            }
        }
        // Run locomotion after this frame's Dash / Context / Grab state is resolved so stick
        // masking matches the current frame with zero 1-frame lag or dual-action conflict (#562).
        let pre_loco_yaw = self.view_yaw;
        self.apply_locomotion(input, dt, shared);
        let mut floor_model = make_floor_model(self.view_yaw);
        if self.view_yaw.to_bits() != pre_loco_yaw.to_bits()
            && !self.ui.state.open
            && !self.context_radial.open
            && !lens_blocks_world
            && self.held_grab.is_none()
            && !resuming_from_yield
        {
            // Refresh open-air laser hit against the post-turn floor_model so rendered world,
            // highlight, and laser tip stay aligned on turn frames with zero 1-frame lag.
            world_hit_pairs = [
                pick_hand_world_hit(HandSide::Left, smooth_left, floor_model),
                pick_hand_world_hit(HandSide::Right, smooth_right, floor_model),
            ];
        }
        let held_before_aim = self.held_grab.map(|h| h.entity_id);
        let held_intent = resolve_held_grab_world_aim(
            &mut self.held_grab,
            self.context_radial.open,
            smooth_left,
            smooth_right,
            floor_model,
        );
        // Tracking loss clears `held_grab` inside resolve without the grip-release path.
        if held_before_aim.is_some() && self.held_grab.is_none() && grab_release.is_none() {
            shared.clear_held_grab_prediction();
        }
        // s-697: world Grab bimanual Scale (same entity + both grips → hand-distance ratio).
        // Independent of Lens Gizmo `tick_two_hand` (blocked while `held_grab` is Some).
        if !self.ui.state.open
            && !self.context_radial.open
            && !resuming_from_yield
            && !suppress_world_grab
            && !lens_blocks_world
        {
            if let Some(held) = self.held_grab.as_mut() {
                let both = self.grip_held[0] && self.grip_held[1];
                let opp = opposite_hand(held.hand);
                let opp_smooth = match opp {
                    HandSide::Left => smooth_left,
                    HandSide::Right => smooth_right,
                };
                let opp_hit = if both {
                    pick_hand_world_hit(opp, opp_smooth, floor_model).map(|(hit, _)| hit.entity_id)
                } else {
                    None
                };
                // Latch on rising same-entity hit; keep while both grips held (tolerate brief ray misses).
                let (next_latched, clear_start) =
                    xr_bimanual_latch_update(held.bimanual_latched, both, held.entity_id, opp_hit);
                held.bimanual_latched = next_latched;
                if clear_start {
                    held.bimanual_start_dist = None;
                }
                let active = xr_bimanual_grab_scale_active(
                    held.entity_id,
                    both,
                    if held.bimanual_latched {
                        Some(held.entity_id)
                    } else {
                        opp_hit
                    },
                );
                if active {
                    let inv_floor = floor_model.inverse();
                    // Smoothed aim origins: same space as opposite-hand hit gate.
                    let left_w = smooth_left.map(|(p, _)| inv_floor.transform_point3(p));
                    let right_w = smooth_right.map(|(p, _)| inv_floor.transform_point3(p));
                    if let (Some(lp), Some(rp)) = (left_w, right_w) {
                        let dist = (lp - rp).length();
                        if held.bimanual_start_dist.is_none()
                            && dist.is_finite()
                            && dist >= XR_BIMANUAL_MIN_HAND_DIST
                        {
                            held.bimanual_start_dist = Some(dist);
                            held.bimanual_base_scale = held.current_scale;
                        }
                        if let Some(start_dist) = held.bimanual_start_dist {
                            let next = xr_bimanual_uniform_scale_from_hand_dist(
                                held.bimanual_base_scale,
                                start_dist,
                                dist,
                            );
                            if next != held.current_scale {
                                let preview_ok =
                                    shared
                                        .owned_prediction
                                        .lock()
                                        .ok()
                                        .is_some_and(|mut owned| {
                                            owned.set_held_scale(held.entity_id, next)
                                        });
                                if preview_ok {
                                    held.current_scale = next;
                                    let min = Duration::from_millis(
                                        alchemy_client_core::gizmo::GIZMO_SCRUB_PUT_MIN_MS,
                                    );
                                    let due = self
                                        .last_grab_scale_scrub
                                        .is_none_or(|t| t.elapsed() >= min);
                                    if due {
                                        let aim = held.last_world_aim;
                                        let rot = held.world_rot;
                                        grab_scale_cmds.push(
                                            SpatialLensCommand::VolatileTransformScrub {
                                                entity_id: held.entity_id,
                                                pos: [
                                                    f64::from(aim.x),
                                                    f64::from(aim.y),
                                                    f64::from(aim.z),
                                                ],
                                                rot: [
                                                    f64::from(rot.x),
                                                    f64::from(rot.y),
                                                    f64::from(rot.z),
                                                    f64::from(rot.w),
                                                ],
                                                scale: [
                                                    f64::from(next[0]),
                                                    f64::from(next[1]),
                                                    f64::from(next[2]),
                                                ],
                                                dirty_mask: alchemy_protocol::scrub_dirty::SCALE_X
                                                    | alchemy_protocol::scrub_dirty::SCALE_Y
                                                    | alchemy_protocol::scrub_dirty::SCALE_Z,
                                            },
                                        );
                                        self.last_grab_scale_scrub = Some(Instant::now());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // s-698: Context Scale ON + empty hands + both grips → UserRoot self scale.
        // Yields to s-697 whenever `held_grab` is active (object bimanual wins).
        // Hand distance is measured in stage space so the ratio is independent of floor scale.
        let both_grips = self.grip_held[0] && self.grip_held[1];
        let user_scale_ok =
            xr_user_scale_gate(shared.scale_mode(), self.held_grab.is_some(), both_grips);
        if user_scale_ok
            && !self.ui.state.open
            && !self.context_radial.open
            && !resuming_from_yield
            && !suppress_world_grab
            && !lens_blocks_world
        {
            if let (Some((lp, _)), Some((rp, _))) = (smooth_left, smooth_right) {
                let dist = (lp - rp).length();
                if self.user_scale_start_dist.is_none()
                    && dist.is_finite()
                    && dist >= XR_BIMANUAL_MIN_HAND_DIST
                {
                    self.user_scale_start_dist = Some(dist);
                    self.user_scale_base = shared.user_scale_uniform();
                }
                if let Some(start_dist) = self.user_scale_start_dist {
                    let next = xr_user_scale_uniform_from_hand_dist(
                        self.user_scale_base,
                        start_dist,
                        dist,
                    );
                    if (next - shared.user_scale_uniform()).abs() > f32::EPSILON {
                        shared.set_user_scale_uniform(next);
                        // Same-frame draw uses refreshed floor; early-frame pick converges next tick.
                        floor_model = make_floor_model(self.view_yaw);
                    }
                }
            }
        } else {
            self.user_scale_start_dist = None;
        }
        if let Some((entity_id, tip, rot)) = held_intent {
            let pred = crate::sync::owned_prediction::PredictionPose::xyz_quat(
                tip.x, tip.y, tip.z, rot.x, rot.y, rot.z, rot.w,
            );
            shared.predict_held_grab(Some(entity_id), Some(pred));
        }
        if let Ok(mut slot) = shared.intent.lock() {
            write_grab_intent(&mut slot, held_intent);
        }
        if !grab_scale_cmds.is_empty() {
            if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                q.extend(grab_scale_cmds);
            }
        }

        let spatial_laser_cfg = self.ui.state.laser;
        let mut context_save_eid: Option<u32> = None;
        let mut context_closed_this_frame = false;
        let mut context_sticky_tip: Option<([f32; 2], bool)> = None;
        if self.context_radial.open && !self.ui.state.open {
            if self.context_board.is_none() {
                let late_hand = match self.context_radial.owner {
                    Some(h) => Some(h),
                    None if aim_right_pose.is_some() => Some(HandSide::Right),
                    None if aim_left_pose.is_some() => Some(HandSide::Left),
                    None => None,
                };
                if let Some(hand) = late_hand {
                    let raw = match hand {
                        HandSide::Left => aim_left_pose,
                        HandSide::Right => aim_right_pose,
                    };
                    if let Some(raw) = raw {
                        let (board, snapped) =
                            snap_and_freeze_context(&mut self.laser, hand, raw, head_orient);
                        match hand {
                            HandSide::Left => smooth_left = Some(snapped),
                            HandSide::Right => smooth_right = Some(snapped),
                        }
                        self.context_board = Some(board);
                        self.context_leave_miss = 0;
                        smooth_aim_pose = smooth_right.or(smooth_left);
                        smooth_owner_aim = match self.context_radial.owner {
                            Some(HandSide::Left) => smooth_left,
                            Some(HandSide::Right) => smooth_right,
                            None => smooth_aim_pose,
                        };
                    }
                }
            }
            // `None` = not grabbing (Save / Duplicate hidden, #408 / S11);
            // `Some(ok)` = grabbing, `ok` = item enabled.
            let grab_save = self.held_grab.map(|held| {
                !self.ui.state.inventory_blocked()
                    && shared
                        .scene_meshes()
                        .iter()
                        .any(|(id, b)| *id == held.entity_id && b.len() == 64)
            });
            let grab_duplicate = self.held_grab.map(|_| self.ui.state.room_save_live());
            let (can_undo, can_redo) = shared
                .undo_stack
                .lock()
                .map(|s| (s.can_undo(), s.can_redo()))
                .unwrap_or((false, false));
            let scale_mode = shared.scale_mode.load(std::sync::atomic::Ordering::Relaxed);
            let create_entity_enabled = self.ui.state.room_save_live();
            self.context_radial
                .set_items(context_radial::build_items_with_history(
                    grab_save,
                    grab_duplicate,
                    can_undo,
                    can_redo,
                    scale_mode,
                    create_entity_enabled,
                ));
            if let Ok(mut st) = shared.undo_status.lock() {
                if let Some(msg) = st.take() {
                    self.context_radial.set_status(msg);
                }
            }
            // Save is no longer disabled-while-grabbing: drop a stale "Save needs ..." hint (#408).
            if grab_save != Some(false) && self.context_radial.status.starts_with("Save needs") {
                self.context_radial.set_status("");
            }
            self.context_radial.primary_down = match self.context_radial.owner {
                Some(HandSide::Left) => trigger_l >= PRIMARY_TRIGGER_THRESHOLD,
                Some(HandSide::Right) => trigger_r >= PRIMARY_TRIGGER_THRESHOLD,
                None => select_down_for_ui,
            };
            let ctx_hand = select_laser_hand(
                true,
                self.context_radial.owner,
                None,
                smooth_left,
                smooth_right,
                input.trigger,
                spatial_laser_cfg.laser_show_primary_min,
            );
            let ctx_trigger = match ctx_hand {
                Some(HandSide::Left) => trigger_l.max(if select_bool { 1.0 } else { 0.0 }),
                Some(HandSide::Right) => trigger_r.max(if select_bool { 1.0 } else { 0.0 }),
                None => {
                    if select_down_for_ui {
                        1.0
                    } else {
                        0.0
                    }
                }
            };
            let mut leave_close = false;
            if let (Some((board_center, board_orient)), Some((aim_pos, aim_orient))) =
                (self.context_board, smooth_owner_aim)
            {
                let (sticky_tip, should_leave) = self.resolve_context_pointer_step(
                    board_center,
                    board_orient,
                    aim_pos,
                    aim_orient,
                    ctx_hand,
                    ctx_trigger,
                    &spatial_laser_cfg,
                    dt,
                );
                context_sticky_tip = sticky_tip;
                leave_close = should_leave;
            }
            if leave_close {
                context_closed_this_frame = true;
                self.context_radial.close();
                self.context_board = None;
                self.context_leave_miss = 0;
                self.context_pending_anchor = None;
                context_sticky_tip = None;
                self.laser.clear_all_ui_stickiness();
            } else {
                match self.context_radial.tick_interaction() {
                    ContextEvent::Fired(ContextItemId::Save) => {
                        context_save_eid = self.held_grab.map(|g| g.entity_id);
                    }
                    ContextEvent::Fired(ContextItemId::Duplicate) => {
                        if let Some(held) = self.held_grab {
                            if let Ok(mut q) = shared.duplicate_requests.lock() {
                                q.push(held.entity_id);
                            }
                            self.context_radial.set_status("Duplicate queued");
                        }
                    }
                    ContextEvent::Fired(ContextItemId::CreateEntity) => {
                        // Live + Zenoh drain on Desktop; queue only when Live (parity with Desktop gate).
                        if self.ui.state.room_save_live() {
                            if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                                q.push(crate::spatial_lens::SpatialLensCommand::Action(
                                    crate::spatial_lens::InspectorAction::CreateNode {
                                        parent_entity_id: 0,
                                        name: "Empty".to_string(),
                                        primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                                        attach_light: false,
                                        attach_procedural_box: false,
                                        reparent_child_after_create: None,
                                    },
                                ));
                            }
                            self.context_radial.set_status("New Entity queued");
                        } else {
                            self.context_radial
                                .set_status("New Entity needs Live session");
                        }
                    }
                    ContextEvent::Fired(ContextItemId::Undo) => {
                        if let Ok(mut q) = shared.undo_requests.lock() {
                            q.push(alchemy_client_core::undo_stack::UndoFlightKind::Undo);
                        }
                        self.context_radial.set_status("Undo queued");
                    }
                    ContextEvent::Fired(ContextItemId::Redo) => {
                        if let Ok(mut q) = shared.undo_requests.lock() {
                            q.push(alchemy_client_core::undo_stack::UndoFlightKind::Redo);
                        }
                        self.context_radial.set_status("Redo queued");
                    }
                    ContextEvent::Fired(ContextItemId::Scale) => {
                        let next = shared.toggle_scale_mode();
                        self.context_radial.set_status(if next {
                            "Scale mode ON (self)"
                        } else {
                            "Scale mode OFF"
                        });
                        // Same-frame ON/OFF label (set_items ran before tick_interaction).
                        self.context_radial
                            .set_items(context_radial::build_items_with_history(
                                grab_save,
                                grab_duplicate,
                                can_undo,
                                can_redo,
                                next,
                                self.ui.state.room_save_live(),
                            ));
                    }
                    ContextEvent::Fired(ContextItemId::Inspector) => {
                        let frame = FrameViewPair::new(
                            shared.epoch.display_frame_snapshot(),
                            shared.scene_store.load(),
                        );
                        let head_forward = head_orient * Vec3::NEG_Z;
                        let pick_ray = smooth_owner_aim.map(|(p, o)| pose_to_ray(p, o));
                        let visible = self.lens.toggle(
                            head_pos,
                            head_forward,
                            pick_ray,
                            1.35,
                            shared,
                            &frame,
                        );
                        if !visible {
                            self.lens_keyboard.set_visible(false);
                            self.lens_kb_primary_was_down = false;
                            self.lens_kb_hit_active = false;
                        }
                        context_closed_this_frame = true;
                        self.context_board = None;
                        self.context_leave_miss = 0;
                        self.context_pending_anchor = None;
                        context_sticky_tip = None;
                        self.laser.clear_all_ui_stickiness();
                        log::info!("XR spatial_lens visible={visible}");
                    }
                    ContextEvent::None => {}
                }
            }
            if self.context_radial.dirty {
                context_radial::build_context_view(&mut self.context_view, &self.context_radial);
                self.context_radial.dirty = false;
            }
        } else {
            self.context_leave_miss = 0;
        }
        if let Some(eid) = context_save_eid {
            if self.ui.state.inventory_blocked() {
                self.context_radial.set_status("Save needs Live session");
            } else if self.context_save_pending {
                self.context_radial.set_status("Save already in flight");
            } else {
                match shared.inventory_peer_actions.lock() {
                    Ok(mut q) => {
                        self.context_save_corr_seq = self.context_save_corr_seq.wrapping_add(1);
                        let corr = self.context_save_corr_seq;
                        q.push(InventoryPeerRequest::PutBack {
                            entity_ids: vec![eid],
                            correlation: Some(corr),
                        });
                        self.context_save_owner = self.context_radial.owner;
                        self.context_save_correlation = Some(corr);
                        self.context_save_pending = true;
                        self.context_save_started_at = Some(Instant::now());
                        self.context_radial.set_status("Saving…");
                    }
                    Err(_) => {
                        self.context_radial.set_status("Save queue unavailable");
                        log::warn!("inventory_peer_actions lock poisoned — XR Save dropped");
                    }
                }
            }
            if self.context_radial.open && self.context_radial.dirty {
                context_radial::build_context_view(&mut self.context_view, &self.context_radial);
                self.context_radial.dirty = false;
            }
        }

        let laser_hand = if context_closed_this_frame {
            // Avoid a 1-frame mismatch where world_hit_pairs and grab hold ran while Context was
            // still open before leave_close cleared context_board.
            None
        } else {
            select_laser_hand(
                self.context_radial.open,
                self.context_radial.owner,
                self.held_grab.map(|g| g.hand),
                smooth_left,
                smooth_right,
                input.trigger,
                spatial_laser_cfg.laser_show_primary_min,
            )
        };
        let active_world_hit = laser_hand.and_then(|hand| world_hit_pairs[hand_index(hand)]);
        let world_hit_raw = active_world_hit.map(|(hit, _)| hit);
        let world_hit_id = active_world_hit.map(|(_, state)| state.entity_id);
        // Keep Dash UI hover / click ray and rendered laser hand unified (#560).
        smooth_aim_pose = resolve_active_aim_pose(laser_hand, smooth_left, smooth_right);

        if self.ui.state.open {
            self.ui.prepare_dash_frame();
        }

        let (dash_click_target, dash_tip_stage, dash_cursor_kind) = self.resolve_dash_pointer_step(
            head_pos,
            head_orient,
            smooth_aim_pose,
            laser_hand,
            input.trigger,
            select_bool,
            select_down_for_ui,
            &spatial_laser_cfg,
            dt,
        );

        // S10: Device-agnostic Spatial Lens driven by active XR hand laser + trigger + Virtual Keyboard.
        let lens_active = self.lens.is_visible()
            && !self.ui.state.open
            && !self.context_radial.open
            && !context_closed_this_frame;
        let lens_trigger = match laser_hand {
            Some(HandSide::Left) => trigger_l,
            Some(HandSide::Right) => trigger_r,
            None => 0.0,
        }
        .max(if select_bool { 1.0 } else { 0.0 });
        let lens_primary_down = select_down_for_ui || lens_trigger >= PRIMARY_TRIGGER_THRESHOLD;
        let mut lens_kb_tip_stage: Option<(Vec3, LaserCursorKind)> = None;
        let mut gizmo_mesh: Option<std::sync::Arc<alchemy_client_core::gizmo::GizmoMeshData>> =
            None;
        if lens_active {
            let stage_ray_opt = smooth_aim_pose.map(|(p, o)| pose_to_ray(p, o));

            let editing_text = self.lens.is_editing_text();
            self.lens_keyboard.set_visible(editing_text);
            let mut kb_consumed_ray = false;
            if editing_text {
                if let Some(stage_ray) = stage_ray_opt {
                    if let Some(kb_hit) = ray_hit_keyboard_board(head_pos, head_orient, stage_ray) {
                        kb_consumed_ray = true;
                        self.lens_keyboard.set_pointer(kb_hit.px, kb_hit.py);
                        let kb_rising = lens_primary_down && !self.lens_kb_primary_was_down;
                        if kb_rising {
                            if let PressResult::Consumed(Some(ev)) =
                                self.lens_keyboard.press(kb_hit.px, kb_hit.py)
                            {
                                if let Some(act) = self.apply_lens_keyboard_event(ev) {
                                    if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                                        q.push(crate::spatial_lens::SpatialLensCommand::Action(
                                            act,
                                        ));
                                    }
                                }
                            }
                        }
                        let len = (kb_hit.t - LASER_TIP_GAP).max(0.01);
                        lens_kb_tip_stage = Some((
                            stage_ray.origin + stage_ray.dir * len,
                            LaserCursorKind::Text,
                        ));
                    } else {
                        self.lens_keyboard.clear_pointer();
                    }
                } else {
                    self.lens_keyboard.clear_pointer();
                }
            }
            // Track raw trigger state regardless of keyboard hit so sweeping an already-held
            // trigger onto the keyboard never fires a spurious rising-edge press.
            let lens_trigger_rising = lens_primary_down && !self.lens_kb_primary_was_down;
            self.lens_kb_primary_was_down = lens_primary_down;
            self.lens_kb_hit_active = kb_consumed_ray;

            let frame = FrameViewPair::new(
                shared.epoch.display_frame_snapshot(),
                shared.scene_store.load(),
            );
            let mut cmds = self.lens.tick(
                SpatialLensPointerInput {
                    eye_pos: head_pos,
                    ray: if kb_consumed_ray { None } else { stage_ray_opt },
                    ray_already_smoothed: true,
                    primary_down: !kb_consumed_ray && lens_primary_down,
                    trigger_analog: if kb_consumed_ray { 0.0 } else { lens_trigger },
                    active_grab_entity: self.held_grab.map(|g| g.entity_id),
                },
                shared,
                &frame,
                &spatial_laser_cfg,
            );
            // S15: XR laser reference bind — trigger rising edge on a world entity while
            // off-panel completes pending EntityRef / ComponentRef binding.
            if !kb_consumed_ray
                && lens_trigger_rising
                && self.lens.hit_t().is_none()
                && !self.lens.gizmo.captures_pointer()
                && self.lens.state.is_ref_bind_pending()
            {
                if let Some(eid) = world_hit_id {
                    if let Some(act) = self.lens.state.try_complete_world_ref_bind(eid, &frame) {
                        cmds.push(crate::spatial_lens::SpatialLensCommand::Action(act));
                    }
                }
            }
            if !cmds.is_empty() {
                if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                    q.extend(cmds);
                }
            }
            // S14: OpenXR two-hand scale/rotate & 3D Gizmo laser drag in world space.
            // Collect selected targets once and share across both paths.
            let gizmo_targets = self.lens.collect_selected_gizmo_targets(shared, &frame);
            let inv_floor = floor_model.inverse();
            let left_world = aim_left_pose.map(|(p, _)| inv_floor.transform_point3(p));
            let right_world = aim_right_pose.map(|(p, _)| inv_floor.transform_point3(p));
            let two_hand_blocked = self.ui.state.open
                || self.context_radial.open
                || self.held_grab.is_some()
                || grab_released_this_frame;
            // On the handoff frame where a 1-frame-early single-hand Grab is releasing,
            // withhold `both_grab_down` so `two_hand_was_down` stays `false` and the next
            // frame sees a clean rising edge into `TwoHandManipState::begin`.
            let both_grips_for_two_hand =
                self.grip_held[0] && self.grip_held[1] && !grab_released_this_frame;
            let two_hand_cmds = self.lens.tick_two_hand_with_targets(
                &gizmo_targets,
                left_world,
                right_world,
                both_grips_for_two_hand,
                two_hand_blocked,
            );
            let world_ray = if kb_consumed_ray {
                None
            } else {
                stage_ray_opt.map(|r| ray_to_world(r, floor_model))
            };
            let cam_world = inv_floor.transform_point3(head_pos);
            let (gizmo_cmds, mesh) = self.lens.tick_gizmo_with_targets(
                &gizmo_targets,
                cam_world,
                world_ray,
                !kb_consumed_ray && lens_primary_down,
                two_hand_blocked,
            );
            gizmo_mesh = mesh
                .is_some()
                .then(|| self.lens.gizmo.cached_mesh_arc())
                .flatten();
            if !two_hand_cmds.is_empty() || !gizmo_cmds.is_empty() {
                if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                    q.extend(two_hand_cmds);
                    q.extend(gizmo_cmds);
                }
            }
            self.lens_keyboard.set_visible(self.lens.is_editing_text());
        } else {
            if self.lens.is_visible() && !context_closed_this_frame {
                self.lens.suspend_interaction(shared);
            }
            self.lens.gizmo.cancel();
            self.lens_keyboard.set_visible(false);
            self.lens_kb_hit_active = false;
            self.lens_kb_primary_was_down = lens_primary_down;
        }

        let draw_hands = if context_closed_this_frame {
            [None, None]
        } else {
            xr_laser_draw_hands(XrLaserDrawHandsInput {
                context_open: self.context_radial.open,
                context_owner: self.context_radial.owner,
                held_hand: self.held_grab.map(|g| g.hand),
                lens_active,
                primary_hand: laser_hand,
                smooth_left: smooth_left.is_some(),
                smooth_right: smooth_right.is_some(),
                trigger: input.trigger,
                cfg: &spatial_laser_cfg,
            })
        };
        // Dense pack into GPU prepare slots (index ≠ HandSide).
        let mut laser_beams: [Option<LaserBeamDraw>; LASER_BEAM_SLOTS] = [None; LASER_BEAM_SLOTS];
        let mut beam_i = 0usize;
        for hand in [HandSide::Left, HandSide::Right] {
            if draw_hands[hand_index(hand)].is_none() || beam_i >= LASER_BEAM_SLOTS {
                continue;
            }
            let Some((aim_pos, aim_orient)) = (match hand {
                HandSide::Left => smooth_left,
                HandSide::Right => smooth_right,
            }) else {
                continue;
            };
            let raw_orient = match hand {
                HandSide::Left => aim_left_pose.map(|(_, o)| o).unwrap_or(aim_orient),
                HandSide::Right => aim_right_pose.map(|(_, o)| o).unwrap_or(aim_orient),
            };
            let stage_ray = pose_to_ray(aim_pos, aim_orient);
            let raw_dir = pose_to_ray(aim_pos, raw_orient).dir;
            let is_primary = laser_hand == Some(hand);
            let hand_hit = world_hit_pairs[hand_index(hand)];
            let hand_hit_raw = hand_hit.map(|(hit, _)| hit);
            let hand_hit_id = hand_hit.map(|(_, state)| state.entity_id);
            let (target_stage, cursor) = if self.ui.state.open {
                if is_primary {
                    let tip = dash_tip_stage.unwrap_or_else(|| {
                        stage_ray.origin + stage_ray.dir * OPEN_AIR_LASER_LENGTH
                    });
                    (tip, dash_cursor_kind)
                } else {
                    (
                        stage_ray.origin + stage_ray.dir * OPEN_AIR_LASER_LENGTH,
                        LaserCursorKind::Default,
                    )
                }
            } else if let (true, Some((c, o))) = (self.context_radial.open, self.context_board) {
                if let Some((vis_uv, hovered)) = context_sticky_tip {
                    let (bw, bh) =
                        context_radial::context_board_size(UI_CANVAS_W as f32, UI_CANVAS_H as f32);
                    let header = GpuPanelHeader {
                        world_matrix: context_board_world_matrix(c, o).to_cols_array_2d(),
                        dimensions: [UI_CANVAS_W as f32, UI_CANVAS_H as f32, bw, bh],
                        prim_start_index: 0,
                        prim_count: 0,
                        lod_level: 0,
                        _pad: 0,
                    };
                    let tip = canvas_uv_to_world_pos(&header, vis_uv[0], vis_uv[1], LASER_TIP_GAP);
                    let kind = if hovered {
                        LaserCursorKind::Interaction
                    } else {
                        LaserCursorKind::Default
                    };
                    (tip, kind)
                } else {
                    let len = laser_length_context_board(c, o, stage_ray);
                    (
                        stage_ray.origin + stage_ray.dir * len,
                        LaserCursorKind::Default,
                    )
                }
            } else if let Some(held) = self.held_grab.filter(|h| h.hand == hand) {
                (
                    grab_anchor_stage_pos(
                        held,
                        shared.grab_move_display_pose(held.entity_id),
                        floor_model,
                        stage_ray,
                    ),
                    LaserCursorKind::Grab,
                )
            } else if is_primary {
                if let Some((kb_tip, kb_kind)) = lens_kb_tip_stage {
                    (kb_tip, kb_kind)
                } else if let Some(lens_t) = lens_active.then(|| self.lens.hit_t()).flatten() {
                    let len = (lens_t - LASER_TIP_GAP).max(0.01);
                    (
                        stage_ray.origin + stage_ray.dir * len,
                        self.lens.cursor_kind(),
                    )
                } else {
                    let len = laser_length_from_world_hit(hand_hit_raw.or(world_hit_raw));
                    let eid = hand_hit_id.or(world_hit_id);
                    let kind = if let Some(eid) = eid {
                        if shared.is_peer_soft_leased(eid) {
                            LaserCursorKind::PeerLocked
                        } else {
                            LaserCursorKind::Grab
                        }
                    } else {
                        LaserCursorKind::Default
                    };
                    (stage_ray.origin + stage_ray.dir * len, kind)
                }
            } else {
                let len = laser_length_from_world_hit(hand_hit_raw);
                let kind = if let Some(eid) = hand_hit_id {
                    if shared.is_peer_soft_leased(eid) {
                        LaserCursorKind::PeerLocked
                    } else {
                        LaserCursorKind::Grab
                    }
                } else {
                    LaserCursorKind::Default
                };
                (stage_ray.origin + stage_ray.dir * len, kind)
            };
            laser_beams[beam_i] = Some(LaserBeamDraw {
                curve: QuadraticBezier3::from_raw_aim(
                    aim_pos.to_array(),
                    raw_dir.to_array(),
                    target_stage.to_array(),
                ),
                cursor,
            });
            beam_i += 1;
        }

        self.ui_upload_headers.clear();
        self.ui_upload_prims.clear();
        let ui_cw = UI_CANVAS_W as f32;
        let ui_ch = UI_CANVAS_H as f32;
        let dash_key = self.ui.dash_pack_key(ui_cw, ui_ch, QUAD_WIDTH, QUAD_HEIGHT);
        let dash_hud_key = self.ui.dash_hud_key(ui_cw, ui_ch, QUAD_WIDTH, QUAD_HEIGHT);
        let boards_tier2 = self.ui.keyboard_overlay().is_some()
            || self.ui.candidates_overlay().is_some()
            || self.context_radial.open
            || self.lens.is_visible();
        let reuse_dash = self.ui.state.open && self.dash_pack.can_reuse_dash(dash_key);
        if self.ui.state.open && !reuse_dash {
            self.dash_pack.begin_dash_tier2_frame();
        }
        if boards_tier2 {
            self.dash_pack.begin_boards_tier2_frame();
        }
        if self.lens.is_visible() {
            let lens_frame = crate::spatial_lens::FrameViewPair::new(
                shared.epoch.display_frame_snapshot(),
                shared.scene_store.load(),
            );
            self.lens
                .repack_with_tier2(shared, &lens_frame, &mut self.dash_pack.tier2_boards);
        }
        let draw_ui_panels = if self.ui.state.open {
            let (chrome, page, popup) = self.ui.dash_pack_ref();
            let hud = self.ui.dash_hud_ref();
            self.dash_pack.pack_dash_with_hud_into(
                chrome,
                ui_cw,
                ui_ch,
                head_pos,
                head_orient,
                page,
                popup,
                hud,
                0,
                0,
                dash_key,
                dash_hud_key,
                &mut self.ui_upload_headers,
                &mut self.ui_upload_prims,
            );
            if let Some(kb) = self.ui.keyboard_overlay() {
                use crate::virtual_keyboard::{
                    keyboard_board_size, keyboard_board_world_matrix, KB_CANVAS_H, KB_CANVAS_W,
                };
                let (bw, bh) = keyboard_board_size();
                let prim_start = self.ui_upload_prims.len() as u32;
                self.dash_pack.pack_board(
                    kb,
                    KB_CANVAS_W,
                    KB_CANVAS_H,
                    bw,
                    bh,
                    keyboard_board_world_matrix(head_pos, head_orient),
                    1,
                    prim_start,
                );
                if let Some(h) = self.dash_pack.header.take() {
                    self.ui_upload_headers.push(h);
                }
                self.ui_upload_prims
                    .extend_from_slice(&self.dash_pack.prims);
            }
            if let Some(cand) = self.ui.candidates_overlay() {
                use crate::ime_candidates::{
                    candidates_board_size, candidates_board_world_matrix, CAND_CANVAS_H,
                    CAND_CANVAS_W,
                };
                let (bw, bh) = candidates_board_size();
                let prim_start = self.ui_upload_prims.len() as u32;
                let panel_index = self.ui_upload_headers.len() as u16;
                self.dash_pack.pack_board(
                    cand,
                    CAND_CANVAS_W,
                    CAND_CANVAS_H,
                    bw,
                    bh,
                    candidates_board_world_matrix(head_pos, head_orient),
                    panel_index,
                    prim_start,
                );
                if let Some(h) = self.dash_pack.header.take() {
                    self.ui_upload_headers.push(h);
                }
                self.ui_upload_prims
                    .extend_from_slice(&self.dash_pack.prims);
            }
            true
        } else if self.context_radial.open {
            if self.context_view.paint.prims.is_empty() {
                context_radial::build_context_view(&mut self.context_view, &self.context_radial);
            }
            if let Some((center, orient)) = self.context_board {
                let (bw, bh) =
                    context_radial::context_board_size(UI_CANVAS_W as f32, UI_CANVAS_H as f32);
                self.dash_pack.pack_board(
                    &self.context_view,
                    UI_CANVAS_W as f32,
                    UI_CANVAS_H as f32,
                    bw,
                    bh,
                    context_board_world_matrix(center, orient),
                    0,
                    0,
                );
                if let Some(h) = self.dash_pack.header.take() {
                    self.ui_upload_headers.push(h);
                }
                self.ui_upload_prims
                    .extend_from_slice(&self.dash_pack.prims);
                true
            } else {
                false
            }
        } else if self.lens.is_visible() {
            self.lens
                .append_panels_to(&mut self.ui_upload_headers, &mut self.ui_upload_prims);
            if self.lens_keyboard.visible {
                use crate::virtual_keyboard::{
                    keyboard_board_size, keyboard_board_world_matrix, KB_CANVAS_H, KB_CANVAS_W,
                };
                match self.lens_keyboard.take_paint_dirty() {
                    PaintDirty::Full => {
                        build_keyboard_view(&mut self.lens_keyboard_view, &mut self.lens_keyboard);
                    }
                    PaintDirty::Hover => {
                        if self.lens_keyboard_view.paint.prims.is_empty() {
                            build_keyboard_view(
                                &mut self.lens_keyboard_view,
                                &mut self.lens_keyboard,
                            );
                        } else {
                            apply_keyboard_hover_colors(
                                &mut self.lens_keyboard_view,
                                &self.lens_keyboard,
                            );
                        }
                    }
                    PaintDirty::Clean => {
                        if self.lens_keyboard_view.paint.prims.is_empty() {
                            build_keyboard_view(
                                &mut self.lens_keyboard_view,
                                &mut self.lens_keyboard,
                            );
                        }
                    }
                }
                let (bw, bh) = keyboard_board_size();
                let prim_start = self.ui_upload_prims.len() as u32;
                let panel_index = self.ui_upload_headers.len() as u16;
                self.dash_pack.pack_board(
                    &self.lens_keyboard_view,
                    KB_CANVAS_W,
                    KB_CANVAS_H,
                    bw,
                    bh,
                    keyboard_board_world_matrix(head_pos, head_orient),
                    panel_index,
                    prim_start,
                );
                if let Some(h) = self.dash_pack.header.take() {
                    self.ui_upload_headers.push(h);
                }
                self.ui_upload_prims
                    .extend_from_slice(&self.dash_pack.prims);
            }
            !self.ui_upload_headers.is_empty()
        } else {
            false
        };

        // Official default nameplates (x0152 Phase 2): world-space, Dash-independent.
        // `boards_tier2` already began the Tier2 atlas when KB / candidates / context packed.
        let mut boards_tier2_begun = boards_tier2;
        let anchors = shared.remote_nameplate_anchors();
        let has_nameplates = self.nameplate_cache.pack_from_shared(
            shared,
            &mut self.dash_pack,
            &anchors,
            head_pos,
            &mut self.ui_upload_headers,
            &mut self.ui_upload_prims,
            &mut boards_tier2_begun,
        );

        // World-space component-driven UI (`UiCanvas` / `UiButton` / `UiText`).
        // Sync first so hit-testing uses current-frame poses/pulses (no 1-frame lag), then
        // upload headers transformed into Stage space (`floor_model`) to match `view_stage`.
        let scene_snap = shared.scene_store.load();
        let display_snap = shared.epoch.display_frame_snapshot();
        if self
            .world_ui
            .needs_rebake(&scene_snap, self.world_ui_hover, boards_tier2_begun)
            && !boards_tier2_begun
        {
            self.dash_pack.begin_boards_tier2_frame();
            boards_tier2_begun = true;
        }
        self.world_ui.sync(
            &scene_snap,
            display_snap.as_deref(),
            self.world_ui_hover,
            boards_tier2_begun,
            Some((
                &mut self.dash_pack.tier2_boards,
                crate::spatial_lens::Tier2GpuSlot::Boards,
            )),
        );
        let xr_world_ui_hit = if !self.ui.state.open
            && !self.context_radial.open
            && dash_click_target.is_none()
            && self.lens.hit_t().is_none()
            && !self.lens.gizmo.captures_pointer()
            && !self.lens_kb_hit_active
            && self.held_grab.is_none()
        {
            smooth_aim_pose
                .map(|(p, o)| ray_to_world(pose_to_ray(p, o), floor_model))
                .and_then(|ray| {
                    crate::world_ui::pick_world_ui_button(ray, self.world_ui.canvases())
                        .filter(|h| world_hit_raw.is_none_or(|wh| h.t <= wh.t))
                })
        } else {
            None
        };
        let next_hover = crate::world_ui::WorldUiHoverState {
            hovered_button: xr_world_ui_hit.map(|h| h.button_component_id),
            pressed_button: select_down_for_ui
                .then_some(xr_world_ui_hit.map(|h| h.button_component_id))
                .flatten(),
        };
        if next_hover != self.world_ui_hover {
            self.world_ui_hover = next_hover;
            if !boards_tier2_begun {
                self.dash_pack.begin_boards_tier2_frame();
                boards_tier2_begun = true;
            }
            self.world_ui.sync(
                &scene_snap,
                display_snap.as_deref(),
                self.world_ui_hover,
                boards_tier2_begun,
                Some((
                    &mut self.dash_pack.tier2_boards,
                    crate::spatial_lens::Tier2GpuSlot::Boards,
                )),
            );
        }
        let has_world_ui = {
            let before = self.ui_upload_headers.len();
            self.world_ui.append_to_upload_transformed(
                &mut self.ui_upload_headers,
                &mut self.ui_upload_prims,
                floor_model,
            );
            self.ui_upload_headers.len() > before
        };
        let draw_ui_panels = draw_ui_panels || has_nameplates || has_world_ui;

        let highlight = self.held_grab.map(|g| g.entity_id).or(world_hit_id);

        // Select click (CPU UI) — reuses the stickiness / press-lock resolved UV (#556).
        if select_down_for_ui && !self.select_was_down {
            if let Some(target) = dash_click_target {
                let action = match target {
                    DashClickTarget::Candidates(px, py) => {
                        if let Some(idx) = self.ui.on_candidates_click(px, py) {
                            shared.ime_bridge.request_candidate_select(idx);
                        }
                        UiAction::None
                    }
                    DashClickTarget::Keyboard(px, py) => {
                        let action = self.ui.on_keyboard_click(px, py);
                        self.ui.flush_ime_injects_to_bridge(shared);
                        self.ui.push_dash_logic(shared);
                        action
                    }
                    DashClickTarget::Dash(px, py) => {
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
                if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                    q.push(SpatialLensCommand::WorldUiButtonPulse(hit));
                }
            }
        }
        self.select_was_down = select_down_for_ui;
        self.ui.push_dash_logic(shared);

        XrFrameDraw {
            floor_model,
            highlight,
            laser_beams,
            gizmo_mesh,
            draw_ui_panels,
            head: (head_pos, head_orient),
            smooth_aim: smooth_aim_pose,
        }
    }

    /// Route an XR Virtual Keyboard event into Name or Hierarchy-filter editing (S10 / S13 / P2-2).
    pub(super) fn apply_lens_keyboard_event(
        &mut self,
        ev: KeyboardEvent,
    ) -> Option<crate::spatial_lens::InspectorAction> {
        match ev {
            KeyboardEvent::Text(text) => {
                self.lens.on_text_input(&text);
                None
            }
            KeyboardEvent::Backspace => {
                self.lens.on_backspace();
                None
            }
            KeyboardEvent::Enter | KeyboardEvent::Hide => {
                if self.lens.is_editing_hierarchy_filter() {
                    self.lens.finish_hierarchy_filter_edit();
                    None
                } else {
                    self.lens.finish_name_edit()
                }
            }
            KeyboardEvent::ImeToggle | KeyboardEvent::ImeCycleProfile => None,
        }
    }

    /// Resolves Context Radial pointer UV with magnetic stickiness and trigger press-lock (#556).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn resolve_context_pointer_step(
        &mut self,
        board_center: Vec3,
        board_orient: Quat,
        aim_pos: Vec3,
        aim_orient: Quat,
        ctx_hand: Option<HandSide>,
        ctx_trigger: f32,
        cfg: &InteractionLaserConfig,
        dt: f32,
    ) -> (Option<([f32; 2], bool)>, bool) {
        if let Some(hand) = ctx_hand {
            self.laser.clear_other_hand_ui_stickiness(hand);
        }
        let ray = pose_to_ray(aim_pos, aim_orient);
        match classify_context_board_ray(
            board_center,
            board_orient,
            ray,
            UI_CANVAS_W as f32,
            UI_CANVAS_H as f32,
        ) {
            ContextBoardRayHit::Inside { px, py } | ContextBoardRayHit::Edge { px, py } => {
                let (hovered_binding, hovered_rect) = self
                    .context_radial
                    .hit_item_with_rect(px, py)
                    .unwrap_or((0, [0.0; 4]));
                let (visual_uv, hit_uv, sticky_binding) = if let Some(hand) = ctx_hand {
                    let res = self.laser.apply_ui_stickiness(
                        hand,
                        UiStickySurface::Context,
                        [px, py],
                        hovered_binding,
                        hovered_rect,
                        ctx_trigger,
                        cfg,
                        dt,
                    );
                    (res.visual_uv, res.hit_uv, res.binding)
                } else {
                    ([px, py], [px, py], hovered_binding)
                };
                // Keep the board crosshair aligned with the visual laser tip whenever `visual_uv`
                // already lands in the same sticky item's arc; only fall back to the rect-clamped
                // `hit_uv` when press-lock or margin stickiness holds the item from outside its arc.
                let pointer_uv = if sticky_binding != 0
                    && !self
                        .context_radial
                        .hit_item_with_rect(visual_uv[0], visual_uv[1])
                        .is_some_and(|(b, _)| b == sticky_binding)
                {
                    hit_uv
                } else {
                    visual_uv
                };
                self.context_radial
                    .set_pointer(pointer_uv[0], pointer_uv[1]);
                self.context_leave_miss = 0;
                (Some((visual_uv, sticky_binding != 0)), false)
            }
            ContextBoardRayHit::Miss => {
                if let Some(hand) = ctx_hand {
                    self.laser.clear_ui_stickiness(hand);
                    self.laser.sync_ui_trigger(hand, ctx_trigger);
                }
                self.context_radial.clear_pointer();
                let mut leave_close = false;
                if !self.context_save_pending {
                    self.context_leave_miss = self.context_leave_miss.saturating_add(1);
                    if self.context_leave_miss >= context_radial::LEAVE_MISS_FRAMES {
                        leave_close = true;
                    }
                }
                (None, leave_close)
            }
        }
    }

    /// Resolves Dash / Keyboard / Candidates pointer UV, stickiness, press-lock, tip position,
    /// and context-sensitive cursor kind (#556).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn resolve_dash_pointer_step(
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
                self.laser.clear_all_ui_stickiness();
                self.laser.sync_ui_trigger(HandSide::Left, trigger[0]);
                self.laser.sync_ui_trigger(HandSide::Right, trigger[1]);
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
        match pick_open_dash_ui_board(
            head_pos,
            head_orient,
            ray,
            UI_CANVAS_W as f32,
            UI_CANVAS_H as f32,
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
                let dash_header = dash_hit_header(
                    head_pos,
                    head_orient,
                    UI_CANVAS_W as f32,
                    UI_CANVAS_H as f32,
                    QUAD_WIDTH,
                    QUAD_HEIGHT,
                    QUAD_DISTANCE,
                );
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

    fn dispatch_ui_action(&mut self, action: UiAction, shared: &SharedState) {
        match action {
            UiAction::ExitClientOnly | UiAction::ExitClientAndHost => {
                log::info!("XR UI: exit (handover + stop local host via Desktop)");
                shared.presentation.request_host_shutdown();
                self.exit_requested = true;
            }
            UiAction::ApplyOperatorEndpoints => {
                self.ui.push_dash_logic(shared);
                shared.presentation.request_apply_operator_endpoints();
                self.ui.state.connection.home_status =
                    "Applying server… (Desktop owns endpoints)".into();
                self.ui.rebuild();
            }
            UiAction::AuthLogin => {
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
            UiAction::AuthLogout => {
                shared.presentation.request_leave();
                self.ui.state.end_session_enter();
                self.ui.state.room.worlds_waiting_host = false;
                self.ui.state.room.worlds_host_disconnect = false;
                self.ui.state.room.worlds_can_host_rescue = false;
                self.ui.state.room.worlds_seen_frame_tick = None;
                self.ui.state.room.worlds_last_frame_at = None;
                self.ui.state.room.worlds_in_room = false;
                self.ui.state.room.worlds_key_stale = false;
                self.ui.state.room.worlds_rooms.clear();
                self.ui.state.room.worlds_selected = None;
                self.ui.state.room.worlds_catalog_scroll = 0;
                self.ui.state.room.worlds_catalog_scroll_accum = 0.0;
                self.ui.state.room.worlds_status.clear();
                self.ui.state.room.in_session_peer = false;
                self.ui.state.room.inventory_live_peer = false;
                if self.ui.state.tab == crate::system_ui::DashTab::Room {
                    self.ui.state.tab = crate::system_ui::DashTab::Home;
                }
                self.ui.state.room_sub_tab = crate::system_ui::RoomSubTab::Settings;
                self.ui.state.connection.home_logged_in_as = None;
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
            UiAction::ServerOperatorChanged => {
                let server_operator = self.ui.state.server_operator;
                crate::prefs::operator::update_prefs(|prefs| {
                    prefs.server_operator = server_operator;
                });
            }
            UiAction::DesktopHudHelpChanged => {
                let show_desktop_hud_help = self.ui.state.show_desktop_hud_help;
                crate::prefs::operator::update_prefs(|prefs| {
                    prefs.show_desktop_hud_help = show_desktop_hud_help;
                });
            }
            UiAction::LaserConfigChanged => {
                crate::prefs::laser::save(&self.ui.state.laser);
            }
            UiAction::Voice(op) => self.ui.apply_voice_op(shared, op),
            UiAction::Report(op) => {
                let _ = self.ui.apply_report_op(shared, op);
            }
            UiAction::GrabRadialSave(_) => {}
            UiAction::GrabRadialDuplicate(_) => {}
            // x014a: the re-consent prompt is opened only by the Desktop auth flow and is
            // never mirrored to XR, so this action cannot originate here.
            UiAction::TosReconsentAccept => {}
            UiAction::None => {}
        }
    }
}
