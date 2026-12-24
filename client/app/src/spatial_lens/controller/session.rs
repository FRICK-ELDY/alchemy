//! Spatial Lens controller state, lifecycle, text editing, and SoftLease chrome refresh.
//!
//! Guarantees: device-agnostic session lifecycle (`open_in_front` / `close` / `suspend_interaction`)
//! and pure command/pointer types without transport or windowing dependencies.
//! Non-guarantees: per-frame pointer tick / scrub integration (see `tick`) or 3D Gizmo math (see `gizmo`).

use std::time::Instant;

use glam::{Quat, Vec3};

use crate::scene::SharedState;
use crate::spatial_lens::extract::{
    decode_hierarchy_binding, decode_hierarchy_collapse_binding, decode_inspector_pos_binding,
    is_inspector_scalar_binding, pack_personal_lens_with_frame, place_in_front_of_ray,
    scrub_selected_entity, HeldRefGrab, InspectorAction, InspectorScrub, SoftLeaseChrome,
    SpatialLensState,
};
use crate::spatial_lens::frame_view::{FrameViewPair, InspectorDraft};
use crate::spatial_lens::hit::pick_panel;
use crate::spatial_lens::laser::{HandLaserState, LaserCursorKind};
use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};
use crate::world_hit::Ray;

use super::xr_text_apply::{XrTextApplyKind, XrTextApplyPayload};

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
    /// World UI discrete commit (`Button` pulse, `Checkbox` toggle, `Slider` release · s-868).
    WorldUiCommit(crate::world_ui::WorldUiCommit),
    /// Spawn a shared room `SceneInspector` Slot at `(pos, rot)` in world space (s-886).
    SpawnSharedInspector {
        pos: Vec3,
        rot: Quat,
        width_m: f32,
        height_m: f32,
        res_x: f32,
        res_y: f32,
    },
    /// Despawn a bound shared `SceneInspector` Slot without recording Undo (s-886).
    DespawnSharedInspector { entity_id: u32 },
    /// Spawn a shared room `NodeBrowser` Slot at `(pos, rot)` in world space (s-1059).
    SpawnSharedNodeBrowser {
        pos: Vec3,
        rot: Quat,
        domain: alchemy_shared_sim::NodeDomain,
        category_hash: u32,
    },
    /// Despawn a bound shared `NodeBrowser` Slot without recording Undo (s-1059).
    DespawnSharedNodeBrowser { entity_id: u32 },
    /// Sync shared `NodeBrowser` component fields (`domain`, `category_hash`) without Undo (s-1059).
    SyncNodeBrowserFields {
        entity_id: u32,
        component_id: u64,
        domain: u32,
        category_hash: u32,
    },
    /// Publish an atomic `EditSpawnPrefab` for a `FluxTool` Primary `FormulaNode` spawn (s-1059).
    SpawnFormulaNodePrefab(alchemy_protocol::EditSpawnPrefab),
    /// Publish an XR-prepared Formula / Shader two-phase Apply payload via the Zenoh worker (s-1113).
    PublishXrTextApply {
        request_id: u64,
        kind: XrTextApplyKind,
        phase_b: bool,
        payload: XrTextApplyPayload,
    },
    /// Spatial Formula node editor command (node move POS batch, port wire, HeldRef bind · s-914).
    DualEditor(crate::dual_editor::DualEditorCommand),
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

/// Logical owner of each packed [`GpuPanelHeader`] inside [`SpatialLensController::headers`] (s-1061).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PanelOwner {
    PrimaryInspector,
    DetachedCodeEditor,
    ExtraInspector(usize),
}

/// Device-agnostic Spatial Lens state machine + GPU prim buffer owner (S10 / s-887).
#[derive(Debug)]
pub struct SpatialLensController {
    /// Active (focused) inspector panel state, or offline local panel state.
    pub state: SpatialLensState,
    /// Additional live room-shared `SceneInspector` panel states (volatile state isolated per Slot · s-887).
    pub(super) extra_slots: Vec<SpatialLensState>,
    /// Logical owner for each entry in [`Self::headers`] (keeps Detached Code Panel distinct from extra slots · s-1061).
    pub(super) panel_owners: Vec<PanelOwner>,
    /// Shared `SceneInspector` Slot entity IDs currently pending Despawn RTT (s-887).
    pub(super) closing_slot_entity_ids: Vec<u32>,
    /// Deferred `SCENE_INSPECTOR_SELECTED_ENTITY` applied once a newly spawned shared Slot binds (s-701).
    pub(super) pending_selected_entity_on_bind: Option<u32>,
    /// Controller-scoped local volatile reference grab token spanning all panels (s-905).
    pub(super) held_ref: Option<HeldRefGrab>,
    pub laser: HandLaserState,
    /// 3D Gizmo & OpenXR two-hand direct manipulation runtime (S14).
    pub gizmo: alchemy_client_core::gizmo::GizmoRuntime,
    pub headers: Vec<GpuPanelHeader>,
    pub prims: Vec<GpuUiPrim>,
    /// Reusable per-panel pack scratch buffers (zero steady-state alloc across multi-panel packs).
    pub(super) scratch_headers: Vec<GpuPanelHeader>,
    pub(super) scratch_prims: Vec<GpuUiPrim>,
    pub(super) hit_t: Option<f32>,
    pub(super) last_tick: Option<Instant>,
    pub(super) fresh_pack: bool,
    pub(super) primary_was_down: bool,
    pub(super) last_scrub_put: Option<Instant>,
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
            extra_slots: Vec::new(),
            panel_owners: Vec::new(),
            closing_slot_entity_ids: Vec::new(),
            pending_selected_entity_on_bind: None,
            held_ref: None,
            laser: HandLaserState::default(),
            gizmo: alchemy_client_core::gizmo::GizmoRuntime::default(),
            headers: Vec::new(),
            prims: Vec::new(),
            scratch_headers: Vec::new(),
            scratch_prims: Vec::new(),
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

    #[inline]
    pub fn is_editing_formula_text(&self) -> bool {
        self.state.is_editing_formula_text() || self.state.is_editing_shader_text()
    }

    /// True when Name, Hierarchy filter, or Formula code editor is capturing keyboard input.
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

    /// Cursor affordance for laser rendering based on active ref-grab / scrub / hovered binding / SoftLease.
    pub fn cursor_kind(&self) -> LaserCursorKind {
        let peer_locked = self.state.soft_lease.is_some_and(|sl| !sl.is_mine);
        if self.held_ref.is_some() {
            if peer_locked
                && self.state.hovered_binding != 0
                && decode_hierarchy_binding(self.state.hovered_binding).is_none()
                && decode_hierarchy_collapse_binding(self.state.hovered_binding).is_none()
            {
                LaserCursorKind::PeerLocked
            } else {
                LaserCursorKind::RefGrab
            }
        } else if self.state.scrub.is_some()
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
            if peer_locked
                && decode_hierarchy_binding(self.state.hovered_binding).is_none()
                && decode_hierarchy_collapse_binding(self.state.hovered_binding).is_none()
            {
                LaserCursorKind::PeerLocked
            } else {
                LaserCursorKind::Interaction
            }
        } else {
            LaserCursorKind::Default
        }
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
        self.panel_owners.clear();
        if !self.headers.is_empty() {
            self.panel_owners.push(PanelOwner::PrimaryInspector);
        }
        // Grab gate from real pick against the active pointer ray (eye on Desktop, hand on XR).
        self.hit_t = pick_ray
            .and_then(|ray| pick_panel(ray, &self.headers, &self.prims))
            .map(|h| h.t);
        self.fresh_pack = true;
        self.last_tick = Some(Instant::now());
        self.primary_was_down = false;
        self.last_scrub_put = None;
    }

    /// Suspend active pointer interaction while keeping the Lens open (e.g. when Dash or Context
    /// Radial temporarily takes focus in XR), clearing in-flight scrubs and local preview poses.
    pub fn suspend_interaction(&mut self, shared: &SharedState) {
        if let Some(prev) = self.state.scrub.take() {
            shared.pending_local.clear(prev.entity_id);
        }
        self.state.scalar_scrub = None;
        if matches!(
            self.state.draft,
            Some(
                InspectorDraft::Scalar { .. }
                    | InspectorDraft::U32Scalar { .. }
                    | InspectorDraft::F32x3Element { .. }
                    | InspectorDraft::F32x4Element { .. }
            )
        ) {
            self.state.draft = None;
        }
        self.state.hovered_binding = 0;
        self.state.last_hover_uv = None;
        self.state.last_hover_detached_code = false;
        for extra in &mut self.extra_slots {
            extra.hovered_binding = 0;
            extra.last_hover_uv = None;
            extra.last_hover_detached_code = false;
        }
        self.held_ref = None;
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
        self.state.reset_panel_dimensions();
        for mut extra in self.extra_slots.drain(..) {
            if let Some(prev) = extra.scrub.take() {
                shared.pending_local.clear(prev.entity_id);
            }
        }
        self.primary_was_down = false;
        self.last_scrub_put = None;
        self.held_ref = None;
        self.pending_selected_entity_on_bind = None;
        self.headers.clear();
        self.prims.clear();
        self.panel_owners.clear();
        self.state.hovered_binding = 0;
        self.state.last_hover_detached_code = false;
        self.hit_t = None;
        self.last_tick = None;
        self.fresh_pack = false;
    }

    /// Forward text input (Desktop keyboard or XR Virtual Keyboard) to Name, Hierarchy filter,
    /// or Formula DSL text surface.
    pub fn on_text_input(&mut self, text: &str) {
        if self.state.read_only {
            return;
        }
        if self.state.is_editing_formula_text() {
            self.state
                .formula_text
                .on_text_input(text, self.state.read_only);
        } else if self.state.is_editing_shader_text() {
            self.state
                .shader_text
                .on_text_input(text, self.state.read_only);
        } else if self.state.is_editing_hierarchy_filter() {
            self.state.on_hierarchy_filter_text_input(text);
        } else {
            self.state.on_name_text_input(text);
        }
        self.fresh_pack = false;
    }

    /// Forward backspace (Desktop keyboard or XR Virtual Keyboard) to Name, Hierarchy filter,
    /// or Formula DSL text surface.
    pub fn on_backspace(&mut self) {
        if self.state.read_only {
            return;
        }
        if self.state.is_editing_formula_text() {
            self.state.formula_text.on_backspace(self.state.read_only);
        } else if self.state.is_editing_shader_text() {
            self.state.shader_text.on_backspace(self.state.read_only);
        } else if self.state.is_editing_hierarchy_filter() {
            self.state.on_hierarchy_filter_backspace();
        } else {
            self.state.on_name_backspace();
        }
        self.fresh_pack = false;
    }

    /// Finish inline Name editing (Desktop Enter or XR Virtual Keyboard Enter/Hide) and return
    /// any pending `SetNodeField(NODE_NAME)` action (S13).
    pub fn finish_name_edit(&mut self) -> Option<InspectorAction> {
        if self.state.read_only {
            return None;
        }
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
    /// Returns `(selected_entity_id, optional_shared_slot_sync_action)`.
    pub fn select_hovered_binding(
        &mut self,
        shared: &SharedState,
        frame: &FrameViewPair,
    ) -> Option<(u32, Option<InspectorAction>)> {
        if self.state.read_only {
            return None;
        }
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
        let sync_act = self.state.shared_inspector_ref_action(
            frame,
            alchemy_protocol::edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY,
            Some(target),
        );
        Some((target, sync_act))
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

    /// Visit the Formula DSL text surface state of the primary slot and all extra shared slots
    /// so in-flight two-phase Apply commits still reach their originating panel after focus swaps (s-912).
    pub fn for_each_formula_text_mut(
        &mut self,
        mut f: impl FnMut(&mut crate::spatial_lens::formula_text::FormulaTextSurfaceState),
    ) {
        f(&mut self.state.formula_text);
        for extra in &mut self.extra_slots {
            f(&mut extra.formula_text);
        }
    }
}
