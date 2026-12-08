//! Dash chrome + session-enter overlay paint (x00ff / x011a / ui-core chrome path).
//!
//! Guarantees: Room-tab heal stays single-site inside build_chrome_view;
//! top/bottom bars + tab strip built via [`alchemy_ui_core::UiBuilder`] + Theme;
//! voice cluster (mic mode / meter / speaker) + Safe Mode shield + Settings gear
//! (top-right, icon-only) via AdaptedViewBuilder;
//! mic-mode dropdown paints into a chrome **popup** layer (packed after page so the center
//! board does not occlude it); Step1/Sign in locked strip is Home/Inventory/Room/Exit
//! (Settings lives on the top bar; locked = muted, no hit);
//! Session Enter overlay remains AdaptedViewBuilder absolute layout.
//! Non-guarantees: Whisper/Shout/Broadcast range; noise-gate drag.

use alchemy_ui_core::{
    ButtonVariant, NodeKey, PanelSize, TabItem, TabState, TextColor, TextSize, Theme, UiBuilder,
    UiFrame,
};
use alchemy_ui_text::DefaultShaper;

use super::super::paint::{append_adapted_layout, AdaptedLayout, AdaptedViewBuilder};
use super::super::ui_bridge::{
    adapted_from_ui_frame, apply_host_interaction, offset_adapted_layout, NodeWidgetMap,
};
use super::super::voice_ui::MicVoiceMode;
use super::*;

fn widget_key(id: WidgetId) -> NodeKey {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    NodeKey::new((h.finish() as u32) | 1)
}

const ICON_SIDE: f32 = 28.0;
const METER_W: f32 = 88.0;
const METER_H: f32 = 14.0;
const MENU_ROW_H: f32 = 30.0;
const MENU_W: f32 = 168.0;

/// Build top/bottom chrome into `out`. Mic-mode dropdown (and future chrome popups) go to
/// `popup` so pack can draw them **after** the page board (page would occlude chrome-only paint).
pub(crate) fn build_chrome_view(
    out: &mut AdaptedLayout,
    popup: &mut AdaptedLayout,
    state: &mut DashState,
) {
    popup.clear();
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

    // Top chrome bar: login + clock/fps via UiBuilder; voice + shield + Settings absolute.
    // Mic-mode menu is painted after bottom tabs so dismiss/rows win reverse hit order.
    let mic_menu_anchor_x;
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

        let login_right = top
            .hits
            .iter()
            .filter(|h| {
                matches!(
                    h.widget,
                    WidgetId::ChromeLogout | WidgetId::ChromeLoginRegister
                )
            })
            .map(|h| h.rect[0] + h.rect[2])
            .fold(edge_dp + 12.0, f32::max);

        let mut voice = AdaptedLayout::default();
        {
            let mut view = AdaptedViewBuilder::new(&mut voice);
            mic_menu_anchor_x = paint_voice_cluster(&mut view, state, login_right + 8.0, edge_dp);
            place_top_right_chrome_and_recenter_clock(
                &mut top,
                &mut view,
                state,
                w,
                edge_dp,
                login_right,
            );
        }
        append_adapted_layout(&mut top, &voice);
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
                WidgetId::TabExit,
                "power",
                FacetId::Exit.label(),
                DashTab::Exit,
            ),
        ];
        let mut items = Vec::with_capacity(4);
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

    if state.mic_mode_menu_open {
        // Popup layer (packed after page): dismiss/rows must not sit under the center board.
        let mut view = AdaptedViewBuilder::new(popup);
        paint_mic_mode_menu(&mut view, state, mic_menu_anchor_x, edge_dp, w, h);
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

fn mode_tint(mode: MicVoiceMode) -> Color {
    match mode {
        MicVoiceMode::Mute => Color::rgba(0.92, 0.28, 0.28, 1.0),
        MicVoiceMode::Whisper => Color::rgba(0.72, 0.45, 0.95, 1.0),
        MicVoiceMode::Normal => Color::rgba(0.35, 0.85, 0.45, 1.0),
        MicVoiceMode::Shout => Color::rgba(0.95, 0.82, 0.28, 1.0),
        MicVoiceMode::Broadcast => Color::rgba(0.45, 0.78, 0.98, 1.0),
    }
}

/// Mic mode button + level meter + speaker. Returns the mic button x (menu anchor).
fn paint_voice_cluster(
    view: &mut AdaptedViewBuilder<'_>,
    state: &DashState,
    start_x: f32,
    edge_dp: f32,
) -> f32 {
    let y = edge_dp + (TOP_H - ICON_SIDE) * 0.5;
    let mut x = start_x;
    let mode = MicVoiceMode::from_mic_muted(state.voice.mic_muted);

    let mic = Rect::new(x, y, ICON_SIDE, ICON_SIDE);
    view.push_icon_colored(mic, mode.icon(), mode_tint(mode));
    view.register_hit(WidgetId::MicModeOpen, mic);
    let mic_x = x;
    x += ICON_SIDE + 6.0;

    let meter = Rect::new(x, y + (ICON_SIDE - METER_H) * 0.5, METER_W, METER_H);
    paint_level_meter(
        view,
        meter,
        state.voice.input_level_pct,
        state.voice.gate_mark_pct,
    );
    x += METER_W + 6.0;

    let speaker = Rect::new(x, y, ICON_SIDE, ICON_SIDE);
    view.push_icon_colored(speaker, "volume_up", TEXT);
    view.register_hit(WidgetId::Volume, speaker);

    mic_x
}

fn paint_level_meter(view: &mut AdaptedViewBuilder<'_>, meter: Rect, level_pct: u8, gate_pct: u8) {
    // Dark green capsule track + bright fill + gate mark (visual only).
    view.push_rect(meter, Color::rgba(0.08, 0.18, 0.10, 0.95));
    let fill_w = meter.w * (f32::from(level_pct) / 100.0).clamp(0.0, 1.0);
    if fill_w > 0.5 {
        view.push_rect(
            Rect::new(meter.x, meter.y, fill_w, meter.h),
            Color::rgba(0.22, 0.55, 0.28, 0.95),
        );
    }
    // Center hairline.
    view.push_rect(
        Rect::new(meter.x, meter.y + meter.h * 0.5 - 0.5, meter.w, 1.0),
        Color::rgba(0.35, 0.85, 0.45, 0.85),
    );
    let gate_x = meter.x + meter.w * (f32::from(gate_pct.min(100)) / 100.0);
    view.push_rect(
        Rect::new(gate_x - 0.75, meter.y, 1.5, meter.h),
        Color::rgba(0.45, 0.95, 0.55, 1.0),
    );
}

fn paint_mic_mode_menu(
    view: &mut AdaptedViewBuilder<'_>,
    state: &DashState,
    mic_x: f32,
    edge_dp: f32,
    canvas_w: f32,
    canvas_h: f32,
) {
    // Dismiss catcher first; rows register later so they win hit_test rev order.
    view.register_hit(
        WidgetId::MicModeMenuDismiss,
        Rect::new(0.0, 0.0, canvas_w, canvas_h),
    );

    let menu_y = edge_dp + TOP_H + 4.0;
    let menu_h = MENU_ROW_H * MicVoiceMode::ALL.len() as f32 + 8.0;
    let menu_x = mic_x.clamp(edge_dp, (canvas_w - edge_dp - MENU_W).max(edge_dp));
    let panel = Rect::new(menu_x, menu_y, MENU_W, menu_h);
    view.push_card(panel, CARD);

    let current = MicVoiceMode::from_mic_muted(state.voice.mic_muted);
    let mut row_y = menu_y + 4.0;
    for mode in MicVoiceMode::ALL {
        let row = Rect::new(menu_x + 4.0, row_y, MENU_W - 8.0, MENU_ROW_H);
        let selectable = mode.is_selectable();
        let selected = mode == current;
        if selected {
            view.push_rect(row, Color::rgba(0.20, 0.45, 0.25, 0.85));
        }
        let tint = if selectable { mode_tint(mode) } else { MUTED };
        let icon_r = Rect::new(row.x + 4.0, row.y + 3.0, 24.0, 24.0);
        view.push_icon_colored(icon_r, mode.icon(), tint);
        let label_color = if selectable { TEXT } else { MUTED };
        view.push_label(
            Rect::new(row.x + 34.0, row.y + 6.0, MENU_W - 48.0, 18.0),
            mode.label(),
            label_color,
            1.05,
        );
        let id = match mode {
            MicVoiceMode::Mute => WidgetId::MicModeMute,
            MicVoiceMode::Normal => WidgetId::MicModeNormal,
            MicVoiceMode::Whisper | MicVoiceMode::Shout | MicVoiceMode::Broadcast => {
                WidgetId::MicModeStub
            }
        };
        view.register_hit(id, row);
        row_y += MENU_ROW_H;
    }
}

/// Place Settings gear (far right) + Safe Mode shield (left of FPS); clamp the clock
/// away from left voice / right shield.
///
/// Absolute icons (Settings / shield) intentionally match each other: tint-only feedback
/// (no UiBuilder Hot). Settings hit is larger than the gear glyph for comfort.
fn place_top_right_chrome_and_recenter_clock(
    chrome: &mut AdaptedLayout,
    voice: &mut AdaptedViewBuilder<'_>,
    state: &DashState,
    canvas_w: f32,
    edge: f32,
    login_right: f32,
) {
    let bar_right = canvas_w - edge - 12.0;
    let mut time_idx = None;
    let mut fps_idx = None;
    for (i, meta) in chrome.meta.iter().enumerate() {
        if let Some(label) = &meta.label {
            if label.text.as_str() == state.time_label {
                time_idx = Some(i);
            } else if label.text.as_str() == state.fps_label {
                fps_idx = Some(i);
            }
        }
    }

    let icon_y = edge + (TOP_H - ICON_SIDE) * 0.5;
    // Match bottom-tab hit height; glyph stays ICON_SIDE.
    let settings_hit_side = BOTTOM_H - 8.0;

    // Far-right Settings gear (icon-only; was a bottom-tab label+icon).
    let settings_hit_x = bar_right - settings_hit_side;
    let settings_icon = Rect::new(
        settings_hit_x + (settings_hit_side - ICON_SIDE) * 0.5,
        icon_y,
        ICON_SIDE,
        ICON_SIDE,
    );
    let settings_hit = Rect::new(
        settings_hit_x,
        edge + (TOP_H - settings_hit_side) * 0.5,
        settings_hit_side,
        settings_hit_side,
    );
    let settings_locked = state.shell.locks_nav_tabs();
    let settings_tint = if settings_locked {
        MUTED
    } else if state.tab == DashTab::Settings {
        ACCENT
    } else {
        TEXT
    };
    // Transparent pad so hit == paint (P3) while the glyph stays ICON_SIDE.
    voice.push_rect(settings_hit, Color::rgba(0.0, 0.0, 0.0, 0.0));
    voice.push_icon_colored(settings_icon, "settings", settings_tint);
    if !settings_locked {
        voice.register_hit(WidgetId::TabSettings, settings_hit);
    }

    let fps_w = fps_idx
        .map(|i| chrome.paint.prims[i].rect[2])
        .unwrap_or(48.0);
    let fps_x = settings_hit_x - 8.0 - fps_w;
    if let Some(i) = fps_idx {
        chrome.paint.prims[i].rect[0] = fps_x;
    }

    let shield_x = fps_x - 8.0 - ICON_SIDE;
    let shield = Rect::new(shield_x, icon_y, ICON_SIDE, ICON_SIDE);
    let shield_tint = if state.voice.safe_mode {
        Color::rgba(0.95, 0.35, 0.35, 1.0)
    } else {
        TEXT
    };
    voice.push_icon_colored(shield, "shield", shield_tint);
    voice.register_hit(WidgetId::Hearing, shield);

    if let Some(i) = time_idx {
        let tw = chrome.paint.prims[i].rect[2];
        let mut x = (canvas_w - tw) * 0.5;
        let left_end = login_right + 8.0 + ICON_SIDE + 6.0 + METER_W + 6.0 + ICON_SIDE;
        x = x.max(left_end + 16.0);
        // Right cluster grew by Settings; keep clock clear of shield (leftmost right icon).
        x = x.min(shield_x - 12.0 - tw);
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
