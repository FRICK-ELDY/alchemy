//! Settings page view (Laser / Server Operator / Hierarchy).

use super::metrics::{
    laser_show_reset_widths, settings_content_height, settings_server_operator_y,
    SETTINGS_LASER_ROWS_TOP, SETTINGS_LASER_ROW_H, SETTINGS_LASER_Y,
};
use super::*;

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

const HIERARCHY_ROW_IDS: [WidgetId; 8] = [
    WidgetId::HierarchyRow0,
    WidgetId::HierarchyRow1,
    WidgetId::HierarchyRow2,
    WidgetId::HierarchyRow3,
    WidgetId::HierarchyRow4,
    WidgetId::HierarchyRow5,
    WidgetId::HierarchyRow6,
    WidgetId::HierarchyRow7,
];

pub(crate) fn build_settings_view(out: &mut AdaptedLayout, state: &DashState) {
    let panel = state.settings_panel_rect();
    let panel_h = panel.h;
    let content_h = settings_content_height(state);
    let max_scroll = (content_h - panel_h).max(0.0);
    let scroll = state.settings_scroll.clamp(0.0, max_scroll);
    let cx = panel.x;
    let cy0 = panel.y;
    let cw = panel.w;
    let y0 = cy0 - scroll;
    let mut view = PageViewBuilder::new(out);

    view.push_rect(panel, Color::rgba(0.12, 0.13, 0.16, 1.0));
    view.with_clip(panel, |view| {
        view.push_label(
            Rect::new(cx + 24.0, y0 + 16.0, cw - 48.0, 24.0),
            "Locomotion",
            TEXT,
            2.0,
        );
        view.push_label(
            Rect::new(cx + 24.0, y0 + 48.0, cw - 48.0, 22.0),
            &state.max_speed_label,
            TEXT,
            1.5,
        );

        let toggle = Rect::new(cx + 24.0, y0 + 80.0, (cw - 48.0).min(420.0), 40.0);
        view.push_rect(toggle, state.interact(WidgetId::TurnModeToggle, ACCENT));
        view.push_label(
            Rect::new(toggle.x + 16.0, toggle.y + 10.0, toggle.w - 32.0, 22.0),
            &state.turn_mode_label,
            TEXT,
            1.4,
        );
        view.register_hit(WidgetId::TurnModeToggle, toggle);

        view.push_label(
            Rect::new(cx + 24.0, y0 + 132.0, cw - 48.0, 18.0),
            &state.snap_degrees_label,
            TEXT,
            1.2,
        );
        view.push_label(
            Rect::new(cx + 24.0, y0 + 154.0, cw - 48.0, 18.0),
            &state.smooth_turn_label,
            TEXT,
            1.2,
        );

        let hs = Rect::new(cx + 24.0, y0 + 184.0, (cw - 48.0).min(520.0), 40.0);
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

        let laser_y = y0 + SETTINGS_LASER_Y;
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

        let so_y = y0 + settings_server_operator_y();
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

        let mut adv_y = so_y + 124.0;
        if state.session_shell_active() && !state.home_status.is_empty() {
            view.push_label(
                Rect::new(cx + 24.0, so_y + 116.0, cw - 48.0, 28.0),
                &state.home_status,
                Color::rgba(0.95, 0.75, 0.35, 1.0),
                1.1,
            );
            adv_y = so_y + 152.0;
        }

        view.push_label(
            Rect::new(cx + 24.0, adv_y, cw - 48.0, 22.0),
            "Hierarchy (Epoch)",
            TEXT,
            1.8,
        );
        let hier_up = Rect::new(cx + 24.0, adv_y + 26.0, 72.0, 28.0);
        let hier_dn = Rect::new(cx + 104.0, adv_y + 26.0, 72.0, 28.0);
        view.push_rect(hier_up, state.interact(WidgetId::HierarchyScrollUp, BTN));
        view.push_label(
            Rect::new(hier_up.x + 12.0, hier_up.y + 6.0, 48.0, 16.0),
            "Up",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::HierarchyScrollUp, hier_up);
        view.push_rect(hier_dn, state.interact(WidgetId::HierarchyScrollDown, BTN));
        view.push_label(
            Rect::new(hier_dn.x + 8.0, hier_dn.y + 6.0, 56.0, 16.0),
            "Down",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::HierarchyScrollDown, hier_dn);
        let collapse_armed = state
            .hierarchy_selected
            .and_then(|id| {
                state
                    .hierarchy_rows
                    .iter()
                    .find(|r| r.row_id == id)
                    .map(|r| r.has_children)
            })
            .unwrap_or(false);
        let hier_col = Rect::new(cx + 184.0, adv_y + 26.0, 110.0, 28.0);
        if collapse_armed {
            view.push_rect(hier_col, state.interact(WidgetId::HierarchyCollapse, BTN));
            view.push_label(
                Rect::new(hier_col.x + 8.0, hier_col.y + 6.0, 94.0, 16.0),
                "Collapse",
                TEXT,
                1.2,
            );
            view.register_hit(WidgetId::HierarchyCollapse, hier_col);
        } else {
            view.push_rect(hier_col, BTN);
            view.push_label(
                Rect::new(hier_col.x + 8.0, hier_col.y + 6.0, 94.0, 16.0),
                "Collapse",
                MUTED,
                1.2,
            );
        }

        let mut hier_y = adv_y + 60.0;
        let hier_row_h = 26.0;
        if state.hierarchy_rows.is_empty() {
            view.push_label(
                Rect::new(cx + 24.0, hier_y, cw - 48.0, 18.0),
                "No Epoch rows yet (join a Live room).",
                MUTED,
                1.0,
            );
            hier_y += 28.0;
        } else {
            for (i, row) in state.hierarchy_rows.iter().take(8).enumerate() {
                let id = HIERARCHY_ROW_IDS[i];
                let row_r = Rect::new(cx + 24.0, hier_y, cw - 48.0, hier_row_h);
                let selected = state.hierarchy_selected == Some(row.row_id);
                let base = if selected {
                    Color::rgba(0.22, 0.36, 0.30, 1.0)
                } else {
                    BTN
                };
                view.push_rect(row_r, state.interact(id, base));
                view.push_label(
                    Rect::new(cx + 36.0, hier_y + 4.0, cw - 72.0, 18.0),
                    row.label(),
                    TEXT,
                    0.95,
                );
                view.register_hit(id, row_r);
                hier_y += hier_row_h + 3.0;
            }
        }
        adv_y = hier_y + 8.0;

        if !state.epoch_xray_text.is_empty() {
            view.push_label(
                Rect::new(cx + 24.0, adv_y, cw - 48.0, 22.0),
                "Tape X-Ray",
                TEXT,
                1.8,
            );
            view.push_label(
                Rect::new(cx + 24.0, adv_y + 26.0, cw - 48.0, 88.0),
                &state.epoch_xray_text,
                MUTED,
                0.95,
            );
            adv_y += 120.0;
        }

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
        let room_editable = state.home_logged_in_as.is_some();
        let room_focused = room_editable && state.home_focus == Some(HomeField::RoomId);
        view.push_rect(
            room_field,
            if room_focused {
                ACCENT
            } else if room_editable {
                state.interact(WidgetId::SettingsRoomId, BTN)
            } else {
                BTN
            },
        );
        let room_label = if !room_editable {
            if state.home_room_id.is_empty() {
                "room_id (sign in to edit)".into()
            } else {
                format!("room_id: {} (sign in to edit)", state.home_room_id)
            }
        } else if state.home_room_id.is_empty() {
            "room_id (click + type)".into()
        } else {
            format!("room_id: {}", state.home_room_id)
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
        let join = Rect::new(cx + 24.0, btn_y, 160.0, 40.0);
        let start = Rect::new(cx + 200.0, btn_y, 180.0, 40.0);
        // Join stays Desktop-owned HTTP until x0124. Start is PCVR-delegable (x0123).
        let signed_in = state.home_logged_in_as.is_some();
        let not_in_session = !state.session_shell_active();
        let join_ok = signed_in && state.home_session_actions_enabled && not_in_session;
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
            } else if state.home_logged_in_as.is_none() {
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
            Rect::new(cx + 24.0, btn_y + 48.0, cw - 48.0, 18.0),
            &state.home_status,
            MUTED,
            1.0,
        );
    });

    if max_scroll > 1.0 {
        let up = Rect::new(cx + cw - 44.0, cy0 + 8.0, 36.0, 28.0);
        let down = Rect::new(cx + cw - 44.0, cy0 + panel_h - 36.0, 36.0, 28.0);
        view.push_rect(up, state.interact(WidgetId::SettingsScrollUp, BTN));
        view.push_label(
            Rect::new(up.x + 10.0, up.y + 6.0, 16.0, 16.0),
            "^",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::SettingsScrollUp, up);
        view.push_rect(down, state.interact(WidgetId::SettingsScrollDown, BTN));
        view.push_label(
            Rect::new(down.x + 10.0, down.y + 6.0, 16.0, 16.0),
            "v",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::SettingsScrollDown, down);
    }
}
