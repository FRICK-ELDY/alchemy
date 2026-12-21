//! GPU primitive packing entrypoints for Personal Lens (Tier-1 / Tier-2) and demo panels.
//!
//! Guarantees: clears output buffers, reuses `state.pack_view` scratch without leaking across
//! panics, and emits panel header 0 matching the packed primitive range.
//! Non-guarantees: layout construction (see `layout::build_lens_view`) or GPU buffer upload.

use alchemy_client_core::pending_edits::PendingEditOverlay;
use glam::{Mat4, Vec3};

use super::super::super::frame_view::FrameViewPair;
use super::super::super::glass::{shell_payload, shell_rect_inset, SHELL_BORDER, SHELL_FILL, TEXT};
use super::super::super::msdf::{push_ascii_glyphs, AsciiGlyphBlit, MSDF_ADVANCE_SCALE};
use super::super::super::prim::{
    pack_direct_number, pack_panel_kind, pack_rgba8, GpuPanelHeader, GpuUiPrim, UiPrimKind,
};
use super::super::layout::build_lens_view_with_held_ref;
use super::super::state::{HeldRefGrab, SpatialLensState};
use crate::sync::epoch_view::EpochViewState;
use crate::system_ui::paint::pack_paint_to_gpu;

/// Pack Hierarchy window + optional Inspector into prims (panel 0) using a frozen [`FrameViewPair`] (S7).
///
/// Thin wrapper: [`build_lens_view_with_held_ref`] → [`pack_paint_to_gpu`] (x0103).
/// Returns how many hierarchy rows were emitted (for scroll UX).
pub fn pack_personal_lens_with_frame(
    state: &mut SpatialLensState,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    epoch: &EpochViewState,
    out_headers: &mut Vec<GpuPanelHeader>,
    out_prims: &mut Vec<GpuUiPrim>,
) -> usize {
    pack_personal_lens_with_frame_tier2_with_held_ref(
        state,
        frame,
        pending,
        epoch,
        out_headers,
        out_prims,
        None,
        None,
    )
}

/// Same as [`pack_personal_lens_with_frame`], additionally routing non-ASCII labels (e.g. CJK
/// entity names) through the Tier-2 dynamic atlas when provided (S24).
#[cfg(test)]
pub fn pack_personal_lens_with_frame_tier2(
    state: &mut SpatialLensState,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    epoch: &EpochViewState,
    out_headers: &mut Vec<GpuPanelHeader>,
    out_prims: &mut Vec<GpuUiPrim>,
    tier2: Option<(
        &mut alchemy_ui_text::Tier2Atlas,
        crate::spatial_lens::Tier2GpuSlot,
    )>,
) -> usize {
    pack_personal_lens_with_frame_tier2_with_held_ref(
        state,
        frame,
        pending,
        epoch,
        out_headers,
        out_prims,
        tier2,
        None,
    )
}

/// Same as [`pack_personal_lens_with_frame_tier2`], additionally supplying the controller-scoped
/// [`HeldRefGrab`] for local held-ID chip and compatible-field highlighting (s-905).
#[allow(clippy::too_many_arguments)]
pub fn pack_personal_lens_with_frame_tier2_with_held_ref(
    state: &mut SpatialLensState,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    epoch: &EpochViewState,
    out_headers: &mut Vec<GpuPanelHeader>,
    out_prims: &mut Vec<GpuUiPrim>,
    tier2: Option<(
        &mut alchemy_ui_text::Tier2Atlas,
        crate::spatial_lens::Tier2GpuSlot,
    )>,
    held_ref: Option<HeldRefGrab>,
) -> usize {
    out_headers.clear();
    out_prims.clear();
    if !state.visible {
        return 0;
    }

    // Take view only while building (overlaps `&mut state`). Restore before pack so a
    // pack panic does not drop the reused scratch buffers.
    let mut view = std::mem::take(&mut state.pack_view);
    let row_count =
        build_lens_view_with_held_ref(&mut view, state, frame, pending, epoch, held_ref);
    state.pack_view = view;
    pack_paint_to_gpu(
        &state.pack_view,
        state.width_px,
        state.height_px,
        0,
        out_prims,
        &mut state.pack_spans,
        tier2,
    );

    out_headers.push(GpuPanelHeader {
        world_matrix: state.world_matrix.to_cols_array_2d(),
        dimensions: [
            state.width_px,
            state.height_px,
            state.width_m,
            state.height_m,
        ],
        prim_start_index: 0,
        prim_count: out_prims.len() as u32,
        lod_level: state.lod_level,
        _pad: 0,
    });
    row_count
}

/// Demo prims for Uber-SDF pipeline tests (no Epoch). Keeps direct GpuUiPrim path.
#[allow(dead_code)] // P2-2: 公開API — Uber-SDF demo helper
pub fn pack_demo_panel(
    tick: f64,
    out_headers: &mut Vec<GpuPanelHeader>,
    out_prims: &mut Vec<GpuUiPrim>,
) {
    out_headers.clear();
    out_prims.clear();
    let w = 320.0_f32;
    let h = 180.0_f32;
    let clip = [0.0, 0.0, w, h];
    let shell = shell_rect_inset(w, h);
    out_prims.push(GpuUiPrim {
        rect: shell,
        clip_rect: clip,
        payload: shell_payload(true),
        panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
        color_rgba: SHELL_FILL.packed(),
        border_rgba: SHELL_BORDER.packed(),
        binding_id: 0,
    });
    push_ascii_glyphs(
        out_prims,
        AsciiGlyphBlit {
            panel: 0,
            origin_x: 24.0,
            origin_y: 36.0,
            size_px: 28.0,
            tracking: MSDF_ADVANCE_SCALE,
            clip,
            color_rgba: TEXT.packed(),
            binding_id: 0,
            text: "MSDF",
            flags_override: None,
        },
    );
    out_prims.push(GpuUiPrim {
        rect: [24.0, 80.0, 200.0, 36.0],
        clip_rect: clip,
        payload: pack_direct_number(tick, 3),
        panel_and_kind: pack_panel_kind(0, UiPrimKind::DirectNumber, 0),
        color_rgba: TEXT.packed(),
        border_rgba: pack_rgba8(0, 0, 0, 0),
        binding_id: 1,
    });
    let m = Mat4::from_translation(Vec3::new(0.0, 1.4, -1.5));
    out_headers.push(GpuPanelHeader {
        world_matrix: m.to_cols_array_2d(),
        dimensions: [w, h, 0.64, 0.36],
        prim_start_index: 0,
        prim_count: out_prims.len() as u32,
        lod_level: 0,
        _pad: 0,
    });
}
