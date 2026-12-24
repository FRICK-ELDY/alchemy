//! Shared page-level scroll state for Room, Inventory, Home (signed-in / Create),
//! Voice Report modal, and ToS re-consent modal (s-979).
//!
//! Guarantees: scroll offset is always clamped to `[0, max_scroll]`; scrollbar geometry
//! matches the active page's viewport and content height; track jump and thumb drag
//! move only the active page's `page_scroll`.
//! Non-guarantees: Settings (`settings_scroll`) and signed-out Auth (`auth_scroll`) keep
//! their dedicated scroll paths in `scroll.rs`.

use super::super::home::{create_scroll_metrics, home_signed_in_scroll_metrics};
use super::super::inventory::{inventory_scroll_content_height, inventory_scroll_viewport_rect};
use super::super::metrics::{settings_scrollbar_geom, SettingsScrollbarGeom};
use super::super::report::report_scroll_metrics;
use super::super::room::{room_scroll_content_height, room_scroll_viewport_rect};
use super::super::tos::tos_scroll_metrics;
use super::super::{page_overlay_kind, PageOverlayKind};
use super::DashState;
use crate::system_ui::layout::Rect;

impl DashState {
    /// Active `(viewport, content_height)` for pages using the shared `page_scroll` (s-979).
    pub(crate) fn page_scroll_metrics(&self) -> Option<(Rect, f32)> {
        if !self.open || self.modal_overlay_blocks_background() {
            return None;
        }
        match page_overlay_kind(self)? {
            PageOverlayKind::Room => Some((
                room_scroll_viewport_rect(self),
                room_scroll_content_height(self),
            )),
            PageOverlayKind::Inventory => Some((
                inventory_scroll_viewport_rect(self),
                inventory_scroll_content_height(self),
            )),
            PageOverlayKind::Home { .. } => {
                if self.room.home_create_open {
                    Some(create_scroll_metrics(self))
                } else {
                    home_signed_in_scroll_metrics(self)
                }
            }
            PageOverlayKind::VoiceReport => report_scroll_metrics(self),
            PageOverlayKind::TosReconsent => tos_scroll_metrics(self),
            PageOverlayKind::Settings
            | PageOverlayKind::Step1Operator
            | PageOverlayKind::Step1FederationStub
            | PageOverlayKind::MainHub
            | PageOverlayKind::Exit
            | PageOverlayKind::GatewayPrefs => None,
        }
    }

    /// True when a full-screen blocking modal overlay (`SessionEnter` / `GatewayPrefs` / `FederationVisitConfirm`) covers the page.
    pub(crate) fn modal_overlay_blocks_background(&self) -> bool {
        self.room.session_enter_active
            || self.gateway_prefs_open
            || self.room.federation_visit_confirm.is_some()
    }

    /// Maximum scroll offset for the active shared-scroll page.
    pub(crate) fn page_max_scroll(&self) -> f32 {
        let Some((vp, ch)) = self.page_scroll_metrics() else {
            return 0.0;
        };
        (ch - vp.h).max(0.0)
    }

    /// Clamp `page_scroll` after viewport resize or content changes.
    pub(crate) fn clamp_page_scroll(&mut self) {
        let max = self.page_max_scroll();
        if self.page_scroll > max {
            self.page_scroll = max;
        }
        if self.page_scroll < 0.0 {
            self.page_scroll = 0.0;
        }
    }

    /// Reset `page_scroll` and any active drag when switching pages or steps.
    pub(crate) fn reset_page_scroll(&mut self) {
        self.page_scroll = 0.0;
        self.page_scroll_drag = None;
    }

    /// Scroll the active shared-scroll page by `delta_px` (positive = down).
    /// Returns `true` when the scroll offset changed.
    pub(crate) fn scroll_page_by(&mut self, delta_px: f32) -> bool {
        let max = self.page_max_scroll();
        let next = (self.page_scroll + delta_px).clamp(0.0, max);
        if (next - self.page_scroll).abs() > 0.01 {
            self.page_scroll = next;
            true
        } else {
            false
        }
    }

    /// Scrollbar geometry for the active shared-scroll page, if it overflows.
    pub(crate) fn page_scrollbar_geom(&self) -> Option<SettingsScrollbarGeom> {
        let (vp, ch) = self.page_scroll_metrics()?;
        settings_scrollbar_geom(vp, ch, self.page_scroll)
    }

    /// Begin dragging the shared page scrollbar thumb at cursor `y`.
    pub(crate) fn begin_page_scrollbar_drag(&mut self, y: f32) -> bool {
        let Some(bar) = self.page_scrollbar_geom() else {
            return false;
        };
        self.page_scroll_drag = Some((y - bar.thumb.y).clamp(0.0, bar.thumb.h));
        true
    }

    /// Jump shared `page_scroll` so the thumb centers on `y` and start dragging.
    pub(crate) fn jump_page_scrollbar_to(&mut self, y: f32) -> bool {
        let Some(bar) = self.page_scrollbar_geom() else {
            return false;
        };
        let grab = bar.thumb.h * 0.5;
        self.page_scroll_drag = Some(grab);
        self.apply_page_scrollbar_drag(y)
    }

    /// Apply pointer movement `y` during a shared page scrollbar drag.
    pub(crate) fn apply_page_scrollbar_drag(&mut self, y: f32) -> bool {
        let Some(grab) = self.page_scroll_drag else {
            return false;
        };
        let Some(bar) = self.page_scrollbar_geom() else {
            self.page_scroll_drag = None;
            return false;
        };
        let travel = (bar.track.h - bar.thumb.h).max(1.0);
        let ratio = ((y - grab - bar.track.y) / travel).clamp(0.0, 1.0);
        let next = ratio * self.page_max_scroll();
        if (next - self.page_scroll).abs() > 0.01 {
            self.page_scroll = next;
            true
        } else {
            false
        }
    }

    /// End any in-flight shared page scrollbar drag.
    pub(crate) fn clear_page_scrollbar_drag(&mut self) {
        self.page_scroll_drag = None;
    }
}
