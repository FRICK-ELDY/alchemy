//! Device-agnostic Spatial Lens input & interaction controller (S10).
//!
//! Guarantees:
//! - Both Desktop (`surface/desktop`) and OpenXR (`surface/xr`) operate on [`SpatialLensState`]
//!   exclusively through [`SpatialLensController`].
//! - Pure command emission: no Zenoh / wgpu / winit / OpenXR dependency inside this module;
//!   callers dispatch [`SpatialLensCommand`] through their transport owner.
//! - SoftLease chrome (`LK` + holder) and POS 2D scrub press-time `expected_hash` preservation
//!   behave identically across Desktop and OpenXR.
//! - [`SpatialLensController::append_panels_to`] safely rebases `prim_start_index` and
//!   `GpuUiPrim::panel_and_kind` low 16-bit panel indices so XR / Desktop can merge Lens panels
//!   with other UI boards (e.g. Virtual Keyboard) into a single GPU upload batch.
//!
//! Non-guarantees:
//! - Transport dispatch (Zenoh / Undo stack recording lives in the Desktop/App transport layer).
//! - Coordinate-space selection (Desktop uses world space; XR uses stage space matching
//!   `spatial_lens_gpu.draw(..., view_stage, proj)`).

#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

use glam::Vec3;

use crate::scene::SharedState;
use crate::spatial_lens::extract::{
    decode_hierarchy_binding, decode_inspector_pos_binding, inspector_pos_axis,
    inspector_secondary_axis, is_inspector_scalar_binding, pack_personal_lens_with_frame,
    place_in_front_of_ray, row_id_for_entity, scrub_selected_entity, world_pos_xyz,
    InspectorAction, InspectorScalarScrub, InspectorScrub, SoftLeaseChrome, SpatialLensState,
    INSPECTOR_SCRUB_M_PER_PX, INSPECTOR_SCRUB_SECONDARY_DEADZONE_PX,
};
use crate::spatial_lens::frame_view::{FrameViewPair, InspectorDraft};
use crate::spatial_lens::hit::pick_panel;
use crate::spatial_lens::inspector_edit::expected_hash_for_axis;
use crate::spatial_lens::laser::{HandLaserState, InteractionLaserConfig, LaserCursorKind};
use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};
use crate::sync::pending_local_ops::PendingPose;
use crate::world_hit::Ray;

/// Process-local monotonic milliseconds for Gizmo scrub throttling.
///
/// `alchemy_client_core` は `std::time::Instant` を使えない（wasm 対応）ため、時刻源はネイティブ側の本ファイルで持つ。
#[inline]
fn gizmo_now_ms() -> u64 {
    static ORIGIN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Minimum interval between volatile POS scrub puts (≤ 30 Hz · x012a).
const SCRUB_PUT_MIN: Duration = Duration::from_nanos(1_000_000_000 / 30);

/// Pure commands produced by [`SpatialLensController::tick`] for the transport layer to dispatch.
#[derive(Clone, Debug)]
pub enum SpatialLensCommand {
    /// Discrete Inspector action (attach/detach/enable component, set component/node field).
    Action(InspectorAction),
    /// Throttled volatile POS scrub overlay for peers while primary is held (x012a).
    VolatilePosScrub {
        scrub: InspectorScrub,
        preview_xyz: [f64; 3],
    },
    /// Final POS scrub commit on primary release (preserves press-time `expected_hash`).
    CommitPosScrub(InspectorScrub),
    /// Throttled volatile Transform scrub overlay from 3D Gizmo or VR two-hand manipulation (S14).
    VolatileTransformScrub {
        entity_id: u32,
        pos: [f64; 3],
        rot: [f64; 4],
        scale: [f64; 3],
        dirty_mask: u32,
    },
    /// Final atomic Transform commit on 3D Gizmo / VR two-hand release (S14).
    CommitGizmoEntries(Vec<alchemy_client_core::gizmo::GizmoCommitEntry>),
    /// World UI `UiButton` laser click (CAS-protected `UI_BUTTON_PULSE` increment, non-undoable).
    WorldUiButtonPulse(crate::world_ui::WorldUiButtonHit),
}

/// Device-agnostic pointer snapshot for one Spatial Lens tick.
#[derive(Clone, Copy, Debug)]
pub struct SpatialLensPointerInput {
    /// Viewer eye / HMD origin in the same space as the Lens panel (`world` on Desktop, `stage` on XR).
    pub eye_pos: Vec3,
    /// Pointer ray in the same space as the Lens panel (`None` when pointer is unavailable).
    pub ray: Option<Ray>,
    /// True when the caller already smoothed `ray.dir` per hand (OpenXR `XrLaserHands`),
    /// so [`SpatialLensController`] skips a second smoothing pass and avoids hand-switch lag.
    pub ray_already_smoothed: bool,
    /// Whether primary trigger / mouse button is currently pressed.
    pub primary_down: bool,
    /// Analog trigger value (`0.0..=1.0`) for stickiness / press-lock filtering.
    pub trigger_analog: f32,
    /// Currently grabbed entity id, if any (blocks volatile POS scrub put while Grab owns SSoT).
    pub active_grab_entity: Option<u32>,
}

/// Device-agnostic Spatial Lens state machine + GPU prim buffer owner (S10).
#[derive(Debug)]
pub struct SpatialLensController {
    pub state: SpatialLensState,
    pub laser: HandLaserState,
    /// 3D Gizmo & OpenXR two-hand direct manipulation runtime (S14).
    pub gizmo: alchemy_client_core::gizmo::GizmoRuntime,
    pub headers: Vec<GpuPanelHeader>,
    pub prims: Vec<GpuUiPrim>,
    hit_t: Option<f32>,
    last_tick: Option<Instant>,
    fresh_pack: bool,
    primary_was_down: bool,
    last_scrub_put: Option<Instant>,
}

impl Default for SpatialLensController {
    fn default() -> Self {
        Self::new()
    }
}

impl SpatialLensController {
    pub fn new() -> Self {
        Self {
            state: SpatialLensState::default(),
            laser: HandLaserState::default(),
            gizmo: alchemy_client_core::gizmo::GizmoRuntime::default(),
            headers: Vec::new(),
            prims: Vec::new(),
            hit_t: None,
            last_tick: None,
            fresh_pack: false,
            primary_was_down: false,
            last_scrub_put: None,
        }
    }

    #[inline]
    pub fn is_visible(&self) -> bool {
        self.state.visible
    }

    #[inline]
    pub fn is_editing_name(&self) -> bool {
        self.state.is_editing_name()
    }

    #[inline]
    pub fn is_editing_hierarchy_filter(&self) -> bool {
        self.state.is_editing_hierarchy_filter()
    }

    /// True when Name or Hierarchy filter is capturing keyboard input.
    #[inline]
    pub fn is_editing_text(&self) -> bool {
        self.state.is_editing_text()
    }

    #[inline]
    pub fn hit_t(&self) -> Option<f32> {
        self.hit_t
    }

    #[inline]
    pub fn smoothed_dir(&self) -> Vec3 {
        Vec3::from_array(self.laser.smoothed_dir).normalize_or_zero()
    }

    /// Collect live topmost world-space TRS targets for all currently selected entities in one pass (S14).
    ///
    /// Filters out selected descendants whose ancestor is already selected so parent World TRS
    /// transforms propagate cleanly without double-moving or chunk-boundary CAS failures, while
    /// preserving the primary selection at index `0` for `GizmoSpace::Local`.
    pub fn collect_selected_gizmo_targets(
        &self,
        shared: &SharedState,
        frame: &FrameViewPair,
    ) -> Vec<alchemy_client_core::gizmo::GizmoTargetPose> {
        let live_ids: Vec<u32> = self
            .state
            .all_selected_entity_ids()
            .into_iter()
            .filter(|&id| frame.scene.is_live(id))
            .collect();
        let topmost =
            crate::spatial_lens::inspector_edit::filter_topmost_selected(&frame.scene, &live_ids);
        crate::spatial_lens::extract::world_trs_for_entities(&shared.epoch, &topmost)
    }

    /// Tick 3D Gizmo hover / drag / release using pre-collected targets and return a borrowed mesh (S14).
    #[allow(clippy::too_many_arguments)]
    pub fn tick_gizmo_with_targets(
        &mut self,
        targets: &[alchemy_client_core::gizmo::GizmoTargetPose],
        camera_world_pos: Vec3,
        world_ray: Option<Ray>,
        primary_down: bool,
        blocked_by_ui: bool,
    ) -> (
        Vec<SpatialLensCommand>,
        Option<&alchemy_client_core::gizmo::GizmoMeshData>,
    ) {
        if !self.state.visible {
            self.gizmo.cancel();
            return (Vec::new(), None);
        }
        let ray_tuple = world_ray.map(|r| (r.origin, r.dir));
        let raw_cmds = self.gizmo.tick_pointer(
            targets,
            self.state.gizmo_mode,
            self.state.gizmo_space,
            self.state.gizmo_snap,
            camera_world_pos,
            ray_tuple,
            primary_down,
            blocked_by_ui,
            self.hit_t.is_some(),
            gizmo_now_ms(),
        );
        let cmds = raw_cmds.into_iter().map(map_gizmo_command).collect();
        let mesh = self.gizmo.build_mesh(
            targets,
            self.state.gizmo_mode,
            self.state.gizmo_space,
            camera_world_pos,
        );
        (cmds, mesh)
    }

    /// Tick 3D Gizmo hover / drag / release and build the current-frame 3D Gizmo mesh (S14).
    ///
    /// Shared by both Desktop (mouse ray) and OpenXR (laser ray in world space).
    #[allow(clippy::too_many_arguments)]
    pub fn tick_gizmo(
        &mut self,
        shared: &SharedState,
        frame: &FrameViewPair,
        camera_world_pos: Vec3,
        world_ray: Option<Ray>,
        primary_down: bool,
        blocked_by_ui: bool,
    ) -> (
        Vec<SpatialLensCommand>,
        Option<&alchemy_client_core::gizmo::GizmoMeshData>,
    ) {
        if !self.state.visible {
            self.gizmo.cancel();
            return (Vec::new(), None);
        }
        let targets = self.collect_selected_gizmo_targets(shared, frame);
        self.tick_gizmo_with_targets(
            &targets,
            camera_world_pos,
            world_ray,
            primary_down,
            blocked_by_ui,
        )
    }

    /// Tick OpenXR two-hand direct manipulation using pre-collected targets (S14).
    pub fn tick_two_hand_with_targets(
        &mut self,
        targets: &[alchemy_client_core::gizmo::GizmoTargetPose],
        left_world_pos: Option<Vec3>,
        right_world_pos: Option<Vec3>,
        both_grab_down: bool,
        blocked_by_ui: bool,
    ) -> Vec<SpatialLensCommand> {
        if !self.state.visible {
            return Vec::new();
        }
        self.gizmo
            .tick_two_hand(
                targets,
                self.state.gizmo_snap,
                left_world_pos,
                right_world_pos,
                both_grab_down,
                blocked_by_ui,
                gizmo_now_ms(),
            )
            .into_iter()
            .map(map_gizmo_command)
            .collect()
    }

    /// Cursor affordance for laser rendering based on active scrub / hovered binding / SoftLease.
    pub fn cursor_kind(&self) -> LaserCursorKind {
        let peer_locked = self.state.soft_lease.is_some_and(|sl| !sl.is_mine);
        if self.state.scrub.is_some()
            || self.state.scalar_scrub.is_some()
            || decode_inspector_pos_binding(self.state.hovered_binding).is_some()
            || is_inspector_scalar_binding(self.state.hovered_binding)
        {
            if peer_locked {
                LaserCursorKind::PeerLocked
            } else {
                LaserCursorKind::Slider
            }
        } else if self.state.hovered_binding != 0 {
            if peer_locked && decode_hierarchy_binding(self.state.hovered_binding).is_none() {
                LaserCursorKind::PeerLocked
            } else {
                LaserCursorKind::Interaction
            }
        } else {
            LaserCursorKind::Default
        }
    }

    /// Toggle visibility. Opening places the panel `distance_m` in front of `(eye, look)`
    /// and performs an immediate pack + pick against `pick_ray` so grab gates see real panel hits on frame 0.
    pub fn toggle(
        &mut self,
        eye: Vec3,
        look: Vec3,
        pick_ray: Option<Ray>,
        distance_m: f32,
        shared: &SharedState,
        frame: &FrameViewPair,
    ) -> bool {
        if self.state.visible {
            self.close(shared);
        } else {
            self.open_in_front(eye, look, pick_ray, distance_m, shared, frame);
        }
        self.state.visible
    }

    /// Open the Spatial Lens `distance_m` in front of `(eye, look)` and pick with `pick_ray`.
    pub fn open_in_front(
        &mut self,
        eye: Vec3,
        look: Vec3,
        pick_ray: Option<Ray>,
        distance_m: f32,
        shared: &SharedState,
        frame: &FrameViewPair,
    ) {
        self.state.visible = true;
        place_in_front_of_ray(&mut self.state, eye, look, distance_m);
        let init_dir = pick_ray.map(|r| r.dir).unwrap_or(look).normalize_or_zero();
        let snap_dir = if init_dir.length_squared() > 1e-6 {
            init_dir
        } else {
            Vec3::NEG_Z
        };
        self.laser
            .snap_direction([snap_dir.x, snap_dir.y, snap_dir.z]);
        if let Some(eid) = scrub_selected_entity(&mut self.state, frame) {
            shared.pending_local.clear(eid);
        }
        // SoftLease chrome before first pack (avoid 1–2 frame lag · x00f3).
        // `place_in_front_of_ray` already resets lod_level=0 — no refresh_lod needed.
        self.refresh_soft_lease_chrome(shared);
        let pending = shared
            .pending_edits
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _ = pack_personal_lens_with_frame(
            &mut self.state,
            frame,
            &pending,
            &shared.epoch,
            &mut self.headers,
            &mut self.prims,
        );
        // Grab gate from real pick against the active pointer ray (eye on Desktop, hand on XR).
        self.hit_t = pick_ray
            .and_then(|ray| pick_panel(ray, &self.headers, &self.prims))
            .map(|h| h.t);
        self.fresh_pack = true;
        self.last_tick = Some(Instant::now());
        self.primary_was_down = false;
        self.last_scrub_put = None;
    }

    /// Repack the visible Spatial Lens using the Tier-2 CJK dynamic atlas so non-ASCII
    /// entity names and live IME edits render with real glyphs (S24).
    pub fn repack_with_tier2(
        &mut self,
        shared: &SharedState,
        frame: &FrameViewPair,
        tier2_boards: &mut alchemy_ui_text::Tier2Atlas,
    ) {
        if !self.state.visible {
            return;
        }
        let pending = shared
            .pending_edits
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _ = crate::spatial_lens::extract::pack_personal_lens_with_frame_tier2(
            &mut self.state,
            frame,
            &pending,
            &shared.epoch,
            &mut self.headers,
            &mut self.prims,
            Some((tier2_boards, crate::spatial_lens::Tier2GpuSlot::Boards)),
        );
    }

    /// Suspend active pointer interaction while keeping the Lens open (e.g. when Dash or Context
    /// Radial temporarily takes focus in XR), clearing in-flight scrubs and local preview poses.
    pub fn suspend_interaction(&mut self, shared: &SharedState) {
        if let Some(prev) = self.state.scrub.take() {
            shared.pending_local.clear(prev.entity_id);
        }
        self.state.scalar_scrub = None;
        if matches!(self.state.draft, Some(InspectorDraft::Scalar { .. })) {
            self.state.draft = None;
        }
        self.state.hovered_binding = 0;
        self.state.last_hover_uv = None;
        self.hit_t = None;
        self.last_tick = None;
        self.primary_was_down = false;
        self.last_scrub_put = None;
    }

    /// Close the Spatial Lens and release transient interaction state.
    pub fn close(&mut self, shared: &SharedState) {
        self.state.visible = false;
        if let Some(prev) = self.state.scrub.take() {
            shared.pending_local.clear(prev.entity_id);
        }
        self.state.soft_lease = None;
        self.state.reset_transient_ui();
        self.primary_was_down = false;
        self.last_scrub_put = None;
        self.headers.clear();
        self.prims.clear();
        self.state.hovered_binding = 0;
        self.hit_t = None;
        self.last_tick = None;
        self.fresh_pack = false;
    }

    /// Scroll whichever pane (Hierarchy / Inspector) is currently hovered.
    pub fn scroll_at_hover(&mut self, steps: isize) {
        self.state.scroll_at_hover(steps);
        self.fresh_pack = false;
    }

    /// Forward text input (Desktop keyboard or XR Virtual Keyboard) to Name or Hierarchy filter.
    pub fn on_text_input(&mut self, text: &str) {
        if self.state.is_editing_hierarchy_filter() {
            self.state.on_hierarchy_filter_text_input(text);
        } else {
            self.state.on_name_text_input(text);
        }
        self.fresh_pack = false;
    }

    /// Forward backspace (Desktop keyboard or XR Virtual Keyboard) to Name or Hierarchy filter.
    pub fn on_backspace(&mut self) {
        if self.state.is_editing_hierarchy_filter() {
            self.state.on_hierarchy_filter_backspace();
        } else {
            self.state.on_name_backspace();
        }
        self.fresh_pack = false;
    }

    /// Finish inline Name editing (Desktop Enter or XR Virtual Keyboard Enter/Hide) and return
    /// any pending `SetNodeField(NODE_NAME)` action (S13).
    pub fn finish_name_edit(&mut self) -> Option<InspectorAction> {
        let act = self.state.finish_name_edit();
        self.fresh_pack = false;
        act
    }

    /// Cancel inline Name editing (Esc) without emitting a network edit.
    pub fn cancel_name_edit(&mut self) {
        self.state.cancel_name_edit();
        self.fresh_pack = false;
    }

    /// Keep Hierarchy filter text and release keyboard focus (Enter / focus loss · P2-2).
    pub fn finish_hierarchy_filter_edit(&mut self) {
        self.state.finish_hierarchy_filter_edit();
        self.fresh_pack = false;
    }

    /// Clear Hierarchy filter and release keyboard focus (Esc · P2-2).
    pub fn cancel_hierarchy_filter_edit(&mut self) {
        self.state.cancel_hierarchy_filter_edit();
        self.fresh_pack = false;
    }

    /// Select the hierarchy row under the current sticky hovered binding (e.g. `F` key on Desktop).
    pub fn select_hovered_binding(
        &mut self,
        shared: &SharedState,
        frame: &FrameViewPair,
    ) -> Option<u32> {
        if let Some(eid) = scrub_selected_entity(&mut self.state, frame) {
            shared.pending_local.clear(eid);
        }
        let binding = self.state.hovered_binding;
        let vis_idx = decode_hierarchy_binding(binding)?;
        let target = self
            .state
            .ensure_hierarchy_cache(frame)
            .get(vis_idx as usize)
            .map(|r| r.entity_id)?;
        if let Some(prev) = self.state.scrub.take() {
            shared.pending_local.clear(prev.entity_id);
        }
        self.state.select_entity(target, &shared.epoch);
        Some(target)
    }

    /// Refresh SoftLease chrome (`LK` badge + holder) for the selected entity (x00f3 / S10).
    pub fn refresh_soft_lease_chrome(&mut self, shared: &SharedState) {
        let Some(entity_id) = self.state.selected_entity_id else {
            self.state.soft_lease = None;
            return;
        };
        let now = Instant::now();
        let holder = shared
            .soft_lease_hints
            .lock()
            .ok()
            .and_then(|mut t| t.holder_of(entity_id, now));
        let Some(holder_actor_id) = holder else {
            self.state.soft_lease = None;
            return;
        };
        let local_actor = shared.local_actor_id();
        let is_mine = local_actor != 0 && local_actor == holder_actor_id;
        self.state.soft_lease = Some(SoftLeaseChrome {
            holder_actor_id,
            is_mine,
        });
    }

    /// Run one frame of Spatial Lens packing, ray picking, stickiness, click & scrub handling.
    pub fn tick(
        &mut self,
        input: SpatialLensPointerInput,
        shared: &SharedState,
        frame: &FrameViewPair,
        laser_cfg: &InteractionLaserConfig,
    ) -> Vec<SpatialLensCommand> {
        let mut commands = Vec::new();
        self.state.set_local_actor_id(shared.local_actor_id());
        if !self.state.visible {
            if let Some(prev) = self.state.scrub.take() {
                shared.pending_local.clear(prev.entity_id);
            }
            self.state.soft_lease = None;
            self.headers.clear();
            self.prims.clear();
            self.state.hovered_binding = 0;
            self.hit_t = None;
            self.last_tick = None;
            self.fresh_pack = false;
            self.primary_was_down = false;
            return commands;
        }

        let now = Instant::now();
        let dt = self
            .last_tick
            .map(|t| now.duration_since(t).as_secs_f32())
            .unwrap_or(1.0 / 60.0)
            .clamp(1.0 / 240.0, 0.05);
        self.last_tick = Some(now);

        if let Some(eid) = scrub_selected_entity(&mut self.state, frame) {
            shared.pending_local.clear(eid);
        }
        crate::sync::epoch_view::scrub_xray_row(&shared.epoch);
        // Intentional: while Lens holds a live selection, it owns Tape X-Ray
        // (Settings Hierarchy click also writes xray_row; Lens wins each tick when selected).
        if let Some(eid) = self.state.selected_entity_id {
            if let Some(row) = row_id_for_entity(&shared.epoch, eid) {
                shared.epoch.set_xray_row(Some(row));
            }
        }
        self.refresh_soft_lease_chrome(shared);

        if let Some(ray) = input.ray {
            let dir = [ray.dir.x, ray.dir.y, ray.dir.z];
            if input.ray_already_smoothed {
                self.laser.snap_direction(dir);
            } else {
                let _ = self.laser.update_smoothed_direction(dir, laser_cfg, dt);
            }
        }

        // Pack unless `open_in_front` already packed this frame. Hover fill uses prior
        // `hovered_binding` (1-frame lag by design — avoids a second hierarchy walk).
        let skip_pack = self.fresh_pack;
        self.fresh_pack = false;
        if !skip_pack {
            self.state.refresh_lod(input.eye_pos);
            let pending = shared
                .pending_edits
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _ = pack_personal_lens_with_frame(
                &mut self.state,
                frame,
                &pending,
                &shared.epoch,
                &mut self.headers,
                &mut self.prims,
            );
        }

        let hit = input.ray.and_then(|ray| {
            let pick_ray = if input.ray_already_smoothed {
                ray
            } else {
                let smooth_dir = self.smoothed_dir();
                let dir = if smooth_dir.length_squared() > 1e-6 {
                    smooth_dir
                } else {
                    ray.dir
                };
                Ray {
                    origin: ray.origin,
                    dir,
                }
            };
            pick_panel(pick_ray, &self.headers, &self.prims)
        });
        self.hit_t = hit.as_ref().map(|h| h.t);
        let (raw_uv, hovered, rect) = match hit {
            Some(h) => (h.uv_px, h.binding_id, h.rect_px),
            None => ([0.0, 0.0], 0, [0.0; 4]),
        };
        let (_sticky_uv, binding) = self.laser.apply_stickiness_and_press_lock(
            raw_uv,
            hovered,
            rect,
            input.trigger_analog,
            laser_cfg,
            dt,
        );
        self.state.hovered_binding = binding;
        self.state.last_hover_uv = hit.as_ref().map(|h| h.uv_px);

        // Scrub UV is independent of stickiness/press-lock: panel hit → live UV;
        // miss while primary held → last-good UV (never miss sentinel `[0,0]`).
        let panel_hit = hit.as_ref().map(|h| (h.uv_px, h.binding_id));
        self.tick_interaction(
            input.primary_down,
            input.active_grab_entity,
            shared,
            frame,
            panel_hit,
            &mut commands,
        );
        commands
    }

    /// Append this controller's packed panels into a shared GPU upload buffer, rebasing
    /// `prim_start_index` and `GpuUiPrim::panel_and_kind` panel indices cleanly.
    pub fn append_panels_to(
        &self,
        dst_headers: &mut Vec<GpuPanelHeader>,
        dst_prims: &mut Vec<GpuUiPrim>,
    ) {
        append_rebased_panels(&self.headers, &self.prims, dst_headers, dst_prims);
    }

    fn tick_interaction(
        &mut self,
        primary_down: bool,
        active_grab_entity: Option<u32>,
        shared: &SharedState,
        frame: &FrameViewPair,
        panel_hit: Option<([f32; 2], u32)>,
        commands: &mut Vec<SpatialLensCommand>,
    ) {
        let rising = primary_down && !self.primary_was_down;
        self.primary_was_down = primary_down;

        // Click outside the Lens: leave Name typing and close the Attach popup (I-1 / S13).
        if rising && panel_hit.is_none() {
            if let Some(act) = self.state.finish_name_edit() {
                commands.push(SpatialLensCommand::Action(act));
            }
            self.state.close_attach_browser();
        }

        // S7: discrete UI clicks (Home / Clear / Hierarchy / Name / Attach / Component Header / Enum)
        // and horizontal scalar scrub (Component Float fields; drag updates draft, release commits).
        if primary_down {
            if self.state.scalar_scrub.is_none() && self.state.scrub.is_none() && rising {
                if let Some((uv, binding)) = panel_hit {
                    let pending = shared
                        .pending_edits
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    let (consumed, action) =
                        self.state
                            .handle_click_with_frame(binding, frame, &pending, &shared.epoch);
                    if let Some(act) = action {
                        commands.push(SpatialLensCommand::Action(act));
                    }
                    if consumed {
                        return;
                    }
                    if let Some(base_value) =
                        self.state
                            .scalar_value_for_binding(binding, frame, &pending, &shared.epoch)
                    {
                        self.state.scalar_scrub = Some(InspectorScalarScrub {
                            field_binding: binding,
                            start_u: uv[0],
                            base_value,
                        });
                        return;
                    }
                }
            }
            if let Some(s) = self.state.scalar_scrub {
                if let Some((uv, _)) = panel_hit {
                    let du_px = uv[0] - s.start_u;
                    self.state.apply_scalar_drag_for_binding(
                        s.field_binding,
                        frame,
                        s.base_value,
                        s.start_u,
                        du_px,
                    );
                }
                return;
            }
        } else if self.state.scalar_scrub.is_some() {
            if let Some(act) = self.state.finish_scalar_drag(&shared.epoch) {
                commands.push(SpatialLensCommand::Action(act));
            }
        }

        if primary_down {
            if self.state.scrub.is_none() && rising {
                let Some((uv, binding)) = panel_hit else {
                    return;
                };
                if decode_inspector_pos_binding(binding).is_none() {
                    return;
                }
                let Some(entity_id) = self.state.selected_entity_id else {
                    return;
                };
                if inspector_pos_axis(binding).is_none() {
                    return;
                }
                let Some(row) = row_id_for_entity(&shared.epoch, entity_id) else {
                    return;
                };
                let Some(base_xyz) = world_pos_xyz(&shared.epoch, row) else {
                    return;
                };
                let mut expected_hash = [[0u8; 32]; 3];
                for (i, &v) in base_xyz.iter().enumerate() {
                    expected_hash[i] = expected_hash_for_axis(v);
                }
                self.state.scrub = Some(InspectorScrub {
                    field_binding: binding,
                    row,
                    entity_id,
                    start_uv: uv,
                    last_uv: uv,
                    base_xyz,
                    draft_xyz: base_xyz,
                    dirty: [false; 3],
                    expected_hash,
                });
            }

            let preview = {
                let Some(scrub) = self.state.scrub.as_mut() else {
                    return;
                };
                let Some(primary) = inspector_pos_axis(scrub.field_binding) else {
                    return;
                };
                let secondary = inspector_secondary_axis(primary);
                let uv = match panel_hit {
                    Some((uv, _)) => {
                        scrub.last_uv = uv;
                        uv
                    }
                    None => scrub.last_uv,
                };
                let du = (uv[0] - scrub.start_uv[0]) as f64;
                let dv = (uv[1] - scrub.start_uv[1]) as f64;
                // Dirty vs press-time base (Commit absolute). Preview blends Curr for
                // non-dirty axes so physics drift follows until release (x00f2 / x00f4).
                scrub.dirty = [false; 3];
                let mut primary_v = scrub.base_xyz[primary] + du * INSPECTOR_SCRUB_M_PER_PX;
                if !primary_v.is_finite() {
                    primary_v = scrub.base_xyz[primary];
                }
                if (primary_v - scrub.base_xyz[primary]).abs() > f64::EPSILON {
                    scrub.dirty[primary] = true;
                    scrub.draft_xyz[primary] = primary_v;
                } else {
                    scrub.draft_xyz[primary] = scrub.base_xyz[primary];
                }
                let secondary_v = scrub.base_xyz[secondary] + dv * INSPECTOR_SCRUB_M_PER_PX;
                if secondary_v.is_finite()
                    && dv.abs() >= INSPECTOR_SCRUB_SECONDARY_DEADZONE_PX
                    && (secondary_v - scrub.base_xyz[secondary]).abs() > f64::EPSILON
                {
                    scrub.dirty[secondary] = true;
                    scrub.draft_xyz[secondary] = secondary_v;
                } else {
                    scrub.draft_xyz[secondary] = scrub.base_xyz[secondary];
                }
                // Third axis stays at base for Commit; Curr overlay happens below.
                let third = 3 - primary - secondary;
                scrub.dirty[third] = false;
                scrub.draft_xyz[third] = scrub.base_xyz[third];
                (scrub.entity_id, scrub.row, scrub.draft_xyz, scrub.dirty)
            };
            let (entity_id, row, draft_xyz, dirty) = preview;
            // Non-finite / missing Curr → drop scrub (no stale Commit on release).
            let Some(curr) = world_pos_xyz(&shared.epoch, row) else {
                self.state.scrub = None;
                shared.pending_local.clear(entity_id);
                return;
            };
            // Preview: Curr for clean axes, draft for dirty (f32 PendingPose; Commit f64).
            let mut pose = PendingPose::xyz(curr[0] as f32, curr[1] as f32, curr[2] as f32);
            if dirty[0] {
                pose.x = draft_xyz[0] as f32;
            }
            if dirty[1] {
                pose.y = draft_xyz[1] as f32;
            }
            if dirty[2] {
                pose.z = draft_xyz[2] as f32;
            }
            shared.pending_local.push_pose(entity_id, pose);

            // x012a: net volatile scrub (other peers via host Frame overlay). Grab hold
            // on this entity skips put (Grab SSoT). Throttle ≤ Intent Hz.
            let grab_blocks = active_grab_entity == Some(entity_id);
            let due = self
                .last_scrub_put
                .is_none_or(|t| t.elapsed() >= SCRUB_PUT_MIN);
            if dirty.iter().any(|&d| d) && !grab_blocks && due {
                let preview_xyz = [
                    if dirty[0] { draft_xyz[0] } else { curr[0] },
                    if dirty[1] { draft_xyz[1] } else { curr[1] },
                    if dirty[2] { draft_xyz[2] } else { curr[2] },
                ];
                if let Some(ref scrub) = self.state.scrub {
                    self.last_scrub_put = Some(Instant::now());
                    commands.push(SpatialLensCommand::VolatilePosScrub {
                        scrub: scrub.clone(),
                        preview_xyz,
                    });
                }
            }
            return;
        }

        // Release: keep press-time `expected_hash` (computed from authoritative `base_xyz`
        // before volatile `ScrubOverlay` modified incoming Frame poses · x012a).
        // Refreshing from `shared.epoch` here would hash the overlaid preview pose instead
        // of host `world.curr`, causing `prepare_pos_queue` to reject every scrub as stale.
        let Some(scrub) = self.state.scrub.take() else {
            return;
        };
        self.last_scrub_put = None;
        shared.pending_local.clear(scrub.entity_id);
        if scrub.dirty.iter().any(|&d| d) {
            commands.push(SpatialLensCommand::CommitPosScrub(scrub));
        }
    }
}

/// Append `(src_headers, src_prims)` onto `(dst_headers, dst_prims)`, rebasing panel indices and
/// primitive offsets so multiple UI boards render in one `SpatialLensGpu::upload` batch.
///
/// Validates all panel/primitive offsets up front so overflow or out-of-range panel indices are
/// rejected atomically without mutating `dst_headers` / `dst_prims`.
pub fn append_rebased_panels(
    src_headers: &[GpuPanelHeader],
    src_prims: &[GpuUiPrim],
    dst_headers: &mut Vec<GpuPanelHeader>,
    dst_prims: &mut Vec<GpuUiPrim>,
) {
    if src_headers.is_empty() || src_prims.is_empty() {
        return;
    }
    let Ok(panel_offset) = u16::try_from(dst_headers.len()) else {
        return;
    };
    let Ok(src_count) = u16::try_from(src_headers.len()) else {
        return;
    };
    let Ok(prim_offset) = u32::try_from(dst_prims.len()) else {
        return;
    };
    let Ok(src_prim_count) = u32::try_from(src_prims.len()) else {
        return;
    };
    if panel_offset.checked_add(src_count).is_none()
        || prim_offset.checked_add(src_prim_count).is_none()
    {
        return;
    }
    for header in src_headers {
        let Some(src_end) = header.prim_start_index.checked_add(header.prim_count) else {
            return;
        };
        if src_end > src_prim_count {
            return;
        }
        let Some(rebased_start) = header.prim_start_index.checked_add(prim_offset) else {
            return;
        };
        if rebased_start.checked_add(header.prim_count).is_none() {
            return;
        }
    }
    for prim in src_prims {
        let old_panel = (prim.panel_and_kind & 0xffff) as u16;
        if old_panel >= src_count || panel_offset.checked_add(old_panel).is_none() {
            return;
        }
    }

    dst_headers.reserve(src_headers.len());
    for header in src_headers {
        let mut rebased = *header;
        rebased.prim_start_index += prim_offset;
        dst_headers.push(rebased);
    }
    dst_prims.reserve(src_prims.len());
    for prim in src_prims {
        let mut rebased = *prim;
        let old_panel = (rebased.panel_and_kind & 0xffff) as u16;
        let new_panel = old_panel + panel_offset;
        rebased.panel_and_kind = (rebased.panel_and_kind & !0xffff) | u32::from(new_panel);
        dst_prims.push(rebased);
    }
}

fn map_gizmo_command(cmd: alchemy_client_core::gizmo::GizmoCommand) -> SpatialLensCommand {
    match cmd {
        alchemy_client_core::gizmo::GizmoCommand::VolatileScrub {
            entity_id,
            pos,
            rot,
            scale,
            dirty_mask,
        } => SpatialLensCommand::VolatileTransformScrub {
            entity_id,
            pos,
            rot,
            scale,
            dirty_mask,
        },
        alchemy_client_core::gizmo::GizmoCommand::Commit(entries) => {
            SpatialLensCommand::CommitGizmoEntries(entries)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spatial_lens::prim::{pack_panel_kind, UiPrimKind};

    #[test]
    fn append_rebased_panels_offsets_headers_and_prim_panel_indices() {
        let mut dst_headers = vec![GpuPanelHeader {
            prim_start_index: 0,
            prim_count: 2,
            ..Default::default()
        }];
        let mut dst_prims = vec![
            GpuUiPrim {
                panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
                ..Default::default()
            },
            GpuUiPrim {
                panel_and_kind: pack_panel_kind(0, UiPrimKind::MsdfGlyph, 3),
                ..Default::default()
            },
        ];

        let src_headers = vec![
            GpuPanelHeader {
                prim_start_index: 0,
                prim_count: 1,
                ..Default::default()
            },
            GpuPanelHeader {
                prim_start_index: 1,
                prim_count: 1,
                ..Default::default()
            },
        ];
        let src_prims = vec![
            GpuUiPrim {
                panel_and_kind: pack_panel_kind(0, UiPrimKind::FlatRect, 5),
                binding_id: 101,
                ..Default::default()
            },
            GpuUiPrim {
                panel_and_kind: pack_panel_kind(1, UiPrimKind::MsdfGlyph, 7),
                binding_id: 202,
                ..Default::default()
            },
        ];

        append_rebased_panels(&src_headers, &src_prims, &mut dst_headers, &mut dst_prims);

        assert_eq!(dst_headers.len(), 3);
        assert_eq!(dst_headers[1].prim_start_index, 2);
        assert_eq!(dst_headers[2].prim_start_index, 3);
        assert_eq!(dst_prims.len(), 4);
        assert_eq!(
            dst_prims[2].panel_and_kind,
            pack_panel_kind(1, UiPrimKind::FlatRect, 5)
        );
        assert_eq!(
            dst_prims[3].panel_and_kind,
            pack_panel_kind(2, UiPrimKind::MsdfGlyph, 7)
        );
        assert_eq!(dst_prims[2].binding_id, 101);
        assert_eq!(dst_prims[3].binding_id, 202);
    }

    #[test]
    fn append_rebased_panels_rejects_out_of_range_panel_index_atomically() {
        let mut dst_headers = vec![GpuPanelHeader::default()];
        let mut dst_prims = vec![GpuUiPrim::default()];
        let src_headers = vec![GpuPanelHeader {
            prim_start_index: 0,
            prim_count: 1,
            ..Default::default()
        }];
        let bad_prims = vec![GpuUiPrim {
            panel_and_kind: pack_panel_kind(2, UiPrimKind::FlatRect, 0),
            ..Default::default()
        }];
        append_rebased_panels(&src_headers, &bad_prims, &mut dst_headers, &mut dst_prims);
        assert_eq!(dst_headers.len(), 1);
        assert_eq!(dst_prims.len(), 1);
    }

    #[test]
    fn cursor_kind_tracks_binding_and_scrub_states() {
        let mut ctrl = SpatialLensController::new();
        assert_eq!(ctrl.cursor_kind(), LaserCursorKind::Default);

        ctrl.state.hovered_binding = 1;
        assert_eq!(ctrl.cursor_kind(), LaserCursorKind::Interaction);

        ctrl.state.scalar_scrub = Some(InspectorScalarScrub {
            field_binding: 99,
            start_u: 10.0,
            base_value: 1.0,
        });
        assert_eq!(ctrl.cursor_kind(), LaserCursorKind::Slider);

        ctrl.state.soft_lease = Some(SoftLeaseChrome {
            holder_actor_id: 77,
            is_mine: false,
        });
        assert_eq!(ctrl.cursor_kind(), LaserCursorKind::PeerLocked);

        ctrl.state.soft_lease = Some(SoftLeaseChrome {
            holder_actor_id: 10,
            is_mine: true,
        });
        assert_eq!(ctrl.cursor_kind(), LaserCursorKind::Slider);
    }
}
