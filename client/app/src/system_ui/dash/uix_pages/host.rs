//! Composite `UixEngine` host for Dash chrome, page body, and popup layers (`s-1119` / `s-1120`).
//!
//! Guarantees:
//! - Hosts all Dash pages (`PageOverlayKind`), chrome (`top/bottom/tabs/welcome/session-enter`),
//!   and chrome popups (`mic-mode menu`) in dedicated local `UixLayerHost` instances so each
//!   layer keeps its own `MAX_NODES_PER_CANVAS` budget and dirty lifecycle.
//! - Hit-testing and IME focus rect queries resolve directly from `UixEngine` baked widgets.
//!
//! Non-guarantees:
//! - Network replication or non-Dash overlays (keyboard / IME candidates / Spatial Lens).

use alchemy_ui_text::Tier2Atlas;

#[cfg(test)]
use crate::spatial_lens::prim::GpuUiPrim;
use crate::spatial_lens::Tier2GpuSlot;

use super::super::super::layout::WidgetId;
use super::super::uix_layer::DashLayer;
use super::super::{DashState, PageOverlayKind};
use super::layer_host::UixLayerHost;

/// Local `SceneStore` + `UixEngine` host for all Dash layers (`chrome` / `page` / `popup`).
pub(crate) struct DashUixPages {
    chrome: UixLayerHost,
    page: UixLayerHost,
    popup: UixLayerHost,
    active_kind: Option<PageOverlayKind>,
}

impl Default for DashUixPages {
    fn default() -> Self {
        Self::new()
    }
}

impl DashUixPages {
    /// Create an empty inactive Dash UIX host.
    pub(crate) fn new() -> Self {
        Self {
            chrome: UixLayerHost::new(),
            page: UixLayerHost::new(),
            popup: UixLayerHost::new(),
            active_kind: None,
        }
    }

    /// Clear active page UIX state (e.g. when Dash closes or enter modal hides page body).
    pub(crate) fn clear(&mut self) {
        self.active_kind = None;
        self.page.clear();
    }

    /// Clear chrome, page, and popup UIX state (e.g. Dash closed or full reset).
    pub(crate) fn clear_all(&mut self) {
        self.active_kind = None;
        self.chrome.clear();
        self.page.clear();
        self.popup.clear();
    }

    /// True when a Dash page overlay is currently hosted by `UixEngine`.
    #[cfg(test)]
    #[inline]
    pub(crate) fn is_active(&self) -> bool {
        self.active_kind.is_some() && self.page.is_active()
    }

    /// True when Dash chrome is currently hosted by `UixEngine`.
    #[cfg(test)]
    #[inline]
    pub(crate) fn is_chrome_active(&self) -> bool {
        self.chrome.is_active()
    }

    /// True when Dash popup (mic-mode menu) is currently hosted by `UixEngine`.
    #[cfg(test)]
    #[inline]
    pub(crate) fn is_popup_active(&self) -> bool {
        self.popup.is_active()
    }

    /// Currently active page overlay kind, if any.
    #[cfg(test)]
    #[inline]
    pub(crate) fn active_kind(&self) -> Option<PageOverlayKind> {
        self.active_kind
    }

    /// Baked primitive count emitted by `UixEngine` for the active page (tests / telemetry).
    #[cfg(test)]
    #[inline]
    pub(crate) fn baked_prim_count(&self) -> usize {
        self.page.baked_prim_count()
    }

    /// Baked interactive widget count registered by `UixEngine` for the active page.
    #[cfg(test)]
    #[inline]
    pub(crate) fn baked_widget_count(&self) -> usize {
        self.page.baked_widget_count()
    }

    /// Borrow baked GPU primitives emitted by `UixEngine` for the active page.
    #[cfg(test)]
    #[inline]
    pub(crate) fn baked_prims(&self) -> &[GpuUiPrim] {
        self.page.baked_prims()
    }

    /// Baked primitive count emitted by `UixEngine` for the chrome layer (tests / telemetry).
    #[cfg(test)]
    #[inline]
    pub(crate) fn chrome_baked_prim_count(&self) -> usize {
        self.chrome.baked_prim_count()
    }

    /// Baked interactive widget count registered by `UixEngine` for the chrome layer.
    #[cfg(test)]
    #[inline]
    pub(crate) fn chrome_baked_widget_count(&self) -> usize {
        self.chrome.baked_widget_count()
    }

    /// Synchronize the Dash chrome layer into its local `SceneStore` + `UixEngine`.
    pub(crate) fn sync_chrome(
        &mut self,
        state: &DashState,
        layer: &DashLayer,
        tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
    ) {
        self.chrome.sync_layer(state, layer, tier2);
    }

    /// Synchronize the Dash popup layer (mic-mode menu) into its local `SceneStore` + `UixEngine`.
    pub(crate) fn sync_popup(
        &mut self,
        state: &DashState,
        layer: &DashLayer,
        tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
    ) {
        self.popup.sync_layer(state, layer, tier2);
    }

    /// Synchronize any Dash page (`PageOverlayKind`) into its local `SceneStore` + `UixEngine`.
    pub(crate) fn sync_page(
        &mut self,
        kind: PageOverlayKind,
        state: &DashState,
        layer: &DashLayer,
        tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
    ) {
        self.page.sync_layer(state, layer, tier2);
        self.active_kind = if self.page.is_active() {
            Some(kind)
        } else {
            None
        };
    }

    /// Hit-test the active Dash page via `UixEngine`.
    pub(crate) fn hit_test_with_rect(&self, px: f32, py: f32) -> Option<(WidgetId, [f32; 4])> {
        self.page.hit_test_with_rect(px, py)
    }

    /// Hit-test the Dash chrome layer via `UixEngine`.
    pub(crate) fn chrome_hit_test_with_rect(
        &self,
        px: f32,
        py: f32,
    ) -> Option<(WidgetId, [f32; 4])> {
        self.chrome.hit_test_with_rect(px, py)
    }

    /// Hit-test the Dash popup layer via `UixEngine`.
    pub(crate) fn popup_hit_test_with_rect(
        &self,
        px: f32,
        py: f32,
    ) -> Option<(WidgetId, [f32; 4])> {
        self.popup.hit_test_with_rect(px, py)
    }

    /// Look up the baked `[x, y, w, h]` rect of a specific `WidgetId` (page first, then chrome).
    pub(crate) fn widget_rect(&self, target: WidgetId) -> Option<[f32; 4]> {
        self.page
            .widget_rect(target)
            .or_else(|| self.chrome.widget_rect(target))
            .or_else(|| self.popup.widget_rect(target))
    }
}
