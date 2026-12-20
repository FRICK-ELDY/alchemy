//! Shared SoA zero-allocation `UixEngine` with per-canvas Layout/Visual dirty split and distance LOD.
//!
//! Guarantees:
//! - Drives both room-synced `SceneStore` (`UixPoseSource::DisplayFrame`) and independent local
//!   non-network `SceneStore` (`UixPoseSource::Fixed`) through a single `sync` API.
//! - Reuses pre-allocated `LayoutScratch`, `canvas_candidates`, and `BakedCanvas` pools so steady-state
//!   frames perform zero inter-frame heap allocations.
//! - Separates per-canvas Layout Dirty (`layout_rebuild_count`) from Visual/Hover Dirty
//!   (`visual_rebuild_count`); hover-only changes patch affected button primitives in place with
//!   zero layout recomputation.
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
use glam::{Mat4, Quat, Vec3};

use crate::spatial_lens::lod::update_panel_lod;
use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};
use crate::spatial_lens::Tier2GpuSlot;
use crate::sync::epoch_view::DisplayFrame;

use super::bake::{
    apply_hover_patch, emit_canvas_prims, read_f32_range, read_rgba, BakedCanvas, WorldUiHoverState,
};
use super::dirty::compute_canvas_signatures;
use super::layout::{compute_canvas_layout, is_node_active, LayoutScratch, MAX_WORLD_UI_CANVASES};

/// Pose resolver for `Canvas` entities during [`UixEngine::sync`].
#[derive(Clone, Copy)]
pub enum UixPoseSource<'a> {
    /// Resolve each `Canvas` world transform + `(scale_x, scale_y)` from `DisplayFrame`.
    /// Missing display frame or missing entity pose is treated fail-closed (`has_valid_pose = false`).
    DisplayFrame(Option<&'a DisplayFrame>),
    /// Use a fixed world/stage matrix with unit scale for all canvases (local non-network UIX;
    /// used by local `SceneStore` consumers such as Context Radial in s-870 and unit tests).
    #[allow(dead_code)]
    Fixed(Mat4),
}

/// Room-level scene signature for fast clean-frame short-circuiting.
/// Includes `max_lamport` and first canvas owner to prevent cross-store collisions.
type SceneSig = (u64, usize, u64, EntityId);

/// Shared zero-allocation UIX engine for both room-synced and local `SceneStore` instances.
pub struct UixEngine {
    last_scene_sig: Option<SceneSig>,
    last_hover: WorldUiHoverState,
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

    /// True when `scene` has mutated since the last sync, so callers that have not yet begun
    /// the Boards `Tier2Atlas` frame should call `begin_boards_tier2_frame()` before [`Self::sync`].
    ///
    /// Hover-only transitions patch button fill colors in place and do not require Tier-2 re-pinning.
    pub fn needs_tier2_rebake(&self, scene: &SceneStore) -> bool {
        let sig = compute_scene_sig(scene);
        self.last_scene_sig != Some(sig)
    }

    /// Synchronize canvases from `scene`, resolving poses via `pose_source` and distance LODs
    /// against `camera_eye` (`None` forces `LOD0`, e.g. for local head-locked or overlay UI).
    pub fn sync(
        &mut self,
        scene: &SceneStore,
        pose_source: UixPoseSource<'_>,
        camera_eye: Option<Vec3>,
        hover: WorldUiHoverState,
        boards_tier2_begun: bool,
        mut tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
    ) {
        let sig = compute_scene_sig(scene);
        let scene_changed = self.last_scene_sig != Some(sig);

        if !scene_changed {
            let prev_hover = self.last_hover;
            let hover_changed = prev_hover != hover;
            let tier2_repin = boards_tier2_begun && self.has_tier2_glyphs;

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
                            tier2.as_mut().map(|(a, s)| (&mut **a, *s)),
                            &mut canvas.prims,
                            &mut canvas.buttons,
                        );
                        canvas.header.prim_count = canvas.prims.len() as u32;
                        self.visual_rebuild_count = self.visual_rebuild_count.wrapping_add(1);
                    }
                    self.has_tier2_glyphs |= canvas.has_tier2_glyphs;
                }
            } else if hover_changed {
                // Fast visual-only path: O(1) in-place color patch for affected button prims.
                // Layout is untouched (`layout_rebuild_count` unchanged).
                for canvas in &mut self.canvases {
                    if canvas.hover_affects_canvas(prev_hover, hover)
                        && apply_hover_patch(
                            scene,
                            &canvas.buttons,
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

        // Scene changed: evaluate Layout Dirty and Visual Dirty independently per Canvas.
        let prev_hover = self.last_hover;
        let hover_changed = prev_hover != hover;
        self.last_scene_sig = Some(sig);
        self.last_hover = hover;
        self.has_tier2_glyphs = false;

        self.canvas_candidates.clear();
        for &cid in scene.component_ids_of_kind(ComponentKind::Canvas) {
            if let Some(comp) = scene.component(cid) {
                if comp.attached && comp.enabled && is_node_active(scene, comp.owner) {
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
                &mut self.layout_scratch,
            );

            let layout_dirty = !canvas.has_layout_cache || canvas.layout_sig != sigs.layout_sig;
            if layout_dirty {
                compute_canvas_layout(
                    scene,
                    entity_id,
                    res_x,
                    res_y,
                    &mut self.layout_scratch,
                    &mut canvas.layout,
                );
                canvas.layout_sig = sigs.layout_sig;
                canvas.has_layout_cache = true;
                self.layout_rebuild_count = self.layout_rebuild_count.wrapping_add(1);
            }

            let hover_dirty = hover_changed && canvas.hover_affects_canvas(prev_hover, hover);
            let tier2_dirty = boards_tier2_begun && canvas.has_tier2_glyphs;
            let visual_dirty = layout_dirty
                || !canvas.has_visual_cache
                || canvas.visual_sig != sigs.visual_sig
                || hover_dirty
                || tier2_dirty;

            if visual_dirty {
                canvas.has_tier2_glyphs = emit_canvas_prims(
                    scene,
                    &canvas.layout,
                    res_x,
                    res_y,
                    bg_color,
                    hover,
                    tier2.as_mut().map(|(a, s)| (&mut **a, *s)),
                    &mut canvas.prims,
                    &mut canvas.buttons,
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

fn take_or_reuse_canvas(
    prev_canvases: &mut Vec<BakedCanvas>,
    free_pool: &mut Vec<BakedCanvas>,
    entity_id: EntityId,
) -> BakedCanvas {
    if let Some(pos) = prev_canvases.iter().position(|c| c.entity_id == entity_id) {
        return prev_canvases.swap_remove(pos);
    }
    let mut canvas = free_pool.pop().unwrap_or_default();
    canvas.reset_for_reuse(entity_id);
    canvas
}

fn read_canvas_bg_for_entity(scene: &SceneStore, entity_id: EntityId) -> [f32; 4] {
    super::layout::first_enabled_component(scene, entity_id, ComponentKind::Canvas)
        .map(|cid| {
            read_rgba(
                scene,
                cid,
                edit_field_id::UI_CANVAS_BG_COLOR,
                UI_CANVAS_DEFAULT_BG_COLOR,
            )
        })
        .unwrap_or(UI_CANVAS_DEFAULT_BG_COLOR)
}

fn update_canvas_pose_and_lod(
    canvas: &mut BakedCanvas,
    pose_source: UixPoseSource<'_>,
    camera_eye: Option<Vec3>,
) {
    match resolve_canvas_pose(pose_source, canvas.entity_id) {
        Some((mat, sx, sy)) => {
            canvas.has_valid_pose = true;
            canvas.header.world_matrix = mat.to_cols_array_2d();
            canvas.header.dimensions[2] = canvas.base_width_m * sx;
            canvas.header.dimensions[3] = canvas.base_height_m * sy;
            let next_lod = match camera_eye {
                Some(eye) if eye.is_finite() => update_panel_lod(mat, eye, canvas.lod_level),
                _ => 0,
            };
            canvas.lod_level = next_lod;
            canvas.header.lod_level = next_lod;
        }
        None => {
            canvas.has_valid_pose = false;
        }
    }
}

fn compute_scene_sig(scene: &SceneStore) -> SceneSig {
    let first_canvas_id = scene
        .component_ids_of_kind(ComponentKind::Canvas)
        .first()
        .and_then(|&cid| scene.component(cid))
        .map(|c| c.owner)
        .unwrap_or(0);
    (
        scene.mutation_rev(),
        scene.len(),
        scene.max_lamport(),
        first_canvas_id,
    )
}

/// Resolve world transform (rotation + translation) and `(scale_x, scale_y)` for a `Canvas`
/// entity from `pose_source`. Returns `None` fail-closed when no valid pose is available.
fn resolve_canvas_pose(
    pose_source: UixPoseSource<'_>,
    entity_id: EntityId,
) -> Option<(Mat4, f32, f32)> {
    match pose_source {
        UixPoseSource::Fixed(mat) => Some((mat, 1.0, 1.0)),
        UixPoseSource::DisplayFrame(display) => {
            let d = display?;
            let row = d.pose_for_entity(entity_id)?;
            let pos = Vec3::from(row.pos);
            if !pos.is_finite() {
                return None;
            }
            let rot = Quat::from_xyzw(row.rot[0], row.rot[1], row.rot[2], row.rot[3]);
            let rot = if rot.length_squared() > 1e-8 && rot.is_finite() {
                rot.normalize()
            } else {
                Quat::IDENTITY
            };
            let sx = if row.scale[0].is_finite() {
                row.scale[0].abs().clamp(1e-3, 100.0)
            } else {
                1.0
            };
            let sy = if row.scale[1].is_finite() {
                row.scale[1].abs().clamp(1e-3, 100.0)
            } else {
                1.0
            };
            Some((Mat4::from_rotation_translation(rot, pos), sx, sy))
        }
    }
}
