//! Chrome popup overlays: mic-mode dropdown menu and full-canvas session-enter modal.

use super::super::super::paint::AdaptedViewBuilder;
use super::super::super::voice_ui::MicVoiceMode;
use super::super::*;
use super::bars::mode_tint;

const MENU_ROW_H: f32 = 30.0;
const MENU_W: f32 = 168.0;

pub(super) fn paint_mic_mode_menu(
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

/// Modal covering Create/Join/Host until first host frame (or Cancel).
pub(super) fn push_session_enter_overlay(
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

    let pw = (w * 0.62).clamp(360.0, 640.0).min((w - 24.0).max(1.0));
    let ph = (h * 0.55).clamp(260.0, 420.0).min((h - 24.0).max(1.0));
    let px = ((w - pw) * 0.5).max(0.0);
    let py = ((h - ph) * 0.42).max(0.0);
    let panel = Rect::new(px, py, pw, ph);
    view.push_card(panel, CARD);

    let pad = 20.0_f32.min(pw * 0.08);
    let inner_w = (pw - pad * 2.0).max(1.0);
    view.with_clip(panel, |view| {
        view.push_label(
            Rect::new(px + pad, py + 16.0, inner_w, 24.0),
            if state.room.session_enter_title.is_empty() {
                "Entering world..."
            } else {
                state.room.session_enter_title.as_str()
            },
            TEXT,
            1.6,
        );
        view.push_label(
            Rect::new(px + pad, py + 44.0, inner_w, 16.0),
            format!("room {}", state.room.home_room_id),
            MUTED,
            1.0,
        );

        let track = Rect::new(px + pad, py + 78.0, inner_w, 14.0);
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
            Rect::new(px + pad, py + 98.0, inner_w, 14.0),
            format!(
                "{:.0}%",
                state.room.session_enter_progress.clamp(0.0, 1.0) * 100.0
            ),
            MUTED,
            0.95,
        );

        let log_top = py + 122.0;
        let log_h = (ph - 122.0 - 56.0).max(24.0);
        let log_rect = Rect::new(px + pad, log_top, inner_w, log_h);
        view.push_rect(log_rect, Color::rgba(0.07, 0.08, 0.10, 1.0));
        let mut ly = log_top + 8.0;
        let line_h = 16.0;
        let max_lines = ((log_h - 12.0) / line_h).floor().max(1.0) as usize;
        let start = state
            .room
            .session_enter_logs
            .len()
            .saturating_sub(max_lines);
        for line in state.room.session_enter_logs.iter().skip(start) {
            view.push_label(
                Rect::new(px + pad + 8.0, ly, (inner_w - 16.0).max(1.0), line_h),
                line.clone(),
                MUTED,
                0.95,
            );
            ly += line_h;
        }

        let cancel_w = 140.0_f32.min(inner_w);
        let cancel = Rect::new(px + pad, py + ph - 44.0, cancel_w, 32.0);
        view.push_control(
            cancel,
            state.interact(WidgetId::SessionEnterCancel, BTN_DANGER),
        );
        view.push_label(
            Rect::new(
                cancel.x + 18.0,
                cancel.y + 8.0,
                (cancel.w - 36.0).max(1.0),
                16.0,
            ),
            "Cancel",
            TEXT,
            1.1,
        );
        view.register_hit(WidgetId::SessionEnterCancel, cancel);
    });
}
