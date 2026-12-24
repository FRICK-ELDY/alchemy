//! Chrome / page / keyboard view rebuild and dash pack assembly.
//!
//! Guarantees: hit rects and paint prims are baked from the same `DashLayer` + `UixEngine` per rebuild.
//! Non-guarantees: GPU upload is done by `SpatialLensGpu`.

use super::*;

impl SystemUi {
    pub fn rebuild(&mut self) {
        self.rebuild_dash(true);
    }

    /// Clock / FPS / voice meter: dynamic HUD overlay only.
    /// Does not touch `chrome_view_epoch` or `page_view_epoch` (#574).
    pub(super) fn rebuild_hud_only(&mut self) {
        build_chrome_hud_view(&mut self.hud_view, &self.state);
        self.hud_view_epoch = self.hud_view_epoch.saturating_add(1);
    }

    pub(super) fn rebuild_dash(&mut self, rebuild_page_overlay: bool) {
        self.state.discard_cleartext_remote_if_off_screen();
        self.state.clamp_settings_scroll();
        self.state.clamp_organizing_scroll();
        self.state.clamp_step1_scroll();
        self.state.clamp_page_scroll();
        if !self.state.open {
            self.chrome_view.clear();
            self.popup_view.clear();
            self.hud_view.clear();
            self.page_view.clear();
            self.page_view_kind = None;
            self.uix_pages.clear_all();
            self.state.reset_page_scroll();
            self.sync_keyboard_from_focus();
            self.sync_candidates_view();
            return;
        }
        // Heal itself lives in build_chrome_view; we only notice stale Room so
        // Desktop↔XR chrome sync gets a dirty push (x00b6).
        let stale_room = self.state.tab == DashTab::Room && !self.state.room_tab_allowed();
        build_chrome_view(&mut self.chrome_view, &mut self.popup_view, &mut self.state);
        self.uix_pages
            .sync_chrome(&self.state, &self.chrome_view, None);
        self.uix_pages
            .sync_popup(&self.state, &self.popup_view, None);
        self.chrome_view_epoch = self.chrome_view_epoch.saturating_add(1);
        build_chrome_hud_view(&mut self.hud_view, &self.state);
        self.hud_view_epoch = self.hud_view_epoch.saturating_add(1);
        // Enter modal lives at the end of chrome and must win paint+hit. Page overlay
        // is skipped while enter is active (x00fb / x00fc). Mic-mode menu lives in
        // `popup_view` (packed after page). Rebuild when forced, empty, or kind
        // changed so chrome-only ticks never keep a stale page body.
        match page_overlay_kind(&self.state) {
            None => {
                self.page_view.clear();
                self.page_view_kind = None;
                self.uix_pages.clear();
                self.state.reset_page_scroll();
            }
            Some(kind)
                if rebuild_page_overlay
                    || self.page_view.paint.prims.is_empty()
                    || self.page_view_kind != Some(kind) =>
            {
                if self.page_view_kind != Some(kind) {
                    self.state.reset_page_scroll();
                }
                self.state.clamp_page_scroll();
                // P0-1: never mirror IME preedit into DashState while a secret field is focused.
                if self.focus_is_secret() {
                    self.state.connection.ime_preedit_paint.clear();
                } else {
                    self.state.connection.ime_preedit_paint = self.ime_preedit.clone();
                }
                build_page_view(&mut self.page_view, &self.state, kind);
                self.uix_pages
                    .sync_page(kind, &self.state, &self.page_view, None);
                self.page_view_kind = Some(kind);
                self.page_view_epoch = self.page_view_epoch.saturating_add(1);
            }
            Some(_) => {}
        }
        if stale_room {
            debug_assert_eq!(self.state.tab, DashTab::Home);
            self.mark_dash_chrome_dirty();
        }
        self.sync_keyboard_from_focus();
        self.sync_candidates_view();
    }

    /// Show/hide official KB board from Active Focus (XR only · x0101).
    pub(super) fn sync_keyboard_from_focus(&mut self) {
        use crate::virtual_keyboard::{KB_CANVAS_H, KB_CANVAS_W};
        self.keyboard.set_canvas(KB_CANVAS_W, KB_CANVAS_H);
        let want = self.vr_keyboard_enabled && self.accepts_text_input();
        self.keyboard.set_visible(want);
        if !want {
            self.keyboard_view.clear();
            let _ = self.keyboard.take_paint_dirty();
            return;
        }
        if self.keyboard_view.paint.prims.is_empty() {
            // Force a full bake when the overlay was cleared.
            let _ = self.keyboard.take_paint_dirty();
            build_keyboard_view(&mut self.keyboard_view, &mut self.keyboard);
            return;
        }
        if self.keyboard.needs_paint() {
            self.sync_keyboard_view();
        }
    }

    pub(super) fn sync_keyboard_view(&mut self) {
        match self.keyboard.take_paint_dirty() {
            PaintDirty::Clean => {}
            PaintDirty::Hover => {
                apply_keyboard_hover_colors(&mut self.keyboard_view, &self.keyboard);
            }
            PaintDirty::Full => {
                build_keyboard_view(&mut self.keyboard_view, &mut self.keyboard);
            }
        }
    }

    /// Content key for Dash static GPU pack reuse (issue #316 / #574).
    pub fn dash_pack_key(
        &self,
        canvas_w: f32,
        canvas_h: f32,
        width_m: f32,
        height_m: f32,
    ) -> DashPackKey {
        DashPackKey {
            chrome_epoch: self.chrome_view_epoch,
            page_epoch: self.page_view_epoch,
            canvas_w,
            canvas_h,
            width_m,
            height_m,
        }
    }

    /// Content key for the dynamic top-bar HUD overlay GPU pack (#574).
    pub fn dash_hud_key(
        &self,
        canvas_w: f32,
        canvas_h: f32,
        width_m: f32,
        height_m: f32,
    ) -> DashHudKey {
        DashHudKey {
            hud_epoch: self.hud_view_epoch,
            canvas_w,
            canvas_h,
            width_m,
            height_m,
        }
    }

    /// Offscreen surface cache key for Desktop Dash static layer (#574).
    pub fn dash_static_surface_key(
        &self,
        canvas_w: f32,
        canvas_h: f32,
        width_px: u32,
        height_px: u32,
    ) -> crate::spatial_lens::SurfaceCacheKey {
        let content_id = (u64::from(canvas_w.to_bits()) << 32) | u64::from(canvas_h.to_bits());
        crate::spatial_lens::SurfaceCacheKey {
            content_id,
            epoch_a: self.chrome_view_epoch,
            epoch_b: self.page_view_epoch,
            width: width_px,
            height: height_px,
        }
    }

    /// Ensure Desktop static Dash (`chrome + page + popup`) is packed into `pack`'s static cache
    /// with in-place pixel snapping and zero copy into `pack.prims` (#574).
    pub fn ensure_dash_static_screen<'a>(
        &mut self,
        pack: &'a mut DashPanelPack,
        canvas_w: f32,
        canvas_h: f32,
    ) -> (
        crate::spatial_lens::GpuPanelHeader,
        &'a [crate::spatial_lens::GpuUiPrim],
    ) {
        let key = self.dash_pack_key(canvas_w, canvas_h, canvas_w, canvas_h);
        let (chrome, page, popup) = self.dash_pack_mut();
        pack.ensure_dash_static_screen(chrome, canvas_w, canvas_h, page, popup, key)
    }

    /// Ensure Desktop dynamic HUD (`clock / FPS / voice meter`) is packed into `pack`'s HUD cache
    /// with in-place pixel snapping and zero copy into `pack.prims` (#574).
    pub fn ensure_dash_hud_screen<'a>(
        &mut self,
        pack: &'a mut DashPanelPack,
        canvas_w: f32,
        canvas_h: f32,
        panel_index: u16,
    ) -> &'a [crate::spatial_lens::GpuUiPrim] {
        let key = self.dash_hud_key(canvas_w, canvas_h, canvas_w, canvas_h);
        pack.ensure_dash_hud_screen(&mut self.hud_view, canvas_w, canvas_h, panel_index, key)
    }

    /// Shared ref to dynamic top-bar HUD overlay for XR Dash pack (#574).
    pub fn dash_hud_ref(&self) -> Option<&DashLayer> {
        (!self.hud_view.paint.prims.is_empty()).then_some(&self.hud_view)
    }

    /// Disjoint borrows for [`Self::ensure_dash_static_screen`] (Desktop).
    ///
    /// Not `pub`: callers must use [`Self::ensure_dash_static_screen`] (Desktop) or [`Self::dash_pack_ref`] (XR).
    pub(super) fn dash_pack_mut(
        &mut self,
    ) -> (
        &mut DashLayer,
        Option<&mut DashLayer>,
        Option<&mut DashLayer>,
    ) {
        let has_page = !self.page_view.paint.prims.is_empty();
        // Popup must carry paint (not hit-only): empty paint would skip pack and desync hit.
        let has_popup = !self.popup_view.paint.prims.is_empty();
        (
            &mut self.chrome_view,
            if has_page {
                Some(&mut self.page_view)
            } else {
                None
            },
            if has_popup {
                Some(&mut self.popup_view)
            } else {
                None
            },
        )
    }

    /// Shared refs for XR Dash pack (no in-place snap). KB packs separately via [`Self::keyboard_overlay`].
    pub fn dash_pack_ref(&self) -> (&DashLayer, Option<&DashLayer>, Option<&DashLayer>) {
        (
            &self.chrome_view,
            (!self.page_view.paint.prims.is_empty()).then_some(&self.page_view),
            (!self.popup_view.paint.prims.is_empty()).then_some(&self.popup_view),
        )
    }
}
