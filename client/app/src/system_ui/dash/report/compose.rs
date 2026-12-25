//! Report dialog picker and details steps plus shared summary/control widgets.

use super::super::*;
use super::submit::{confirm_step, done_step, failed_step, report_panel_and_height, sending_step};
use crate::voice::report::{
    clock, frames_secs, short, ClipSource, FrozenView, Reason, ReportView, StepView,
};

pub(super) const WARN: Color = Color::rgba(0.95, 0.75, 0.35, 1.0);
pub(super) const OK: Color = Color::rgba(0.55, 0.85, 0.55, 1.0);
pub(super) const BTN_H: f32 = 32.0;

pub(super) const REASON_IDS: [WidgetId; 4] = [
    WidgetId::ReportReason0,
    WidgetId::ReportReason1,
    WidgetId::ReportReason2,
    WidgetId::ReportReason3,
];

const PICK_IDS: [WidgetId; crate::voice::report::PICK_ROWS] = [
    WidgetId::ReportPick0,
    WidgetId::ReportPick1,
    WidgetId::ReportPick2,
    WidgetId::ReportPick3,
    WidgetId::ReportPick4,
    WidgetId::ReportPick5,
];

/// Index of a `ReportPick*` widget in the picker.
pub(crate) fn report_pick_index(id: WidgetId) -> Option<usize> {
    PICK_IDS.iter().position(|w| *w == id)
}

/// Index of a `ReportReason*` widget in [`Reason::ALL`].
pub(crate) fn report_reason_index(id: WidgetId) -> Option<usize> {
    REASON_IDS.iter().position(|w| *w == id)
}

/// How a held / frozen attachment reads, e.g. `50 frames (about 1.0 s) from the live buffer`.
fn attachment_text(target_frames: usize, source: ClipSource) -> String {
    let from = match source {
        ClipSource::Live => "live buffer",
        ClipSource::Draft => "kept audio",
        ClipSource::None => return "none - the report goes without audio".to_owned(),
    };
    format!(
        "{target_frames} frames (about {:.1} s) from the {from}",
        frames_secs(target_frames)
    )
}

fn own_text(own_frames: usize) -> String {
    if own_frames == 0 {
        "not attached".to_owned()
    } else {
        format!(
            "attached ({own_frames} frames, about {:.1} s)",
            frames_secs(own_frames)
        )
    }
}

/// Confirm / Failed summary of what is (or was being) sent.
pub(super) fn summary_lines(v: &ReportView, f: Option<&FrozenView>) -> Vec<String> {
    let who = v
        .target
        .as_ref()
        .map(|t| format!("Who: {}   room: {}", short(&t.sub), t.room_id))
        .unwrap_or_default();
    let why = v.reason.map_or("-", Reason::label);
    let (voice, mine) = match f {
        Some(f) => (
            attachment_text(f.target_frames, f.source),
            own_text(f.own_frames),
        ),
        None => ("none".to_owned(), "not attached".to_owned()),
    };
    vec![
        who,
        format!("Reason: {why}"),
        format!("Their voice: {voice}"),
        format!("Your own voice: {mine}"),
        format!("Sent to: {}", v.dest),
    ]
}

pub(super) fn button(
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
    view.push_control(rect, bg);
    view.push_label(
        Rect::new(rect.x + 10.0, rect.y + 8.0, (rect.w - 20.0).max(0.0), 18.0),
        label,
        fg,
        1.1,
    );
    if enabled {
        view.register_hit(id, rect);
    }
}

pub(crate) fn build_report_view(out: &mut DashLayer, state: &DashState) {
    let Some(v) = state.report.modal.as_ref() else {
        return;
    };
    let (panel, content_h) = report_panel_and_height(state, v);
    let max_scroll = (content_h - panel.h).max(0.0);
    let scroll = state.page_scroll.clamp(0.0, max_scroll);
    let bar = super::super::metrics::settings_scrollbar_geom(panel, content_h, scroll);
    let gutter = if bar.is_some() {
        super::super::metrics::SETTINGS_SCROLLBAR_GUTTER
    } else {
        0.0
    };
    let pad = 20.0_f32.min(panel.w * 0.05);
    let (cx, cy0, cw) = (
        panel.x + pad,
        panel.y + 12.0 - scroll,
        (panel.w - pad * 2.0 - gutter).max(120.0),
    );
    let mut view = DashLayerBuilder::new(out);
    view.push_center_board(state, panel);
    view.with_clip(panel, |view| match &v.step {
        StepView::Pick => pick_step(view, state, v, cx, cy0, cw),
        StepView::Details => details_step(view, state, v, cx, cy0, cw),
        StepView::Confirm => confirm_step(view, state, v, cx, cy0, cw),
        StepView::Sending => sending_step(view, state, v, cx, cy0, cw),
        StepView::Failed { retryable, summary } => {
            failed_step(view, state, v, *retryable, summary, cx, cy0, cw)
        }
        StepView::Done {
            has_clip,
            integrity,
        } => done_step(view, state, *has_clip, integrity.as_deref(), cx, cy0, cw),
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

pub(super) fn title(view: &mut DashLayerBuilder<'_>, cx: f32, y: f32, cw: f32, text: &str) {
    view.push_label(Rect::new(cx, y, cw, 24.0), text, TEXT, 2.0);
}

pub(super) fn close_button(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    rect: Rect,
    label: &str,
) {
    button(view, state, WidgetId::ReportClose, rect, label, BTN, true);
}

fn pick_step(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    v: &ReportView,
    cx: f32,
    y0: f32,
    cw: f32,
) {
    title(view, cx, y0, cw, "Report: who?");
    view.push_label(
        Rect::new(cx, y0 + 30.0, cw, 18.0),
        "People you met since you signed in. Only names are remembered - no audio.",
        MUTED,
        1.0,
    );
    let mut y = y0 + 58.0;
    if v.rows.is_empty() {
        view.push_label(
            Rect::new(cx, y, cw, 18.0),
            "Nobody to report yet.",
            MUTED,
            1.1,
        );
        y += 26.0;
    }
    for (row, id) in v.rows.iter().zip(PICK_IDS) {
        let rect = Rect::new(cx, y, cw.min(620.0), BTN_H - 2.0);
        let status = if row.present { "in room" } else { "left" };
        button(
            view,
            state,
            id,
            rect,
            format!("{}   {}   room {}", short(&row.sub), status, row.room_id),
            BTN,
            true,
        );
        y += BTN_H + 2.0;
    }
    let cancel_w = 160.0_f32.min(cw);
    let ph = BTN_H + 4.0;
    close_button(view, state, Rect::new(cx, y + 10.0, cancel_w, ph), "Cancel");
    if v.pages > 1 {
        let (px0, py) = if cw >= cancel_w + 16.0 + 288.0 {
            (cx + cancel_w + 16.0, y + 10.0)
        } else {
            (cx, y + 10.0 + ph + 8.0)
        };
        let prev_w = 96.0_f32.min((cw - 16.0).max(0.0) * 0.34).max(32.0);
        let avail_mid = (cw - prev_w * 2.0 - 16.0).max(0.0);
        let page_w = avail_mid.min(80.0);
        let prev = Rect::new(px0, py, prev_w, ph);
        let next_x = (prev.x + prev.w + page_w + 16.0).min(cx + cw - prev_w);
        let next = Rect::new(next_x, py, prev_w, ph);
        button(
            view,
            state,
            WidgetId::ReportPagePrev,
            prev,
            "< Prev",
            BTN,
            v.page > 0,
        );
        view.push_label(
            Rect::new(prev.x + prev.w + 8.0, py + 10.0, page_w, 18.0),
            format!("{} / {}", v.page + 1, v.pages),
            MUTED,
            1.0,
        );
        button(
            view,
            state,
            WidgetId::ReportPageNext,
            next,
            "Next >",
            BTN,
            v.page + 1 < v.pages,
        );
    }
}

fn details_step(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    v: &ReportView,
    cx: f32,
    y0: f32,
    cw: f32,
) {
    title(view, cx, y0, cw, "Report a participant");
    let who = v.target.as_ref().map_or_else(String::new, |t| {
        format!(
            "Who: {}   room: {}   ({})",
            short(&t.sub),
            t.room_id,
            if v.target_present {
                "in room"
            } else {
                "not in room"
            }
        )
    });
    view.push_label(Rect::new(cx, y0 + 30.0, cw, 18.0), who, TEXT, 1.1);
    view.push_label(Rect::new(cx, y0 + 54.0, cw, 18.0), "Why?", MUTED, 1.0);

    // Reasons: 2x2 grid.
    let gap = 8.0;
    let rw = ((cw - gap) / 2.0).max(60.0);
    for (i, (reason, id)) in Reason::ALL.iter().zip(REASON_IDS).enumerate() {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        let rect = Rect::new(
            cx + col * (rw + gap),
            y0 + 72.0 + row * (BTN_H + gap),
            rw,
            BTN_H,
        );
        let base = if v.reason == Some(*reason) {
            ACCENT
        } else {
            BTN
        };
        button(view, state, id, rect, reason.label(), base, true);
    }

    // Attachments: target voice (default on when held) and own voice (default off).
    let aw = cw.min(560.0);
    let mut y = y0 + 72.0 + 2.0 * (BTN_H + gap) + 6.0;
    let held = v.avail.source != ClipSource::None;
    let (attach_label, attach_base) = if !held {
        (
            "Their voice: nothing held - report without audio".to_owned(),
            BTN,
        )
    } else if v.attach_target {
        (
            format!(
                "Attach their voice: ON ({:.1} s, {})",
                frames_secs(v.avail.target_frames),
                match v.avail.source {
                    ClipSource::Draft => "kept audio",
                    _ => "live buffer",
                }
            ),
            ACCENT,
        )
    } else {
        (
            "Attach their voice: OFF - report without audio".to_owned(),
            BTN,
        )
    };
    button(
        view,
        state,
        WidgetId::ReportToggleTarget,
        Rect::new(cx, y, aw, BTN_H),
        attach_label,
        attach_base,
        held,
    );
    y += BTN_H + 6.0;
    let own_label = if v.include_own {
        "Include my own voice for context: ON"
    } else if v.own_selectable && v.attach_target {
        "Include my own voice for context: OFF"
    } else {
        "My own voice: not available"
    };
    button(
        view,
        state,
        WidgetId::ReportToggleOwn,
        Rect::new(cx, y, aw, BTN_H),
        own_label,
        if v.include_own { ACCENT } else { BTN },
        v.include_own || (v.own_selectable && v.attach_target),
    );
    y += BTN_H + 6.0;

    // A notice (the audio this report had chosen vanished) wins over the usual hint.
    let (hint, hint_color) = match (&v.notice, v.draft_secs) {
        (Some(n), _) => (n.clone(), WARN),
        (None, Some(s)) => (
            format!("Kept audio is discarded in {} (memory only).", clock(s)),
            MUTED,
        ),
        (None, None) => (
            "Audio stays in memory and is not uploaded until you confirm.".to_owned(),
            MUTED,
        ),
    };
    view.push_label(Rect::new(cx, y, cw, 18.0), hint, hint_color, 1.0);
    y += 24.0;

    // Keep for later / discard (wraps on narrow viewports so Discard is never hidden).
    let keep_visible = v.in_room && v.attach_target && v.avail.source == ClipSource::Live;
    let discard_visible = v.draft_secs.is_some();
    if keep_visible {
        let keep_w = 360.0_f32.min(cw);
        button(
            view,
            state,
            WidgetId::ReportKeepLeave,
            Rect::new(cx, y, keep_w, BTN_H),
            "Keep audio for report and leave room",
            BTN_DANGER,
            true,
        );
        if discard_visible {
            if cw >= keep_w + 12.0 + 200.0 {
                button(
                    view,
                    state,
                    WidgetId::ReportDiscardDraft,
                    Rect::new(cx + keep_w + 12.0, y, 200.0, BTN_H),
                    "Discard kept audio",
                    BTN,
                    true,
                );
            } else {
                y += BTN_H + 8.0;
                button(
                    view,
                    state,
                    WidgetId::ReportDiscardDraft,
                    Rect::new(cx, y, 200.0_f32.min(cw), BTN_H),
                    "Discard kept audio",
                    BTN,
                    true,
                );
            }
        }
        y += BTN_H + 10.0;
    } else if discard_visible {
        button(
            view,
            state,
            WidgetId::ReportDiscardDraft,
            Rect::new(cx, y, 200.0_f32.min(cw), BTN_H),
            "Discard kept audio",
            BTN,
            true,
        );
        y += BTN_H + 10.0;
    }

    y += 4.0;
    let review_w = 200.0_f32.min(cw);
    button(
        view,
        state,
        WidgetId::ReportReview,
        Rect::new(cx, y, review_w, BTN_H + 4.0),
        if v.reason.is_some() {
            "Review report"
        } else {
            "Choose a reason first"
        },
        ACCENT,
        v.reason.is_some(),
    );
    if cw >= review_w + 12.0 + 140.0 {
        close_button(
            view,
            state,
            Rect::new(cx + review_w + 12.0, y, 140.0, BTN_H + 4.0),
            "Cancel",
        );
    } else {
        close_button(
            view,
            state,
            Rect::new(cx, y + BTN_H + 10.0, 140.0_f32.min(cw), BTN_H + 4.0),
            "Cancel",
        );
    }
}
