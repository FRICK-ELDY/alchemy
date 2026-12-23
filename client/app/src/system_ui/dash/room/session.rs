//! Room sub-tab shell, Session overlay→canonical Save view, and Users/Permissions sub-tabs.

use super::super::metrics::{settings_scrollbar_geom, SETTINGS_SCROLLBAR_GUTTER};
use super::super::*;
use super::voice::{build_voice_view, voice_content_height};

const ROOM_PAD: f32 = 16.0;

fn room_header_height(inner_w: f32) -> f32 {
    // Title(28) + sub-tabs (1 row = 32; narrow <360dp wraps 2 cols: 4 tabs = 70, 5 tabs = 108) + gap(14).
    #[cfg(not(feature = "ai-experimental"))]
    let sub_h = if inner_w < 360.0 { 70.0 } else { 32.0 };
    #[cfg(feature = "ai-experimental")]
    let sub_h = if inner_w < 360.0 { 108.0 } else { 32.0 };
    28.0 + sub_h + 14.0
}

/// Scrollable body viewport inside the Room page board (below title + sub-tabs · s-979).
pub(crate) fn room_scroll_viewport_rect(state: &DashState) -> Rect {
    let body = page_body_rect(state);
    let inner_w = (body.w - ROOM_PAD * 2.0).max(1.0);
    let header_h = room_header_height(inner_w);
    let y = body.y + ROOM_PAD + header_h;
    let h = (body.y + body.h - ROOM_PAD - y).max(40.0);
    Rect::new(body.x + ROOM_PAD, y, inner_w, h)
}

fn session_shell_content_height(state: &DashState, cw: f32) -> f32 {
    let btn_h = 36.0;
    let gap = 10.0;
    let mut y = 28.0;
    if state.room.worlds_key_stale {
        y += 26.0;
        let side = cw >= 332.0;
        y += if side {
            btn_h + gap
        } else {
            btn_h * 2.0 + gap * 2.0
        };
    } else if state.room.worlds_waiting_host {
        y += 40.0;
        let host_cta = state.room.worlds_can_host_rescue
            || state.room.worlds_can_takeover
            || state.room.worlds_nominated_host;
        let second_w = if state.server_operator { 220.0 } else { 260.0 };
        let side = !host_cta || cw >= 160.0 + 12.0 + second_w;
        y += if side {
            btn_h + gap
        } else {
            btn_h * 2.0 + gap * 2.0
        };
        if host_cta && !state.server_operator {
            y += 36.0;
        }
    } else if state.room.worlds_in_room {
        y += 26.0 + btn_h + gap;
    }
    let skip_status_dup = state.room.worlds_waiting_host
        && state.room.worlds_host_disconnect
        && state.room.worlds_status == HOST_CONNECTION_LOST_MSG;
    if !state.room.worlds_status.is_empty() && !skip_status_dup {
        y += 24.0;
    }
    // Save Changes button (y+8, h=36) + help label (+42, h=32) + bottom pad(12).
    y + 8.0 + 42.0 + 32.0 + 12.0
}

fn room_users_content_height(state: &DashState, cw: f32) -> f32 {
    let side = cw >= 280.0;
    let base = if side { 84.0 } else { 128.0 };
    let status_h = if state.room_kick_status.is_empty() {
        0.0
    } else {
        36.0
    };
    base + status_h + 12.0
}

/// Content height for the active Room sub-tab (matches paint layout · s-979).
pub(crate) fn room_scroll_content_height(state: &DashState) -> f32 {
    let viewport = room_scroll_viewport_rect(state);
    let raw_h = room_sub_content_height_for_width(state, viewport.w);
    if raw_h > viewport.h + 1.0 {
        let cw = (viewport.w - SETTINGS_SCROLLBAR_GUTTER).max(1.0);
        room_sub_content_height_for_width(state, cw)
    } else {
        raw_h
    }
}

fn room_sub_content_height_for_width(state: &DashState, cw: f32) -> f32 {
    match state.room_sub_tab {
        RoomSubTab::Settings => session_shell_content_height(state, cw),
        RoomSubTab::Users => room_users_content_height(state, cw),
        RoomSubTab::Permissions => 52.0,
        RoomSubTab::Voice => voice_content_height(state, cw),
        #[cfg(feature = "ai-experimental")]
        RoomSubTab::Ai => super::ai::ai_content_height(state, cw),
    }
}

/// In-room session shell only (x007c). Catalog lives on MainHub - no Worlds tab body.
fn build_session_shell_view(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    cy0: f32,
    cw: f32,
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
        let side = cw >= 332.0;
        let rejoin_w = 160.0_f32.min(cw);
        let rejoin = Rect::new(cx, y, rejoin_w, btn_h);
        view.push_rect(rejoin, state.interact(WidgetId::WorldsRejoin, ACCENT));
        view.push_label(
            Rect::new(
                rejoin.x + 12.0,
                rejoin.y + 10.0,
                (rejoin.w - 24.0).max(1.0),
                16.0,
            ),
            "Rejoin room",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::WorldsRejoin, rejoin);
        let leave = if side {
            Rect::new(cx + 172.0, y, 160.0_f32.min((cw - 172.0).max(1.0)), btn_h)
        } else {
            y += btn_h + gap;
            Rect::new(cx, y, 160.0_f32.min(cw), btn_h)
        };
        view.push_rect(leave, state.interact(WidgetId::WorldsLeave, BTN_DANGER));
        view.push_label(
            Rect::new(
                leave.x + 12.0,
                leave.y + 10.0,
                (leave.w - 24.0).max(1.0),
                16.0,
            ),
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
        let leave = Rect::new(cx, y, 160.0_f32.min(cw), btn_h);
        view.push_rect(leave, state.interact(WidgetId::WorldsLeave, BTN_DANGER));
        view.push_label(
            Rect::new(
                leave.x + 12.0,
                leave.y + 10.0,
                (leave.w - 24.0).max(1.0),
                16.0,
            ),
            "Leave session",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::WorldsLeave, leave);
        let host_cta = state.room.worlds_can_host_rescue
            || state.room.worlds_can_takeover
            || state.room.worlds_nominated_host;
        if host_cta {
            let second_w = if state.server_operator { 220.0 } else { 260.0 };
            let side = cw >= 160.0 + 12.0 + second_w;
            let (cta_x, cta_y, cta_w) = if side {
                (cx + 172.0, y, second_w.min((cw - 172.0).max(1.0)))
            } else {
                y += btn_h + gap;
                (cx, y, second_w.min(cw))
            };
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
                let rescue = Rect::new(cta_x, cta_y, cta_w, btn_h);
                view.push_rect(rescue, state.interact(widget, ACCENT));
                view.push_label(
                    Rect::new(
                        rescue.x + 12.0,
                        rescue.y + 10.0,
                        (rescue.w - 24.0).max(1.0),
                        16.0,
                    ),
                    label,
                    TEXT,
                    1.2,
                );
                view.register_hit(widget, rescue);
            } else {
                // Avoid Settings deadlock: enable here (or via Settings tab while in-room).
                let enable = Rect::new(cta_x, cta_y, cta_w, btn_h);
                view.push_rect(
                    enable,
                    state.interact(WidgetId::ServerOperatorToggle, ACCENT),
                );
                view.push_label(
                    Rect::new(
                        enable.x + 10.0,
                        enable.y + 10.0,
                        (enable.w - 20.0).max(1.0),
                        16.0,
                    ),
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
        let leave = Rect::new(cx, y, 160.0_f32.min(cw), btn_h);
        view.push_rect(leave, state.interact(WidgetId::WorldsLeave, BTN_DANGER));
        view.push_label(
            Rect::new(
                leave.x + 12.0,
                leave.y + 10.0,
                (leave.w - 24.0).max(1.0),
                16.0,
            ),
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
    let save = Rect::new(cx, y + 8.0, 180.0_f32.min(cw), 36.0);
    let soft_enabled = state.room_save_soft_enabled();
    let save_bg = if soft_enabled {
        state.interact(WidgetId::RoomSaveChanges, ACCENT)
    } else {
        Color::rgba(0.18, 0.18, 0.20, 0.85)
    };
    let save_fg = if soft_enabled { TEXT } else { MUTED };
    view.push_rect(save, save_bg);
    view.push_label(
        Rect::new(save.x + 12.0, save.y + 10.0, (save.w - 24.0).max(1.0), 16.0),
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
pub(in super::super) fn room_save_status_is_progress(status: &str) -> bool {
    status.starts_with("saving") || status == INTENT_BIND_PENDING_STATUS
}

/// Room tab body: Settings / Users / Permissions / Voice sub-menus with scrollable body (s-979).
pub(crate) fn build_room_view(out: &mut AdaptedLayout, state: &DashState) {
    let body = page_body_rect(state);
    let mut view = PageViewBuilder::new(out);
    view.push_center_board(state, body);

    let cx = body.x + ROOM_PAD;
    let cy0 = body.y + ROOM_PAD;
    let cw = (body.w - ROOM_PAD * 2.0).max(1.0);
    view.with_clip(body, |view| {
        view.push_label(Rect::new(cx, cy0, cw, 22.0), "Room", TEXT, 2.0);
        let sub_y = cy0 + 28.0;
        let sub_h = 32.0;
        let gap = 8.0;
        #[cfg(not(feature = "ai-experimental"))]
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
        #[cfg(feature = "ai-experimental")]
        let subs = [
            (RoomSubTab::Settings, WidgetId::RoomSubSettings, "Session"),
            (RoomSubTab::Users, WidgetId::RoomSubUsers, "Users"),
            (
                RoomSubTab::Permissions,
                WidgetId::RoomSubPermissions,
                "Permissions",
            ),
            (RoomSubTab::Voice, WidgetId::RoomSubVoice, "Voice"),
            (RoomSubTab::Ai, WidgetId::RoomSubAi, "AI"),
        ];
        let two_by_two = cw < 360.0;
        let cols = if two_by_two { 2 } else { subs.len() };
        let sub_w = ((cw - gap * (cols as f32 - 1.0)) / cols as f32).max(1.0);
        for (i, (sub, id, label)) in subs.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let x = cx + (sub_w + gap) * col as f32;
            let y = sub_y + (sub_h + 6.0) * row as f32;
            let r = Rect::new(x, y, sub_w, sub_h);
            let active = state.room_sub_tab == *sub;
            let base = if active {
                Color::rgba(0.18, 0.32, 0.36, 0.95)
            } else {
                BTN
            };
            view.push_rect(r, state.interact(*id, base));
            view.push_label(
                Rect::new(r.x + 8.0, r.y + 8.0, (r.w - 16.0).max(1.0), 16.0),
                *label,
                TEXT,
                1.1,
            );
            view.register_hit(*id, r);
        }
    });

    let viewport = room_scroll_viewport_rect(state);
    let content_h = room_scroll_content_height(state);
    let max_scroll = (content_h - viewport.h).max(0.0);
    let scroll = state.page_scroll.clamp(0.0, max_scroll);
    let bar = settings_scrollbar_geom(viewport, content_h, scroll);
    let content_w = if bar.is_some() {
        (viewport.w - SETTINGS_SCROLLBAR_GUTTER).max(1.0)
    } else {
        viewport.w
    };
    let y0 = viewport.y - scroll;

    view.with_clip(viewport, |view| match state.room_sub_tab {
        RoomSubTab::Settings => {
            build_session_shell_view(view, state, viewport.x, y0, content_w);
        }
        RoomSubTab::Users => {
            super::users::build_room_users_view(view, state, viewport.x, y0, content_w);
        }
        RoomSubTab::Permissions => {
            super::users::build_room_permissions_view(view, viewport.x, y0, content_w);
        }
        RoomSubTab::Voice => build_voice_view(view, state, viewport.x, y0, content_w),
        #[cfg(feature = "ai-experimental")]
        RoomSubTab::Ai => super::ai::build_room_ai_view(view, state, viewport.x, y0, content_w),
    });

    if let Some(bar) = bar {
        push_scrollbar(
            &mut view,
            state,
            bar,
            WidgetId::PageScrollTrack,
            WidgetId::PageScrollThumb,
        );
    }
}
