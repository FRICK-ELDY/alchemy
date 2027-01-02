//! Exit Alchemy page view (Pinned Exit Facet).

use super::super::*;

pub(crate) fn build_exit_view(out: &mut DashLayer, state: &DashState) {
    let body = page_body_rect(state);
    let pad = 20.0_f32.min(body.w * 0.08);
    let cx = body.x + pad;
    let cy0 = body.y + pad;
    let cw = (body.w - pad * 2.0).max(1.0);
    let mut view = DashLayerBuilder::new(out);
    view.push_center_board(state, body);
    view.with_clip(body, |view| {
        view.push_label(
            Rect::new(cx, cy0, cw, 28.0),
            "Exit Alchemy",
            Color::rgba(0.70, 0.45, 0.95, 1.0),
            3.0,
        );

        let btn_h = 64.0;
        let btn_y = cy0 + 56.0;
        let btn_w = cw.min(420.0);
        let exit_btn = Rect::new(cx, btn_y, btn_w, btn_h);
        view.push_rect(
            exit_btn,
            state.interact(WidgetId::ExitClientAndHost, BTN_DANGER),
        );
        debug_assert!(DashRoot::is_pinned(facet_of(WidgetId::ExitClientAndHost)));
        view.push_icon(
            Rect::new(cx + 16.0, btn_y + 16.0, 32.0, 32.0),
            "exit_to_app",
        );
        view.push_label(
            Rect::new(cx + 56.0, btn_y + 22.0, (btn_w - 70.0).max(1.0), 24.0),
            "Exit",
            TEXT,
            2.0,
        );
        view.register_hit(WidgetId::ExitClientAndHost, exit_btn);
        view.push_label(
            Rect::new(cx, btn_y + btn_h + 32.0, cw, 40.0),
            "Stops this client's supervised host only (if Start session spawned one). External/CI hosts are untouched. Guest Leave keeps host; local-host Leave/Logout stop it.",
            MUTED,
            1.0,
        );
    });
}
