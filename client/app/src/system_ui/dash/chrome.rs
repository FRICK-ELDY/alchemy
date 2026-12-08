//! Dash chrome + session-enter overlay paint (x00ff / x011a / ui-core chrome path).
//!
//! Guarantees: Room-tab heal stays single-site inside build_chrome_view;
//! top/bottom bars + tab strip built via [`alchemy_ui_core::UiBuilder`] + Theme;
//! Step1/Sign in locked strip is the common 5 tabs (x0143);
//! Session Enter overlay remains AdaptedViewBuilder absolute layout.
//! Non-guarantees: full chrome art redesign; mic MSDF mapping.

use alchemy_ui_core::{
    ButtonVariant, NodeKey, PanelSize, TabItem, TabState, TextColor, TextSize, Theme, UiBuilder,
    UiFrame,
};
use alchemy_ui_text::DefaultShaper;

use super::super::paint::{append_adapted_layout, AdaptedLayout, AdaptedViewBuilder};
use super::super::ui_bridge::{
    adapted_from_ui_frame, apply_host_interaction, offset_adapted_layout, NodeWidgetMap,
};
use super::*;

fn widget_key(id: WidgetId) -> NodeKey {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    NodeKey::new((h.finish() as u32) | 1)
}

pub(crate) fn build_chrome_view(out: &mut AdaptedLayout, state: &mut DashState) {
    if !state.open {
        out.clear();
        return;
    }
    if state.tab == DashTab::Room && !state.room_tab_allowed() {
        state.tab = DashTab::Home;
        state.room_sub_tab = RoomSubTab::Settings;
    }

    let w = state.canvas_w.max(1.0);
    let h = state.canvas_h.max(1.0);
    let float_bars = state.shell.float_chrome_bars();
    let show_bottom_tabs = state.shell.shows_bottom_tabs();
    let tabs_locked = state.shell.locks_nav_tabs();
    let edge_dp = if float_bars { CHROME_EDGE } else { 0.0 };
    let bar_w = (w - 2.0 * edge_dp).max(1.0);

    let mut shaper = DefaultShaper::default();
    let mut map = NodeWidgetMap::new();

    // Scene dim / opaque shell behind floating chrome.
    {
        let mut backdrop = AdaptedLayout::default();
        {
            let mut view = AdaptedViewBuilder::new(&mut backdrop);
            let canvas = Rect::new(0.0, 0.0, w, h);
            if float_bars {
                view.push_rect(canvas, STEP1_SCENE_DIM);
            } else {
                view.push_rect(canvas, BG);
            }
        }
        *out = backdrop;
    }

    // Top chrome bar at y = edge_dp (absolute; avoids column stack drift).
    {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let panel = PanelSize::new(bar_w, TOP_H);
        {
            let mut ui = UiBuilder::begin(&mut frame, panel, 0, &mut shaper);
            ui.bar(NodeKey::new(20)).height(TOP_H).pad_x(3).show(|ui| {
                ui.row(NodeKey::new(21)).gap(3).items_center().show(|ui| {
                    if let Some(name) = state.home_logged_in_as.as_ref() {
                        ui.text(NodeKey::new(22), name.clone())
                            .size(TextSize::Sm)
                            .color(TextColor::Content)
                            .show();
                        let nk = widget_key(WidgetId::ChromeLogout);
                        map.bind(nk, WidgetId::ChromeLogout);
                        ui.button_ex(nk, "Logout", ButtonVariant::Danger);
                    } else {
                        let nk = widget_key(WidgetId::ChromeLoginRegister);
                        map.bind(nk, WidgetId::ChromeLoginRegister);
                        ui.button_ex(nk, "Login / Register", ButtonVariant::Primary);
                    }
                    // One mic slot (x0152 Phase 2): mic when SelfMicState is live (Ready /
                    // Transmitting = 送信中 once gate is open); mic_off for Muted / Unavailable.
                    // Both ids toggle the same microphone; the id only follows the painted icon.
                    let mic = if state.voice.self_mic.is_live() {
                        ("mic", WidgetId::Mic)
                    } else {
                        ("mic_off", WidgetId::MicOff)
                    };
                    for (name, id) in [
                        mic,
                        ("volume_up", WidgetId::Volume),
                        ("hearing", WidgetId::Hearing),
                    ] {
                        let nk = widget_key(id);
                        map.bind(nk, id);
                        ui.icon_button(nk, name);
                    }
                });
                ui.text(NodeKey::new(30), state.time_label.clone())
                    .size(TextSize::Base)
                    .color(TextColor::Content)
                    .show();
                ui.text(NodeKey::new(31), state.fps_label.clone())
                    .size(TextSize::Base)
                    .color(TextColor::Muted)
                    .show();
            });
        }
        apply_host_interaction(&mut frame, &map, state.hover, state.pressed);
        let mut top = AdaptedLayout::default();
        adapted_from_ui_frame(&frame, &map, &mut top);
        offset_adapted_layout(&mut top, edge_dp, edge_dp);
        recenter_chrome_clock_and_fps(&mut top, w, edge_dp, &state.time_label, &state.fps_label);
        append_adapted_layout(out, &top);
    }

    if show_bottom_tabs {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let panel = PanelSize::new(bar_w, BOTTOM_H);
        let tabs = [
            (
                WidgetId::TabHome,
                "home",
                FacetId::Home.label(),
                DashTab::Home,
            ),
            (
                WidgetId::TabInventory,
                "inventory_2",
                FacetId::Inventory.label(),
                DashTab::Inventory,
            ),
            (
                WidgetId::TabRoom,
                "public",
                FacetId::Room.label(),
                DashTab::Room,
            ),
            (
                WidgetId::TabSettings,
                "settings",
                FacetId::Settings.label(),
                DashTab::Settings,
            ),
            (
                WidgetId::TabExit,
                "power",
                FacetId::Exit.label(),
                DashTab::Exit,
            ),
        ];
        let mut items = Vec::with_capacity(5);
        for (id, icon, label, tab) in tabs {
            let nk = widget_key(id);
            map.bind(nk, id);
            let st = if tabs_locked && id != WidgetId::TabExit {
                TabState::Locked
            } else if state.tab == tab {
                TabState::Active
            } else {
                TabState::Idle
            };
            items.push(TabItem {
                key: nk,
                icon,
                label,
                state: st,
            });
        }
        {
            let mut ui = UiBuilder::begin(&mut frame, panel, 0, &mut shaper);
            ui.bar(NodeKey::new(50))
                .height(BOTTOM_H)
                .pad_x(1)
                .show(|ui| {
                    ui.tab_strip(NodeKey::new(51), &items);
                });
        }
        apply_host_interaction(&mut frame, &map, state.hover, state.pressed);
        let mut bottom = AdaptedLayout::default();
        adapted_from_ui_frame(&frame, &map, &mut bottom);
        let bottom_y = h - edge_dp - BOTTOM_H;
        offset_adapted_layout(&mut bottom, edge_dp, bottom_y);
        append_adapted_layout(out, &bottom);
    }

    if state.session_enter_active {
        let mut enter = AdaptedLayout::default();
        {
            let mut view = AdaptedViewBuilder::new(&mut enter);
            push_session_enter_overlay(&mut view, state, w, h);
        }
        append_adapted_layout(out, &enter);
    }
}

/// Place clock on canvas center and FPS against the floating bar's right inset (x0141).
fn recenter_chrome_clock_and_fps(
    chrome: &mut AdaptedLayout,
    canvas_w: f32,
    edge: f32,
    time_label: &str,
    fps_label: &str,
) {
    let bar_right = canvas_w - edge - 12.0;
    let mut time_idx = None;
    let mut fps_idx = None;
    for (i, meta) in chrome.meta.iter().enumerate() {
        if let Some(label) = &meta.label {
            if label.text.as_str() == time_label {
                time_idx = Some(i);
            } else if label.text.as_str() == fps_label {
                fps_idx = Some(i);
            }
        }
    }
    if let Some(i) = fps_idx {
        let w = chrome.paint.prims[i].rect[2];
        chrome.paint.prims[i].rect[0] = bar_right - w;
    }
    if let Some(i) = time_idx {
        let w = chrome.paint.prims[i].rect[2];
        let mut x = (canvas_w - w) * 0.5;
        let left_end = chrome
            .hits
            .iter()
            .filter(|h| {
                matches!(
                    h.widget,
                    WidgetId::Mic
                        | WidgetId::MicOff
                        | WidgetId::Volume
                        | WidgetId::Hearing
                        | WidgetId::ChromeLogout
                        | WidgetId::ChromeLoginRegister
                )
            })
            .map(|h| h.rect[0] + h.rect[2])
            .fold(edge + 12.0, f32::max);
        x = x.max(left_end + 16.0);
        if let Some(fi) = fps_idx {
            let fps_x = chrome.paint.prims[fi].rect[0];
            x = x.min(fps_x - 12.0 - w);
        }
        chrome.paint.prims[i].rect[0] = x;
    }
}

/// Modal covering Create/Join/Host until first host frame (or Cancel).
fn push_session_enter_overlay(
    view: &mut AdaptedViewBuilder<'_>,
    state: &DashState,
    w: f32,
    h: f32,
) {
    view.push_rect(
        Rect::new(0.0, 0.0, w, h),
        Color::rgba(0.02, 0.03, 0.05, 0.88),
    );
    view.register_hit(WidgetId::SessionEnterBlocker, Rect::new(0.0, 0.0, w, h));

    let pw = (w * 0.62).clamp(360.0, 640.0);
    let ph = (h * 0.55).clamp(260.0, 420.0);
    let px = (w - pw) * 0.5;
    let py = (h - ph) * 0.42;
    let panel = Rect::new(px, py, pw, ph);
    view.push_card(panel, CARD);

    let pad = 20.0;
    view.push_label(
        Rect::new(px + pad, py + 16.0, pw - pad * 2.0, 24.0),
        if state.session_enter_title.is_empty() {
            "Entering world..."
        } else {
            state.session_enter_title.as_str()
        },
        TEXT,
        1.6,
    );
    view.push_label(
        Rect::new(px + pad, py + 44.0, pw - pad * 2.0, 16.0),
        format!("room {}", state.home_room_id),
        MUTED,
        1.0,
    );

    let track = Rect::new(px + pad, py + 78.0, pw - pad * 2.0, 14.0);
    view.push_rect(track, Color::rgba(0.08, 0.09, 0.12, 1.0));
    let progress = state.session_enter_progress.clamp(0.0, 1.0);
    if progress > 0.0 {
        let fill_w = (track.w * progress).max(2.0);
        view.push_rect(
            Rect::new(track.x, track.y, fill_w, track.h),
            Color::rgba(0.40, 0.55, 0.95, 1.0),
        );
    }
    view.push_label(
        Rect::new(px + pad, py + 98.0, pw - pad * 2.0, 14.0),
        format!(
            "{:.0}%",
            state.session_enter_progress.clamp(0.0, 1.0) * 100.0
        ),
        MUTED,
        0.95,
    );

    let log_top = py + 122.0;
    let log_h = ph - 122.0 - 56.0;
    view.push_rect(
        Rect::new(px + pad, log_top, pw - pad * 2.0, log_h),
        Color::rgba(0.07, 0.08, 0.10, 1.0),
    );
    let mut ly = log_top + 8.0;
    let line_h = 16.0;
    let max_lines = ((log_h - 12.0) / line_h).floor() as usize;
    let start = state
        .session_enter_logs
        .len()
        .saturating_sub(max_lines.max(1));
    for line in state.session_enter_logs.iter().skip(start) {
        view.push_label(
            Rect::new(px + pad + 8.0, ly, pw - pad * 2.0 - 16.0, line_h),
            line.clone(),
            MUTED,
            0.95,
        );
        ly += line_h;
    }

    let cancel = Rect::new(px + pad, py + ph - 44.0, 140.0, 32.0);
    view.push_control(
        cancel,
        state.interact(WidgetId::SessionEnterCancel, BTN_DANGER),
    );
    view.push_label(
        Rect::new(cancel.x + 18.0, cancel.y + 8.0, 104.0, 16.0),
        "Cancel",
        TEXT,
        1.1,
    );
    view.register_hit(WidgetId::SessionEnterCancel, cancel);
}
