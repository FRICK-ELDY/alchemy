//! Screen-space Dash / HUD overlay panel packing and offscreen surface-cache fallback helpers.

use crate::spatial_lens::{GpuPanelHeader, GpuUiPrim};
use crate::system_ui::dash_panel::DashPanelPack;
use crate::system_ui::paint::{pack_screen_overlay_layout, AdaptedLayout};

/// Build a screen-space [`GpuPanelHeader`] with identity world matrix and `cw x ch` dimensions.
pub(super) fn screen_panel_header(
    cw: f32,
    ch: f32,
    prim_start_index: u32,
    prim_count: u32,
) -> GpuPanelHeader {
    GpuPanelHeader {
        world_matrix: glam::Mat4::IDENTITY.to_cols_array_2d(),
        dimensions: [cw, ch, cw, ch],
        prim_start_index,
        prim_count,
        lod_level: 0,
        _pad: 0,
    }
}

/// Pack a transient screen-space overlay layout (`hud_toast` / `hud_help`) into the upload lists.
pub(super) fn push_screen_overlay_panel(
    dash_pack: &mut DashPanelPack,
    layout: &AdaptedLayout,
    cw: f32,
    ch: f32,
    upload_headers: &mut Vec<GpuPanelHeader>,
    upload_prims: &mut Vec<GpuUiPrim>,
) -> Option<u32> {
    let panel_index = upload_headers.len() as u16;
    let prim_start = upload_prims.len() as u32;
    let prims = pack_screen_overlay_layout(
        layout,
        cw,
        ch,
        panel_index,
        &mut dash_pack.prims,
        &mut dash_pack.spans,
    );
    if prims.is_empty() {
        return None;
    }
    let storage_index = upload_headers.len() as u32;
    upload_headers.push(screen_panel_header(cw, ch, prim_start, prims.len() as u32));
    upload_prims.extend_from_slice(prims);
    Some(storage_index)
}

/// Fallback to direct instanced rendering when offscreen Dash surface-cache baking fails (#574).
pub(super) fn append_fallback_static_dash_prims(
    dash_pack: &DashPanelPack,
    dash_static_storage: Option<u32>,
    upload_headers: &mut [GpuPanelHeader],
    upload_prims: &mut Vec<GpuUiPrim>,
) {
    let Some(static_idx) = dash_static_storage else {
        return;
    };
    let fallback_prims = dash_pack.cached_dash_prims();
    if fallback_prims.is_empty() {
        return;
    }
    let prim_start = upload_prims.len() as u32;
    let panel_idx = static_idx as u16;
    upload_prims.extend(fallback_prims.iter().map(|p| {
        let mut q = *p;
        q.panel_and_kind = (q.panel_and_kind & !0xffff) | u32::from(panel_idx);
        q
    }));
    if let Some(hdr) = upload_headers.get_mut(static_idx as usize) {
        hdr.prim_start_index = prim_start;
        hdr.prim_count = fallback_prims.len() as u32;
    }
}
