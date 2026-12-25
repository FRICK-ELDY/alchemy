//! Screen-space Dash / HUD overlay panel packing and offscreen surface-cache fallback helpers.

use crate::spatial_lens::{GpuPanelHeader, GpuUiPrim};
use crate::system_ui::dash_panel::DashPanelPack;
use crate::system_ui::paint::{pack_screen_overlay_layout, AdaptedLayout};
use crate::system_ui::SystemUi;

/// Storage indices of active screen-space overlay panels for the current frame.
#[derive(Default)]
pub(super) struct ScreenOverlaySlots {
    pub(super) dash_static: Option<u32>,
    pub(super) dash_hud: Option<u32>,
    pub(super) hud_toast: Option<u32>,
    pub(super) hud_help: Option<u32>,
}

impl ScreenOverlaySlots {
    /// Collect `(panel_index, dash_vp)` screen-space projection overrides for active slots.
    pub(super) fn screen_overrides(&self, dash_vp: glam::Mat4) -> ([(u32, glam::Mat4); 4], usize) {
        let mut overrides = [(0u32, glam::Mat4::IDENTITY); 4];
        let mut len = 0usize;
        for idx in [
            self.dash_static,
            self.dash_hud,
            self.hud_toast,
            self.hud_help,
        ]
        .into_iter()
        .flatten()
        {
            overrides[len] = (idx, dash_vp);
            len += 1;
        }
        (overrides, len)
    }
}

/// Pack the dynamic Dash top-bar HUD overlay (`clock / FPS / voice meter`) if present (#574).
pub(super) fn push_dash_hud_overlay(
    ui: &mut SystemUi,
    dash_pack: &mut DashPanelPack,
    cw: f32,
    ch: f32,
    upload_headers: &mut Vec<GpuPanelHeader>,
    upload_prims: &mut Vec<GpuUiPrim>,
) -> Option<u32> {
    ui.dash_hud_ref()?;
    let hud_panel_index = upload_headers.len() as u16;
    let hud_prim_start = upload_prims.len() as u32;
    let hud_prims = ui.ensure_dash_hud_screen(dash_pack, cw, ch, hud_panel_index);
    if hud_prims.is_empty() {
        return None;
    }
    let storage_index = upload_headers.len() as u32;
    upload_headers.push(screen_panel_header(
        cw,
        ch,
        hud_prim_start,
        hud_prims.len() as u32,
    ));
    upload_prims.extend_from_slice(hud_prims);
    Some(storage_index)
}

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
