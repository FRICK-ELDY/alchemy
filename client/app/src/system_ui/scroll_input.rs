//! Wheel scroll and scrollbar drag routing across Dash pages and modals (s-979).
//!
//! Guarantees: modal overlays (`SessionEnter`, `VoiceReport`, `TosReconsent`) never leak wheel
//! scroll or scrollbar drags to background pages; wheel input cancels any active scrollbar drag
//! on the same view; all scroll offsets stay clamped within `[0, max_scroll]`.
//! Non-guarantees: click dispatch lives in `click`; geometry lives in `dash::metrics` / `dash::state`.

use super::*;

impl SystemUi {
    pub(super) fn has_any_scrollbar_drag(&self) -> bool {
        self.state.settings_scroll_drag.is_some()
            || self.state.organizing_scroll_drag.is_some()
            || self.state.step1_scroll_drag.is_some()
            || self.state.auth_scroll_drag.is_some()
            || self.state.page_scroll_drag.is_some()
    }

    pub(super) fn clear_all_scrollbar_drags(&mut self) {
        self.state.clear_settings_scrollbar_drag();
        self.state.clear_organizing_scrollbar_drag();
        self.state.clear_step1_scrollbar_drag();
        self.state.clear_auth_scrollbar_drag();
        self.state.clear_page_scrollbar_drag();
    }

    pub(super) fn active_scrollbar_drag_widget(&self) -> Option<WidgetId> {
        if self.state.settings_scroll_drag.is_some() {
            Some(WidgetId::SettingsScrollThumb)
        } else if self.state.organizing_scroll_drag.is_some() {
            Some(WidgetId::OrganizingScrollThumb)
        } else if self.state.step1_scroll_drag.is_some() {
            Some(WidgetId::Step1ScrollThumb)
        } else if self.state.auth_scroll_drag.is_some() {
            Some(WidgetId::AuthScrollThumb)
        } else if self.state.page_scroll_drag.is_some() {
            Some(WidgetId::PageScrollThumb)
        } else {
            None
        }
    }

    /// Organizing: continuous body scroll first; at the end, page My worlds rows (wheel).
    /// Returns true when either stage moved.
    pub(super) fn scroll_organizing_with_row_fallback(&mut self, delta_y: f32) -> bool {
        if self.state.organizing_max_scroll() > 0.0 {
            let before = self.state.organizing_scroll;
            self.state.scroll_organizing_by(delta_y);
            if self.state.organizing_scroll != before {
                return true;
            }
        }
        self.state.worlds_organizing_max_scroll() > 0
            && self.state.scroll_worlds_catalog_pixels(delta_y)
    }

    fn try_scroll_shared_page(&mut self, px: f32, py: f32, delta_y: f32) -> bool {
        let Some((viewport, _)) = self.state.page_scroll_metrics() else {
            return false;
        };
        if !viewport.contains(px, py) || self.state.page_max_scroll() <= 0.0 {
            return true;
        }
        let had_grab = self.state.page_scroll_drag.is_some();
        self.state.clear_page_scrollbar_drag();
        let pressed_bar = matches!(
            self.state.pressed,
            Some(WidgetId::PageScrollThumb | WidgetId::PageScrollTrack)
        );
        if pressed_bar {
            self.state.pressed = None;
        }
        let moved = self.state.scroll_page_by(delta_y);
        if moved || had_grab || pressed_bar {
            self.rebuild();
        }
        true
    }

    /// Mouse wheel / trackpad scroll (canvas pixels).
    /// Settings / Organizing / shared pages: continuous pixel scroll. Participation catalog: row steps.
    /// Positive `delta_y` scrolls content up (reveal lower widgets / later rooms).
    pub fn on_scroll(&mut self, px: f32, py: f32, delta_y: f32) {
        if !self.state.open || self.state.modal_overlay_blocks_background() {
            return;
        }
        // Modal dialogs (Report / ToS) scroll only themselves and never leak to background pages.
        if self.state.report.modal.is_some()
            || matches!(
                page_overlay_kind(&self.state),
                Some(PageOverlayKind::TosReconsent)
            )
        {
            let _ = self.try_scroll_shared_page(px, py, delta_y);
            return;
        }
        if self.state.step1_picker_active() {
            if !self.state.step1_scroll_viewport_rect().contains(px, py)
                || self.state.step1_max_scroll() <= 0.0
            {
                return;
            }
            let had_grab = self.state.step1_scroll_drag.is_some();
            self.state.clear_step1_scrollbar_drag();
            let pressed_bar = matches!(
                self.state.pressed,
                Some(WidgetId::Step1ScrollThumb | WidgetId::Step1ScrollTrack)
            );
            if pressed_bar {
                self.state.pressed = None;
            }
            let before = self.state.step1_scroll;
            self.state.scroll_step1_by(delta_y);
            if (self.state.step1_scroll - before).abs() > 1e-4 || had_grab || pressed_bar {
                self.rebuild();
            }
            return;
        }
        if self.state.auth_view_active() {
            if !self.state.auth_scroll_viewport_rect().contains(px, py)
                || self.state.auth_max_scroll() <= 0.0
            {
                return;
            }
            let had_grab = self.state.auth_scroll_drag.is_some();
            self.state.clear_auth_scrollbar_drag();
            let pressed_bar = matches!(
                self.state.pressed,
                Some(WidgetId::AuthScrollThumb | WidgetId::AuthScrollTrack)
            );
            if pressed_bar {
                self.state.pressed = None;
            }
            let before = self.state.auth_scroll;
            self.state.scroll_auth_by(delta_y);
            if (self.state.auth_scroll - before).abs() > 1e-4 || had_grab || pressed_bar {
                self.rebuild();
            }
            return;
        }
        if self.state.tab == DashTab::Settings {
            if !self.state.settings_content_rect().contains(px, py)
                || self.state.settings_max_scroll() <= 0.0
            {
                return;
            }
            self.state.clear_settings_scrollbar_drag();
            if matches!(
                self.state.pressed,
                Some(WidgetId::SettingsScrollThumb | WidgetId::SettingsScrollTrack)
            ) {
                self.state.pressed = None;
            }
            self.state.scroll_settings_by(delta_y);
            self.rebuild();
            return;
        }
        if self.try_scroll_shared_page(px, py, delta_y) {
            return;
        }
        if self.state.connection.shell != OnboardingShell::MainHub
            || self.state.connection.home_logged_in_as.is_none()
            || self.state.session_shell_active()
            || self.state.room.tos_reconsent.is_some()
        {
            return;
        }
        match self.state.main_hub_tab {
            MainHubTab::Organizing => {
                if !self.state.server_operator {
                    return;
                }
                let body = self.state.organizing_body_rect();
                if !body.contains(px, py) {
                    return;
                }
                let had_grab = self.state.organizing_scroll_drag.is_some();
                self.state.clear_organizing_scrollbar_drag();
                let pressed_bar = matches!(
                    self.state.pressed,
                    Some(WidgetId::OrganizingScrollThumb | WidgetId::OrganizingScrollTrack)
                );
                if pressed_bar {
                    self.state.pressed = None;
                }
                let moved = self.scroll_organizing_with_row_fallback(delta_y);
                if moved || had_grab || pressed_bar {
                    self.rebuild();
                }
            }
            MainHubTab::Participation => {
                if self.state.worlds_active_catalog_max_scroll() == 0 {
                    return;
                }
                if !self.state.worlds_catalog_list_rect().contains(px, py) {
                    return;
                }
                if self.state.scroll_worlds_catalog_pixels(delta_y) {
                    self.rebuild();
                }
            }
        }
    }

    pub(super) fn step_all_scrollbar_drags(
        &mut self,
        px: f32,
        py: f32,
        primary_down: bool,
    ) -> bool {
        let mut scroll_dirty = false;
        let hit_for_drag = if primary_down {
            self.hit_test(px, py)
        } else {
            None
        };
        let blocked = self.state.modal_overlay_blocks_background();
        scroll_dirty |= self.step_scrollbar_drag(
            !blocked && self.state.tab == DashTab::Settings && self.state.report.modal.is_none(),
            primary_down,
            py,
            hit_for_drag,
            WidgetId::SettingsScrollThumb,
            WidgetId::SettingsScrollTrack,
            |s| s.settings_scroll_drag.is_some(),
            |s, y| s.apply_settings_scrollbar_pointer(y),
            |s, y, thumb| s.begin_settings_scrollbar_drag(y, thumb),
            |s| s.clear_settings_scrollbar_drag(),
        );
        let organizing_active = !blocked
            && self.state.connection.shell == OnboardingShell::MainHub
            && self.state.main_hub_tab == MainHubTab::Organizing
            && self.state.server_operator
            && self.state.connection.home_logged_in_as.is_some()
            && !self.state.session_shell_active()
            && self.state.report.modal.is_none()
            && self.state.room.tos_reconsent.is_none();
        scroll_dirty |= self.step_scrollbar_drag(
            organizing_active,
            primary_down,
            py,
            hit_for_drag,
            WidgetId::OrganizingScrollThumb,
            WidgetId::OrganizingScrollTrack,
            |s| s.organizing_scroll_drag.is_some(),
            |s, y| s.apply_organizing_scrollbar_pointer(y),
            |s, y, thumb| s.begin_organizing_scrollbar_drag(y, thumb),
            |s| s.clear_organizing_scrollbar_drag(),
        );
        let step1_scroll_active =
            !blocked && self.state.step1_picker_active() && self.state.report.modal.is_none();
        scroll_dirty |= self.step_scrollbar_drag(
            step1_scroll_active,
            primary_down,
            py,
            hit_for_drag,
            WidgetId::Step1ScrollThumb,
            WidgetId::Step1ScrollTrack,
            |s| s.step1_scroll_drag.is_some(),
            |s, y| s.apply_step1_scrollbar_pointer(y),
            |s, y, thumb| s.begin_step1_scrollbar_drag(y, thumb),
            |s| s.clear_step1_scrollbar_drag(),
        );
        let auth_scroll_active =
            !blocked && self.state.auth_view_active() && self.state.report.modal.is_none();
        scroll_dirty |= self.step_scrollbar_drag(
            auth_scroll_active,
            primary_down,
            py,
            hit_for_drag,
            WidgetId::AuthScrollThumb,
            WidgetId::AuthScrollTrack,
            |s| s.auth_scroll_drag.is_some(),
            |s, y| s.apply_auth_scrollbar_pointer(y),
            |s, y, thumb| s.begin_auth_scrollbar_drag(y, thumb),
            |s| s.clear_auth_scrollbar_drag(),
        );
        let page_scroll_active = self.state.page_scroll_metrics().is_some();
        scroll_dirty |= self.step_scrollbar_drag(
            page_scroll_active,
            primary_down,
            py,
            hit_for_drag,
            WidgetId::PageScrollThumb,
            WidgetId::PageScrollTrack,
            |s| s.page_scroll_drag.is_some(),
            |s, y| s.apply_page_scrollbar_drag(y),
            |s, y, thumb| {
                if thumb {
                    s.begin_page_scrollbar_drag(y)
                } else {
                    s.jump_page_scrollbar_to(y)
                }
            },
            |s| s.clear_page_scrollbar_drag(),
        );
        scroll_dirty
    }

    #[allow(clippy::too_many_arguments)]
    fn step_scrollbar_drag(
        &mut self,
        active: bool,
        primary_down: bool,
        py: f32,
        hit: Option<WidgetId>,
        thumb: WidgetId,
        track: WidgetId,
        is_dragging: fn(&DashState) -> bool,
        apply: fn(&mut DashState, f32) -> bool,
        begin: fn(&mut DashState, f32, bool) -> bool,
        clear: fn(&mut DashState),
    ) -> bool {
        if !active {
            if is_dragging(&self.state) {
                clear(&mut self.state);
            }
            return false;
        }
        if primary_down {
            if is_dragging(&self.state) {
                return apply(&mut self.state, py);
            }
            if hit == Some(thumb) {
                return begin(&mut self.state, py, true);
            }
            if hit == Some(track) {
                return begin(&mut self.state, py, false);
            }
            false
        } else if is_dragging(&self.state) {
            clear(&mut self.state);
            true
        } else {
            false
        }
    }
}
