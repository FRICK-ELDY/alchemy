//! Dash chrome + session-enter overlay paint (x00ff / x011a / ui-core chrome path).
//!
//! Guarantees: Room-tab heal stays single-site inside build_chrome_view;
//! top/bottom bars + tab strip built via [`alchemy_ui_core::UiBuilder`] + Theme;
//! voice cluster (mic mode / meter / speaker) + Safe Mode shield + Settings gear
//! (top-right, icon-only) via AdaptedViewBuilder;
//! auth login/logout/register are **not** on top chrome (Home left pane);
//! mic-mode dropdown paints into a chrome **popup** layer (packed after page so the center
//! board does not occlude it); Step1/Sign in locked strip is Home/Inventory/Room/Exit
//! (Settings lives on the top bar; locked = muted, no hit);
//! Session Enter overlay remains AdaptedViewBuilder absolute layout.
//! Non-guarantees: Whisper/Shout/Broadcast selection (stubs). Live meter tint follows
//! [`MicVoiceMode::from_mic_muted`] (Mute/Normal only); `mode_tint` keeps stub colors ready.
//! Pitch bins are F0 history from pulls (sparkline contour); L→R fill is RMS level.
//! Noise-gate drag is visual-only.

use alchemy_ui_core::{NodeKey, PanelSize, TabItem, TabState, Theme, UiBuilder, UiFrame};
use alchemy_ui_text::{measure_line, DefaultShaper};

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
/// Chrome input meter: wide capsule between mic mode and speaker.
pub(crate) const METER_W: f32 = 156.0;
/// ~2× prior thin bar so the pitch sparkline has vertical room.
pub(crate) const METER_H: f32 = 24.0;
/// Reserved width for the top-right FPS readout so the Safe Mode shield never shifts horizontally
/// when FPS digits change (and static chrome does not depend on live FPS text).
const FPS_SLOT_W: f32 = 64.0;
const MENU_ROW_H: f32 = 30.0;
const MENU_W: f32 = 168.0;
/// Light gray track under mode-colored L→R level fill + pitch sparkline.
const METER_TRACK: Color = Color::rgba(0.52, 0.54, 0.58, 0.90);

/// Shared geometry for top-bar static chrome and dynamic HUD (SSoT so clock/FPS/meter
/// align with mic/speaker/shield/Settings without rebuilding static chrome).
struct TopBarHudLayout {
    canvas_w: f32,
    edge_dp: f32,
    voice_left: f32,
    icon_y: f32,
    meter_rect: Rect,
    settings_hit_side: f32,
    settings_hit_x: f32,
    fps_slot_right: f32,
    shield_x: f32,
}

impl TopBarHudLayout {
    fn compute(state: &DashState) -> Self {
        let canvas_w = state.canvas_w.max(1.0);
        let float_bars = state.connection.shell.float_chrome_bars();
        let edge_dp = if float_bars { CHROME_EDGE } else { 0.0 };
        let bar_right = canvas_w - edge_dp - 12.0;
        let icon_y = edge_dp + (TOP_H - ICON_SIDE) * 0.5;
        let voice_left = edge_dp + 12.0;
        let meter_x = voice_left + ICON_SIDE + 6.0;
        let meter_rect = Rect::new(
            meter_x,
            icon_y + (ICON_SIDE - METER_H) * 0.5,
            METER_W,
            METER_H,
        );
        // Match bottom-tab hit height; glyph stays ICON_SIDE.
        let settings_hit_side = BOTTOM_H - 8.0;
        let settings_hit_x = bar_right - settings_hit_side;
        let fps_slot_right = settings_hit_x - 8.0;
        let shield_x = fps_slot_right - FPS_SLOT_W - 8.0 - ICON_SIDE;
        Self {
            canvas_w,
            edge_dp,
            voice_left,
            icon_y,
            meter_rect,
            settings_hit_side,
            settings_hit_x,
            fps_slot_right,
            shield_x,
        }
    }
}

/// Build static top/bottom chrome into `out`. Mic-mode dropdown (and future chrome popups) go to
/// `popup` so pack can draw them **after** the page board (page would occlude chrome-only paint).
/// Dynamic indicators (clock, FPS, voice meter) live in [`build_chrome_hud_view`] so 1–10 Hz
/// updates never invalidate the retained static chrome + page layer (#574).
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
    let float_bars = state.connection.shell.float_chrome_bars();
    let show_bottom_tabs = state.connection.shell.shows_bottom_tabs();
    let tabs_locked = state.connection.shell.locks_nav_tabs();
    let hud = TopBarHudLayout::compute(state);
    let edge_dp = hud.edge_dp;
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

    // Top chrome bar shell via UiBuilder; static icons (mic, speaker, shield, Settings) absolute.
    // Dynamic HUD (clock, FPS, meter) is built separately by `build_chrome_hud_view`.
    // Auth (login / logout / register) lives on the Home left pane, not here.
    let mic_menu_anchor_x;
    {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let panel = PanelSize::new(bar_w, TOP_H);
        {
            let mut ui = UiBuilder::begin(&mut frame, panel, 0, &mut shaper);
            ui.bar(NodeKey::new(20)).height(TOP_H).pad_x(3).show(|_| {});
        }
        apply_host_interaction(&mut frame, &map, state.hover, state.pressed);
        let mut top = AdaptedLayout::default();
        adapted_from_ui_frame(&frame, &map, &mut top);
        offset_adapted_layout(&mut top, edge_dp, edge_dp);

        let mut voice = AdaptedLayout::default();
        {
            let mut view = AdaptedViewBuilder::new(&mut voice);
            mic_menu_anchor_x = paint_voice_cluster_static(&mut view, state, &hud);
            place_top_right_chrome(&mut view, state, &hud);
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

    if state.room.session_enter_active {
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

fn with_alpha(c: Color, a: f32) -> Color {
    Color::rgba(c.r, c.g, c.b, a)
}

/// Soft mode wash baked into the gray track so the capsule SDF stays clean.
fn meter_track_color(tint: Color) -> Color {
    Color::rgba(
        METER_TRACK.r * 0.78 + tint.r * 0.22,
        METER_TRACK.g * 0.78 + tint.g * 0.22,
        METER_TRACK.b * 0.78 + tint.b * 0.22,
        METER_TRACK.a,
    )
}

/// Build the dynamic top-bar HUD overlay (clock, FPS, voice input level meter) into `out`.
///
/// Separated from [`build_chrome_view`] so 1 Hz clock/FPS ticks and 10 Hz voice meter
/// updates never rebuild or re-upload the static chrome + page layer (#574).
/// Empty when Dash is closed or while the full-canvas Session Enter modal is active.
pub(crate) fn build_chrome_hud_view(out: &mut AdaptedLayout, state: &DashState) {
    out.clear();
    if !state.open || state.room.session_enter_active {
        return;
    }
    let hud = TopBarHudLayout::compute(state);
    let mode = MicVoiceMode::from_mic_muted(state.voice.mic_muted);
    let base_dp = Theme::DEFAULT
        .text
        .base
        .max(Theme::DEFAULT.density.min_text_dp());
    let scale = (base_dp / 12.0).max(0.5);

    let mut view = AdaptedViewBuilder::new(out);
    paint_level_meter(
        &mut view,
        hud.meter_rect,
        mode,
        state.voice.input_level_pct,
        &state.meter_wave,
        state.voice.gate_mark_pct,
    );

    if !state.fps_label.is_empty() {
        let m = measure_line(&state.fps_label, base_dp);
        let fw = m.width.clamp(1.0, FPS_SLOT_W);
        let fh = m.line_height.max(base_dp);
        let fx = (hud.fps_slot_right - fw).max(hud.shield_x + ICON_SIDE + 8.0);
        let fy = hud.edge_dp + (TOP_H - fh) * 0.5;
        view.push_label(Rect::new(fx, fy, fw, fh), &state.fps_label, MUTED, scale);
    }

    if !state.time_label.is_empty() {
        let m = measure_line(&state.time_label, base_dp);
        let tw = m.width.max(1.0);
        let th = m.line_height.max(base_dp);
        let left_end = hud.voice_left + ICON_SIDE + 6.0 + METER_W + 6.0 + ICON_SIDE;
        let tx = ((hud.canvas_w - tw) * 0.5)
            .max(left_end + 16.0)
            .min(hud.shield_x - 12.0 - tw);
        let ty = hud.edge_dp + (TOP_H - th) * 0.5;
        view.push_label(Rect::new(tx, ty, tw, th), &state.time_label, TEXT, scale);
    }
}

/// Static voice icons (mic mode button + speaker); dynamic meter lives in [`build_chrome_hud_view`].
/// Returns the mic button x (menu anchor).
fn paint_voice_cluster_static(
    view: &mut AdaptedViewBuilder<'_>,
    state: &DashState,
    hud: &TopBarHudLayout,
) -> f32 {
    let mode = MicVoiceMode::from_mic_muted(state.voice.mic_muted);
    let mic = Rect::new(hud.voice_left, hud.icon_y, ICON_SIDE, ICON_SIDE);
    view.push_icon_colored(mic, mode.icon(), mode_tint(mode));
    view.register_hit(WidgetId::MicModeOpen, mic);

    let speaker_x = hud.meter_rect.x + hud.meter_rect.w + 6.0;
    let speaker = Rect::new(speaker_x, hud.icon_y, ICON_SIDE, ICON_SIDE);
    view.push_icon_colored(speaker, "volume_up", TEXT);
    view.register_hit(WidgetId::Volume, speaker);

    hud.voice_left
}

/// Wide light-gray rounded track + mode border; L→R RMS fill; pitch sparkline (newest left).
fn paint_level_meter(
    view: &mut AdaptedViewBuilder<'_>,
    meter: Rect,
    mode: MicVoiceMode,
    level_pct: u8,
    wave: &[u8],
    gate_pct: u8,
) {
    let tint = mode_tint(mode);
    let control = crate::spatial_lens::glass::control_payload();
    view.push_rect_styled(
        meter,
        meter_track_color(tint),
        Some(control),
        Some(super::super::paint::to_ui_color(tint).packed()),
    );
    // Border-inset span for fill / gate (keeps the mode edge visible; no CONTROL_RADIUS gap).
    // Sparkline uses an extra residual-radius X pad inside this span — see paint_meter_sparkline.
    let inset = crate::spatial_lens::glass::CONTROL_BORDER_T.max(1.0);
    let span = Rect::new(
        meter.x + inset,
        meter.y + inset,
        (meter.w - inset * 2.0).max(1.0),
        (meter.h - inset * 2.0).max(1.0),
    );
    let fill_w = span.w * (f32::from(level_pct) / 100.0).clamp(0.0, 1.0);
    if fill_w > 0.5 {
        // Radius clamped to half-min so a short fill stays a stub, not a full control pill.
        let radius = crate::spatial_lens::glass::CONTROL_RADIUS
            .min(fill_w * 0.5)
            .min(span.h * 0.5);
        view.push_rect_styled(
            Rect::new(span.x, span.y, fill_w, span.h),
            with_alpha(tint, 0.45),
            Some(crate::spatial_lens::prim::rounded_box_payload(
                radius, 0.0, 0.0,
            )),
            None,
        );
    }
    paint_meter_sparkline(view, span, tint, wave);
    // Gate mark (visual only); clamped so the 1.5dp stroke stays inside `span`.
    let gate_half = 0.75;
    let gate_lo = span.x + gate_half;
    let gate_hi = (span.x + span.w - gate_half).max(gate_lo);
    let gate_x = (span.x + span.w * (f32::from(gate_pct.min(100)) / 100.0)).clamp(gate_lo, gate_hi);
    view.push_rect(
        Rect::new(
            gate_x - gate_half,
            span.y + 1.0,
            gate_half * 2.0,
            span.h - 2.0,
        ),
        Color::rgba(0.88, 0.90, 0.93, 0.95),
    );
}

/// Mode-colored pitch contour (sparkline): Y = F0 bin, newest left; unvoiced sits on the floor.
///
/// X is inset by the residual control radius so stamps stay inside the capsule flat; fill/gate
/// keep the wider border-inset span (level % vs F0 contour — different jobs).
/// No line prim: near-flat chords are one thin rect; steeper chords are endpoint dots only.
fn paint_meter_sparkline(view: &mut AdaptedViewBuilder<'_>, span: Rect, tint: Color, wave: &[u8]) {
    let n = wave.len();
    if n == 0 {
        return;
    }
    let thickness = 1.5;
    // Same border inset as fill/gate, then residual control radius for the round caps.
    let inset = crate::spatial_lens::glass::CONTROL_BORDER_T.max(1.0);
    let cap_pad = (crate::spatial_lens::glass::CONTROL_RADIUS - inset).max(thickness);
    let pad_y = 1.0;
    let plot_w = (span.w - cap_pad * 2.0).max(1.0);
    let plot_h = (span.h - pad_y * 2.0).max(1.0);
    let plot_x = span.x + cap_pad;
    let step = plot_w / n as f32;
    let stroke = with_alpha(tint, 0.95);
    let y_at = |pct: u8| {
        let t = (f32::from(pct) / 100.0).clamp(0.0, 1.0);
        // High pitch toward the top of the capsule; silence rides the floor.
        span.y + pad_y + plot_h * (1.0 - t)
    };
    let x_at = |i: usize| plot_x + (i as f32 + 0.5) * step;

    if n == 1 {
        push_line_dot(view, x_at(0), y_at(wave[0]), thickness, stroke);
        return;
    }
    for i in 0..(n - 1) {
        push_line_segment(
            view,
            x_at(i),
            y_at(wave[i]),
            x_at(i + 1),
            y_at(wave[i + 1]),
            thickness,
            stroke,
        );
    }
}

fn push_line_dot(view: &mut AdaptedViewBuilder<'_>, x: f32, y: f32, thickness: f32, color: Color) {
    view.push_rect(
        Rect::new(
            x - thickness * 0.5,
            y - thickness * 0.5,
            thickness,
            thickness,
        ),
        color,
    );
}

/// Chrome-cheap chord: flat → one thin rect; steep → endpoint dots (not a filled stroke).
fn push_line_segment(
    view: &mut AdaptedViewBuilder<'_>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    color: Color,
) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 0.25 {
        push_line_dot(view, x0, y0, thickness, color);
        return;
    }
    // Near-horizontal (silence floor / gentle pitch): one thin rect, O(1) prims.
    if dy.abs() <= thickness {
        let x = x0.min(x1);
        let y = (y0 + y1) * 0.5 - thickness * 0.5;
        view.push_rect(Rect::new(x, y, dx.abs().max(thickness), thickness), color);
        return;
    }
    // Steeper: endpoints only (≤2 prims / chord). Joint dots may overlap — cosmetic only.
    push_line_dot(view, x0, y0, thickness, color);
    push_line_dot(view, x1, y1, thickness, color);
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

/// Place Settings gear (far right) + Safe Mode shield (left of the fixed FPS slot).
///
/// Absolute icons (Settings / shield) intentionally match each other: tint-only feedback
/// (no UiBuilder Hot). Settings hit is larger than the gear glyph for comfort.
fn place_top_right_chrome(
    voice: &mut AdaptedViewBuilder<'_>,
    state: &DashState,
    hud: &TopBarHudLayout,
) {
    // Far-right Settings gear (icon-only; was a bottom-tab label+icon).
    let settings_icon = Rect::new(
        hud.settings_hit_x + (hud.settings_hit_side - ICON_SIDE) * 0.5,
        hud.icon_y,
        ICON_SIDE,
        ICON_SIDE,
    );
    let settings_hit = Rect::new(
        hud.settings_hit_x,
        hud.edge_dp + (TOP_H - hud.settings_hit_side) * 0.5,
        hud.settings_hit_side,
        hud.settings_hit_side,
    );
    let settings_locked = state.connection.shell.locks_nav_tabs();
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

    let shield = Rect::new(hud.shield_x, hud.icon_y, ICON_SIDE, ICON_SIDE);
    let shield_tint = if state.voice.safe_mode {
        Color::rgba(0.95, 0.35, 0.35, 1.0)
    } else {
        TEXT
    };
    voice.push_icon_colored(shield, "shield", shield_tint);
    voice.register_hit(WidgetId::Hearing, shield);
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
        if state.room.session_enter_title.is_empty() {
            "Entering world..."
        } else {
            state.room.session_enter_title.as_str()
        },
        TEXT,
        1.6,
    );
    view.push_label(
        Rect::new(px + pad, py + 44.0, pw - pad * 2.0, 16.0),
        format!("room {}", state.room.home_room_id),
        MUTED,
        1.0,
    );

    let track = Rect::new(px + pad, py + 78.0, pw - pad * 2.0, 14.0);
    view.push_rect(track, Color::rgba(0.08, 0.09, 0.12, 1.0));
    let progress = state.room.session_enter_progress.clamp(0.0, 1.0);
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
            state.room.session_enter_progress.clamp(0.0, 1.0) * 100.0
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
        .room
        .session_enter_logs
        .len()
        .saturating_sub(max_lines.max(1));
    for line in state.room.session_enter_logs.iter().skip(start) {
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
