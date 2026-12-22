//! Pointer, scroll, canvas size, toggle and clock / FPS tick entry points.
//!
//! Guarantees: hover / press state is cleared on close; the Report modal blocks scroll behind it.
//! Non-guarantees: click dispatch lives in `click`.

use super::*;

impl SystemUi {
    /// Set logical **Dash** canvas size for layout / hit (XR fixed board px or tests).
    /// Official KB keeps its own [`crate::virtual_keyboard::KB_CANVAS_*`] (XR board · x0101).
    pub fn set_canvas_size(&mut self, width: u32, height: u32) {
        self.state.canvas_w = width.max(1) as f32;
        self.state.canvas_h = height.max(1) as f32;
        self.state.clamp_settings_scroll();
        self.state.clamp_organizing_scroll();
        self.state.clamp_step1_scroll();
        self.state.clamp_auth_scroll();
        self.state.ensure_auth_focus_visible();
        self.rebuild();
    }

    /// Apply Desktop variable logical viewport size (dp) and rebuild at most once when changed (s-975).
    ///
    /// Clears stale hover/pressed/scrollbar drags before rebuilding so no hit remains on the
    /// previous layout geometry. Returns `true` when a rebuild was performed.
    pub fn set_logical_canvas_size(&mut self, width_dp: f32, height_dp: f32) -> bool {
        let w = if width_dp.is_finite() {
            width_dp.max(1.0)
        } else {
            1.0
        };
        let h = if height_dp.is_finite() {
            height_dp.max(1.0)
        } else {
            1.0
        };
        let unchanged = (self.state.canvas_w - w).abs() < 1e-4
            && (self.state.canvas_h - h).abs() < 1e-4
            && !self.chrome_view.paint.prims.is_empty();
        if unchanged {
            return false;
        }
        self.state.canvas_w = w;
        self.state.canvas_h = h;
        self.state.hover = None;
        self.state.pressed = None;
        self.clear_all_scrollbar_drags();
        self.state.clamp_settings_scroll();
        self.state.clamp_organizing_scroll();
        self.state.clamp_step1_scroll();
        self.state.clamp_auth_scroll();
        self.state.ensure_auth_focus_visible();
        self.rebuild();
        true
    }

    fn has_any_scrollbar_drag(&self) -> bool {
        self.state.settings_scroll_drag.is_some()
            || self.state.organizing_scroll_drag.is_some()
            || self.state.step1_scroll_drag.is_some()
            || self.state.auth_scroll_drag.is_some()
    }

    fn clear_all_scrollbar_drags(&mut self) {
        self.state.clear_settings_scrollbar_drag();
        self.state.clear_organizing_scrollbar_drag();
        self.state.clear_step1_scrollbar_drag();
        self.state.clear_auth_scrollbar_drag();
    }

    /// Logical `[x, y, w, h]` rect of the currently focused non-secret IME text field (s-975).
    pub fn focused_ime_rect(&self) -> Option<[f32; 4]> {
        let target = focus::focused_ime_widget(&self.state)?;
        self.page_view
            .hits
            .iter()
            .rev()
            .find(|h| h.widget == target)
            .or_else(|| {
                self.chrome_view
                    .hits
                    .iter()
                    .rev()
                    .find(|h| h.widget == target)
            })
            .map(|h| h.rect)
    }

    pub fn toggle(&mut self) {
        self.state.open = !self.state.open;
        // Local Esc/Menu owns open/closed; first Live Frame must not force-close (#446).
        self.state.room.session_enter_close_dash_on_live = false;
        if !self.state.open {
            self.state.hover = None;
            self.state.pressed = None;
            self.clear_all_scrollbar_drags();
            self.state.mic_mode_menu_open = false;
        }
        self.mark_dash_chrome_dirty();
        self.rebuild();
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

    /// Mouse wheel / trackpad scroll (canvas pixels).
    /// Settings / Organizing: continuous pixel scroll. Participation catalog: discrete row steps.
    /// Positive `delta_y` scrolls content up (reveal lower widgets / later rooms).
    pub fn on_scroll(&mut self, px: f32, py: f32, delta_y: f32) {
        if !self.state.open {
            return;
        }
        // The report dialog is not scrollable and covers the page behind it (x0154).
        if self.state.report.modal.is_some() {
            return;
        }
        if self.state.step1_picker_active() {
            if !self.state.step1_scroll_viewport_rect().contains(px, py) {
                return;
            }
            if self.state.step1_max_scroll() <= 0.0 {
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
            if !self.state.auth_scroll_viewport_rect().contains(px, py) {
                return;
            }
            if self.state.auth_max_scroll() <= 0.0 {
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
            // Wheel over the category rail does not scroll the content board.
            if !self.state.settings_content_rect().contains(px, py) {
                return;
            }
            if self.state.settings_max_scroll() <= 0.0 {
                return;
            }
            // Wheel wins over an in-progress grab so the next pointer apply
            // does not snap back to the old absolute mapping.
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
        if self.state.connection.shell != OnboardingShell::MainHub
            || self.state.connection.home_logged_in_as.is_none()
            || self.state.session_shell_active()
            // ToS re-consent covers the MainHub body (same gate as `on_pointer`).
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
                // Wheel wins over an in-progress grab so the next pointer apply
                // does not snap back to the old absolute mapping.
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
                // Rebuild even when the scroll offset is unchanged (edge): drag / press
                // highlight must be cleared on screen.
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

    /// Pointer / laser UV in **Dash** canvas pixels. `primary_down` = mouse LMB or XR Select.
    /// Surfaces pass coordinates only - this module does not know OpenXR / winit.
    /// Official KB is a separate board — use [`Self::on_keyboard_pointer`] (XR).
    pub fn on_pointer(&mut self, px: f32, py: f32, primary_down: bool) {
        if !self.state.open {
            if self.state.hover.is_some()
                || self.state.pressed.is_some()
                || self.has_any_scrollbar_drag()
            {
                self.state.hover = None;
                self.state.pressed = None;
                self.clear_all_scrollbar_drags();
                self.rebuild();
            }
            return;
        }

        // Settings / Organizing / Step1 / Auth scrollbars: keep tracking while primary is held.
        let mut scroll_dirty = false;
        let hit_for_drag = if primary_down {
            self.hit_test(px, py)
        } else {
            None
        };
        scroll_dirty |= self.step_scrollbar_drag(
            self.state.tab == DashTab::Settings,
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
        let organizing_active = self.state.connection.shell == OnboardingShell::MainHub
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
            self.state.step1_picker_active() && self.state.report.modal.is_none();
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
        let auth_scroll_active = self.state.auth_view_active() && self.state.report.modal.is_none();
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

        let hit = self.hit_test(px, py);
        let pressed = if primary_down {
            // Keep pressed on the thumb while dragging off-widget.
            if self.state.settings_scroll_drag.is_some() {
                Some(WidgetId::SettingsScrollThumb)
            } else if self.state.organizing_scroll_drag.is_some() {
                Some(WidgetId::OrganizingScrollThumb)
            } else if self.state.step1_scroll_drag.is_some() {
                Some(WidgetId::Step1ScrollThumb)
            } else if self.state.auth_scroll_drag.is_some() {
                Some(WidgetId::AuthScrollThumb)
            } else {
                hit
            }
        } else {
            None
        };
        if hit != self.state.hover || pressed != self.state.pressed || scroll_dirty {
            self.state.hover = hit;
            self.state.pressed = pressed;
            self.rebuild();
        }
    }

    /// XR: pointer on the official keyboard board (dedicated canvas · x0101).
    /// Clears Dash widget hover while the ray is on the KB.
    pub fn on_keyboard_pointer(&mut self, px: f32, py: f32) {
        if !self.keyboard.visible {
            return;
        }
        let kb_dirty = self.keyboard.set_pointer(px, py);
        let had_scroll_drag = self.has_any_scrollbar_drag();
        if self.state.hover.is_some() || self.state.pressed.is_some() || had_scroll_drag {
            self.state.hover = None;
            self.state.pressed = None;
            self.clear_all_scrollbar_drags();
            if self.state.open {
                self.rebuild();
            }
        } else if kb_dirty {
            self.sync_keyboard_view();
        }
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

    /// XR: Select click on the official keyboard board UV.
    pub fn on_keyboard_click(&mut self, px: f32, py: f32) -> UiAction {
        match self.keyboard.press(px, py) {
            PressResult::Consumed(Some(ev)) => self.apply_keyboard_event(ev),
            PressResult::Consumed(None) => {
                if self.keyboard.needs_paint() {
                    self.sync_keyboard_view();
                }
                UiAction::None
            }
            PressResult::Miss => UiAction::None,
        }
    }

    /// XR: ray left the keyboard board onto Dash / empty space.
    pub fn clear_keyboard_pointer(&mut self) {
        if self.keyboard.clear_pointer() {
            self.sync_keyboard_view();
        }
    }

    /// Clear Dash hover/pressed/scrollbar-drag state without triggering a rebuild (s-975).
    ///
    /// Used on queued resize/DPI/minimize events so relayout stays bounded to at most once
    /// per frame when the viewport snapshot commits. Returns `true` if any state was cleared.
    pub fn clear_pointer_without_rebuild(&mut self) -> bool {
        let had_state = self.state.hover.is_some()
            || self.state.pressed.is_some()
            || self.has_any_scrollbar_drag();
        self.state.hover = None;
        self.state.pressed = None;
        self.clear_all_scrollbar_drags();
        had_state
    }

    pub fn clear_pointer(&mut self) {
        let had_widget = self.state.hover.is_some() || self.state.pressed.is_some();
        let had_scroll_drag = self.has_any_scrollbar_drag();
        let kb_cleared = self.keyboard.clear_pointer();
        let cand_cleared = self.candidates.clear_pointer();
        if cand_cleared {
            build_candidates_view(&mut self.candidates_view, &mut self.candidates);
        }
        if had_widget || had_scroll_drag {
            self.state.hover = None;
            self.state.pressed = None;
            self.clear_all_scrollbar_drags();
            if self.state.open {
                self.rebuild();
            } else if kb_cleared {
                self.sync_keyboard_view();
            }
        } else if kb_cleared {
            self.sync_keyboard_view();
        }
    }

    pub fn set_time_now(&mut self) {
        let unix_sec = current_unix_sec();
        if self.last_clock_unix_sec == unix_sec && !self.state.time_label.is_empty() {
            return;
        }
        self.last_clock_unix_sec = unix_sec;
        let now = chrono_lite_now();
        if self.state.time_label != now {
            self.state.time_label = now;
            if self.state.open {
                self.rebuild_hud_only();
            }
        }
    }

    pub fn tick_fps(&mut self) {
        self.frames_in_window += 1;
        let elapsed = self.last_fps_instant.elapsed();
        if elapsed >= std::time::Duration::from_secs(1) {
            self.fps = self.frames_in_window as f32 / elapsed.as_secs_f32();
            self.frames_in_window = 0;
            self.last_fps_instant = std::time::Instant::now();
            let label = format!("{:.0} FPS", self.fps);
            if self.state.fps_label != label {
                self.state.fps_label = label;
                if self.state.open {
                    self.rebuild_hud_only();
                }
            }
        }
    }
}
