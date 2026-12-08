//! Chrome / page / keyboard view rebuild and dash pack assembly.
//!
//! Guarantees: hit rects and paint prims are baked from the same `AdaptedLayout` per rebuild.
//! Non-guarantees: GPU upload is done by `SpatialLensGpu`.

use super::*;

impl SystemUi {
    pub fn rebuild(&mut self) {
        self.rebuild_dash(true);
    }

    /// Clock / FPS: chrome view only. Keep page overlay if still valid (x00fb S2).
    pub(super) fn rebuild_chrome_only(&mut self) {
        self.rebuild_dash(false);
    }

    pub(super) fn rebuild_dash(&mut self, rebuild_page_overlay: bool) {
        self.state.discard_cleartext_remote_if_off_screen();
        self.state.clamp_settings_scroll();
        self.state.clamp_organizing_scroll();
        // Heal itself lives in build_chrome_view; we only notice stale Room so
        // Desktop↔XR chrome sync gets a dirty push (x00b6).
        let stale_room = self.state.tab == DashTab::Room && !self.state.room_tab_allowed();
        build_chrome_view(&mut self.chrome_view, &mut self.popup_view, &mut self.state);
        self.chrome_view_epoch = self.chrome_view_epoch.saturating_add(1);
        // Enter modal lives at the end of chrome and must win paint+hit. Page overlay
        // is skipped while enter is active (x00fb / x00fc). Mic-mode menu lives in
        // `popup_view` (packed after page). Rebuild when forced, empty, or kind
        // changed so chrome-only ticks never keep a stale page body.
        match page_overlay_kind(&self.state) {
            None => {
                self.page_view.clear();
                self.page_view_kind = None;
            }
            Some(kind)
                if rebuild_page_overlay
                    || self.page_view.paint.prims.is_empty()
                    || self.page_view_kind != Some(kind) =>
            {
                self.state.ime_preedit_paint = self.ime_preedit.clone();
                build_page_view(&mut self.page_view, &self.state, kind);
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

    /// Content key for Dash GPU pack reuse (issue #316).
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

    /// Desktop screen pack: snaps chrome/page paint in place (x00fa). KB is XR-only.
    ///
    /// Prefer this over calling [`DashPanelPack::pack_dash_screen`] alone so hit=paint stays closed.
    /// Clean frames reuse the previous GPU pack (issue #316).
    pub fn pack_dash_screen(
        &mut self,
        pack: &mut DashPanelPack,
        canvas_w: f32,
        canvas_h: f32,
        panel_index: u16,
        prim_start: u32,
    ) -> bool {
        let key = self.dash_pack_key(canvas_w, canvas_h, canvas_w, canvas_h);
        let (chrome, page, popup) = self.dash_pack_mut();
        pack.pack_dash_screen(
            chrome,
            canvas_w,
            canvas_h,
            page,
            popup,
            panel_index,
            prim_start,
            key,
        )
    }

    /// Disjoint borrows for [`Self::pack_dash_screen`] (Desktop).
    ///
    /// Not `pub`: callers must use [`Self::pack_dash_screen`] (Desktop) or [`Self::dash_pack_ref`] (XR).
    pub(super) fn dash_pack_mut(
        &mut self,
    ) -> (
        &mut AdaptedLayout,
        Option<&mut AdaptedLayout>,
        Option<&mut AdaptedLayout>,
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
    pub fn dash_pack_ref(
        &self,
    ) -> (
        &AdaptedLayout,
        Option<&AdaptedLayout>,
        Option<&AdaptedLayout>,
    ) {
        (
            &self.chrome_view,
            (!self.page_view.paint.prims.is_empty()).then_some(&self.page_view),
            (!self.popup_view.paint.prims.is_empty()).then_some(&self.popup_view),
        )
    }
}
