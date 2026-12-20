use super::super::*;
use super::compose::{summary_lines, BTN_H, REASON_IDS};
use super::*;
use crate::voice::report::{
    clock, frames_secs, Avail, ClipSource, FrozenView, Reason, RecentRow, ReportEntry,
    ReportSnapshot, ReportView, StepView, Target,
};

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
