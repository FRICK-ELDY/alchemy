//! `OutlinedArc` 64B `GpuUiPrim` emission and hover/press color resolution (s-869).
//!
//! Guarantees:
//! - Emits 1 `UiPrimKind::OutlinedArc` prim per valid sector (1 sector = 1 quad, 0 CPU meshes).
//! - Keeps visual SDF geometry and [`PolarArcHit`] in exact lockstep (`mid_angle`, `half_sweep`,
//!   `inner_r_px`, `outer_r_px`).
//! - Supports O(1) hover/press color patching for `Button` + `OutlinedArc` sectors.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    OUTLINED_ARC_DEFAULT_BORDER_COLOR, OUTLINED_ARC_DEFAULT_BORDER_WIDTH,
    OUTLINED_ARC_DEFAULT_FILL_COLOR, UI_BUTTON_DEFAULT_HOVER_COLOR, UI_BUTTON_DEFAULT_PRESS_COLOR,
};
use alchemy_shared_sim::{ComponentId, SceneStore};

use crate::spatial_lens::prim::{outlined_arc_payload, pack_panel_kind, GpuUiPrim, UiPrimKind};

use super::super::layout::ResolvedArcSector;
use super::canvas::{PolarArcHit, WorldUiHoverState, MAX_PRIMS_PER_CANVAS};
use super::emit::{canvas_to_board_rect, pack_rgba_f32, read_f32_range, read_rgba};

/// Resolve the packed RGBA8 fill color for an `OutlinedArc` (with optional `Button` hover/press).
#[inline]
pub(super) fn resolve_outlined_arc_fill_rgba(
    scene: &SceneStore,
    arc_cid: ComponentId,
    button_cid: Option<ComponentId>,
    hover: WorldUiHoverState,
) -> u32 {
    let color = if let Some(bcid) = button_cid {
        if hover.pressed_widget == Some(bcid) {
            read_rgba(
                scene,
                bcid,
                edit_field_id::UI_BUTTON_PRESS_COLOR,
                UI_BUTTON_DEFAULT_PRESS_COLOR,
            )
        } else if hover.hovered_widget == Some(bcid) {
            read_rgba(
                scene,
                bcid,
                edit_field_id::UI_BUTTON_HOVER_COLOR,
                UI_BUTTON_DEFAULT_HOVER_COLOR,
            )
        } else {
            read_rgba(
                scene,
                arc_cid,
                edit_field_id::OUTLINED_ARC_FILL_COLOR,
                OUTLINED_ARC_DEFAULT_FILL_COLOR,
            )
        }
    } else {
        read_rgba(
            scene,
            arc_cid,
            edit_field_id::OUTLINED_ARC_FILL_COLOR,
            OUTLINED_ARC_DEFAULT_FILL_COLOR,
        )
    };
    pack_rgba_f32(color)
}

/// Convert a [`ResolvedArcSector`] into a [`PolarArcHit`] region in canvas virtual px.
#[inline]
pub(super) fn polar_hit_from_sector(sector: ResolvedArcSector) -> PolarArcHit {
    PolarArcHit {
        center_x: sector.center[0],
        center_y: sector.center[1],
        inner_r_px: sector.inner_radius * sector.max_r_px,
        outer_r_px: sector.outer_radius * sector.max_r_px,
        mid_angle_rad: sector.mid_angle_deg.to_radians(),
        half_sweep_rad: (sector.sweep_angle_deg * 0.5).to_radians(),
    }
}

/// Emit one 64B `UiPrimKind::OutlinedArc` primitive for `arc_cid` using its resolved `sector`.
///
/// Returns `Some(prim_index)` if emitted, or `None` if primitive budget is exhausted.
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_outlined_arc_prim(
    scene: &SceneStore,
    arc_cid: ComponentId,
    button_cid: Option<ComponentId>,
    sector: ResolvedArcSector,
    board_clip: [f32; 4],
    res_y: f32,
    hover: WorldUiHoverState,
    out_prims: &mut Vec<GpuUiPrim>,
) -> Option<usize> {
    if out_prims.len() >= MAX_PRIMS_PER_CANVAS {
        return None;
    }
    let fill_rgba = resolve_outlined_arc_fill_rgba(scene, arc_cid, button_cid, hover);
    let border = read_rgba(
        scene,
        arc_cid,
        edit_field_id::OUTLINED_ARC_BORDER_COLOR,
        OUTLINED_ARC_DEFAULT_BORDER_COLOR,
    );
    let border_w = read_f32_range(
        scene,
        arc_cid,
        edit_field_id::OUTLINED_ARC_BORDER_WIDTH,
        0.0,
        64.0,
        OUTLINED_ARC_DEFAULT_BORDER_WIDTH,
    );
    let mid_rad = sector.mid_angle_deg.to_radians();
    let half_sweep_rad = (sector.sweep_angle_deg * 0.5).to_radians();
    let prim_idx = out_prims.len();
    out_prims.push(GpuUiPrim {
        rect: canvas_to_board_rect(sector.bounds_rect, res_y),
        clip_rect: board_clip,
        payload: outlined_arc_payload(
            mid_rad,
            half_sweep_rad,
            sector.inner_radius,
            sector.outer_radius,
            border_w,
        ),
        panel_and_kind: pack_panel_kind(0, UiPrimKind::OutlinedArc, 0),
        color_rgba: fill_rgba,
        border_rgba: pack_rgba_f32(border),
        binding_id: 0,
    });
    Some(prim_idx)
}
