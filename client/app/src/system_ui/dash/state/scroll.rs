//! Scroll and scrollbar-drag geometry for Settings, MainHub Organizing, and Worlds catalogs.

use super::super::super::layout::Rect;
use super::super::home::{
    auth_focus_y_range, auth_scroll_content_height, auth_scroll_viewport_rect, home_split_rects,
    HOME_PANE_PAD,
};
use super::super::metrics::{organizing_content_height, page_body_rect, settings_content_height};
use super::model::DashState;
use super::navigation::MainHubTab;

impl DashState {
    /// Center page-body panel (Settings / Home / Exit). Same geometry as `rebuild` center.
    pub fn settings_panel_rect(&self) -> Rect {
        page_body_rect(self)
    }

    /// Settings scrollable content board (right pane on wide; list or detail body on narrow).
    pub fn settings_content_rect(&self) -> Rect {
        super::super::metrics::settings_active_scroll_rect(self)
    }

    /// Max Settings scroll for current canvas / bottom-tab chrome.
    pub fn settings_max_scroll(&self) -> f32 {
        let panel_h = self.settings_content_rect().h;
        (settings_content_height(self) - panel_h).max(0.0)
    }

    /// Clamp `settings_scroll` after resize / content-height changes.
    pub fn clamp_settings_scroll(&mut self) {
        let max = self.settings_max_scroll();
        self.settings_scroll = self.settings_scroll.clamp(0.0, max);
    }

    /// `delta_y` > 0 scrolls content up (reveal lower widgets). Clamped.
    pub fn scroll_settings_by(&mut self, delta_y: f32) {
        self.clamp_settings_scroll();
        let max = self.settings_max_scroll();
        self.settings_scroll = (self.settings_scroll + delta_y).clamp(0.0, max);
    }

    /// Current Settings scrollbar geometry, if content overflows.
    pub(crate) fn settings_scrollbar_geom(
        &self,
    ) -> Option<super::super::metrics::SettingsScrollbarGeom> {
        let panel = self.settings_content_rect();
        super::super::metrics::settings_scrollbar_geom(
            panel,
            settings_content_height(self),
            self.settings_scroll,
        )
    }

    /// Begin a scrollbar drag. Thumb keeps the press offset; track jumps so the
    /// pointer sits on the thumb center. Returns `false` when there is no bar
    /// or the thumb cannot travel.
    pub(crate) fn begin_settings_scrollbar_drag(&mut self, py: f32, on_thumb: bool) -> bool {
        let Some(geom) = self.settings_scrollbar_geom() else {
            self.settings_scroll_drag = None;
            return false;
        };
        if geom.travel <= 0.0 {
            self.settings_scroll_drag = None;
            return false;
        }
        let grab = if on_thumb {
            (py - geom.thumb.y).clamp(0.0, geom.thumb.h)
        } else {
            geom.thumb.h * 0.5
        };
        self.settings_scroll_drag = Some(grab);
        self.apply_settings_scrollbar_pointer(py);
        true
    }

    /// Update `settings_scroll` from pointer Y while a drag is active.
    /// Returns `true` when scroll changed.
    pub(crate) fn apply_settings_scrollbar_pointer(&mut self, py: f32) -> bool {
        let Some(grab) = self.settings_scroll_drag else {
            return false;
        };
        let Some(geom) = self.settings_scrollbar_geom() else {
            self.settings_scroll_drag = None;
            return false;
        };
        let Some(next) = super::super::metrics::settings_scroll_from_pointer_y(&geom, py, grab)
        else {
            // Degenerate track: drop the grab so we do not eat other hits.
            self.settings_scroll_drag = None;
            return false;
        };
        if (next - self.settings_scroll).abs() < 0.01 {
            return false;
        }
        self.settings_scroll = next.clamp(0.0, geom.max_scroll);
        true
    }

    /// End scrollbar drag (pointer up / dash close / leave Settings).
    pub(crate) fn clear_settings_scrollbar_drag(&mut self) {
        self.settings_scroll_drag = None;
    }

    /// Organizing body panel (MainHub tabs + status reserved above `body_y`).
    pub fn organizing_body_rect(&self) -> Rect {
        let content = self.worlds_participation_content_rect();
        let body_y = content.y + Self::WORLDS_HUB_CHROME_H;
        let body_h = (content.h - Self::WORLDS_HUB_CHROME_H).max(80.0);
        Rect::new(content.x, body_y, content.w, body_h)
    }

    pub fn organizing_max_scroll(&self) -> f32 {
        let body_h = self.organizing_body_rect().h;
        (organizing_content_height(self) - body_h).max(0.0)
    }

    pub fn clamp_organizing_scroll(&mut self) {
        let max = self.organizing_max_scroll();
        self.organizing_scroll = self.organizing_scroll.clamp(0.0, max);
    }

    /// `delta_y` > 0 scrolls Organizing content up (reveal Host / Create). Clamped.
    pub fn scroll_organizing_by(&mut self, delta_y: f32) {
        self.clamp_organizing_scroll();
        let max = self.organizing_max_scroll();
        self.organizing_scroll = (self.organizing_scroll + delta_y).clamp(0.0, max);
    }

    /// Current Organizing scrollbar geometry, if content overflows.
    pub(crate) fn organizing_scrollbar_geom(
        &self,
    ) -> Option<super::super::metrics::SettingsScrollbarGeom> {
        let body = self.organizing_body_rect();
        super::super::metrics::settings_scrollbar_geom(
            body,
            organizing_content_height(self),
            self.organizing_scroll,
        )
    }

    /// Begin an Organizing scrollbar drag. Thumb keeps the press offset; track jumps so the
    /// pointer sits on the thumb center. Returns `false` when there is no bar or no travel.
    pub(crate) fn begin_organizing_scrollbar_drag(&mut self, py: f32, on_thumb: bool) -> bool {
        let Some(geom) = self.organizing_scrollbar_geom() else {
            self.organizing_scroll_drag = None;
            return false;
        };
        if geom.travel <= 0.0 {
            self.organizing_scroll_drag = None;
            return false;
        }
        let grab = if on_thumb {
            (py - geom.thumb.y).clamp(0.0, geom.thumb.h)
        } else {
            geom.thumb.h * 0.5
        };
        self.organizing_scroll_drag = Some(grab);
        self.apply_organizing_scrollbar_pointer(py);
        true
    }

    /// Update `organizing_scroll` from pointer Y while a drag is active.
    /// Returns `true` when scroll changed.
    pub(crate) fn apply_organizing_scrollbar_pointer(&mut self, py: f32) -> bool {
        let Some(grab) = self.organizing_scroll_drag else {
            return false;
        };
        let Some(geom) = self.organizing_scrollbar_geom() else {
            self.organizing_scroll_drag = None;
            return false;
        };
        let Some(next) = super::super::metrics::settings_scroll_from_pointer_y(&geom, py, grab)
        else {
            self.organizing_scroll_drag = None;
            return false;
        };
        if (next - self.organizing_scroll).abs() < 0.01 {
            return false;
        }
        self.organizing_scroll = next.clamp(0.0, geom.max_scroll);
        true
    }

    /// End Organizing scrollbar drag (pointer up / dash close / leave Organizing).
    pub(crate) fn clear_organizing_scrollbar_drag(&mut self) {
        self.organizing_scroll_drag = None;
    }

    /// Step1 connection picker scrollable body viewport (s-977).
    pub fn step1_scroll_viewport_rect(&self) -> Rect {
        super::super::worlds::step1_scroll_viewport_rect(self)
    }

    /// Max Step1 picker scroll for current canvas / expanded sections (s-977).
    pub fn step1_max_scroll(&self) -> f32 {
        let viewport_h = self.step1_scroll_viewport_rect().h;
        (super::super::worlds::step1_scroll_content_height(self) - viewport_h).max(0.0)
    }

    /// Clamp `step1_scroll` after resize, profile delete, or section toggle (s-977).
    pub fn clamp_step1_scroll(&mut self) {
        let max = self.step1_max_scroll();
        self.step1_scroll = self.step1_scroll.clamp(0.0, max);
    }

    /// `delta_y` > 0 scrolls Step1 picker content up (reveal lower profiles / Direct connect).
    pub fn scroll_step1_by(&mut self, delta_y: f32) {
        self.clamp_step1_scroll();
        let max = self.step1_max_scroll();
        self.step1_scroll = (self.step1_scroll + delta_y).clamp(0.0, max);
    }

    /// Current Step1 picker scrollbar geometry, if content overflows (s-977).
    pub(crate) fn step1_scrollbar_geom(
        &self,
    ) -> Option<super::super::metrics::SettingsScrollbarGeom> {
        let viewport = self.step1_scroll_viewport_rect();
        super::super::metrics::settings_scrollbar_geom(
            viewport,
            super::super::worlds::step1_scroll_content_height(self),
            self.step1_scroll,
        )
    }

    /// Begin a Step1 picker scrollbar drag (s-977).
    pub(crate) fn begin_step1_scrollbar_drag(&mut self, py: f32, on_thumb: bool) -> bool {
        let Some(geom) = self.step1_scrollbar_geom() else {
            self.step1_scroll_drag = None;
            return false;
        };
        if geom.travel <= 0.0 {
            self.step1_scroll_drag = None;
            return false;
        }
        let grab = if on_thumb {
            (py - geom.thumb.y).clamp(0.0, geom.thumb.h)
        } else {
            geom.thumb.h * 0.5
        };
        self.step1_scroll_drag = Some(grab);
        self.apply_step1_scrollbar_pointer(py);
        true
    }

    /// Update `step1_scroll` from pointer Y while a drag is active (s-977).
    pub(crate) fn apply_step1_scrollbar_pointer(&mut self, py: f32) -> bool {
        let Some(grab) = self.step1_scroll_drag else {
            return false;
        };
        let Some(geom) = self.step1_scrollbar_geom() else {
            self.step1_scroll_drag = None;
            return false;
        };
        let Some(next) = super::super::metrics::settings_scroll_from_pointer_y(&geom, py, grab)
        else {
            self.step1_scroll_drag = None;
            return false;
        };
        if (next - self.step1_scroll).abs() < 0.01 {
            return false;
        }
        self.step1_scroll = next.clamp(0.0, geom.max_scroll);
        true
    }

    /// End Step1 picker scrollbar drag (s-977).
    pub(crate) fn clear_step1_scrollbar_drag(&mut self) {
        self.step1_scroll_drag = None;
    }

    /// Signed-out Auth form scrollable body viewport (s-978).
    pub fn auth_scroll_viewport_rect(&self) -> Rect {
        auth_scroll_viewport_rect(self)
    }

    /// Max signed-out Auth form scroll for current canvas / mode / mismatch state (s-978).
    pub fn auth_max_scroll(&self) -> f32 {
        let viewport_h = self.auth_scroll_viewport_rect().h;
        (auth_scroll_content_height(self) - viewport_h).max(0.0)
    }

    /// Clamp `auth_scroll` after resize, mode switch, or validation change (s-978).
    pub fn clamp_auth_scroll(&mut self) {
        let max = self.auth_max_scroll();
        self.auth_scroll = self.auth_scroll.clamp(0.0, max);
    }

    /// `delta_y` > 0 scrolls Auth form content up (reveal lower fields / checkboxes).
    pub fn scroll_auth_by(&mut self, delta_y: f32) {
        self.clamp_auth_scroll();
        let max = self.auth_max_scroll();
        self.auth_scroll = (self.auth_scroll + delta_y).clamp(0.0, max);
    }

    /// Scroll the Auth form just enough so the currently focused field/control is visible (s-978).
    pub fn ensure_auth_focus_visible(&mut self) {
        if !self.auth_view_active() {
            return;
        }
        self.clamp_auth_scroll();
        let Some((top, bottom)) = auth_focus_y_range(self) else {
            return;
        };
        let viewport_h = self.auth_scroll_viewport_rect().h;
        if top < self.auth_scroll {
            self.auth_scroll = top;
        } else if bottom > self.auth_scroll + viewport_h {
            self.auth_scroll = (bottom - viewport_h).max(0.0);
        }
        self.clamp_auth_scroll();
    }

    /// Current Auth form scrollbar geometry, if content overflows (s-978).
    pub(crate) fn auth_scrollbar_geom(
        &self,
    ) -> Option<super::super::metrics::SettingsScrollbarGeom> {
        let viewport = self.auth_scroll_viewport_rect();
        super::super::metrics::settings_scrollbar_geom(
            viewport,
            auth_scroll_content_height(self),
            self.auth_scroll,
        )
    }

    /// Begin an Auth form scrollbar drag (s-978).
    pub(crate) fn begin_auth_scrollbar_drag(&mut self, py: f32, on_thumb: bool) -> bool {
        let Some(geom) = self.auth_scrollbar_geom() else {
            self.auth_scroll_drag = None;
            return false;
        };
        if geom.travel <= 0.0 {
            self.auth_scroll_drag = None;
            return false;
        }
        let grab = if on_thumb {
            (py - geom.thumb.y).clamp(0.0, geom.thumb.h)
        } else {
            geom.thumb.h * 0.5
        };
        self.auth_scroll_drag = Some(grab);
        self.apply_auth_scrollbar_pointer(py);
        true
    }

    /// Update `auth_scroll` from pointer Y while a drag is active (s-978).
    pub(crate) fn apply_auth_scrollbar_pointer(&mut self, py: f32) -> bool {
        let Some(grab) = self.auth_scroll_drag else {
            return false;
        };
        let Some(geom) = self.auth_scrollbar_geom() else {
            self.auth_scroll_drag = None;
            return false;
        };
        let Some(next) = super::super::metrics::settings_scroll_from_pointer_y(&geom, py, grab)
        else {
            self.auth_scroll_drag = None;
            return false;
        };
        if (next - self.auth_scroll).abs() < 0.01 {
            return false;
        }
        self.auth_scroll = next.clamp(0.0, geom.max_scroll);
        true
    }

    /// End Auth form scrollbar drag (s-978).
    pub(crate) fn clear_auth_scrollbar_drag(&mut self) {
        self.auth_scroll_drag = None;
    }

    /// Base profile index mapped to `OperatorRecentConnect0` / `OperatorRecentDelete0` (s-977).
    pub fn step1_recent_slot_base(&self) -> usize {
        super::super::worlds::step1_recent_slot_base(self)
    }

    /// How many Participation rows fit in `list_h` (matches `build_main_hub_participation_view`).
    pub fn worlds_catalog_visible_rows(list_h: f32) -> usize {
        let stride = super::super::worlds::PUBLIC_ROW_H + super::super::worlds::PUBLIC_ROW_GAP;
        (((list_h - 16.0) / stride).floor() as usize).clamp(1, 8)
    }

    pub fn worlds_catalog_max_scroll(&self, list_h: f32) -> usize {
        let visible = Self::worlds_catalog_visible_rows(list_h);
        self.room.worlds_rooms.len().saturating_sub(visible)
    }

    /// Public catalog header height above the list (single source for layout/scroll; s-989).
    pub const WORLDS_CATALOG_HEADER_H: f32 = 28.0;
    /// Gap above Join + Join button height (bottom pane pad is [`HOME_PANE_PAD`], not here).
    pub const WORLDS_CATALOG_JOIN_RESERVE: f32 = 8.0 + 36.0;
    /// MainHub chrome above Participation body: status + affiliation + tabs + gap (matches `build_main_hub_view_inner`).
    pub const WORLDS_HUB_CHROME_H: f32 = 100.0;
    /// Narrow MainHub logout strip when the left rail is collapsed.
    pub const WORLDS_NARROW_LOGOUT_STRIP_H: f32 = 36.0;

    /// Participation content box inside the main board (split + [`HOME_PANE_PAD`]).
    fn worlds_participation_content_rect(&self) -> Rect {
        let panel = self.settings_panel_rect();
        let (split, _, main) = home_split_rects(panel);
        let pad = HOME_PANE_PAD;
        let mut y = main.y + pad;
        let mut h = (main.h - pad * 2.0).max(80.0);
        if !split && self.connection.home_logged_in_as.is_some() {
            y += Self::WORLDS_NARROW_LOGOUT_STRIP_H;
            h = (h - Self::WORLDS_NARROW_LOGOUT_STRIP_H).max(80.0);
        }
        Rect::new(main.x + pad, y, (main.w - pad * 2.0).max(1.0), h)
    }

    /// Vertical space reserved by the Home resume banner above the Participation header (s-990).
    fn worlds_resume_banner_h(&self) -> f32 {
        if super::super::worlds::active_resume_room(self).is_some() {
            super::super::worlds::RESUME_CARD_BLOCK_H
        } else {
            0.0
        }
    }

    /// Vertical space reserved by the MainHub federated exhibits section when non-empty (s-1115).
    fn worlds_federated_section_h(&self) -> f32 {
        if self.room.federated_exhibits.is_empty() {
            0.0
        } else {
            super::super::worlds::FED_SECTION_H + super::super::worlds::FED_SECTION_GAP
        }
    }

    /// Participation catalog list height (same offsets as `build_main_hub_participation_view`).
    pub fn worlds_catalog_list_h(&self) -> f32 {
        let content = self.worlds_participation_content_rect();
        let body_h = (content.h - Self::WORLDS_HUB_CHROME_H).max(80.0);
        (body_h
            - self.worlds_resume_banner_h()
            - Self::WORLDS_CATALOG_HEADER_H
            - Self::WORLDS_CATALOG_JOIN_RESERVE
            - self.worlds_federated_section_h())
        .max(72.0)
    }

    pub fn worlds_catalog_list_rect(&self) -> Rect {
        let content = self.worlds_participation_content_rect();
        let body_y = content.y + Self::WORLDS_HUB_CHROME_H;
        let list_y = body_y + self.worlds_resume_banner_h() + Self::WORLDS_CATALOG_HEADER_H;
        Rect::new(content.x, list_y, content.w, self.worlds_catalog_list_h())
    }

    /// Organizing "My worlds" window size (matches `MAIN_MY_WORLD_ROW_IDS`).
    pub const WORLDS_ORGANIZING_VISIBLE_ROWS: usize = 8;

    pub fn worlds_organizing_max_scroll(&self) -> usize {
        self.room
            .worlds_rooms
            .len()
            .saturating_sub(Self::WORLDS_ORGANIZING_VISIBLE_ROWS)
    }

    /// Active catalog max scroll for the current MainHub tab.
    pub fn worlds_active_catalog_max_scroll(&self) -> usize {
        if self.main_hub_tab == MainHubTab::Organizing && self.server_operator {
            self.worlds_organizing_max_scroll()
        } else {
            self.worlds_catalog_max_scroll(self.worlds_catalog_list_h())
        }
    }

    pub fn clamp_worlds_catalog_scroll(&mut self) {
        let max = self.worlds_active_catalog_max_scroll();
        if self.room.worlds_catalog_scroll > max {
            self.room.worlds_catalog_scroll = max;
        }
    }

    /// Scroll catalog by room rows (`delta_rows` > 0 -> later rooms).
    pub fn scroll_worlds_catalog_by(&mut self, delta_rows: i32) {
        let max = self.worlds_active_catalog_max_scroll() as i32;
        let next = (self.room.worlds_catalog_scroll as i32 + delta_rows).clamp(0, max);
        self.room.worlds_catalog_scroll = next as usize;
    }

    /// Accumulate wheel/trackpad pixels; step one row per ~40px.
    pub fn scroll_worlds_catalog_pixels(&mut self, delta_y: f32) -> bool {
        const STEP_PX: f32 = 40.0;
        self.room.worlds_catalog_scroll_accum += delta_y;
        let mut stepped = false;
        while self.room.worlds_catalog_scroll_accum >= STEP_PX {
            self.room.worlds_catalog_scroll_accum -= STEP_PX;
            let before = self.room.worlds_catalog_scroll;
            self.scroll_worlds_catalog_by(1);
            stepped |= self.room.worlds_catalog_scroll != before;
            if self.room.worlds_catalog_scroll == before {
                self.room.worlds_catalog_scroll_accum = 0.0;
                break;
            }
        }
        while self.room.worlds_catalog_scroll_accum <= -STEP_PX {
            self.room.worlds_catalog_scroll_accum += STEP_PX;
            let before = self.room.worlds_catalog_scroll;
            self.scroll_worlds_catalog_by(-1);
            stepped |= self.room.worlds_catalog_scroll != before;
            if self.room.worlds_catalog_scroll == before {
                self.room.worlds_catalog_scroll_accum = 0.0;
                break;
            }
        }
        stepped
    }
}
