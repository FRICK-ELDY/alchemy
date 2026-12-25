//! Isolated GPU pack helpers for non-Dash tool boards and transient screen overlays (s-1120).
//!
//! Guarantees:
//! - Packs non-Dash [`AdaptedLayout`] views (`virtual_keyboard`, `ime_candidates`, `node_browser`,
//!   `hud_toast`, `hud_help`) into `GpuPanelHeader` + `GpuUiPrim` using the shared `tier2_boards`
//!   atlas without coupling `dash_panel/` to `AdaptedLayout`.
//!
//! Non-guarantees:
//! - Retained Dash static/HUD caching (owned by `system_ui/dash_panel/` for UIX `DashLayer`s).

use alchemy_ui_text::Tier2Atlas;
use glam::Mat4;

use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};
use crate::spatial_lens::Tier2GpuSlot;

use super::gpu_pack::pack_paint_to_gpu;
use super::model::{AdaptedLayout, GpuPrimSpan};

/// Pack a non-Dash [`AdaptedLayout`] for a world-space board (KB / candidates / NodeBrowser).
#[allow(clippy::too_many_arguments)]
pub fn pack_board_layout(
    layout: &AdaptedLayout,
    canvas_w: f32,
    canvas_h: f32,
    width_m: f32,
    height_m: f32,
    world_matrix: Mat4,
    panel_index: u16,
    prim_start: u32,
    tier2_boards: &mut Tier2Atlas,
    out_prims: &mut Vec<GpuUiPrim>,
    out_spans: &mut Vec<GpuPrimSpan>,
) -> GpuPanelHeader {
    pack_paint_to_gpu(
        layout,
        canvas_w,
        canvas_h,
        panel_index,
        out_prims,
        out_spans,
        Some((tier2_boards, Tier2GpuSlot::Boards)),
    );
    GpuPanelHeader {
        world_matrix: world_matrix.to_cols_array_2d(),
        dimensions: [canvas_w, canvas_h, width_m, height_m],
        prim_start_index: prim_start,
        prim_count: out_prims.len() as u32,
        lod_level: 0,
        _pad: 0,
    }
}

/// Pack a transient Desktop screen-space overlay (`hud_toast` / `hud_help`) using Tier-1 MSDF only.
pub fn pack_screen_overlay_layout<'a>(
    layout: &AdaptedLayout,
    canvas_w: f32,
    canvas_h: f32,
    panel_index: u16,
    out_prims: &'a mut Vec<GpuUiPrim>,
    out_spans: &mut Vec<GpuPrimSpan>,
) -> &'a [GpuUiPrim] {
    out_prims.clear();
    out_spans.clear();
    if !layout.paint.prims.is_empty() {
        pack_paint_to_gpu(
            layout,
            canvas_w,
            canvas_h,
            panel_index,
            out_prims,
            out_spans,
            None,
        );
    }
    out_prims.as_slice()
}
