//! `SystemUi` behavior tests, split by screen. Shared hit / label helpers live here.

mod affiliation;
mod auth_form;
mod catalog_preview;
mod catalog_thumbnails;
mod chrome;
mod click_coverage;
mod connection_status;
mod create;
mod federation_exhibits;
mod gateway_language;
mod gateway_preferences;
mod home_destinations;
mod home_resume;
mod keyboard_ime;
mod layout;
mod nav;
mod report;
mod responsive_auth;
mod responsive_dash;
mod settings;
mod step1;
mod step1_picker;
mod sync;
mod uix_phase_b;
mod voice;
mod welcome;

use super::*;
use crate::prefs::content_rating::AgeTier;
use crate::spatial_lens::InteractionLaserConfig;
use crate::system_ui::layout::Rect;
use crate::system_ui::paint::AdaptedLayout;

fn page_hit_rect(ui: &SystemUi, id: WidgetId) -> Option<Rect> {
    ui.page_overlay()?
        .hits
        .iter()
        .find(|hit| hit.widget == id)
        .map(|hit| {
            let [x, y, w, h] = hit.rect;
            Rect::new(x, y, w, h)
        })
}

fn page_has_hit(ui: &SystemUi, id: WidgetId) -> bool {
    page_hit_rect(ui, id).is_some()
}

/// Scroll Settings from the top in wheel-sized steps until `id` has a hit (the Safety block
/// of x0154 lengthens the page, so "scrolled to the very bottom" no longer shows every row).
fn scroll_settings_until_hit(ui: &mut SystemUi, id: WidgetId) {
    ui.state.scroll_settings_by(-ui.state.settings_max_scroll());
    ui.rebuild();
    while ui.state.settings_scroll < ui.state.settings_max_scroll() {
        let visible = ui
            .settings_overlay()
            .is_some_and(|v| v.hits.iter().any(|hit| hit.widget == id));
        if visible {
            return;
        }
        ui.state.scroll_settings_by(48.0);
        ui.rebuild();
    }
}

fn chrome_has_hit(ui: &SystemUi, id: WidgetId) -> bool {
    let in_layout = |layout: &AdaptedLayout| layout.hits.iter().any(|hit| hit.widget == id);
    ui.chrome_overlay().is_some_and(in_layout) || ui.popup_overlay().is_some_and(in_layout)
}

fn chrome_hit_rect(ui: &SystemUi, id: WidgetId) -> Option<Rect> {
    let from = |layout: &AdaptedLayout| {
        layout.hits.iter().find(|hit| hit.widget == id).map(|hit| {
            let [x, y, w, h] = hit.rect;
            Rect::new(x, y, w, h)
        })
    };
    ui.chrome_overlay()
        .and_then(from)
        .or_else(|| ui.popup_overlay().and_then(from))
}

fn chrome_label_contains(ui: &SystemUi, needle: &str) -> bool {
    ui.chrome_overlay()
        .map(|c| {
            c.meta.iter().any(|m| {
                m.label
                    .as_ref()
                    .is_some_and(|l| l.text.as_str().contains(needle))
            })
        })
        .unwrap_or(false)
}

fn page_label_contains(ui: &SystemUi, needle: &str) -> bool {
    ui.page_overlay().is_some_and(|p| {
        p.meta.iter().any(|m| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str().contains(needle))
        })
    })
}

fn hit_rect(ui: &SystemUi, id: WidgetId) -> [f32; 4] {
    ui.page_overlay()
        .expect("page overlay")
        .hits
        .iter()
        .find(|h| h.widget == id)
        .unwrap_or_else(|| panic!("{id:?} hit"))
        .rect
}

fn assert_overlay_hits_match_paint(ui: &SystemUi, label: &str) {
    let overlay = ui
        .page_overlay()
        .unwrap_or_else(|| panic!("{label} overlay"));
    assert!(!overlay.hits.is_empty(), "{label} hits empty");
    for hit in &overlay.hits {
        assert!(
            overlay.paint.prims.iter().any(|prim| prim.rect == hit.rect),
            "{label} hit {:?} {:?}",
            hit.widget,
            hit.rect
        );
    }
}

fn assert_chrome_punct_folded(s: &str) {
    assert!(
        !s.contains('…') && !s.contains('—') && !s.contains('–'),
        "typographic punct must be folded: {s:?}"
    );
}

fn register_ui() -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.connection.home_mode = HomeMode::Register;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    ui
}
