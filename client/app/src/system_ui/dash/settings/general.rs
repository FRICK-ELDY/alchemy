//! Settings categories: Locomotion, Interface, Laser, Server Operator, Safety, and Debug.

use super::super::metrics::{
    laser_show_reset_widths, SETTINGS_LASER_ROWS_TOP, SETTINGS_LASER_ROW_H,
};
use super::super::*;

fn laser_float_widgets(param: LaserFloatParam) -> (WidgetId, WidgetId) {
    match param {
        LaserFloatParam::SmoothSpeed => (WidgetId::LaserSmoothDec, WidgetId::LaserSmoothInc),
        LaserFloatParam::ModulateStartAngle => {
            (WidgetId::LaserModStartDec, WidgetId::LaserModStartInc)
        }
        LaserFloatParam::ModulateEndAngle => (WidgetId::LaserModEndDec, WidgetId::LaserModEndInc),
        LaserFloatParam::ModulateExponent => (WidgetId::LaserModExpDec, WidgetId::LaserModExpInc),
        LaserFloatParam::ModulateSpeedMultiplier => {
            (WidgetId::LaserModMulDec, WidgetId::LaserModMulInc)
        }
        LaserFloatParam::Stickiness => (WidgetId::LaserStickDec, WidgetId::LaserStickInc),
        LaserFloatParam::ShowPrimaryMin => {
            (WidgetId::LaserPrimaryMinDec, WidgetId::LaserPrimaryMinInc)
        }
    }
}

pub(super) fn paint_settings_locomotion(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
) {
    view.push_label(
        Rect::new(cx + 24.0, y0, cw - 48.0, 24.0),
        "Locomotion",
        TEXT,
        2.0,
    );
    view.push_label(
        Rect::new(cx + 24.0, y0 + 32.0, cw - 48.0, 22.0),
        &state.max_speed_label,
        TEXT,
        1.5,
    );

    let toggle = Rect::new(cx + 24.0, y0 + 64.0, (cw - 48.0).min(420.0), 40.0);
    view.push_rect(toggle, state.interact(WidgetId::TurnModeToggle, ACCENT));
    view.push_label(
        Rect::new(toggle.x + 16.0, toggle.y + 10.0, toggle.w - 32.0, 22.0),
        &state.turn_mode_label,
        TEXT,
        1.4,
    );
    view.register_hit(WidgetId::TurnModeToggle, toggle);

    view.push_label(
        Rect::new(cx + 24.0, y0 + 116.0, cw - 48.0, 18.0),
        &state.snap_degrees_label,
        TEXT,
        1.2,
    );
    view.push_label(
        Rect::new(cx + 24.0, y0 + 138.0, cw - 48.0, 18.0),
        &state.smooth_turn_label,
        TEXT,
        1.2,
    );

    let hs = Rect::new(cx + 24.0, y0 + 168.0, (cw - 48.0).min(520.0), 40.0);
    let hs_color = if state.hotswitch_available {
        state.interact(WidgetId::HotswitchAutoToggle, ACCENT)
    } else {
        Color::rgba(0.25, 0.26, 0.28, 1.0)
    };
    view.push_rect(hs, hs_color);
    view.push_label(
        Rect::new(hs.x + 16.0, hs.y + 10.0, hs.w - 32.0, 22.0),
        &state.hotswitch_label,
        TEXT,
        1.4,
    );
    if state.hotswitch_available {
        view.register_hit(WidgetId::HotswitchAutoToggle, hs);
    }
}

pub(super) fn paint_settings_interface(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
) {
    view.push_label(
        Rect::new(cx + 24.0, y0, cw - 48.0, 22.0),
        "Interface",
        TEXT,
        1.8,
    );
    view.push_label(
        Rect::new(cx + 24.0, y0 + 26.0, cw - 48.0, 36.0),
        "Show controls hint in Desktop 3D view after 3s idle (XR mode unaffected).",
        MUTED,
        1.0,
    );
    let btn = Rect::new(cx + 24.0, y0 + 68.0, (cw - 48.0).min(520.0), 40.0);
    let base = if state.show_desktop_hud_help {
        ACCENT
    } else {
        BTN
    };
    view.push_rect(
        btn,
        state.interact(WidgetId::SettingsDesktopHudHelpToggle, base),
    );
    view.push_label(
        Rect::new(btn.x + 16.0, btn.y + 10.0, btn.w - 32.0, 22.0),
        if state.show_desktop_hud_help {
            "Idle controls hint (Desktop): ON"
        } else {
            "Idle controls hint (Desktop): OFF"
        },
        TEXT,
        1.4,
    );
    view.register_hit(WidgetId::SettingsDesktopHudHelpToggle, btn);
}

pub(super) fn paint_settings_laser(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    laser_y: f32,
    cw: f32,
) {
    view.push_label(
        Rect::new(cx + 24.0, laser_y, cw - 48.0, 22.0),
        "Laser",
        TEXT,
        1.8,
    );
    view.push_label(
        Rect::new(cx + 24.0, laser_y + 22.0, cw - 48.0, 16.0),
        "XR: ShowPrimaryMin + Smooth/Modulate. Stick -> Desktop Lens (XR Stick -> later).",
        MUTED,
        0.95,
    );
    let row_w = (cw - 48.0).max(0.0);
    let (show_w, gap, reset_w) = laser_show_reset_widths(row_w);
    let show_d = Rect::new(cx + 24.0, laser_y + 40.0, show_w, 36.0);
    if show_w > 0.0 {
        view.push_rect(
            show_d,
            state.interact(WidgetId::LaserShowInDesktopToggle, ACCENT),
        );
        view.push_label(
            Rect::new(
                show_d.x + 12.0,
                show_d.y + 8.0,
                (show_d.w - 24.0).max(0.0),
                20.0,
            ),
            if state.laser.show_lasers_in_desktop_mode {
                "ShowInDesktop: ON (-> L3)"
            } else {
                "ShowInDesktop: OFF"
            },
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::LaserShowInDesktopToggle, show_d);
    }
    if reset_w > 0.0 {
        let reset = Rect::new(show_d.x + show_d.w + gap, laser_y + 40.0, reset_w, 36.0);
        view.push_rect(reset, state.interact(WidgetId::LaserResetDefaults, BTN));
        view.push_label(
            Rect::new(
                reset.x + 10.0,
                reset.y + 8.0,
                (reset.w - 20.0).max(0.0),
                20.0,
            ),
            "Reset defaults",
            TEXT,
            1.15,
        );
        view.register_hit(WidgetId::LaserResetDefaults, reset);
    }
    let mut row_y = laser_y + SETTINGS_LASER_ROWS_TOP;
    for param in LaserFloatParam::ALL {
        let label = state.laser.format_float_label(param);
        view.push_label(
            Rect::new(cx + 24.0, row_y, cw - 48.0, 18.0),
            label,
            TEXT,
            1.1,
        );
        let (dec_id, inc_id) = laser_float_widgets(param);
        let dec = Rect::new(cx + 24.0, row_y + 20.0, 44.0, 28.0);
        let inc = Rect::new(cx + 76.0, row_y + 20.0, 44.0, 28.0);
        view.push_rect(dec, state.interact(dec_id, BTN));
        view.push_label(
            Rect::new(dec.x + 14.0, dec.y + 6.0, 20.0, 16.0),
            "-",
            TEXT,
            1.3,
        );
        view.register_hit(dec_id, dec);
        view.push_rect(inc, state.interact(inc_id, BTN));
        view.push_label(
            Rect::new(inc.x + 14.0, inc.y + 6.0, 20.0, 16.0),
            "+",
            TEXT,
            1.3,
        );
        view.register_hit(inc_id, inc);
        row_y += SETTINGS_LASER_ROW_H;
    }
}

pub(super) fn paint_settings_server_operator(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    so_y: f32,
    cw: f32,
) {
    view.push_label(
        Rect::new(cx + 24.0, so_y, cw - 48.0, 22.0),
        "Server Operator",
        TEXT,
        1.8,
    );
    view.push_label(
        Rect::new(cx + 24.0, so_y + 26.0, cw - 48.0, 36.0),
        "Hosts a world on this PC (CPU/GPU load). Not recommended on weak machines.",
        MUTED,
        1.0,
    );
    let so = Rect::new(cx + 24.0, so_y + 68.0, (cw - 48.0).min(520.0), 40.0);
    view.push_rect(so, state.interact(WidgetId::ServerOperatorToggle, ACCENT));
    view.push_label(
        Rect::new(so.x + 16.0, so.y + 10.0, so.w - 32.0, 22.0),
        if state.server_operator {
            "Server Operator: ON - Organizing enabled"
        } else {
            "Server Operator: OFF - join only"
        },
        TEXT,
        1.4,
    );
    view.register_hit(WidgetId::ServerOperatorToggle, so);

    if state.session_shell_active() && !state.connection.home_status.is_empty() {
        view.push_label(
            Rect::new(cx + 24.0, so_y + 116.0, cw - 48.0, 28.0),
            &state.connection.home_status,
            Color::rgba(0.95, 0.75, 0.35, 1.0),
            1.1,
        );
    }
}

pub(super) fn paint_settings_safety(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    safety_y: f32,
    cw: f32,
) {
    // Safety (x0154): report someone met recently, also after leaving the room.
    view.push_label(
        Rect::new(cx + 24.0, safety_y, cw - 48.0, 22.0),
        "Safety",
        TEXT,
        1.8,
    );
    let entry = &state.report.entry;
    let can_report = entry.recents > 0;
    let report_btn = Rect::new(cx + 24.0, safety_y + 28.0, (cw - 48.0).min(420.0), 36.0);
    view.push_rect(
        report_btn,
        if can_report {
            state.interact(WidgetId::SettingsReportOpen, BTN_DANGER)
        } else {
            Color::rgba(0.18, 0.18, 0.20, 0.85)
        },
    );
    view.push_label(
        Rect::new(
            report_btn.x + 14.0,
            report_btn.y + 9.0,
            report_btn.w - 28.0,
            18.0,
        ),
        "Report a recent participant...",
        if can_report { TEXT } else { MUTED },
        1.2,
    );
    if can_report {
        view.register_hit(WidgetId::SettingsReportOpen, report_btn);
    }
    let safety_hint = match &entry.draft {
        Some((who, secs)) => format!(
            "Kept audio of {who}: {} left (memory only).",
            crate::voice::report::clock(*secs)
        ),
        None if can_report => {
            "Works after leaving a room, with or without audio. Names only are remembered."
                .to_owned()
        }
        None => "Nobody to report yet (people you meet in a room appear here).".to_owned(),
    };
    view.push_label(
        Rect::new(cx + 24.0, safety_y + 70.0, cw - 48.0, 18.0),
        safety_hint,
        MUTED,
        1.0,
    );
}

pub(super) fn paint_settings_debug(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
) {
    let adv_y = y0;

    view.push_label(
        Rect::new(cx + 24.0, adv_y, cw - 48.0, 22.0),
        "Advanced room (debug)",
        TEXT,
        1.8,
    );
    view.push_label(
        Rect::new(cx + 24.0, adv_y + 26.0, cw - 48.0, 28.0),
        "Prefer Main hub for catalog Join/Host. These use a fixed ROOM_ID (env retarget).",
        MUTED,
        1.0,
    );

    let room_field = Rect::new(cx + 24.0, adv_y + 60.0, (cw - 48.0).min(420.0), 36.0);
    let room_editable = state.connection.home_logged_in_as.is_some();
    let room_focused = room_editable && state.connection.home_focus == Some(HomeField::RoomId);
    let room_selected = room_focused && state.connection.field_select_all;
    view.push_rect(
        room_field,
        if room_selected {
            FIELD_SELECT
        } else if room_focused {
            FIELD_FOCUS
        } else if room_editable {
            state.interact(WidgetId::SettingsRoomId, BTN)
        } else {
            BTN
        },
    );
    let room_label = if !room_editable {
        if state.room.home_room_id.is_empty() {
            "room_id (sign in to edit)".into()
        } else {
            format!("room_id: {} (sign in to edit)", state.room.home_room_id)
        }
    } else if state.room.home_room_id.is_empty() {
        "room_id (click + type)".into()
    } else {
        format!("room_id: {}", state.room.home_room_id)
    };
    view.push_label(
        Rect::new(
            room_field.x + 12.0,
            room_field.y + 8.0,
            room_field.w - 24.0,
            20.0,
        ),
        room_label,
        if room_editable { TEXT } else { MUTED },
        1.2,
    );
    if room_editable {
        view.register_hit(WidgetId::SettingsRoomId, room_field);
    }

    let btn_y = adv_y + 108.0;
    let row_w = (cw - 48.0).max(1.0);
    let side_by_side = row_w >= 356.0;
    let join = Rect::new(cx + 24.0, btn_y, 160.0_f32.min(row_w), 40.0);
    let start = if side_by_side {
        Rect::new(
            cx + 200.0,
            btn_y,
            180.0_f32.min((row_w - 176.0).max(1.0)),
            40.0,
        )
    } else {
        Rect::new(cx + 24.0, btn_y + 48.0, 180.0_f32.min(row_w), 40.0)
    };
    let status_y = if side_by_side {
        btn_y + 48.0
    } else {
        btn_y + 96.0
    };
    // Join / Start are PCVR-delegable (x0123 Start · x0124 Join); Desktop owns HTTP.
    let signed_in = state.connection.home_logged_in_as.is_some();
    let not_in_session = !state.session_shell_active();
    let join_ok = signed_in && not_in_session;
    let start_ok = signed_in && not_in_session;
    if join_ok {
        view.push_rect(join, state.interact(WidgetId::SettingsJoinRoom, BTN));
        view.push_label(
            Rect::new(join.x + 12.0, join.y + 10.0, join.w - 24.0, 20.0),
            "Join room",
            TEXT,
            1.3,
        );
        view.register_hit(WidgetId::SettingsJoinRoom, join);
    } else {
        let join_l = if state.session_shell_active() {
            "Join (Leave first)"
        } else if state.connection.home_logged_in_as.is_none() {
            "Join (sign in)"
        } else {
            "Join (Desktop)"
        };
        view.push_rect(join, BTN);
        view.push_label(
            Rect::new(join.x + 12.0, join.y + 10.0, join.w - 24.0, 20.0),
            join_l,
            MUTED,
            1.2,
        );
    }
    if start_ok {
        view.push_rect(
            start,
            state.interact(WidgetId::SettingsStartSession, ACCENT),
        );
        view.push_label(
            Rect::new(start.x + 12.0, start.y + 10.0, start.w - 24.0, 20.0),
            "Start session",
            TEXT,
            1.3,
        );
        view.register_hit(WidgetId::SettingsStartSession, start);
    } else {
        let start_l = if state.session_shell_active() {
            "Start (Leave first)"
        } else {
            "Start (sign in)"
        };
        view.push_rect(start, BTN);
        view.push_label(
            Rect::new(start.x + 12.0, start.y + 10.0, start.w - 24.0, 20.0),
            start_l,
            MUTED,
            1.2,
        );
    }
    view.push_label(
        Rect::new(cx + 24.0, status_y, (cw - 48.0).max(1.0), 18.0),
        &state.connection.home_status,
        MUTED,
        1.0,
    );
}
