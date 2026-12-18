//! Voice report dialog (x0154): picker → details → confirm → sending / failed / done.
//!
//! Paints [`crate::voice::report::ReportView`] (pulled from `ReportFlow`; the UI keeps no state of
//! its own). The only Send hit exists on the Confirm step and on a retryable failure, so an
//! unconfirmed report can never be submitted by a stray click. Everything stays inside the fixed
//! page body (clipped), including on the 960x540 Dash canvas.

use super::*;
use crate::voice::report::{
    clock, frames_secs, short, ClipSource, FrozenView, Reason, ReportView, StepView,
};

const WARN: Color = Color::rgba(0.95, 0.75, 0.35, 1.0);
const OK: Color = Color::rgba(0.55, 0.85, 0.55, 1.0);
const BTN_H: f32 = 32.0;

const REASON_IDS: [WidgetId; 4] = [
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
fn summary_lines(v: &ReportView, f: Option<&FrozenView>) -> Vec<String> {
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

fn button(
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

pub(crate) fn build_report_view(out: &mut AdaptedLayout, state: &DashState) {
    let Some(v) = state.report.modal.as_ref() else {
        return;
    };
    let body = page_body_rect(state);
    let (cx, cy0, cw) = (body.x + 24.0, body.y + 12.0, (body.w - 48.0).max(120.0));
    let mut view = PageViewBuilder::new(out);
    view.push_center_board(state, body);
    view.with_clip(body, |view| match &v.step {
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
}

fn title(view: &mut PageViewBuilder<'_>, cx: f32, y: f32, cw: f32, text: &str) {
    view.push_label(Rect::new(cx, y, cw, 24.0), text, TEXT, 2.0);
}

fn close_button(view: &mut PageViewBuilder<'_>, state: &DashState, rect: Rect, label: &str) {
    button(view, state, WidgetId::ReportClose, rect, label, BTN, true);
}

fn pick_step(
    view: &mut PageViewBuilder<'_>,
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
    close_button(
        view,
        state,
        Rect::new(cx, y + 10.0, cancel_w, BTN_H + 4.0),
        "Cancel",
    );
    if v.pages > 1 {
        // Same line as Cancel, so more pages cost no extra height.
        let (py, ph) = (y + 10.0, BTN_H + 4.0);
        let prev = Rect::new(cx + cancel_w + 16.0, py, 96.0, ph);
        let next = Rect::new(prev.x + prev.w + 96.0, py, 96.0, ph);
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
            Rect::new(prev.x + prev.w + 8.0, py + 10.0, 84.0, 18.0),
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
    view: &mut PageViewBuilder<'_>,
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

    // Keep for later / discard.
    let mut x = cx;
    if v.in_room && v.attach_target && v.avail.source == ClipSource::Live {
        button(
            view,
            state,
            WidgetId::ReportKeepLeave,
            Rect::new(x, y, 360.0_f32.min(cw), BTN_H),
            "Keep audio for report and leave room",
            BTN_DANGER,
            true,
        );
        x += 372.0;
    }
    if v.draft_secs.is_some() && x + 200.0 <= cx + cw {
        button(
            view,
            state,
            WidgetId::ReportDiscardDraft,
            Rect::new(x, y, 200.0, BTN_H),
            "Discard kept audio",
            BTN,
            true,
        );
    }
    y += BTN_H + 14.0;

    button(
        view,
        state,
        WidgetId::ReportReview,
        Rect::new(cx, y, 200.0_f32.min(cw), BTN_H + 4.0),
        if v.reason.is_some() {
            "Review report"
        } else {
            "Choose a reason first"
        },
        ACCENT,
        v.reason.is_some(),
    );
    close_button(
        view,
        state,
        Rect::new(
            cx + 212.0,
            y,
            140.0_f32.min((cw - 212.0).max(0.0)),
            BTN_H + 4.0,
        ),
        "Cancel",
    );
}

fn confirm_step(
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

fn sending_step(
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
fn failed_step(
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

fn done_step(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::report::{Avail, RecentRow, ReportEntry, ReportSnapshot, Target};

    fn target() -> Target {
        Target {
            room_id: "room-a".into(),
            sub: "0123456789abcdef".into(),
        }
    }

    fn view_with(step: StepView) -> ReportView {
        ReportView {
            step,
            target: Some(target()),
            target_present: true,
            reason: None,
            attach_target: true,
            include_own: false,
            own_selectable: false,
            avail: Avail {
                source: ClipSource::None,
                target_frames: 0,
                own_frames: 0,
            },
            draft_secs: None,
            in_room: true,
            frozen: None,
            dest: "http://world.test".into(),
            rows: Vec::new(),
            page: 0,
            pages: 1,
            notice: None,
        }
    }

    fn state_of(v: ReportView) -> DashState {
        DashState {
            open: true,
            report: ReportSnapshot {
                entry: ReportEntry::default(),
                modal: Some(v),
            },
            ..Default::default()
        }
    }

    fn layout_of(v: ReportView) -> (DashState, AdaptedLayout) {
        let state = state_of(v);
        let mut out = AdaptedLayout::default();
        build_report_view(&mut out, &state);
        (state, out)
    }

    fn has_hit(out: &AdaptedLayout, id: WidgetId) -> bool {
        out.hits.iter().any(|h| h.widget == id)
    }

    #[test]
    fn send_hit_exists_only_on_confirm_and_on_a_retryable_failure() {
        let mut v = view_with(StepView::Confirm);
        v.reason = Some(Reason::Harassment);
        let confirm = layout_of(v.clone());
        assert!(has_hit(&confirm.1, WidgetId::ReportSend));

        for step in [
            StepView::Pick,
            StepView::Details,
            StepView::Sending,
            StepView::Done {
                has_clip: false,
                integrity: None,
            },
            StepView::Failed {
                retryable: false,
                summary: "no".into(),
            },
        ] {
            let mut v = v.clone();
            v.step = step.clone();
            let (_, out) = layout_of(v);
            assert!(
                !has_hit(&out, WidgetId::ReportSend),
                "no Send hit while {step:?}"
            );
        }
        let mut retryable = v;
        retryable.step = StepView::Failed {
            retryable: true,
            summary: "down".into(),
        };
        assert!(has_hit(&layout_of(retryable).1, WidgetId::ReportSend));
    }

    #[test]
    fn every_step_keeps_a_way_out() {
        for step in [
            StepView::Pick,
            StepView::Details,
            StepView::Confirm,
            StepView::Sending,
            StepView::Failed {
                retryable: true,
                summary: "x".into(),
            },
            StepView::Done {
                has_clip: true,
                integrity: Some("verified".into()),
            },
        ] {
            let (_, out) = layout_of(view_with(step.clone()));
            assert!(has_hit(&out, WidgetId::ReportClose), "Close on {step:?}");
        }
    }

    #[test]
    fn review_is_inert_until_a_reason_is_chosen() {
        let (_, out) = layout_of(view_with(StepView::Details));
        assert!(!has_hit(&out, WidgetId::ReportReview));
        for id in REASON_IDS {
            assert!(has_hit(&out, id));
        }
        let mut v = view_with(StepView::Details);
        v.reason = Some(Reason::GroomingMinor);
        assert!(has_hit(&layout_of(v).1, WidgetId::ReportReview));
    }

    #[test]
    fn keep_and_leave_is_offered_only_in_the_room_with_live_audio() {
        let mut v = view_with(StepView::Details);
        assert!(!has_hit(&layout_of(v.clone()).1, WidgetId::ReportKeepLeave));
        v.avail = Avail {
            source: ClipSource::Live,
            target_frames: 100,
            own_frames: 0,
        };
        assert!(has_hit(&layout_of(v.clone()).1, WidgetId::ReportKeepLeave));
        v.in_room = false;
        assert!(!has_hit(&layout_of(v.clone()).1, WidgetId::ReportKeepLeave));
        v.in_room = true;
        v.attach_target = false;
        assert!(!has_hit(&layout_of(v).1, WidgetId::ReportKeepLeave));
    }

    #[test]
    fn discard_shows_only_while_audio_is_kept_and_toggles_follow_availability() {
        let mut v = view_with(StepView::Details);
        assert!(!has_hit(
            &layout_of(v.clone()).1,
            WidgetId::ReportDiscardDraft
        ));
        assert!(
            !has_hit(&layout_of(v.clone()).1, WidgetId::ReportToggleTarget),
            "nothing held: no toggle"
        );
        v.draft_secs = Some(120);
        v.avail.source = ClipSource::Draft;
        v.avail.target_frames = 50;
        let out = layout_of(v.clone()).1;
        assert!(has_hit(&out, WidgetId::ReportDiscardDraft));
        assert!(has_hit(&out, WidgetId::ReportToggleTarget));
        assert!(!has_hit(&out, WidgetId::ReportToggleOwn));
        v.own_selectable = true;
        assert!(has_hit(&layout_of(v).1, WidgetId::ReportToggleOwn));
    }

    #[test]
    fn picker_lists_rows_with_their_own_hits_and_an_empty_state() {
        let mut v = view_with(StepView::Pick);
        v.target = None;
        assert!(!has_hit(&layout_of(v.clone()).1, WidgetId::ReportPick0));
        v.rows = (0..3)
            .map(|i| RecentRow {
                room_id: "room-a".into(),
                sub: format!("sub-{i}"),
                present: i == 0,
            })
            .collect();
        let out = layout_of(v).1;
        for id in [
            WidgetId::ReportPick0,
            WidgetId::ReportPick1,
            WidgetId::ReportPick2,
        ] {
            assert!(has_hit(&out, id));
        }
        assert!(!has_hit(&out, WidgetId::ReportPick3));
        assert_eq!(report_pick_index(WidgetId::ReportPick2), Some(2));
        assert_eq!(report_pick_index(WidgetId::ReportClose), None);
        assert_eq!(report_reason_index(WidgetId::ReportReason3), Some(3));
    }

    #[test]
    fn picker_pages_only_offer_the_directions_that_exist() {
        let mut v = view_with(StepView::Pick);
        v.target = None;
        v.rows = (0..crate::voice::report::PICK_ROWS)
            .map(|i| RecentRow {
                room_id: "room-a".into(),
                sub: format!("sub-{i}"),
                present: false,
            })
            .collect();
        // One page: no paging controls.
        let out = layout_of(v.clone()).1;
        assert!(!has_hit(&out, WidgetId::ReportPagePrev));
        assert!(!has_hit(&out, WidgetId::ReportPageNext));
        // First of three: only Next.
        v.pages = 3;
        let out = layout_of(v.clone()).1;
        assert!(!has_hit(&out, WidgetId::ReportPagePrev));
        assert!(has_hit(&out, WidgetId::ReportPageNext));
        // Middle: both; last: only Prev. Cancel stays everywhere.
        v.page = 1;
        let out = layout_of(v.clone()).1;
        assert!(has_hit(&out, WidgetId::ReportPagePrev) && has_hit(&out, WidgetId::ReportPageNext));
        v.page = 2;
        let out = layout_of(v).1;
        assert!(has_hit(&out, WidgetId::ReportPagePrev));
        assert!(!has_hit(&out, WidgetId::ReportPageNext));
        assert!(has_hit(&out, WidgetId::ReportClose));
    }

    #[test]
    fn confirm_text_names_target_reason_attachment_own_voice_and_destination() {
        let mut v = view_with(StepView::Confirm);
        v.reason = Some(Reason::ExtortionCrime);
        v.frozen = Some(FrozenView {
            source: ClipSource::Draft,
            target_frames: 50,
            own_frames: 25,
            bytes: 4096,
        });
        let lines = summary_lines(&v, v.frozen.as_ref()).join("\n");
        assert!(lines.contains("01234567"), "{lines}");
        assert!(lines.contains("room-a"));
        assert!(lines.contains("Extortion"));
        assert!(lines.contains("50 frames") && lines.contains("kept audio"));
        assert!(lines.contains("attached (25 frames"));
        assert!(lines.contains("http://world.test"));
        // Without audio the text says so.
        v.frozen = Some(FrozenView {
            source: ClipSource::None,
            target_frames: 0,
            own_frames: 0,
            bytes: 0,
        });
        let lines = summary_lines(&v, v.frozen.as_ref()).join("\n");
        assert!(lines.contains("without audio"));
        assert!(lines.contains("not attached"));
    }

    #[test]
    fn nothing_is_painted_outside_the_page_body_on_the_fixed_canvas() {
        // 960x540 canvas: every hit of the busiest step stays inside the body rect.
        let mut v = view_with(StepView::Details);
        v.reason = Some(Reason::Harassment);
        v.avail = Avail {
            source: ClipSource::Live,
            target_frames: 1000,
            own_frames: 1000,
        };
        v.own_selectable = true;
        v.draft_secs = Some(100);
        let mut state = state_of(v);
        state.canvas_w = 960.0;
        state.canvas_h = 540.0;
        let mut out = AdaptedLayout::default();
        build_report_view(&mut out, &state);
        // Hits are clipped to the body: a button that does not fully fit would be truncated, so
        // every action must keep its full height.
        for id in [
            WidgetId::ReportReview,
            WidgetId::ReportClose,
            WidgetId::ReportKeepLeave,
            WidgetId::ReportDiscardDraft,
            WidgetId::ReportToggleTarget,
            WidgetId::ReportToggleOwn,
            WidgetId::ReportReason3,
        ] {
            let hit = out
                .hits
                .iter()
                .find(|h| h.widget == id)
                .unwrap_or_else(|| panic!("{id:?} reachable"));
            assert!(hit.rect[3] >= BTN_H - 0.5, "{id:?} fully inside the body");
        }
    }

    #[test]
    fn a_full_picker_page_and_the_failed_step_keep_their_buttons_whole_on_the_canvas() {
        let full_height = |step: StepView, tweak: &dyn Fn(&mut ReportView), ids: &[WidgetId]| {
            let mut v = view_with(step);
            tweak(&mut v);
            let mut state = state_of(v);
            state.canvas_w = 960.0;
            state.canvas_h = 540.0;
            let mut out = AdaptedLayout::default();
            build_report_view(&mut out, &state);
            for id in ids {
                let hit = out
                    .hits
                    .iter()
                    .find(|h| h.widget == *id)
                    .unwrap_or_else(|| panic!("{id:?} reachable"));
                // Picker rows are `BTN_H - 2` tall by design; a clipped button would be shorter.
                assert!(hit.rect[3] >= BTN_H - 2.5, "{id:?} fully inside the body");
            }
        };
        full_height(
            StepView::Pick,
            &|v| {
                v.target = None;
                v.pages = 3;
                v.page = 1;
                v.rows = (0..crate::voice::report::PICK_ROWS)
                    .map(|i| RecentRow {
                        room_id: "room-a".into(),
                        sub: format!("sub-{i}"),
                        present: false,
                    })
                    .collect();
            },
            &[
                WidgetId::ReportPick5,
                WidgetId::ReportClose,
                WidgetId::ReportPagePrev,
                WidgetId::ReportPageNext,
            ],
        );
        full_height(
            StepView::Failed {
                retryable: true,
                summary: "could not reach the world server".into(),
            },
            &|_| {},
            &[
                WidgetId::ReportSend,
                WidgetId::ReportBack,
                WidgetId::ReportClose,
            ],
        );
    }

    #[test]
    fn frames_secs_and_clock_read_naturally() {
        assert_eq!(clock(272), "4:32");
        assert_eq!(clock(5), "0:05");
        assert!((frames_secs(50) - 1.0).abs() < 1e-6);
    }
}
