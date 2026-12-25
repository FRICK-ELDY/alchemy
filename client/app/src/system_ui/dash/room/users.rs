//! Room Users (owner Kick) and Permissions sub-tab views (s-979).

use super::super::*;

pub(super) fn build_room_users_view(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    x0: f32,
    y0: f32,
    content_w: f32,
) {
    view.push_label(
        Rect::new(x0, y0, content_w, 28.0),
        "Kick (owner) - enter target sub, then Kick. Participant list later.",
        MUTED,
        1.0,
    );
    let side = content_w >= 280.0;
    let field_w = if side {
        (content_w - 112.0).max(120.0)
    } else {
        content_w
    };
    let field = Rect::new(x0, y0 + 36.0, field_w, 36.0);
    let kick_btn = if side {
        Rect::new(
            field.x + field.w + 12.0,
            y0 + 36.0,
            (x0 + content_w - (field.x + field.w + 12.0)).max(64.0),
            36.0,
        )
    } else {
        Rect::new(x0, y0 + 80.0, 120.0_f32.min(content_w), 36.0)
    };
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
        Rect::new(
            field.x + 12.0,
            field.y + 8.0,
            (field.w - 24.0).max(1.0),
            20.0,
        ),
        field_label,
        if kick_ok { TEXT } else { MUTED },
        1.1,
    );
    if kick_ok {
        view.register_hit(WidgetId::RoomKickSubField, field);
        view.push_rect(kick_btn, state.interact(WidgetId::RoomKickSubmit, ACCENT));
        view.push_label(
            Rect::new(
                kick_btn.x + 16.0,
                kick_btn.y + 8.0,
                (kick_btn.w - 32.0).max(1.0),
                20.0,
            ),
            "Kick",
            TEXT,
            1.2,
        );
        view.register_hit(WidgetId::RoomKickSubmit, kick_btn);
    } else {
        view.push_rect(kick_btn, BTN);
        view.push_label(
            Rect::new(
                kick_btn.x + 16.0,
                kick_btn.y + 8.0,
                (kick_btn.w - 32.0).max(1.0),
                20.0,
            ),
            "Kick",
            MUTED,
            1.2,
        );
    }
    if !state.room_kick_status.is_empty() {
        let status_y = if side { y0 + 84.0 } else { y0 + 124.0 };
        view.push_label(
            Rect::new(x0, status_y, content_w, 28.0),
            &state.room_kick_status,
            MUTED,
            1.0,
        );
    }
}

pub(super) fn build_room_permissions_view(
    view: &mut DashLayerBuilder<'_>,
    x0: f32,
    y0: f32,
    content_w: f32,
) {
    view.push_label(
        Rect::new(x0, y0, content_w, 40.0),
        "Permissions - editor roles (editor_subs) coming later.",
        MUTED,
        1.1,
    );
}
