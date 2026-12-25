//! Report dialog confirmation, sending, retryable failure, and completion steps.

use super::super::*;
use super::compose::{button, close_button, summary_lines, title, BTN_H, OK, WARN};
use crate::voice::report::{ClipSource, ReportView, StepView};

/// Scroll viewport and content height for the Voice Report modal (s-979).
pub(crate) fn report_scroll_metrics(state: &DashState) -> Option<(Rect, f32)> {
    let v = state.report.modal.as_ref()?;
    Some(report_panel_and_height(state, v))
}

pub(super) fn report_panel_and_height(state: &DashState, v: &ReportView) -> (Rect, f32) {
    let body = page_body_rect(state);
    let pw = body.w.clamp(1.0, 720.0);
    let px = body.x + (body.w - pw) * 0.5;
    let panel = Rect::new(px, body.y, pw, body.h);
    let pad = 20.0_f32.min(panel.w * 0.05);
    let cw = (panel.w - pad * 2.0 - super::super::metrics::SETTINGS_SCROLLBAR_GUTTER).max(120.0);
    let content_h = match &v.step {
        StepView::Pick => {
            let rows_h = if v.rows.is_empty() {
                26.0
            } else {
                v.rows.len() as f32 * (BTN_H + 2.0)
            };
            let pager_extra = if v.pages > 1 && cw < 464.0 {
                BTN_H + 12.0
            } else {
                0.0
            };
            12.0 + 58.0 + rows_h + 10.0 + (BTN_H + 4.0) + pager_extra + 16.0
        }
        StepView::Details => {
            let keep_visible = v.in_room && v.attach_target && v.avail.source == ClipSource::Live;
            let discard_visible = v.draft_secs.is_some();
            let keep_rows = match (keep_visible, discard_visible) {
                (true, true) if cw < 572.0 => 2.0,
                (true, _) | (_, true) => 1.0,
                (false, false) => 0.0,
            };
            let action_rows = if cw < 356.0 { 2.0 } else { 1.0 };
            12.0 + 72.0
                + 2.0 * (BTN_H + 8.0)
                + 6.0
                + 2.0 * (BTN_H + 6.0)
                + 24.0
                + keep_rows * (BTN_H + 10.0)
                + 10.0
                + action_rows * (BTN_H + 10.0)
                + 16.0
        }
        StepView::Confirm => {
            let btn_rows = if cw < 484.0 { 2.0 } else { 1.0 };
            12.0 + 34.0 + 5.0 * 24.0 + 36.0 + btn_rows * (BTN_H + 12.0) + 16.0
        }
        StepView::Sending => 12.0 + 34.0 + 5.0 * 24.0 + 36.0 + (BTN_H + 4.0) + 16.0,
        StepView::Failed { retryable, .. } => {
            let needed_w = if *retryable { 444.0 } else { 272.0 };
            let btn_rows = if cw < needed_w { 2.0 } else { 1.0 };
            12.0 + 80.0 + 5.0 * 22.0 + 30.0 + btn_rows * (BTN_H + 12.0) + 16.0
        }
        StepView::Done { .. } => 12.0 + 116.0 + (BTN_H + 4.0) + 16.0,
    };
    (panel, content_h)
}

pub(super) fn confirm_step(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    v: &ReportView,
    cx: f32,
    y0: f32,
    cw: f32,
) {
    title(view, cx, y0, cw, "Confirm your report");
    let mut y = y0 + 34.0;
    for line in summary_lines(v, v.frozen.as_ref()) {
        view.push_label(Rect::new(cx, y, cw, 20.0), line, TEXT, 1.1);
        y += 24.0;
    }
    view.push_label(
        Rect::new(cx, y + 4.0, cw, 18.0),
        "Nothing is uploaded until you press Send.",
        WARN,
        1.0,
    );
    y += 36.0;
    let btn_h = BTN_H + 4.0;
    let send_w = 200.0_f32.min(cw);
    button(
        view,
        state,
        WidgetId::ReportSend,
        Rect::new(cx, y, send_w, btn_h),
        "Send report",
        ACCENT,
        true,
    );
    if cw >= 484.0 {
        button(
            view,
            state,
            WidgetId::ReportBack,
            Rect::new(cx + 212.0, y, 120.0, btn_h),
            "Back",
            BTN,
            true,
        );
        close_button(
            view,
            state,
            Rect::new(cx + 344.0, y, 140.0, btn_h),
            "Cancel",
        );
    } else {
        let row2_y = y + btn_h + 8.0;
        let back_w = 120.0_f32.min((cw - 12.0) * 0.45);
        button(
            view,
            state,
            WidgetId::ReportBack,
            Rect::new(cx, row2_y, back_w, btn_h),
            "Back",
            BTN,
            true,
        );
        close_button(
            view,
            state,
            Rect::new(
                cx + back_w + 12.0,
                row2_y,
                140.0_f32.min((cw - back_w - 12.0).max(60.0)),
                btn_h,
            ),
            "Cancel",
        );
    }
}

pub(super) fn sending_step(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    v: &ReportView,
    cx: f32,
    y0: f32,
    cw: f32,
) {
    title(view, cx, y0, cw, "Sending report...");
    let mut y = y0 + 34.0;
    for line in summary_lines(v, v.frozen.as_ref()) {
        view.push_label(Rect::new(cx, y, cw, 20.0), line, MUTED, 1.1);
        y += 24.0;
    }
    view.push_label(
        Rect::new(cx, y + 4.0, cw, 18.0),
        "You can close this window; the report keeps sending.",
        MUTED,
        1.0,
    );
    close_button(
        view,
        state,
        Rect::new(cx, y + 36.0, 160.0_f32.min(cw), BTN_H + 4.0),
        "Close",
    );
}

#[allow(clippy::too_many_arguments)] // paint helper: view + state + step data + rect
pub(super) fn failed_step(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    v: &ReportView,
    retryable: bool,
    summary: &str,
    cx: f32,
    y0: f32,
    cw: f32,
) {
    title(view, cx, y0, cw, "Report not sent");
    view.push_label(
        Rect::new(cx, y0 + 32.0, cw, 20.0),
        format!("Problem: {summary}"),
        WARN,
        1.1,
    );
    view.push_label(
        Rect::new(cx, y0 + 58.0, cw, 18.0),
        "This is what was being sent:",
        MUTED,
        1.0,
    );
    let mut y = y0 + 80.0;
    for line in summary_lines(v, v.frozen.as_ref()) {
        view.push_label(Rect::new(cx, y, cw, 20.0), line, TEXT, 1.0);
        y += 22.0;
    }
    if retryable {
        view.push_label(
            Rect::new(cx, y + 2.0, cw, 18.0),
            "Retrying sends the same report; it will not be counted twice.",
            MUTED,
            1.0,
        );
    }
    y += 30.0;
    let btn_h = BTN_H + 4.0;
    let needed_w = if retryable { 444.0 } else { 272.0 };
    if cw >= needed_w {
        let mut x = cx;
        if retryable {
            button(
                view,
                state,
                WidgetId::ReportSend,
                Rect::new(x, y, 160.0, btn_h),
                "Retry",
                ACCENT,
                true,
            );
            x += 172.0;
        }
        button(
            view,
            state,
            WidgetId::ReportBack,
            Rect::new(x, y, 120.0, btn_h),
            "Back",
            BTN,
            true,
        );
        close_button(view, state, Rect::new(x + 132.0, y, 140.0, btn_h), "Close");
    } else {
        if retryable {
            button(
                view,
                state,
                WidgetId::ReportSend,
                Rect::new(cx, y, 160.0_f32.min(cw), btn_h),
                "Retry",
                ACCENT,
                true,
            );
            y += btn_h + 8.0;
        }
        let back_w = 120.0_f32.min((cw - 12.0) * 0.45);
        button(
            view,
            state,
            WidgetId::ReportBack,
            Rect::new(cx, y, back_w, btn_h),
            "Back",
            BTN,
            true,
        );
        close_button(
            view,
            state,
            Rect::new(
                cx + back_w + 12.0,
                y,
                140.0_f32.min((cw - back_w - 12.0).max(60.0)),
                btn_h,
            ),
            "Close",
        );
    }
}

pub(super) fn done_step(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    has_clip: bool,
    integrity: Option<&str>,
    cx: f32,
    y0: f32,
    cw: f32,
) {
    title(view, cx, y0, cw, "Report received");
    view.push_label(
        Rect::new(cx, y0 + 34.0, cw, 20.0),
        "Thank you. The report was recorded and will be reviewed.",
        OK,
        1.1,
    );
    let audio = match (has_clip, integrity) {
        (true, Some(i)) => format!("Voice attached (server check: {i})."),
        (true, None) => "Voice attached.".to_owned(),
        (false, _) => "Sent without audio.".to_owned(),
    };
    view.push_label(Rect::new(cx, y0 + 60.0, cw, 18.0), audio, MUTED, 1.0);
    view.push_label(
        Rect::new(cx, y0 + 84.0, cw, 18.0),
        "Mute or block the person to stop hearing them; this report does not do that for you.",
        MUTED,
        1.0,
    );
    close_button(
        view,
        state,
        Rect::new(cx, y0 + 116.0, 160.0_f32.min(cw), BTN_H + 4.0),
        "Close",
    );
}
