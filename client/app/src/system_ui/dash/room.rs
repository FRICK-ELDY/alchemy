//! Room / in-session shell page views and Save status paint.

use super::*;

/// In-room session shell only (x007c). Catalog lives on MainHub - no Worlds tab body.
fn build_session_shell_view(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    cy0: f32,
    cw: f32,
    _ch: f32,
) {
    view.push_label(
        Rect::new(cx, cy0, cw, 16.0),
        format!("room {}", state.room.home_room_id),
        MUTED,
        1.0,
    );

    let mut y = cy0 + 28.0;
    let btn_h = 36.0;
    let gap = 10.0;

    if state.room.worlds_key_stale {
        view.push_label(
            Rect::new(cx, y, cw, 18.0),
            "Room updated - reconnect required (key rotated).",
            Color::rgba(0.95, 0.55, 0.35, 1.0),
            1.1,
        );
        y += 26.0;
        let rejoin = Rect::new(cx, y, 160.0, btn_h);
        view.push_rect(rejoin, state.interact(WidgetId::WorldsRejoin, ACCENT));
        view.push_label(
            Rect::new(rejoin.x + 12.0, rejoin.y + 10.0, 136.0, 16.0),
            "Rejoin room",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::WorldsRejoin, rejoin);
        let leave = Rect::new(cx + 172.0, y, 160.0, btn_h);
        view.push_rect(leave, state.interact(WidgetId::WorldsLeave, BTN_DANGER));
        view.push_label(
            Rect::new(leave.x + 12.0, leave.y + 10.0, 136.0, 16.0),
            "Leave session",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::WorldsLeave, leave);
        y += btn_h + gap;
    } else if state.room.worlds_waiting_host {
        let wait_msg = if state.room.worlds_host_disconnect {
            HOST_CONNECTION_LOST_MSG
        } else {
            "Waiting for host - ticket OK; space starts when a host publishes."
        };
        view.push_label(
            Rect::new(cx, y, cw, 36.0),
            wait_msg,
            Color::rgba(0.95, 0.75, 0.35, 1.0),
            1.1,
        );
        y += 40.0;
        let leave = Rect::new(cx, y, 160.0, btn_h);
        view.push_rect(leave, state.interact(WidgetId::WorldsLeave, BTN_DANGER));
        view.push_label(
            Rect::new(leave.x + 12.0, leave.y + 10.0, 136.0, 16.0),
            "Leave session",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::WorldsLeave, leave);
        let host_cta = state.room.worlds_can_host_rescue
            || state.room.worlds_can_takeover
            || state.room.worlds_nominated_host;
        if host_cta {
            if state.server_operator {
                let (label, widget) = if state.room.worlds_can_takeover
                    && !state.room.worlds_can_host_rescue
                {
                    ("Take over host", WidgetId::WorldsTakeover)
                } else if state.room.worlds_nominated_host && !state.room.worlds_can_host_rescue {
                    ("Start as nominated host", WidgetId::WorldsHostRescue)
                } else {
                    ("Host this room now", WidgetId::WorldsHostRescue)
                };
                let rescue = Rect::new(cx + 172.0, y, 220.0, btn_h);
                view.push_rect(rescue, state.interact(widget, ACCENT));
                view.push_label(
                    Rect::new(rescue.x + 12.0, rescue.y + 10.0, 196.0, 16.0),
                    label,
                    TEXT,
                    1.2,
                );
                view.register_hit(widget, rescue);
            } else {
                // Avoid Settings deadlock: enable here (or via Settings tab while in-room).
                let enable = Rect::new(cx + 172.0, y, 260.0, btn_h);
                view.push_rect(
                    enable,
                    state.interact(WidgetId::ServerOperatorToggle, ACCENT),
                );
                view.push_label(
                    Rect::new(enable.x + 10.0, enable.y + 10.0, 240.0, 16.0),
                    "Enable Server Operator",
                    TEXT,
                    1.2,
                );
                view.register_hit(WidgetId::ServerOperatorToggle, enable);
            }
        }
        y += btn_h + gap;
        if host_cta && !state.server_operator {
            view.push_label(
                Rect::new(cx, y, cw, 32.0),
                "Hosts on this PC (CPU/GPU load). Not recommended on weak machines. Or open Settings.",
                MUTED,
                1.0,
            );
            y += 36.0;
        }
    } else if state.room.worlds_in_room {
        view.push_label(
            Rect::new(cx, y, cw, 18.0),
            "Live - space is running.",
            Color::rgba(0.55, 0.85, 0.55, 1.0),
            1.1,
        );
        y += 26.0;
        let leave = Rect::new(cx, y, 160.0, btn_h);
        view.push_rect(leave, state.interact(WidgetId::WorldsLeave, BTN_DANGER));
        view.push_label(
            Rect::new(leave.x + 12.0, leave.y + 10.0, 136.0, 16.0),
            "Leave session",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::WorldsLeave, leave);
        y += btn_h + gap;
    }

    // #525: skip only when status mirrors the disconnect banner. Other status text
    // written while disconnected (host-rescue / takeover errors) must still show.
    let skip_status_dup = state.room.worlds_waiting_host
        && state.room.worlds_host_disconnect
        && state.room.worlds_status == HOST_CONNECTION_LOST_MSG;
    if !state.room.worlds_status.is_empty() && !skip_status_dup {
        view.push_label(
            Rect::new(cx, y, cw, 20.0),
            &state.room.worlds_status,
            MUTED,
            1.0,
        );
        y += 24.0;
    }

    // Save Changes: overlay->canonical (x00b7). Desktop + XR (chrome-synced soft enable).
    // Soft-disabled (Live, no host/owner role) still hits so click can show why (#329).
    let save = Rect::new(cx, y + 8.0, 180.0, 36.0);
    let soft_enabled = state.room_save_soft_enabled();
    let save_bg = if soft_enabled {
        state.interact(WidgetId::RoomSaveChanges, ACCENT)
    } else {
        Color::rgba(0.18, 0.18, 0.20, 0.85)
    };
    let save_fg = if soft_enabled { TEXT } else { MUTED };
    view.push_rect(save, save_bg);
    view.push_label(
        Rect::new(save.x + 12.0, save.y + 10.0, 156.0, 16.0),
        "Save Changes",
        save_fg,
        1.1,
    );
    if state.room_save_hit_enabled() {
        view.register_hit(WidgetId::RoomSaveChanges, save);
    }
    let help = if !state.room_save_status.is_empty() {
        state.room_save_status.as_str()
    } else if !state.room_save_live() {
        "Save Changes - join a Live session first."
    } else if !state.room_save_enabled {
        "Save Changes - owner or host role required (world also checks scene writer)."
    } else {
        "Save Changes - merge session overlay into the room scene."
    };
    let (help_color, help_scale) = room_save_status_paint(&state.room_save_status);
    view.push_label(
        Rect::new(cx, save.y + 42.0, cw, 32.0),
        help,
        help_color,
        help_scale,
    );
}

/// Soft-gate status while Intent bind is pending (Inventory / Room Save share this copy).
/// Room Save progress paint matches this constant exactly — not free-text English probes.
pub const INTENT_BIND_PENDING_STATUS: &str = "Intent bind in progress - wait a moment";

/// Live → WaitingHost after host-alive stall (x007c). ASCII hyphen so Room body and
/// status mirrors stay one string (#525; avoid em-dash / hyphen twin lines).
pub const HOST_CONNECTION_LOST_MSG: &str = "Host connection lost - wait for return or Leave.";

/// Status line paint for Save Changes (#329): MUTED help / green saved / yellow progress / orange fail.
fn room_save_status_paint(status: &str) -> (Color, f32) {
    if status.is_empty() {
        (MUTED, 1.0)
    } else if status == "saved" {
        (Color::rgba(0.55, 0.85, 0.55, 1.0), 1.1)
    } else if room_save_status_is_progress(status) {
        (Color::rgba(0.95, 0.75, 0.35, 1.0), 1.1)
    } else {
        (Color::rgba(0.95, 0.55, 0.35, 1.0), 1.1)
    }
}

/// Paint-time progress (wider than [`DashState::room_save_busy`]).
/// `busy` = put in flight only (`saving*`, hit debounce). Progress paint also includes
/// soft-gate wait via [`INTENT_BIND_PENDING_STATUS`] exact match.
pub(super) fn room_save_status_is_progress(status: &str) -> bool {
    status.starts_with("saving") || status == INTENT_BIND_PENDING_STATUS
}

/// Room tab body: Settings / Users / Permissions sub-menus (x00b6).
pub(crate) fn build_room_view(out: &mut AdaptedLayout, state: &DashState) {
    let body = page_body_rect(state);
    let cx = body.x;
    let cy0 = body.y;
    let cw = body.w;
    let ch = body.h;
    let mut view = PageViewBuilder::new(out);
    view.push_center_board(state, body);
    build_room_view_inner(&mut view, state, cx, cy0, cw, ch);
}

fn build_room_view_inner(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    cy0: f32,
    cw: f32,
    ch: f32,
) {
    view.push_label(Rect::new(cx, cy0, cw, 22.0), "Room", TEXT, 2.0);

    let sub_y = cy0 + 28.0;
    let sub_h = 32.0;
    let gap = 8.0;
    let sub_w = ((cw - gap * 3.0) / 4.0).max(80.0);
    // First sub labeled "Session" (not "Settings") so it does not collide with
    // the personal Settings bottom tab (x00b6).
    let subs = [
        (RoomSubTab::Settings, WidgetId::RoomSubSettings, "Session"),
        (RoomSubTab::Users, WidgetId::RoomSubUsers, "Users"),
        (
            RoomSubTab::Permissions,
            WidgetId::RoomSubPermissions,
            "Permissions",
        ),
        (RoomSubTab::Voice, WidgetId::RoomSubVoice, "Voice"),
    ];
    for (i, (sub, id, label)) in subs.iter().enumerate() {
        let x = cx + (sub_w + gap) * i as f32;
        let r = Rect::new(x, sub_y, sub_w, sub_h);
        let active = state.room_sub_tab == *sub;
        let base = if active {
            Color::rgba(0.18, 0.32, 0.36, 0.95)
        } else {
            BTN
        };
        view.push_rect(r, state.interact(*id, base));
        view.push_label(
            Rect::new(r.x + 8.0, r.y + 8.0, r.w - 16.0, 16.0),
            *label,
            TEXT,
            1.1,
        );
        view.register_hit(*id, r);
    }

    let body_y = sub_y + sub_h + 16.0;
    let body_h = (cy0 + ch - body_y).max(40.0);
    match state.room_sub_tab {
        RoomSubTab::Settings => {
            build_session_shell_view(view, state, cx, body_y, cw, body_h);
        }
        RoomSubTab::Users => {
            view.push_label(
                Rect::new(cx, body_y, cw, 28.0),
                "Kick (owner) - enter target sub, then Kick. Participant list later.",
                MUTED,
                1.0,
            );
            let field = Rect::new(cx, body_y + 36.0, (cw - 120.0).max(160.0), 36.0);
            let kick_btn = Rect::new(field.x + field.w + 12.0, body_y + 36.0, 100.0, 36.0);
            let kick_ok = state.room_kick_ui_enabled();
            let focused = kick_ok && state.connection.home_focus == Some(HomeField::KickSub);
            let selected = focused && state.connection.field_select_all;
            view.push_rect(
                field,
                if selected {
                    FIELD_SELECT
                } else if focused {
                    FIELD_FOCUS
                } else if kick_ok {
                    state.interact(WidgetId::RoomKickSubField, BTN)
                } else {
                    BTN
                },
            );
            let field_label = if state.room_kick_sub.is_empty() {
                "target sub (click + type)".into()
            } else {
                state.room_kick_sub.clone()
            };
            view.push_label(
                Rect::new(field.x + 12.0, field.y + 8.0, field.w - 24.0, 20.0),
                field_label,
                if kick_ok { TEXT } else { MUTED },
                1.1,
            );
            if kick_ok {
                view.register_hit(WidgetId::RoomKickSubField, field);
                view.push_rect(kick_btn, state.interact(WidgetId::RoomKickSubmit, ACCENT));
                view.push_label(
                    Rect::new(kick_btn.x + 16.0, kick_btn.y + 8.0, kick_btn.w - 32.0, 20.0),
                    "Kick",
                    TEXT,
                    1.2,
                );
                view.register_hit(WidgetId::RoomKickSubmit, kick_btn);
            } else {
                view.push_rect(kick_btn, BTN);
                view.push_label(
                    Rect::new(kick_btn.x + 16.0, kick_btn.y + 8.0, kick_btn.w - 32.0, 20.0),
                    "Kick",
                    MUTED,
                    1.2,
                );
            }
            if !state.room_kick_status.is_empty() {
                view.push_label(
                    Rect::new(cx, body_y + 84.0, cw, 28.0),
                    &state.room_kick_status,
                    MUTED,
                    1.0,
                );
            }
        }
        RoomSubTab::Permissions => {
            view.push_label(
                Rect::new(cx, body_y, cw, 40.0),
                "Permissions - editor roles (editor_subs) coming later.",
                MUTED,
                1.1,
            );
        }
        RoomSubTab::Voice => build_voice_view(view, state, cx, body_y, cw, body_h),
    }
}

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
    view: &mut PageViewBuilder<'_>,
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

/// Room → Voice: microphone, output volume, personal space, nearby peers (x0152).
///
/// The page is a fixed 960×540 canvas, so everything that must stay reachable (mic, volume,
/// shield, Mute / Block) sits in a fixed-height header; only the peer rows flex and they are
/// capped by `body_h`. Peers that do not fit are counted in the footer line, never painted
/// outside the body.
fn build_voice_view(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
    body_h: f32,
) {
    use crate::system_ui::voice_ui::short_sub;
    let v = &state.voice;
    let btn_h = 36.0;
    let gap = 8.0;
    let body_bottom = y0 + body_h;
    let mut y = y0;

    // Row A: microphone (left) and output volume `[-] 70% [+]` (right).
    // Match chrome: SelfMicState (unmute ∧ gate open), not mic_muted alone.
    // Relay loss keeps MUTED + halt banner (#526); device faults stay UNAVAILABLE.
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
        Rect::new(cx, y, 300.0_f32.min(cw), btn_h),
        mic_label,
        mic_color,
        true,
    );
    let vx = cx + 320.0;
    view.push_label(Rect::new(vx, y + 9.0, 70.0, 18.0), "Volume", TEXT, 1.1);
    push_voice_button(
        view,
        state,
        WidgetId::VoiceVolumeDec,
        Rect::new(vx + 80.0, y, 44.0, btn_h),
        "-",
        BTN,
        v.volume_pct > 0,
    );
    view.push_label(
        Rect::new(vx + 134.0, y + 9.0, 60.0, 18.0),
        format!("{}%", v.volume_pct),
        TEXT,
        1.1,
    );
    push_voice_button(
        view,
        state,
        WidgetId::VoiceVolumeInc,
        Rect::new(vx + 194.0, y, 44.0, btn_h),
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

    // Row B: personal space. Adults may opt out; minors are locked on (and relay-only).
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
        Rect::new(cx, y, 360.0_f32.min(cw), btn_h),
        shield_label,
        if v.shield_effective { ACCENT } else { BTN },
        !v.shield_locked,
    );
    let safe_label = if v.safe_mode {
        "Safe Mode: ON"
    } else {
        "Safe Mode: OFF"
    };
    let safe_w = (cw - 380.0).clamp(120.0, 200.0);
    push_voice_button(
        view,
        state,
        WidgetId::VoiceSafeModeToggle,
        Rect::new(cx + 380.0, y, safe_w, btn_h),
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

    // Row C: list header with the actions for the selected peer.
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
    // Report (x0154): always available (a selected row → details, otherwise the picker of
    // people met recently, who may already have left).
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
    y += btn_h + 4.0;

    // Peer rows: as many as fit above the footer line.
    let footer_h = 20.0;
    let row_h = 26.0;
    let fit = ((body_bottom - footer_h - y) / row_h).floor().max(0.0) as usize;
    let mut painted = 0usize;
    for (peer, id) in v.peers.iter().zip(VOICE_PEER_ROW_IDS).take(fit) {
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
    view.push_label(
        Rect::new(cx, body_bottom - footer_h, cw, footer_h - 2.0),
        footer,
        MUTED,
        1.0,
    );
}
