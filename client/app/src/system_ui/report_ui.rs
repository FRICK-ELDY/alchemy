//! Report dialog operations (x0154): what each button of the dialog does to
//! [`crate::voice::report::ReportFlow`].
//!
//! Guarantees:
//! - Every operation goes through `ReportFlow`, which owns the state machine; a button that is not
//!   valid for the current step is a no-op (the flow refuses it), so a stale or double click
//!   cannot advance the dialog.
//! - [`ReportOp::Send`] is the only operation that can reach the network, and `ReportFlow` allows
//!   it only from the Confirm step (or a retry of a retryable failure). Without an access token
//!   nothing is sent and the dialog shows a retryable failure instead.
//! - The target of [`ReportOp::OpenSelected`] / [`ReportOp::Pick`] is resolved from what the UI
//!   showed (selected row / picker row), never guessed.
//!
//! Non-guarantees: that the picked person is still present (a report may concern someone who has
//! left), token refresh (the current access token is read per send), and visibility of an outcome
//! after the dialog was closed mid-send (the send still finishes and releases the draft it used,
//! but a failure is not shown; reporting again mints a new request id).
//!
//! Unlike the other XR operations, Send runs on whichever surface got the click (the XR surface
//! included): it only needs the access token and the world URL held in `SharedState` and a
//! short-lived worker thread, so there is no peer round-trip to delegate to Desktop.

use std::sync::Arc;
use std::time::Instant;

use crate::voice::report::{Reason, RecentRow, ReportFlow, Target};
use crate::voice::report_api::SubmitFailure;

/// A dialog button press (copyable so it can ride on `UiAction`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportOp {
    /// Voice panel "Report": the selected participant, or the picker without a selection.
    OpenSelected,
    /// Settings → Safety: the picker of recent participants.
    OpenPicker,
    /// Choose picker row `i` (of the page shown).
    Pick(usize),
    /// Picker: previous / next page of recent participants.
    PagePrev,
    PageNext,
    /// Choose reason `i` (index into [`Reason::ALL`]).
    Reason(usize),
    ToggleTarget,
    ToggleOwn,
    /// Details → Confirm (freezes the attachment).
    Review,
    /// Confirm / Failed → Details.
    Back,
    /// Confirm → Sending, or retry after a retryable failure.
    Send,
    Close,
    /// Keep the target's audio as the explicit draft (the caller then leaves the room).
    KeepDraft,
    DiscardDraft,
}

/// What an operation needs to know about the surrounding UI / session.
pub struct OpCtx<'a> {
    /// Room the Voice panel belongs to.
    pub room_id: &'a str,
    /// Participant selected in the Voice panel.
    pub selected: Option<&'a str>,
    /// Picker rows as painted (indices of [`ReportOp::Pick`] refer to these).
    pub pick_rows: &'a [RecentRow],
    pub world_url: String,
    pub access_token: Option<String>,
}

/// Run `op`. Returns `true` when `op` was [`ReportOp::KeepDraft`] and audio was actually kept.
pub fn apply_op(flow: &Arc<ReportFlow>, op: ReportOp, ctx: &OpCtx<'_>, now: Instant) -> bool {
    match op {
        ReportOp::OpenSelected => {
            let target = ctx.selected.map(|sub| Target {
                room_id: ctx.room_id.to_owned(),
                sub: sub.to_owned(),
            });
            flow.open(target, now);
        }
        ReportOp::OpenPicker => flow.open(None, now),
        ReportOp::Pick(i) => {
            if let Some(row) = ctx.pick_rows.get(i) {
                let _ = flow.select_target(Target {
                    room_id: row.room_id.clone(),
                    sub: row.sub.clone(),
                });
            }
        }
        ReportOp::PagePrev => {
            let _ = flow.turn_page(false);
        }
        ReportOp::PageNext => {
            let _ = flow.turn_page(true);
        }
        ReportOp::Reason(i) => {
            if let Some(reason) = Reason::ALL.get(i) {
                let _ = flow.set_reason(*reason);
            }
        }
        ReportOp::ToggleTarget => {
            let _ = flow.toggle_attach_target();
        }
        ReportOp::ToggleOwn => {
            let _ = flow.toggle_include_own(now);
        }
        ReportOp::Review => {
            let _ = flow.review(now);
        }
        ReportOp::Back => {
            let _ = flow.back();
        }
        ReportOp::Send => match &ctx.access_token {
            Some(token) => {
                let _ = flow.send(ctx.world_url.clone(), token.clone());
            }
            None => {
                if let Ok(job) = flow.begin_send(ctx.world_url.clone(), String::new()) {
                    job.abort(
                        flow,
                        SubmitFailure {
                            retryable: true,
                            summary: "sign in to send a report".to_owned(),
                        },
                    );
                }
            }
        },
        ReportOp::Close => flow.close(),
        ReportOp::KeepDraft => return flow.keep_draft(now).is_ok(),
        ReportOp::DiscardDraft => flow.discard_draft(),
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::report::{ClipSource, StepView};
    use alchemy_voice_clip::{VoiceClipConfig, VoiceClipRingBuffer};
    use std::sync::Mutex;

    fn flow() -> Arc<ReportFlow> {
        let ring = Arc::new(Mutex::new(VoiceClipRingBuffer::new(
            VoiceClipConfig::default(),
        )));
        ring.lock().unwrap().set_room("room-a").unwrap();
        Arc::new(ReportFlow::new(ring))
    }

    fn ctx<'a>(selected: Option<&'a str>, rows: &'a [RecentRow]) -> OpCtx<'a> {
        OpCtx {
            room_id: "room-a",
            selected,
            pick_rows: rows,
            world_url: "http://127.0.0.1:9/".to_owned(),
            access_token: None,
        }
    }

    fn step(f: &ReportFlow) -> Option<StepView> {
        f.snapshot("w", Instant::now()).modal.map(|m| m.step)
    }

    #[test]
    fn open_selected_starts_at_details_and_without_a_selection_at_the_picker() {
        let f = flow();
        let now = Instant::now();
        apply_op(&f, ReportOp::OpenSelected, &ctx(Some("bob"), &[]), now);
        assert_eq!(step(&f), Some(StepView::Details));
        apply_op(&f, ReportOp::Close, &ctx(None, &[]), now);
        assert_eq!(step(&f), None);
        apply_op(&f, ReportOp::OpenSelected, &ctx(None, &[]), now);
        assert_eq!(step(&f), Some(StepView::Pick));
    }

    #[test]
    fn pick_resolves_the_painted_row_and_ignores_a_stale_index() {
        let f = flow();
        let now = Instant::now();
        let rows = vec![RecentRow {
            room_id: "room-z".into(),
            sub: "carol".into(),
            present: false,
        }];
        apply_op(&f, ReportOp::OpenPicker, &ctx(None, &rows), now);
        apply_op(&f, ReportOp::Pick(5), &ctx(None, &rows), now);
        assert_eq!(
            step(&f),
            Some(StepView::Pick),
            "no such row: nothing happens"
        );
        apply_op(&f, ReportOp::Pick(0), &ctx(None, &rows), now);
        let v = f.snapshot("w", now).modal.unwrap();
        assert_eq!(step_of(&v), StepView::Details);
        assert_eq!(v.target.unwrap().room_id, "room-z");
    }

    fn step_of(v: &crate::voice::report::ReportView) -> StepView {
        v.step.clone()
    }

    #[test]
    fn nothing_is_sent_before_confirm_and_a_missing_token_fails_visibly() {
        let f = flow();
        let now = Instant::now();
        let c = ctx(Some("bob"), &[]);
        apply_op(&f, ReportOp::OpenSelected, &c, now);
        // Send from Details is refused.
        apply_op(&f, ReportOp::Send, &c, now);
        assert_eq!(step(&f), Some(StepView::Details));
        apply_op(&f, ReportOp::Review, &c, now);
        assert_eq!(step(&f), Some(StepView::Details), "needs a reason first");
        apply_op(&f, ReportOp::Reason(2), &c, now);
        apply_op(&f, ReportOp::Review, &c, now);
        assert_eq!(step(&f), Some(StepView::Confirm));
        // Confirm + no token: nothing goes out, the dialog shows a retryable failure.
        apply_op(&f, ReportOp::Send, &c, now);
        match step(&f) {
            Some(StepView::Failed { retryable, summary }) => {
                assert!(retryable);
                assert!(summary.contains("sign in"));
            }
            other => panic!("expected a visible failure, got {other:?}"),
        }
    }

    #[test]
    fn keep_draft_reports_whether_audio_was_kept() {
        let f = flow();
        let now = Instant::now();
        let c = ctx(Some("bob"), &[]);
        apply_op(&f, ReportOp::OpenSelected, &c, now);
        assert!(!apply_op(&f, ReportOp::KeepDraft, &c, now), "nothing held");
        assert_eq!(
            f.snapshot("w", now).modal.unwrap().avail.source,
            ClipSource::None
        );
    }

    #[test]
    fn reason_indices_map_to_the_server_wire_reasons() {
        let wire: Vec<_> = Reason::ALL.iter().map(|r| r.wire()).collect();
        assert_eq!(
            wire,
            [
                "grooming_minor",
                "extortion_crime",
                "harassment",
                "nsfw_in_all_ages"
            ]
        );
    }
}
