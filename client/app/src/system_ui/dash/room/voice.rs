//! Room → Voice sub-tab: microphone, volume, personal space, safe mode, and nearby peers.

use super::super::*;

const VOICE_PEER_ROW_IDS: [WidgetId; crate::system_ui::voice_ui::MAX_PEER_ROWS] = [
    WidgetId::VoicePeerRow0,
    WidgetId::VoicePeerRow1,
    WidgetId::VoicePeerRow2,
    WidgetId::VoicePeerRow3,
    WidgetId::VoicePeerRow4,
    WidgetId::VoicePeerRow5,
];

/// Index of a `VoicePeerRow*` widget in the bounded peer list.
pub(crate) fn voice_peer_row_index(id: WidgetId) -> Option<usize> {
    VOICE_PEER_ROW_IDS.iter().position(|w| *w == id)
}

/// One labelled button; `hit` registers only when `enabled` (disabled buttons stay inert).
#[allow(clippy::too_many_arguments)] // plain paint helper: id + rect + label + colours
fn push_voice_button(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    id: WidgetId,
    rect: Rect,
    label: impl Into<String>,
    base: Color,
    enabled: bool,
) {
    let (bg, fg) = if enabled {
        (state.interact(id, base), TEXT)
    } else {
        (Color::rgba(0.18, 0.18, 0.20, 0.85), MUTED)
    };
    view.push_rect(rect, bg);
    view.push_label(
        Rect::new(rect.x + 10.0, rect.y + 9.0, (rect.w - 20.0).max(0.0), 18.0),
        label,
        fg,
        1.1,
    );
    if enabled {
        view.register_hit(id, rect);
    }
}

/// Content height for Room → Voice (matches [`build_voice_view`] responsive wrap · s-979).
pub(super) fn voice_content_height(state: &DashState, cw: f32) -> f32 {
    let btn_h = 36.0;
    let gap = 8.0;
    let wide = cw >= 560.0;
    let mut h = 0.0;
    // Row A: mic + volume
    h += if wide {
        btn_h + gap
    } else {
        (btn_h + gap) * 2.0
    };
    if state.voice.transmit_halt.message().is_some() {
        h += 22.0;
    }
    // Row B: personal space + safe mode + hint
    h += if wide {
        btn_h + 4.0
    } else {
        btn_h * 2.0 + gap + 4.0
    };
    h += 22.0;
    // Row C: peer actions + peer volume
    h += if wide {
        btn_h + 4.0
    } else {
        btn_h * 2.0 + gap + 4.0
    };
    // Peer rows (all up to MAX_PEER_ROWS; scrolled instead of truncated).
    let rows = state.voice.peers.len().min(VOICE_PEER_ROW_IDS.len()) as f32;
    h += rows * 26.0;
    // Footer + bottom pad.
    h + 24.0 + 12.0
}

/// Room → Voice: microphone, output volume, personal space, nearby peers (x0152 / s-979).
///
/// Stacks Row A / B / C cleanly below 560dp so controls never overflow horizontally and
/// paints all bounded peer rows + footer inside the scrollable Room viewport.
pub(super) fn build_voice_view(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
) {
    use crate::system_ui::voice_ui::short_sub;
    let v = &state.voice;
    let btn_h = 36.0;
    let gap = 8.0;
    let wide = cw >= 560.0;
    let mut y = y0;

    // Row A: microphone (left/top) and output volume `[-] 70% [+]` (right/second row).
    use crate::voice::control::{SelfMicState, TransmitHaltNotice};
    let (mic_label, mic_color) = match (v.self_mic, v.transmit_halt) {
        (SelfMicState::Unavailable, _) => ("Mic: UNAVAILABLE", BTN),
        (SelfMicState::Muted, TransmitHaltNotice::RelayLost) => ("Mic: MUTED", BTN),
        (SelfMicState::Muted, TransmitHaltNotice::RelayRestored) => {
            ("Mic: MUTED - click to unmute", ACCENT)
        }
        (SelfMicState::Muted, _) => ("Mic: MUTED - click to unmute", BTN),
        (SelfMicState::Ready, _) => ("Mic: READY - click to mute", ACCENT),
        (SelfMicState::Transmitting, _) => ("Mic: SENDING - click to mute", ACCENT),
    };
    push_voice_button(
        view,
        state,
        WidgetId::VoiceMicToggle,
        Rect::new(cx, y, if wide { 300.0_f32.min(cw) } else { cw }, btn_h),
        mic_label,
        mic_color,
        true,
    );
    let (vx, vy) = if wide {
        (cx + 320.0, y)
    } else {
        y += btn_h + gap;
        (cx, y)
    };
    view.push_label(Rect::new(vx, vy + 9.0, 70.0, 18.0), "Volume", TEXT, 1.1);
    push_voice_button(
        view,
        state,
        WidgetId::VoiceVolumeDec,
        Rect::new(vx + 80.0, vy, 44.0, btn_h),
        "-",
        BTN,
        v.volume_pct > 0,
    );
    view.push_label(
        Rect::new(vx + 134.0, vy + 9.0, 60.0, 18.0),
        format!("{}%", v.volume_pct),
        TEXT,
        1.1,
    );
    push_voice_button(
        view,
        state,
        WidgetId::VoiceVolumeInc,
        Rect::new(vx + 194.0, vy, 44.0, btn_h),
        "+",
        BTN,
        v.volume_pct < crate::voice::control::OUTPUT_VOLUME_MAX_PCT,
    );
    y += btn_h + gap;
    if let Some(halt_msg) = v.transmit_halt.message() {
        let halt_color = match v.transmit_halt {
            TransmitHaltNotice::RelayRestored => Color::rgba(0.55, 0.85, 0.55, 1.0),
            _ => Color::rgba(0.95, 0.75, 0.35, 1.0),
        };
        view.push_label(Rect::new(cx, y, cw, 18.0), halt_msg, halt_color, 1.0);
        y += 22.0;
    }

    // Row B: personal space + Safe Mode.
    let shield_label = if v.shield_locked {
        "Personal space: ON (locked for minors)"
    } else if v.shield_effective {
        "Personal space: ON - click to turn off"
    } else {
        "Personal space: OFF - click to turn on"
    };
    push_voice_button(
        view,
        state,
        WidgetId::VoiceShieldToggle,
        Rect::new(cx, y, if wide { 360.0_f32.min(cw) } else { cw }, btn_h),
        shield_label,
        if v.shield_effective { ACCENT } else { BTN },
        !v.shield_locked,
    );
    let safe_label = if v.safe_mode {
        "Safe Mode: ON"
    } else {
        "Safe Mode: OFF"
    };
    let safe_rect = if wide {
        let safe_w = (cw - 380.0).clamp(120.0, 200.0);
        Rect::new(cx + 380.0, y, safe_w, btn_h)
    } else {
        y += btn_h + gap;
        Rect::new(cx, y, 200.0_f32.min(cw), btn_h)
    };
    push_voice_button(
        view,
        state,
        WidgetId::VoiceSafeModeToggle,
        safe_rect,
        safe_label,
        if v.safe_mode { BTN_DANGER } else { BTN },
        true,
    );
    y += btn_h + 4.0;
    if v.shield_locked {
        view.push_label(
            Rect::new(cx, y, cw, 18.0),
            "P2P OFF (relay). Non-friends <~0.6 m fade. Safe Mode: shield / F6 / both context.",
            MUTED,
            1.0,
        );
    } else {
        view.push_label(
            Rect::new(cx, y, cw, 18.0),
            "Non-friends <~0.6 m fade. Safe Mode: shield icon / F6 / XR both context.",
            MUTED,
            1.0,
        );
    }
    y += 22.0;

    // Row C: list header with actions for the selected peer.
    let selected_row = state
        .voice_selected
        .as_deref()
        .and_then(|sel| v.peers.iter().find(|p| p.sub == sel));
    let (mute_label, block_label) = match selected_row {
        Some(p) => (
            if p.muted { "Unmute" } else { "Mute" },
            if p.blocked { "Unblock" } else { "Block" },
        ),
        None => ("Mute", "Block"),
    };
    let has_sel = selected_row.is_some();
    let peer_vol = selected_row.map(|p| p.volume_pct).unwrap_or(100);
    view.push_label(
        Rect::new(cx, y + 9.0, 100.0, 18.0),
        format!("In room ({})", v.peers.len() + v.peers_hidden),
        TEXT,
        1.2,
    );
    if wide {
        push_voice_button(
            view,
            state,
            WidgetId::VoiceMuteSelected,
            Rect::new(cx + 110.0, y, 88.0, btn_h),
            mute_label,
            BTN,
            has_sel,
        );
        push_voice_button(
            view,
            state,
            WidgetId::VoiceBlockSelected,
            Rect::new(cx + 206.0, y, 88.0, btn_h),
            block_label,
            BTN_DANGER,
            has_sel,
        );
        push_voice_button(
            view,
            state,
            WidgetId::VoiceReportOpen,
            Rect::new(cx + 302.0, y, 88.0, btn_h),
            "Report...",
            BTN_DANGER,
            true,
        );
        view.push_label(
            Rect::new(cx + 400.0, y + 9.0, 36.0, 18.0),
            "Vol",
            MUTED,
            1.0,
        );
        push_voice_button(
            view,
            state,
            WidgetId::VoicePeerVolumeDec,
            Rect::new(cx + 436.0, y, 36.0, btn_h),
            "-",
            BTN,
            has_sel && peer_vol > 0,
        );
        view.push_label(
            Rect::new(cx + 476.0, y + 9.0, 44.0, 18.0),
            format!("{peer_vol}%"),
            TEXT,
            1.0,
        );
        push_voice_button(
            view,
            state,
            WidgetId::VoicePeerVolumeInc,
            Rect::new(cx + 520.0, y, 36.0, btn_h),
            "+",
            BTN,
            has_sel && peer_vol < crate::voice::control::OUTPUT_VOLUME_MAX_PCT,
        );
    } else {
        // Row C1: In room + Vol [-] xx% [+]
        let vol_x = (cx + cw - 156.0).max(cx + 104.0);
        view.push_label(Rect::new(vol_x, y + 9.0, 32.0, 18.0), "Vol", MUTED, 1.0);
        push_voice_button(
            view,
            state,
            WidgetId::VoicePeerVolumeDec,
            Rect::new(vol_x + 34.0, y, 36.0, btn_h),
            "-",
            BTN,
            has_sel && peer_vol > 0,
        );
        view.push_label(
            Rect::new(vol_x + 74.0, y + 9.0, 42.0, 18.0),
            format!("{peer_vol}%"),
            TEXT,
            1.0,
        );
        push_voice_button(
            view,
            state,
            WidgetId::VoicePeerVolumeInc,
            Rect::new(vol_x + 118.0, y, 36.0, btn_h),
            "+",
            BTN,
            has_sel && peer_vol < crate::voice::control::OUTPUT_VOLUME_MAX_PCT,
        );
        y += btn_h + gap;
        // Row C2: Mute / Block / Report...
        let btn_w = ((cw - gap * 2.0) / 3.0).max(60.0);
        push_voice_button(
            view,
            state,
            WidgetId::VoiceMuteSelected,
            Rect::new(cx, y, btn_w, btn_h),
            mute_label,
            BTN,
            has_sel,
        );
        push_voice_button(
            view,
            state,
            WidgetId::VoiceBlockSelected,
            Rect::new(cx + btn_w + gap, y, btn_w, btn_h),
            block_label,
            BTN_DANGER,
            has_sel,
        );
        push_voice_button(
            view,
            state,
            WidgetId::VoiceReportOpen,
            Rect::new(cx + (btn_w + gap) * 2.0, y, btn_w, btn_h),
            "Report...",
            BTN_DANGER,
            true,
        );
    }
    y += btn_h + 4.0;

    // Peer rows: paint all bounded peers (scrollable instead of truncating).
    let row_h = 26.0;
    let mut painted = 0usize;
    for (peer, id) in v.peers.iter().zip(VOICE_PEER_ROW_IDS) {
        let rect = Rect::new(cx, y, cw.min(520.0), row_h - 4.0);
        let selected = state.voice_selected.as_deref() == Some(peer.sub.as_str());
        let base = if selected {
            Color::rgba(0.18, 0.32, 0.36, 0.95)
        } else {
            BTN
        };
        let mut text = short_sub(&peer.sub).to_owned();
        if peer.friend {
            text.push_str("  [friend]");
        }
        if peer.blocked {
            text.push_str("  [blocked]");
        } else if peer.muted {
            text.push_str("  [muted]");
        } else if peer.speaking {
            text.push_str("  [talking]");
        }
        if peer.volume_pct != 100 {
            text.push_str(&format!("  {}%", peer.volume_pct));
        }
        push_voice_button(view, state, id, rect, text, base, true);
        y += row_h;
        painted += 1;
    }

    // Footer: what is not listed, or the Mute / Block semantics.
    let not_listed = v.peers.len() - painted + v.peers_hidden;
    let footer = if v.peers.is_empty() {
        "Nobody else is here yet.".to_owned()
    } else if not_listed > 0 {
        format!("+{not_listed} more not listed")
    } else {
        "Mute silences audio only. Block also hides the avatar. Both last until you sign out."
            .to_owned()
    };
    view.push_label(Rect::new(cx, y + 4.0, cw, 20.0), footer, MUTED, 1.0);
}
