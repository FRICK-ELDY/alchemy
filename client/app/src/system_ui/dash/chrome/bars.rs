//! Static top/bottom chrome bars, tab strip, voice icons, and top-right controls.

use alchemy_ui_core::{NodeKey, PanelSize, TabItem, TabState, Theme, UiBuilder, UiFrame};
use alchemy_ui_text::DefaultShaper;

use super::super::super::paint::{append_adapted_layout, AdaptedLayout, AdaptedViewBuilder};
use super::super::super::ui_bridge::{
    adapted_from_ui_frame, apply_host_interaction, offset_adapted_layout, NodeWidgetMap,
};
use super::super::super::voice_ui::MicVoiceMode;
use super::super::*;
use super::hud::{FPS_SLOT_W, METER_H, METER_W};
use super::overlays::{paint_mic_mode_menu, push_session_enter_overlay};

fn widget_key(id: WidgetId) -> NodeKey {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    NodeKey::new((h.finish() as u32) | 1)
}

pub(super) const ICON_SIDE: f32 = 28.0;

/// Shared geometry for top-bar static chrome and dynamic HUD (SSoT so clock/FPS/meter
/// align with mic/speaker/shield/Settings without rebuilding static chrome).
pub(super) struct TopBarHudLayout {
    pub(super) canvas_w: f32,
    pub(super) edge_dp: f32,
    pub(super) voice_left: f32,
    pub(super) icon_y: f32,
    pub(super) meter_rect: Rect,
    pub(super) settings_hit_side: f32,
    pub(super) settings_hit_x: f32,
    pub(super) fps_slot_right: f32,
    pub(super) shield_x: f32,
}

impl TopBarHudLayout {
    pub(super) fn compute(state: &DashState) -> Self {
        let canvas_w = state.canvas_w.max(1.0);
        let float_bars = state.connection.shell.float_chrome_bars();
        let edge_dp = if float_bars { CHROME_EDGE } else { 0.0 };
        let bar_right = canvas_w - edge_dp - 12.0;
        let icon_y = edge_dp + (TOP_H - ICON_SIDE) * 0.5;
        let voice_left = edge_dp + 12.0;
        let meter_x = voice_left + ICON_SIDE + 6.0;
        // Match bottom-tab hit height; glyph stays ICON_SIDE.
        let settings_hit_side = BOTTOM_H - 8.0;
        let settings_hit_x = bar_right - settings_hit_side;
        let fps_slot_right = settings_hit_x - 8.0;
        let shield_x = fps_slot_right - FPS_SLOT_W - 8.0 - ICON_SIDE;
        let meter_w = if canvas_w >= super::super::metrics::NARROW_BREAKPOINT_W {
            METER_W
        } else {
            // Reserve room for speaker icon + centered clock on narrow viewports (e.g. 480dp · s-979).
            let avail = shield_x - (meter_x + 6.0 + ICON_SIDE);
            (avail - 108.0).clamp(48.0, METER_W)
        };
        let meter_rect = Rect::new(
            meter_x,
            icon_y + (ICON_SIDE - METER_H) * 0.5,
            meter_w,
            METER_H,
        );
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
    if state.step1_shows_welcome() {
        state.mic_mode_menu_open = false;
        build_welcome_chrome_view(out, state, w, h);
        return;
    }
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

    let modal_blocks_popup = state.room.session_enter_active
        || state.report.modal.is_some()
        || state.gateway_prefs_open
        || matches!(
            page_overlay_kind(state),
            Some(PageOverlayKind::TosReconsent)
        );
    if modal_blocks_popup {
        state.mic_mode_menu_open = false;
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

pub(super) fn mode_tint(mode: MicVoiceMode) -> Color {
    match mode {
        MicVoiceMode::Mute => Color::rgba(0.92, 0.28, 0.28, 1.0),
        MicVoiceMode::Whisper => Color::rgba(0.72, 0.45, 0.95, 1.0),
        MicVoiceMode::Normal => Color::rgba(0.35, 0.85, 0.45, 1.0),
        MicVoiceMode::Shout => Color::rgba(0.95, 0.82, 0.28, 1.0),
        MicVoiceMode::Broadcast => Color::rgba(0.45, 0.78, 0.98, 1.0),
    }
}

pub(super) fn with_alpha(c: Color, a: f32) -> Color {
    Color::rgba(c.r, c.g, c.b, a)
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

/// Minimal top-right utility chrome for the primary Welcome screen (s-976).
///
/// Omits full-canvas dim wash, locked bottom tabs, mic/speaker/shield, and Settings gear so the
/// garden stays unobstructed and no hidden pre-auth controls retain hit targets.
fn build_welcome_chrome_view(out: &mut AdaptedLayout, state: &DashState, w: f32, h: f32) {
    use alchemy_ui_core::ButtonVariant;

    out.clear();
    let bar = welcome_layout_rects(w, h).utility_bar;
    let mut frame = UiFrame::new(Theme::GATEWAY);
    let mut shaper = DefaultShaper::default();
    let mut map = NodeWidgetMap::new();
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(bar.w, bar.h), 0, &mut shaper);
        ui.row(NodeKey::new(90))
            .gap(2)
            .px(0)
            .py(0)
            .items_center()
            .w_full()
            .h(bar.h)
            .justify_between()
            .show(|ui| {
                let locale = state.locale;
                let locale_k = widget_key(WidgetId::Step1LocaleToggle);
                map.bind(locale_k, WidgetId::Step1LocaleToggle);
                ui.button_ex(locale_k, locale.button_label(), ButtonVariant::Neutral);
                let prefs_k = widget_key(WidgetId::GatewayPrefsOpen);
                map.bind(prefs_k, WidgetId::GatewayPrefsOpen);
                ui.button_ex(
                    prefs_k,
                    gateway_i18n::utility_display_prefs(locale),
                    ButtonVariant::Neutral,
                );
                let exit_k = widget_key(WidgetId::TabExit);
                map.bind(exit_k, WidgetId::TabExit);
                ui.button_ex(
                    exit_k,
                    gateway_i18n::utility_exit(locale),
                    ButtonVariant::Neutral,
                );
            });
    }
    apply_host_interaction(&mut frame, &map, state.hover, state.pressed);
    let mut top = AdaptedLayout::default();
    adapted_from_ui_frame(&frame, &map, &mut top);
    offset_adapted_layout(&mut top, bar.x, bar.y);
    append_adapted_layout(out, &top);

    if state.room.session_enter_active {
        let mut enter = AdaptedLayout::default();
        {
            let mut view = AdaptedViewBuilder::new(&mut enter);
            push_session_enter_overlay(&mut view, state, w, h);
        }
        append_adapted_layout(out, &enter);
    }
}
