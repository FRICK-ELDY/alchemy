//! Dirty-gated cache and upload packing for world-space `UiCanvas` panels.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    UI_CANVAS_DEFAULT_BG_COLOR, UI_CANVAS_DEFAULT_HEIGHT_M, UI_CANVAS_DEFAULT_RES_X,
    UI_CANVAS_DEFAULT_RES_Y, UI_CANVAS_DEFAULT_WIDTH_M,
};
use alchemy_shared_sim::{ComponentId, ComponentKind, EntityId, PropValue, SceneStore};
use alchemy_ui_text::Tier2Atlas;
use glam::{Mat4, Quat, Vec3};

use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};
use crate::spatial_lens::Tier2GpuSlot;
use crate::sync::epoch_view::DisplayFrame;

use super::super::layout::{
    compute_canvas_layout, is_node_active, LaidOutNode, UiRectPx, MAX_WORLD_UI_CANVASES,
};
use super::emit::{emit_canvas_prims, read_f32_range, read_rgba};

/// Hard ceiling on emitted [`GpuUiPrim`] items per `UiCanvas`.
pub const MAX_PRIMS_PER_CANVAS: usize = 1024;

/// Currently hovered / pressed world UI button state (for button color feedback).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorldUiHoverState {
    pub hovered_button: Option<ComponentId>,
    pub pressed_button: Option<ComponentId>,
}

/// Interactive `UiButton` hit rectangle in canvas virtual pixels (top-left origin, Y-down).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonHitRect {
    pub entity_id: EntityId,
    pub component_id: ComponentId,
    pub rect: UiRectPx,
    pub clip: UiRectPx,
    pub current_pulse: u32,
}

/// Cached baked output for one `UiCanvas` entity.
#[derive(Clone, Debug)]
pub struct BakedWorldCanvas {
    pub entity_id: EntityId,
    pub interactable: bool,
    pub has_valid_pose: bool,
    pub base_width_m: f32,
    pub base_height_m: f32,
    pub header: GpuPanelHeader,
    pub prims: Vec<GpuUiPrim>,
    pub buttons: Vec<ButtonHitRect>,
}

/// Scene signature used for dirty gating (includes `max_lamport` and first canvas ID to avoid
/// cross-room cache collisions on `SceneStore` replacement).
type SceneSig = (u64, usize, u64, EntityId);

/// Dirty-gated cache of all world-space `UiCanvas` boards in the current room.
#[derive(Default)]
pub struct WorldUiCache {
    last_scene_sig: Option<SceneSig>,
    last_hover: WorldUiHoverState,
    has_tier2_glyphs: bool,
    canvases: Vec<BakedWorldCanvas>,
    layout_scratch: Vec<LaidOutNode>,
    rebuild_count: u64,
}

impl WorldUiCache {
    /// Create an empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of full layout/prim rebuilds performed (telemetry / unit tests).
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub fn rebuild_count(&self) -> u64 {
        self.rebuild_count
    }

    /// Currently cached canvases (ordered deterministically by `EntityId`).
    #[inline]
    pub fn canvases(&self) -> &[BakedWorldCanvas] {
        &self.canvases
    }

    /// Returns true if [`Self::sync`] will perform a full layout/prim rebuild this frame.
    ///
    /// Callers use this before calling `begin_boards_tier2_frame()` so clean frames without
    /// Tier-2 changes do not needlessly invalidate `Tier2Atlas` pins.
    pub fn needs_rebake(
        &self,
        scene: &SceneStore,
        hover: WorldUiHoverState,
        boards_tier2_begun: bool,
    ) -> bool {
        let sig = compute_scene_sig(scene);
        self.last_scene_sig != Some(sig)
            || self.last_hover != hover
            || (boards_tier2_begun && self.has_tier2_glyphs)
    }

    /// Update the cache from `scene` + `display` poses, rebuilding layout/prims only when
    /// `scene` mutated, `hover` changed, or `boards_tier2_begun` requires Tier-2 re-pinning.
    pub fn sync(
        &mut self,
        scene: &SceneStore,
        display: Option<&DisplayFrame>,
        hover: WorldUiHoverState,
        boards_tier2_begun: bool,
        mut tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
    ) {
        let sig = compute_scene_sig(scene);
        let needs_rebuild = self.last_scene_sig != Some(sig)
            || self.last_hover != hover
            || (boards_tier2_begun && self.has_tier2_glyphs);

        if needs_rebuild {
            self.canvases.clear();
            self.has_tier2_glyphs = false;
            self.rebuild_count = self.rebuild_count.wrapping_add(1);
            self.last_scene_sig = Some(sig);
            self.last_hover = hover;

            let mut canvas_entities: Vec<(EntityId, ComponentId)> = Vec::new();
            for &cid in scene.component_ids_of_kind(ComponentKind::UiCanvas) {
                if let Some(comp) = scene.component(cid) {
                    if comp.attached && comp.enabled && is_node_active(scene, comp.owner) {
                        canvas_entities.push((comp.owner, comp.id));
                    }
                }
            }
            // Deterministic order by EntityId, keeping minimum ComponentId per entity.
            canvas_entities.sort_unstable();
            canvas_entities.dedup_by_key(|(eid, _)| *eid);
            canvas_entities.truncate(MAX_WORLD_UI_CANVASES);

            for (entity_id, canvas_cid) in canvas_entities {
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
                let interactable = match scene
                    .component_property(canvas_cid, edit_field_id::UI_CANVAS_INTERACTABLE)
                {
                    Some(PropValue::Bool(b)) => *b,
                    _ => true,
                };

                compute_canvas_layout(scene, entity_id, res_x, res_y, &mut self.layout_scratch);

                let (prims, buttons, used_tier2) = emit_canvas_prims(
                    scene,
                    &self.layout_scratch,
                    res_x,
                    res_y,
                    bg_color,
                    hover,
                    tier2.as_mut().map(|(a, s)| (&mut **a, *s)),
                );
                self.has_tier2_glyphs |= used_tier2;

                let (has_valid_pose, world_matrix, eff_w, eff_h) =
                    match entity_world_pose(display, entity_id) {
                        Some((mat, sx, sy)) => (true, mat, base_width_m * sx, base_height_m * sy),
                        None => (false, Mat4::IDENTITY, base_width_m, base_height_m),
                    };
                let prim_count = prims.len() as u32;
                self.canvases.push(BakedWorldCanvas {
                    entity_id,
                    interactable,
                    has_valid_pose,
                    base_width_m,
                    base_height_m,
                    header: GpuPanelHeader {
                        world_matrix: world_matrix.to_cols_array_2d(),
                        dimensions: [res_x, res_y, eff_w, eff_h],
                        prim_start_index: 0,
                        prim_count,
                        lod_level: 0,
                        _pad: 0,
                    },
                    prims,
                    buttons,
                });
            }
        } else {
            // Fast path: layout and prims are clean; refresh world pose + scale only.
            for canvas in &mut self.canvases {
                match entity_world_pose(display, canvas.entity_id) {
                    Some((mat, sx, sy)) => {
                        canvas.has_valid_pose = true;
                        canvas.header.world_matrix = mat.to_cols_array_2d();
                        canvas.header.dimensions[2] = canvas.base_width_m * sx;
                        canvas.header.dimensions[3] = canvas.base_height_m * sy;
                    }
                    None => {
                        canvas.has_valid_pose = false;
                    }
                }
            }
        }
    }

    /// Append all cached world UI panels into shared `SpatialLensGpu` upload buffers in World space.
    pub fn append_to_upload(
        &self,
        out_headers: &mut Vec<GpuPanelHeader>,
        out_prims: &mut Vec<GpuUiPrim>,
    ) {
        self.append_to_upload_transformed(out_headers, out_prims, Mat4::IDENTITY);
    }

    /// Append all cached world UI panels into shared `SpatialLensGpu` upload buffers, left-multiplying
    /// each panel's `world_matrix` by `board_transform` (e.g. `floor_model` for XR Stage space).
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

fn compute_scene_sig(scene: &SceneStore) -> SceneSig {
    let first_canvas_id = scene
        .component_ids_of_kind(ComponentKind::UiCanvas)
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

/// Resolve world transform (rotation + translation) and `(scale_x, scale_y)` for a `UiCanvas`
/// entity from `DisplayFrame`. Returns `None` when no valid pose is available (fail-closed).
fn entity_world_pose(
    display: Option<&DisplayFrame>,
    entity_id: EntityId,
) -> Option<(Mat4, f32, f32)> {
    let Some(d) = display else {
        #[cfg(test)]
        return Some((Mat4::IDENTITY, 1.0, 1.0));
        #[cfg(not(test))]
        return None;
    };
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
