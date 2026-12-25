//! Retained Dash/HUD GPU pack cache and core pack state.

use alchemy_ui_text::Tier2Atlas;
use glam::Mat4;

use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};
use crate::spatial_lens::Tier2GpuSlot;

use super::super::dash::{append_dash_layer, DashLayer};
use super::super::paint::{pack_slices_to_gpu, GpuPrimSpan};

/// Identity of a Dash chrome+page GPU pack (issue #316 / #574 static layer).
///
/// When this matches the previous successful Dash pack, CPU paint → prim conversion is
/// skipped. `width_m` / `height_m` distinguish screen-space vs head-locked boards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DashPackKey {
    pub chrome_epoch: u64,
    pub page_epoch: u64,
    pub canvas_w: f32,
    pub canvas_h: f32,
    pub width_m: f32,
    pub height_m: f32,
}

/// Identity of the dynamic top-bar HUD overlay GPU pack (clock / FPS / voice meter · #574).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DashHudKey {
    pub hud_epoch: u64,
    pub canvas_w: f32,
    pub canvas_h: f32,
    pub width_m: f32,
    pub height_m: f32,
}

pub(super) struct DashPackCache {
    pub(super) key: DashPackKey,
    pub(super) prims: Vec<GpuUiPrim>,
    pub(super) spans: Vec<GpuPrimSpan>,
    pub(super) panel_index: u16,
    pub(super) prim_start: u32,
    pub(super) dimensions: [f32; 4],
}

pub(super) struct DashHudCache {
    pub(super) key: DashHudKey,
    pub(super) prims: Vec<GpuUiPrim>,
    pub(super) spans: Vec<GpuPrimSpan>,
    pub(super) panel_index: u16,
}

/// Scratch reused across frames (avoid per-frame alloc churn before S4 pools).
///
/// Two [`Tier2Atlas`] instances isolate Dash pin epochs from KB/Context (issue #316).
/// Each `new()` duplicates FontSystem + 2048² CPU pixels; sharing those is future work.
pub struct DashPanelPack {
    pub dash_scratch: DashLayer,
    pub prims: Vec<GpuUiPrim>,
    pub spans: Vec<GpuPrimSpan>,
    pub header: Option<GpuPanelHeader>,
    /// Dash-only Tier2 CJK atlas (issue #316 split).
    pub tier2_dash: Tier2Atlas,
    /// KB / candidates / Context Tier2 atlas (shared pin epoch among boards).
    pub tier2_boards: Tier2Atlas,
    /// Retained Dash static GPU pack; survives [`Self::clear`] / non-Dash board packs (issue #316).
    pub(super) dash_cache: Option<DashPackCache>,
    /// Retained dynamic HUD GPU pack (clock / FPS / voice meter · #574).
    pub(super) hud_cache: Option<DashHudCache>,
    /// Set by the last Dash pack call (`true` = reused cache, no CPU paint).
    #[cfg(test)]
    pub(super) last_dash_pack_skipped: bool,
}

impl Default for DashPanelPack {
    fn default() -> Self {
        Self {
            dash_scratch: DashLayer::default(),
            prims: Vec::new(),
            spans: Vec::new(),
            header: None,
            tier2_dash: Tier2Atlas::new(),
            tier2_boards: Tier2Atlas::new(),
            dash_cache: None,
            hud_cache: None,
            #[cfg(test)]
            last_dash_pack_skipped: false,
        }
    }
}

impl DashPanelPack {
    pub fn clear(&mut self) {
        self.dash_scratch.clear();
        self.prims.clear();
        self.spans.clear();
        self.header = None;
        // Keep Tier2 LRU and dash_cache warm across frames / non-Dash board packs.
    }

    /// Open the Dash Tier2 pin epoch (call only when Dash will CPU-pack this frame).
    /// Also invalidates `hud_cache` so any Tier2 glyphs referenced by the HUD are re-pinned
    /// within the new pin epoch (#574).
    pub fn begin_dash_tier2_frame(&mut self) {
        self.tier2_dash.begin_frame();
        self.hud_cache = None;
    }

    /// Open the boards Tier2 pin epoch (KB / candidates / Context packs).
    pub fn begin_boards_tier2_frame(&mut self) {
        self.tier2_boards.begin_frame();
    }

    /// Whether the last Dash pack reused the GPU cache.
    #[cfg(test)]
    #[inline]
    pub fn last_dash_pack_skipped(&self) -> bool {
        self.last_dash_pack_skipped
    }

    /// Content key hits the retained Dash pack (prims may still need panel restamp).
    #[inline]
    pub fn can_reuse_dash(&self, key: DashPackKey) -> bool {
        self.dash_cache
            .as_ref()
            .is_some_and(|c| c.key == key && !c.prims.is_empty())
    }

    /// Content key hits the retained dynamic HUD pack (#574).
    #[cfg(test)]
    #[inline]
    pub fn can_reuse_hud(&self, key: DashHudKey) -> bool {
        self.hud_cache.as_ref().is_some_and(|c| c.key == key)
    }

    /// Borrow the retained static Dash GPU prims without copying (#574).
    #[inline]
    pub fn cached_dash_prims(&self) -> &[GpuUiPrim] {
        self.dash_cache
            .as_ref()
            .map_or(&[][..], |c| c.prims.as_slice())
    }

    /// Restore cached Dash prims; restamp panel indices; refresh header pose.
    pub(super) fn try_reuse_dash(
        &mut self,
        key: DashPackKey,
        panel_index: u16,
        prim_start: u32,
        world_matrix: Mat4,
    ) -> bool {
        let Some(cache) = self.dash_cache.as_mut() else {
            #[cfg(test)]
            {
                self.last_dash_pack_skipped = false;
            }
            return false;
        };
        if cache.key != key || cache.prims.is_empty() {
            #[cfg(test)]
            {
                self.last_dash_pack_skipped = false;
            }
            return false;
        }
        if cache.panel_index != panel_index {
            restamp_panel_index(&mut cache.prims, cache.panel_index, panel_index);
            cache.panel_index = panel_index;
        }
        cache.prim_start = prim_start;
        self.prims.clone_from(&cache.prims);
        self.spans.clone_from(&cache.spans);
        let count = self.prims.len() as u32;
        self.header = Some(GpuPanelHeader {
            world_matrix: world_matrix.to_cols_array_2d(),
            dimensions: cache.dimensions,
            prim_start_index: prim_start,
            prim_count: count,
            lod_level: 0,
            _pad: 0,
        });
        #[cfg(test)]
        {
            self.last_dash_pack_skipped = true;
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn pack_dash_layers_with_pose(
        &mut self,
        chrome: &DashLayer,
        canvas_w: f32,
        canvas_h: f32,
        width_m: f32,
        height_m: f32,
        world_matrix: Mat4,
        page: Option<&DashLayer>,
        popup: Option<&DashLayer>,
        panel_index: u16,
        prim_start: u32,
        key: DashPackKey,
    ) {
        self.clear();
        append_dash_layer(&mut self.dash_scratch, chrome);
        if let Some(page) = page {
            append_dash_layer(&mut self.dash_scratch, page);
        }
        // Popup last: mic-mode menu must sit above the page center board.
        if let Some(popup) = popup {
            append_dash_layer(&mut self.dash_scratch, popup);
        }
        self.finish_pack(
            canvas_w,
            canvas_h,
            width_m,
            height_m,
            world_matrix,
            panel_index,
            prim_start,
            Some(key),
            Tier2GpuSlot::Dash,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish_pack(
        &mut self,
        canvas_w: f32,
        canvas_h: f32,
        width_m: f32,
        height_m: f32,
        world_matrix: Mat4,
        panel_index: u16,
        prim_start: u32,
        dash_key: Option<DashPackKey>,
        atlas_kind: Tier2GpuSlot,
    ) {
        let atlas = match atlas_kind {
            Tier2GpuSlot::Dash => &mut self.tier2_dash,
            Tier2GpuSlot::Boards => &mut self.tier2_boards,
        };
        pack_slices_to_gpu(
            &self.dash_scratch.paint.prims,
            &self.dash_scratch.meta,
            canvas_w,
            canvas_h,
            panel_index,
            &mut self.prims,
            &mut self.spans,
            Some((atlas, atlas_kind)),
        );
        let count = self.prims.len() as u32;
        let dimensions = [canvas_w, canvas_h, width_m, height_m];
        self.header = Some(GpuPanelHeader {
            world_matrix: world_matrix.to_cols_array_2d(),
            dimensions,
            // GpuUiPrim has no buffer offset — header.prim_start_index places the span.
            prim_start_index: prim_start,
            prim_count: count,
            lod_level: 0,
            _pad: 0,
        });
        if let Some(key) = dash_key {
            let cache = self.dash_cache.get_or_insert_with(|| DashPackCache {
                key,
                prims: Vec::new(),
                spans: Vec::new(),
                panel_index,
                prim_start,
                dimensions,
            });
            cache.key = key;
            cache.prims.clone_from(&self.prims);
            cache.spans.clone_from(&self.spans);
            cache.panel_index = panel_index;
            cache.prim_start = prim_start;
            cache.dimensions = dimensions;
            #[cfg(test)]
            {
                self.last_dash_pack_skipped = false;
            }
        }
    }
}

#[inline]
pub(super) fn restamp_panel_index(prims: &mut [GpuUiPrim], old: u16, new: u16) {
    if old == new {
        return;
    }
    for p in prims {
        let kind_flags = p.panel_and_kind & !0xffff;
        p.panel_and_kind = kind_flags | u32::from(new);
    }
}
