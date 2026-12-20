//! Room sub-tab shell, Session overlay→canonical Save view, and Users/Permissions sub-tabs.

use super::super::*;
use super::voice::build_voice_view;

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
pub(in super::super) fn room_save_status_is_progress(status: &str) -> bool {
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
