//! Click dispatch: hit-test, cross-cutting preamble, then per-screen handlers.
//!
//! Guarantees: page body wins over chrome on overlap, except while the mic-mode menu is open
//! (popup MicMode rows / full-canvas dismiss beat page+chrome — clicking the mic again closes
//! via dismiss); Volume etc. wait until the menu closes; a navigation press behind the Report
//! dialog dismisses it instead of navigating. Non-guarantees: no network; effects are returned
//! as `UiAction`.

use super::*;

mod home;
mod nav;
mod settings;
mod step1;
mod voice_report;
mod worlds;

type ClickHandler = fn(&mut SystemUi, WidgetId) -> Option<UiAction>;

/// Tried in order; the first handler that recognizes the widget wins.
const CLICK_HANDLERS: [ClickHandler; 6] = [
    SystemUi::click_nav,
    SystemUi::click_voice_report,
    SystemUi::click_worlds,
    SystemUi::click_step1,
    SystemUi::click_settings,
    SystemUi::click_home,
];

impl SystemUi {
    /// Hit-test Dash chrome / page / popup and return `(WidgetId, [x, y, w, h])` in canvas px (#556).
    pub fn hit_test_with_rect(&self, px: f32, py: f32) -> Option<(WidgetId, [f32; 4])> {
        // Page body wins over chrome when both hit; enter modal clears page_view
        // and registers last on chrome so Cancel/blocker win in reverse order.
        let hit_in = |hits: &[paint::AdaptedHit]| {
            hits.iter()
                .rev()
                .find(|hit| {
                    let [x, y, w, h] = hit.rect;
                    px >= x && py >= y && px < x + w && py < y + h
                })
                .map(|hit| (hit.widget, hit.rect))
        };
        // Mic-mode popup (packed after page). Full-canvas dismiss covers MicModeOpen / Volume.
        if self.state.mic_mode_menu_open {
            if let Some(pair) = hit_in(&self.popup_view.hits).filter(|(id, _)| {
                matches!(
                    id,
                    WidgetId::MicModeMute
                        | WidgetId::MicModeNormal
                        | WidgetId::MicModeStub
                        | WidgetId::MicModeMenuDismiss
                )
            }) {
                return Some(pair);
            }
        }
        hit_in(&self.page_view.hits).or_else(|| hit_in(&self.chrome_view.hits))
    }

    pub(super) fn hit_test(&self, px: f32, py: f32) -> Option<WidgetId> {
        self.hit_test_with_rect(px, py).map(|(id, _)| id)
    }

    /// Dispatch a known widget click directly (used by keyboard activation; s-978).
    pub(super) fn dispatch_widget_click(&mut self, hit: WidgetId) -> UiAction {
        for handler in CLICK_HANDLERS {
            if let Some(action) = handler(self, hit) {
                return action;
            }
        }
        UiAction::None
    }

    pub fn on_click(&mut self, px: f32, py: f32) -> UiAction {
        if !self.state.open {
            return UiAction::None;
        }
        let Some(hit) = self.hit_test(px, py) else {
            return UiAction::None;
        };
        if let Some(level) = access_level_from_widget(hit) {
            self.state.room.home_access_level = level;
            self.mark_dash_form_dirty();
            self.rebuild();
            return UiAction::None;
        }
        if let Some(rating) = rating_from_widget(hit) {
            // x0148: UI gate only — a minor cannot pick an adult band (world 403s regardless).
            if self.state.content_rating_picker_visible()
                && rating.allowed_for(self.state.room.viewer_age_tier)
            {
                self.state.room.home_content_rating = rating;
                self.mark_dash_form_dirty();
                self.rebuild();
            }
            return UiAction::None;
        }
        // The report dialog covers the page: a navigation press dismisses it rather than changing
        // the tab hidden behind it (a second press then navigates, Exit included).
        if self.state.report.modal.is_some()
            && matches!(
                hit,
                WidgetId::TabHome
                    | WidgetId::TabInventory
                    | WidgetId::TabRoom
                    | WidgetId::TabSettings
                    | WidgetId::TabWorlds
                    | WidgetId::TabExit
            )
        {
            return UiAction::Report(ReportOp::Close);
        }
        // Settings / Organizing scrollbars need pointer Y. Desktop/XR fire `on_click`
        // on press right after `on_pointer`; if pointer already began a Track/Thumb
        // drag, leave it alive for move / release instead of clearing here.
        if matches!(
            hit,
            WidgetId::SettingsScrollTrack | WidgetId::SettingsScrollThumb
        ) {
            if hit == WidgetId::SettingsScrollTrack && self.state.settings_scroll_drag.is_none() {
                // Click-only path (tests that never drive primary `on_pointer`).
                let _ = self.state.begin_settings_scrollbar_drag(py, false);
                self.state.clear_settings_scrollbar_drag();
                self.rebuild();
            }
            return UiAction::None;
        }
        if matches!(
            hit,
            WidgetId::OrganizingScrollTrack | WidgetId::OrganizingScrollThumb
        ) {
            if hit == WidgetId::OrganizingScrollTrack && self.state.organizing_scroll_drag.is_none()
            {
                let _ = self.state.begin_organizing_scrollbar_drag(py, false);
                self.state.clear_organizing_scrollbar_drag();
                self.rebuild();
            }
            return UiAction::None;
        }
        if matches!(hit, WidgetId::Step1ScrollTrack | WidgetId::Step1ScrollThumb) {
            if hit == WidgetId::Step1ScrollTrack && self.state.step1_scroll_drag.is_none() {
                let _ = self.state.begin_step1_scrollbar_drag(py, false);
                self.state.clear_step1_scrollbar_drag();
                self.rebuild();
            }
            return UiAction::None;
        }
        if matches!(hit, WidgetId::AuthScrollTrack | WidgetId::AuthScrollThumb) {
            if hit == WidgetId::AuthScrollTrack && self.state.auth_scroll_drag.is_none() {
                let _ = self.state.begin_auth_scrollbar_drag(py, false);
                self.state.clear_auth_scrollbar_drag();
                self.rebuild();
            }
            return UiAction::None;
        }
        for handler in CLICK_HANDLERS {
            if let Some(action) = handler(self, hit) {
                return action;
            }
        }
        // `HomeAccess*` / `HomeRating*` are consumed by the preamble above
        // (`access_level_from_widget` / `rating_from_widget`); a press that those helpers reject
        // (e.g. a minor on an adult band) intentionally lands here as a no-op.
        // `SyncBadge` is retired from top chrome (x0140); kept only so the id stays valid.
        // `Hearing` is handled in `voice_report` (Safe Mode).
        if matches!(hit, WidgetId::SyncBadge | WidgetId::SettingsPlaceholder) {
            log::info!("system_ui stub click");
        }
        UiAction::None
    }
}
