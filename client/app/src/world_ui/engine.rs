//! Shared SoA zero-allocation `UixEngine` with per-canvas Layout/Visual dirty split,
//! local volatile preview integration (`Slider` / `ScrollRect`), and distance LOD.
//!
//! Guarantees:
//! - Drives both room-synced `SceneStore` (`UixPoseSource::Shared`, backed by `SharedState`
//!   live Grab prediction + frozen `DisplayFrame`; `UixPoseSource::DisplayFrame` retained for
//!   display-only tests) and independent local non-network `SceneStore` (`UixPoseSource::Fixed`)
//!   through a single `sync` API.
//! - Reuses pre-allocated `LayoutScratch`, `canvas_candidates`, and `BakedCanvas` pools so steady-state
//!   frames perform zero inter-frame heap allocations.
//! - Separates per-canvas Layout Dirty (`layout_rebuild_count`) from Visual/Hover Dirty
//!   (`visual_rebuild_count`); hover-only and `Slider` drag preview updates leave layout untouched.
//! - Applies `SpatialLensGpu` 3-tier distance LOD (`LOD0` / `LOD1` / `LOD2`) with per-canvas
//!   hysteresis via `spatial_lens::lod::update_panel_lod`, omitting primitive uploads on `LOD2`.
//! - Fail-closed on missing poses (`DisplayFrame(None)` or missing entity pose) and resource ceilings
//!   (`MAX_WORLD_UI_CANVASES`, `MAX_NODES_PER_CANVAS`, `MAX_UI_TREE_DEPTH`, `MAX_PRIMS_PER_CANVAS`).
//!
//! Non-guarantees:
//! - `NestedCanvas` hierarchical compositing or GPU command submission (handled by `SpatialLensGpu`).

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    UI_CANVAS_DEFAULT_BG_COLOR, UI_CANVAS_DEFAULT_HEIGHT_M, UI_CANVAS_DEFAULT_RES_X,
    UI_CANVAS_DEFAULT_RES_Y, UI_CANVAS_DEFAULT_WIDTH_M,
};
use alchemy_shared_sim::{ComponentId, ComponentKind, EntityId, PropValue, SceneStore};
use alchemy_ui_text::Tier2Atlas;
use glam::{Mat4, Vec3};

use crate::scene::SharedState;
use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};
use crate::spatial_lens::Tier2GpuSlot;
use crate::sync::epoch_view::DisplayFrame;

use super::bake::{
    apply_hover_patch, emit_canvas_prims, read_f32_range, read_rgba, BakedCanvas, WorldUiHoverState,
};
use super::dirty::compute_canvas_signatures;
use super::interaction::WorldUiVolatileState;
use super::layout::{
    compute_canvas_layout_with_scroll, is_node_active, LayoutScratch, MAX_WORLD_UI_CANVASES,
};
use super::pose::{
    compute_scene_sig, read_canvas_bg_for_entity, take_or_reuse_canvas, update_canvas_pose_and_lod,
};

/// Pose resolver for `Canvas` entities during [`UixEngine::sync`].
#[derive(Clone, Copy)]
pub enum UixPoseSource<'a> {
    /// Resolve each `Canvas` world transform + `(scale_x, scale_y)` from `SharedState`
    /// (including live `owned_prediction` Grab pose/rotation/scale, parent `ObjectRoot`
    /// inheritance, and `pending_local` release overrides) backed by frozen `DisplayFrame` (s-885).
    /// Missing pose in both `SharedState` and `DisplayFrame` fails closed (`has_valid_pose = false`).
    Shared {
        shared: &'a SharedState,
        display: Option<&'a DisplayFrame>,
    },
    /// Resolve each `Canvas` world transform + `(scale_x, scale_y)` directly from `DisplayFrame`.
    /// Missing display frame or missing entity pose is treated fail-closed (`has_valid_pose = false`).
    #[cfg_attr(not(test), allow(dead_code))]
    DisplayFrame(Option<&'a DisplayFrame>),
    /// Use a fixed world/stage matrix with unit scale for all canvases (local non-network UIX;
    /// used by local `SceneStore` consumers such as Context Radial and unit tests).
    Fixed(Mat4),
}

/// Room-level scene signature for fast clean-frame short-circuiting.
/// Includes `max_lamport` and first canvas owner to prevent cross-store collisions.
pub(super) type SceneSig = (u64, usize, u64, EntityId);

/// Shared zero-allocation UIX engine for both room-synced and local `SceneStore` instances.
pub struct UixEngine {
    last_scene_sig: Option<SceneSig>,
    last_hover: WorldUiHoverState,
    last_volatile_rev: (u64, u64, u64),
    has_tier2_glyphs: bool,
    canvases: Vec<BakedCanvas>,
    prev_canvases: Vec<BakedCanvas>,
    free_pool: Vec<BakedCanvas>,
    canvas_candidates: Vec<(EntityId, ComponentId)>,
    layout_scratch: LayoutScratch,
    layout_rebuild_count: u64,
    visual_rebuild_count: u64,
}

impl Default for UixEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl UixEngine {
    /// Create a new `UixEngine` with pre-allocated scratch buffers.
    pub fn new() -> Self {
        Self {
            last_scene_sig: None,
            last_hover: WorldUiHoverState::default(),
            last_volatile_rev: (0, 0, 0),
            has_tier2_glyphs: false,
            canvases: Vec::with_capacity(MAX_WORLD_UI_CANVASES),
            prev_canvases: Vec::with_capacity(MAX_WORLD_UI_CANVASES),
            free_pool: Vec::with_capacity(4),
            canvas_candidates: Vec::with_capacity(MAX_WORLD_UI_CANVASES),
            layout_scratch: LayoutScratch::new(),
            layout_rebuild_count: 0,
            visual_rebuild_count: 0,
        }
    }

    /// Number of per-canvas layout solver runs performed (telemetry / unit tests).
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub fn layout_rebuild_count(&self) -> u64 {
        self.layout_rebuild_count
    }

    /// Number of per-canvas visual bake or hover-patch updates performed (telemetry / unit tests).
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub fn visual_rebuild_count(&self) -> u64 {
        self.visual_rebuild_count
    }

    /// Currently cached canvases (ordered deterministically by `EntityId`).
    #[inline]
    pub fn canvases(&self) -> &[BakedCanvas] {
        &self.canvases
    }

    /// Refresh only cached canvas world poses, scaled physical dimensions, and distance LODs
    /// without mutating layout, primitives, or Tier2 glyph state (s-885).
    ///
    /// Used by surfaces that hit-test `canvases()` earlier in the frame than GPU Tier2 packing
    /// so 2D OBB picking tracks live Grab prediction with zero 1-frame lag.
    pub fn sync_poses(&mut self, pose_source: UixPoseSource<'_>, camera_eye: Option<Vec3>) {
        for canvas in &mut self.canvases {
            update_canvas_pose_and_lod(canvas, pose_source, camera_eye);
        }
    }

    /// True when `scene` or local volatile scroll/slider/text_field state has mutated since the last sync,
    /// so callers that have not yet begun the Boards `Tier2Atlas` frame should call
    /// `begin_boards_tier2_frame()` before [`Self::sync_with_volatile`].
    pub fn needs_tier2_rebake(&self, scene: &SceneStore, volatile: &WorldUiVolatileState) -> bool {
        let sig = compute_scene_sig(scene);
        self.last_scene_sig != Some(sig) || self.last_volatile_rev != volatile.revision_triple()
    }

    /// Convenience wrapper over [`Self::sync_with_volatile`] using empty volatile state.
    pub fn sync(
        &mut self,
        scene: &SceneStore,
        pose_source: UixPoseSource<'_>,
        camera_eye: Option<Vec3>,
        hover: WorldUiHoverState,
        boards_tier2_begun: bool,
        tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
    ) {
        let empty = WorldUiVolatileState::new();
        self.sync_with_volatile(
            scene,
            pose_source,
            camera_eye,
            hover,
            &empty,
            boards_tier2_begun,
            tier2,
        );
    }

    /// Synchronize canvases from `scene` and local `volatile` interaction state (`ScrollRect`
    /// offsets + `Slider` drag preview), resolving poses via `pose_source` and distance LODs
    /// against `camera_eye` (`None` forces `LOD0`).
    #[allow(clippy::too_many_arguments)]
    pub fn sync_with_volatile(
        &mut self,
        scene: &SceneStore,
        pose_source: UixPoseSource<'_>,
        camera_eye: Option<Vec3>,
        hover: WorldUiHoverState,
        volatile: &WorldUiVolatileState,
        boards_tier2_begun: bool,
        mut tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
    ) {
        let sig = compute_scene_sig(scene);
        let volatile_rev = volatile.revision_triple();
        let scene_changed = self.last_scene_sig != Some(sig);
        let volatile_changed = self.last_volatile_rev != volatile_rev;
        let text_field_state = Some(volatile.text_field());

        if !scene_changed && !volatile_changed {
            let prev_hover = self.last_hover;
            let hover_changed = prev_hover != hover;
            let tier2_repin = boards_tier2_begun && self.has_tier2_glyphs;
            let slider_preview = volatile.slider_preview();

            if tier2_repin {
                self.has_tier2_glyphs = false;
                for canvas in &mut self.canvases {
                    let canvas_hover_dirty =
                        hover_changed && canvas.hover_affects_canvas(prev_hover, hover);
                    if canvas.has_tier2_glyphs || canvas_hover_dirty {
                        let bg_color = read_canvas_bg_for_entity(scene, canvas.entity_id);
                        let res_x = canvas.header.dimensions[0];
                        let res_y = canvas.header.dimensions[1];
                        canvas.has_tier2_glyphs = emit_canvas_prims(
                            scene,
                            &canvas.layout,
                            res_x,
                            res_y,
                            bg_color,
                            hover,
                            slider_preview,
                            text_field_state,
                            tier2.as_mut().map(|(a, s)| (&mut **a, *s)),
                            &mut canvas.prims,
                            &mut canvas.widgets,
                        );
                        canvas.header.prim_count = canvas.prims.len() as u32;
                        self.visual_rebuild_count = self.visual_rebuild_count.wrapping_add(1);
                    }
                    self.has_tier2_glyphs |= canvas.has_tier2_glyphs;
                }
            } else if hover_changed {
                // Fast visual-only path: O(1) in-place color patch for affected button/checkbox prims.
                // Layout is untouched (`layout_rebuild_count` unchanged).
                for canvas in &mut self.canvases {
                    if canvas.hover_affects_canvas(prev_hover, hover)
                        && apply_hover_patch(
                            scene,
                            &canvas.widgets,
                            &mut canvas.prims,
                            prev_hover,
                            hover,
                        )
                    {
                        self.visual_rebuild_count = self.visual_rebuild_count.wrapping_add(1);
                    }
                }
            }

            self.last_hover = hover;
            for canvas in &mut self.canvases {
                update_canvas_pose_and_lod(canvas, pose_source, camera_eye);
            }
            return;
        }

        // Scene or volatile state changed: evaluate Layout Dirty and Visual Dirty independently per Canvas.
        let prev_hover = self.last_hover;
        let hover_changed = prev_hover != hover;
        self.last_scene_sig = Some(sig);
        self.last_hover = hover;
        self.last_volatile_rev = volatile_rev;
        self.has_tier2_glyphs = false;
        let scroll_offsets = volatile.scroll_offsets();
        let slider_preview = volatile.slider_preview();

        self.canvas_candidates.clear();
        for &cid in scene.component_ids_of_kind(ComponentKind::Canvas) {
            if let Some(comp) = scene.component(cid) {
                let is_dedicated_panel = scene.entity_components(comp.owner).any(|c| {
                    c.attached
                        && c.enabled
                        && matches!(
                            c.kind,
                            ComponentKind::SceneInspector | ComponentKind::NodeBrowser
                        )
                });
                if comp.attached
                    && comp.enabled
                    && is_node_active(scene, comp.owner)
                    && !is_dedicated_panel
                {
                    self.canvas_candidates.push((comp.owner, comp.id));
                }
            }
        }
        // Deterministic order by EntityId, keeping minimum ComponentId per entity.
        self.canvas_candidates.sort_unstable();
        self.canvas_candidates.dedup_by_key(|(eid, _)| *eid);
        self.canvas_candidates.truncate(MAX_WORLD_UI_CANVASES);

        std::mem::swap(&mut self.canvases, &mut self.prev_canvases);
        self.canvases.clear();

        for i in 0..self.canvas_candidates.len() {
            let (entity_id, canvas_cid) = self.canvas_candidates[i];
            let mut canvas =
                take_or_reuse_canvas(&mut self.prev_canvases, &mut self.free_pool, entity_id);

            let base_width_m = read_f32_range(
                scene,
                canvas_cid,
                edit_field_id::UI_CANVAS_WIDTH_M,
                0.05,
                20.0,
                UI_CANVAS_DEFAULT_WIDTH_M,
            );
            let base_height_m = read_f32_range(
                scene,
                canvas_cid,
                edit_field_id::UI_CANVAS_HEIGHT_M,
                0.05,
                20.0,
                UI_CANVAS_DEFAULT_HEIGHT_M,
            );
            let res_x = read_f32_range(
                scene,
                canvas_cid,
                edit_field_id::UI_CANVAS_RES_X,
                64.0,
                4096.0,
                UI_CANVAS_DEFAULT_RES_X,
            );
            let res_y = read_f32_range(
                scene,
                canvas_cid,
                edit_field_id::UI_CANVAS_RES_Y,
                64.0,
                4096.0,
                UI_CANVAS_DEFAULT_RES_Y,
            );
            let bg_color = read_rgba(
                scene,
                canvas_cid,
                edit_field_id::UI_CANVAS_BG_COLOR,
                UI_CANVAS_DEFAULT_BG_COLOR,
            );
            let interactable =
                match scene.component_property(canvas_cid, edit_field_id::UI_CANVAS_INTERACTABLE) {
                    Some(PropValue::Bool(b)) => *b,
                    _ => true,
                };

            let sigs = compute_canvas_signatures(
                scene,
                entity_id,
                canvas_cid,
                res_x,
                res_y,
                scroll_offsets,
                slider_preview,
                text_field_state,
                &mut self.layout_scratch,
            );

            let layout_dirty = !canvas.has_layout_cache || canvas.layout_sig != sigs.layout_sig;
            if layout_dirty {
                compute_canvas_layout_with_scroll(
                    scene,
                    entity_id,
                    res_x,
                    res_y,
                    scroll_offsets,
                    &mut self.layout_scratch,
                    &mut canvas.layout,
                );
                canvas.layout_sig = sigs.layout_sig;
                canvas.has_layout_cache = true;
                self.layout_rebuild_count = self.layout_rebuild_count.wrapping_add(1);
            }

            let hover_dirty = hover_changed && canvas.hover_affects_canvas(prev_hover, hover);
            let tier2_dirty = boards_tier2_begun && canvas.has_tier2_glyphs;
            let slider_dirty = slider_preview.is_some_and(|(cid, _)| canvas.contains_widget(cid));
            let visual_dirty = layout_dirty
                || !canvas.has_visual_cache
                || canvas.visual_sig != sigs.visual_sig
                || hover_dirty
                || tier2_dirty
                || slider_dirty;

            if visual_dirty {
                canvas.has_tier2_glyphs = emit_canvas_prims(
                    scene,
                    &canvas.layout,
                    res_x,
                    res_y,
                    bg_color,
                    hover,
                    slider_preview,
                    text_field_state,
                    tier2.as_mut().map(|(a, s)| (&mut **a, *s)),
                    &mut canvas.prims,
                    &mut canvas.widgets,
                );
                canvas.visual_sig = sigs.visual_sig;
                canvas.has_visual_cache = true;
                self.visual_rebuild_count = self.visual_rebuild_count.wrapping_add(1);
            }

            canvas.entity_id = entity_id;
            canvas.interactable = interactable;
            canvas.base_width_m = base_width_m;
            canvas.base_height_m = base_height_m;
            canvas.header.dimensions[0] = res_x;
            canvas.header.dimensions[1] = res_y;
            canvas.header.prim_count = canvas.prims.len() as u32;
            update_canvas_pose_and_lod(&mut canvas, pose_source, camera_eye);

            self.has_tier2_glyphs |= canvas.has_tier2_glyphs;
            self.canvases.push(canvas);
        }

        // Recycle any removed canvases into `free_pool` up to ceiling.
        while let Some(mut stale) = self.prev_canvases.pop() {
            if self.free_pool.len() < MAX_WORLD_UI_CANVASES {
                stale.reset_for_reuse(0);
                self.free_pool.push(stale);
            }
        }
    }

    /// Append all cached panels into shared `SpatialLensGpu` upload buffers in World space.
    pub fn append_to_upload(
        &self,
        out_headers: &mut Vec<GpuPanelHeader>,
        out_prims: &mut Vec<GpuUiPrim>,
    ) {
        self.append_to_upload_transformed(out_headers, out_prims, Mat4::IDENTITY);
    }

    /// Append all cached panels into shared `SpatialLensGpu` upload buffers, left-multiplying
    /// each panel's `world_matrix` by `board_transform` (e.g. `floor_model` for XR Stage space).
    ///
    /// Panels at `LOD2` upload only the `GpuPanelHeader` (1 glass quad) with `prim_count = 0`.
    pub fn append_to_upload_transformed(
        &self,
        out_headers: &mut Vec<GpuPanelHeader>,
        out_prims: &mut Vec<GpuUiPrim>,
        board_transform: Mat4,
    ) {
        let apply_transform = board_transform != Mat4::IDENTITY;
        for canvas in &self.canvases {
            if !canvas.has_valid_pose || canvas.prims.is_empty() {
                continue;
            }
            let Ok(panel_index) = u16::try_from(out_headers.len()) else {
                break;
            };
            let prim_start = out_prims.len() as u32;
            let mut header = canvas.header;
            if apply_transform {
                let mat = board_transform * Mat4::from_cols_array_2d(&header.world_matrix);
                header.world_matrix = mat.to_cols_array_2d();
            }
            header.prim_start_index = prim_start;
            if header.lod_level >= 2 {
                // LOD2 draws a single glass plate quad without reading per-panel primitives.
                header.prim_count = 0;
                out_headers.push(header);
                continue;
            }
            header.prim_count = canvas.prims.len() as u32;
            out_headers.push(header);

            for &prim in &canvas.prims {
                let mut patched = prim;
                patched.panel_and_kind =
                    (patched.panel_and_kind & 0xffff_0000) | u32::from(panel_index);
                out_prims.push(patched);
            }
        }
    }
}
