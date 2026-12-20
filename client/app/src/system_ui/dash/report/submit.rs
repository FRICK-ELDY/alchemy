//! Report dialog confirmation, sending, retryable failure, and completion steps.

use super::super::*;
use super::compose::{button, close_button, summary_lines, title, BTN_H, OK, WARN};
use crate::voice::report::ReportView;

pub(super) fn confirm_step(
    view: &mut PageViewBuilder<'_>,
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
    button(
        view,
        state,
        WidgetId::ReportSend,
        Rect::new(cx, y, 200.0_f32.min(cw), BTN_H + 4.0),
        "Send report",
        ACCENT,
        true,
    );
    button(
        view,
        state,
        WidgetId::ReportBack,
        Rect::new(
            cx + 212.0,
            y,
            120.0_f32.min((cw - 212.0).max(0.0)),
            BTN_H + 4.0,
        ),
        "Back",
        BTN,
        true,
    );
    close_button(
        view,
        state,
        Rect::new(
            cx + 344.0,
            y,
            140.0_f32.min((cw - 344.0).max(0.0)),
            BTN_H + 4.0,
        ),
        "Cancel",
    );
}

pub(super) fn sending_step(
    view: &mut PageViewBuilder<'_>,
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
    view: &mut PageViewBuilder<'_>,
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
    let mut x = cx;
    if retryable {
        button(
            view,
            state,
            WidgetId::ReportSend,
            Rect::new(x, y, 160.0_f32.min(cw), BTN_H + 4.0),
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
        Rect::new(x, y, 120.0, BTN_H + 4.0),
        "Back",
        BTN,
        x + 120.0 <= cx + cw,
    );
    close_button(
        view,
        state,
        Rect::new(x + 132.0, y, 140.0, BTN_H + 4.0),
        "Close",
    );
}

pub(super) fn done_step(
    view: &mut PageViewBuilder<'_>,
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
