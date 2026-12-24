//! Pointer, canvas size, toggle and clock / FPS tick entry points.
//!
//! Guarantees: hover / press / scrollbar-drag state is cleared on close and viewport resize.
//! Non-guarantees: wheel scroll & scrollbar drags live in `scroll_input`; click dispatch lives in `click`.

use super::*;

impl SystemUi {
    /// Set logical **Dash** canvas size for layout / hit (tests only; production uses `set_logical_canvas_size`).
    /// Official KB keeps its own [`crate::virtual_keyboard::KB_CANVAS_*`] (XR board · x0101).
    #[cfg(test)]
    pub fn set_canvas_size(&mut self, width: u32, height: u32) {
        self.state.canvas_w = width.max(1) as f32;
        self.state.canvas_h = height.max(1) as f32;
        self.state.clamp_settings_scroll();
        self.state.clamp_organizing_scroll();
        self.state.clamp_step1_scroll();
        self.state.clamp_auth_scroll();
        self.state.clamp_page_scroll();
        self.state.ensure_auth_focus_visible();
        self.rebuild();
    }

    /// Set surface-local layout density (`Density::Compact` on Desktop, `Density::Vr` on XR; s-994).
    ///
    /// Surface-local only (never dirties `SharedDashLogic` chrome sync). Rebuilds when changed.
    pub fn set_density(&mut self, density: alchemy_ui_core::Density) -> bool {
        if self.state.density == density {
            return false;
        }
        self.state.density = density;
        self.rebuild();
        true
    }

    /// Apply variable logical viewport size (Desktop dp or XR dmm) and rebuild at most once when changed (s-975 / s-994).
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
        self.state.clamp_page_scroll();
        self.state.ensure_auth_focus_visible();
        self.rebuild();
        true
    }

    /// Logical `[x, y, w, h]` rect of the currently focused non-secret IME text field (s-975).
    pub fn focused_ime_rect(&self) -> Option<[f32; 4]> {
        let target = focus::focused_ime_widget(&self.state)?;
        if self.uix_pages.is_active() {
            if let Some(rect) = self.uix_pages.widget_rect(target) {
                return Some(rect);
            }
        }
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
            self.state.gateway_prefs_open = false;
            self.state.gateway_prefs_focus = None;
            self.state.gateway_prefs_return_focus = None;
        }
        self.mark_dash_chrome_dirty();
        self.rebuild();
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

        let scroll_dirty = self.step_all_scrollbar_drags(px, py, primary_down);

        let hit = self.hit_test(px, py);
        let pressed = if primary_down {
            // Keep pressed on the thumb while dragging off-widget.
            self.active_scrollbar_drag_widget().or(hit)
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
