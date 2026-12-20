//! Idempotent asynchronous report submission (`SendJob`), UI snapshot assembly, and display formatters.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::super::report_api::{self, Receipt, ReportRequest, SubmitFailure};
use super::flow::{pages_for, row_of, sorted_refs};
use super::state::{
    Avail, ClipSource, FrozenView, Inner, OwnedRequest, Recent, RecentRow, Refused, ReportEntry,
    ReportFlow, ReportSnapshot, ReportView, SendJob, Step, StepView, FRAME_MS, PICK_ROWS,
};

/// Shown on Details after the audio a dialog had frozen disappeared.
pub(super) const UNFROZEN_NOTICE: &str =
    "The audio chosen for this report is no longer available. Review again to send without it.";

impl ReportFlow {
    // ---- send ------------------------------------------------------------------------------

    /// Confirm (or a retryable Failed) → Sending. Returns the job to run off the UI thread.
    /// `Err(WrongStep)` for every other step, so a double click cannot start two sends.
    pub fn begin_send(&self, world_url: String, access_token: String) -> Result<SendJob, Refused> {
        let mut guard = self.inner();
        let g: &mut Inner = &mut guard;
        // A copy whose source is gone is dropped here too, so a stale Retry cannot send it. The
        // ring is asked first: it frees an expired (or already replaced) draft on its own clock,
        // possibly before the next UI pull noticed.
        if g.draft.is_some() && !self.ring().has_draft(Instant::now()) {
            g.draft = None;
        }
        unfreeze_unbacked(g);
        let attempt = g.attempts + 1;
        let s = g.session.as_mut().ok_or(Refused::NoSession)?;
        let ok = match &s.step {
            Step::Confirm => true,
            Step::Failed { retryable, .. } => *retryable,
            _ => false,
        };
        if !ok {
            return Err(Refused::WrongStep);
        }
        let (Some(target), Some(reason), Some(request_id), Some(frozen)) = (
            s.target.clone(),
            s.reason,
            s.request_id.clone(),
            s.frozen.as_ref(),
        ) else {
            return Err(Refused::WrongStep);
        };
        let job = SendJob {
            request: OwnedRequest {
                world_url,
                access_token,
                room_id: target.room_id,
                target_sub: target.sub,
                reason: reason.wire(),
                request_id,
            },
            body: Arc::clone(&frozen.body),
            attempt,
            used_draft: frozen
                .draft_id
                .filter(|_| frozen.source == ClipSource::Draft),
        };
        s.attempt = attempt;
        s.step = Step::Sending;
        g.attempts = attempt;
        Ok(job)
    }

    /// Apply a worker result. A success releases the kept draft that was part of the send (and
    /// only that one: a newer draft kept meanwhile stays); the dialog only follows when it still
    /// shows this attempt.
    pub fn finish(
        &self,
        attempt: u64,
        used_draft: Option<u64>,
        result: Result<Receipt, SubmitFailure>,
    ) {
        let mut g = self.inner();
        if let (Ok(_), Some(id)) = (&result, used_draft) {
            if g.draft.as_ref().is_some_and(|m| m.id == id) {
                g.draft = None;
                self.ring().release_draft();
            }
        }
        let Some(s) = g.session.as_mut() else {
            return;
        };
        if s.step != Step::Sending || s.attempt != attempt {
            return;
        }
        match result {
            Ok(receipt) => {
                s.frozen = None;
                s.step = Step::Done {
                    has_clip: receipt.has_clip,
                    integrity: receipt.integrity,
                };
            }
            Err(f) => {
                s.step = Step::Failed {
                    retryable: f.retryable,
                    summary: f.summary,
                };
            }
        }
    }

    /// Prepare and run the send on its own thread.
    pub fn send(self: &Arc<Self>, world_url: String, access_token: String) -> Result<(), Refused> {
        let job = self.begin_send(world_url, access_token)?;
        let flow = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("voice-report".into())
            .spawn(move || job.run(&flow));
        if spawned.is_err() {
            // No thread: surface a retryable failure instead of hanging in Sending.
            let mut g = self.inner();
            if let Some(s) = g.session.as_mut() {
                s.step = Step::Failed {
                    retryable: true,
                    summary: "could not start the sender".to_owned(),
                };
            }
        }
        Ok(())
    }

    // ---- snapshot --------------------------------------------------------------------------

    /// State for painting. `world_url` is shown as the destination.
    pub fn snapshot(&self, world_url: &str, now: Instant) -> ReportSnapshot {
        self.snapshot_with(|| world_url.to_owned(), now)
    }

    /// [`Self::snapshot`] where the destination is only produced while a dialog is open (the
    /// periodic UI pull runs every 100 ms and must not clone the URL when nothing is shown).
    pub fn snapshot_with(
        &self,
        world_url: impl FnOnce() -> String,
        now: Instant,
    ) -> ReportSnapshot {
        let mut g = self.inner();
        {
            // After Leave the audio threads (the only other pruners) are gone, so this periodic
            // pull is what frees an expired kept draft: without it the audio would outlive its
            // 5 minutes until the next join / sign-out.
            let mut ring = self.ring();
            ring.prune(now);
            if g.draft.is_some() && !ring.has_draft(now) {
                g.draft = None;
            }
        }
        // An expired draft, or a live cut of a room since left (a send that was in flight during
        // the Leave and then failed), takes its frozen copy along.
        unfreeze_unbacked(&mut g);
        let g = g;
        let draft = g.draft.as_ref().and_then(|m| {
            let secs = self.ring().draft_remaining(now)?.as_secs();
            Some((short(&m.target.sub), secs))
        });
        let entry = ReportEntry {
            recents: g.recent.len(),
            draft,
        };
        let modal = g.session.as_ref().map(|s| {
            let target = s.target.clone();
            let (avail, draft_secs, in_room, own_selectable) = match &target {
                Some(t) => {
                    let a = self.avail(&g, t, now);
                    let in_room = self.ring().room_id() == Some(t.room_id.as_str());
                    let secs = self
                        .draft_for(&g, t, now)
                        .and_then(|_| self.ring().draft_remaining(now))
                        .map(|d| d.as_secs());
                    // One cut-size scan per pull (the ring lock is shared with the audio threads).
                    let own = own_selectable_in(&a);
                    (a, secs, in_room, own)
                }
                None => (
                    Avail {
                        source: ClipSource::None,
                        target_frames: 0,
                        own_frames: 0,
                    },
                    None,
                    false,
                    false,
                ),
            };
            let target_present = target.as_ref().is_some_and(|t| {
                g.recent
                    .iter()
                    .any(|r| r.present && r.room_id == t.room_id && r.sub == t.sub)
            });
            let (rows, page, pages) = if s.step == Step::Pick {
                rows_page(&g.recent, s.page)
            } else {
                (Vec::new(), 0, 1)
            };
            ReportView {
                step: match &s.step {
                    Step::Pick => StepView::Pick,
                    Step::Details => StepView::Details,
                    Step::Confirm => StepView::Confirm,
                    Step::Sending => StepView::Sending,
                    Step::Failed { retryable, summary } => StepView::Failed {
                        retryable: *retryable,
                        summary: summary.clone(),
                    },
                    Step::Done {
                        has_clip,
                        integrity,
                    } => StepView::Done {
                        has_clip: *has_clip,
                        integrity: integrity.clone(),
                    },
                },
                target,
                target_present,
                reason: s.reason,
                attach_target: s.attach_target,
                include_own: s.include_own,
                own_selectable,
                avail,
                draft_secs,
                in_room,
                frozen: s.frozen.as_ref().map(|f| FrozenView {
                    source: f.source,
                    target_frames: f.target_frames,
                    own_frames: f.own_frames,
                    bytes: f.body.len(),
                }),
                dest: display_dest(&world_url()),
                rows,
                page,
                pages,
                notice: s.notice.clone(),
            }
        });
        ReportSnapshot { entry, modal }
    }
}

impl Drop for SendJob {
    fn drop(&mut self) {
        // The worker usually holds the last reference once the dialog released its frozen copy
        // (success): wipe the bytes then. A failed send leaves the dialog's copy alive for Retry.
        if let Some(v) = Arc::get_mut(&mut self.body) {
            v.fill(0);
        }
    }
}

impl SendJob {
    /// Run the HTTP call and report the result into `flow`. Blocking: call off the UI thread.
    pub fn run(self, flow: &ReportFlow) {
        let req = ReportRequest {
            world_url: &self.request.world_url,
            access_token: &self.request.access_token,
            room_id: &self.request.room_id,
            target_sub: &self.request.target_sub,
            reason: self.request.reason,
            request_id: &self.request.request_id,
        };
        let result = report_api::submit(&req, &self.body);
        flow.finish(self.attempt, self.used_draft, result);
    }

    /// Give up without a request (e.g. no access token): the dialog shows `failure`.
    pub fn abort(self, flow: &ReportFlow, failure: SubmitFailure) {
        flow.finish(self.attempt, self.used_draft, Err(failure));
    }

    #[cfg(test)]
    pub fn request_id(&self) -> &str {
        &self.request.request_id
    }
}

/// The destination as painted: `scheme://host[:port]/path` without userinfo, query or fragment
/// (a custom endpoint may carry credentials; they must never reach the screen).
pub(super) fn display_dest(url: &str) -> String {
    // Whatever the input looks like, nothing before the **last** `@` is ever shown: userinfo may
    // contain `/`, `:`, `?`, `#` or even `://`, so no structural parse is trusted to find where
    // it ends, and the query is cut only after it. (A path or query containing `@` loses its
    // prefix too - the safe direction.)
    let (scheme, rest) = match url.split_once("://") {
        Some((s, r))
            if !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) =>
        {
            (s, r)
        }
        _ => ("", url),
    };
    let rest = rest.rsplit_once('@').map_or(rest, |(_, after)| after);
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let shown = if scheme.is_empty() {
        rest.to_owned()
    } else {
        format!("{scheme}://{rest}")
    };
    shown.trim_end_matches('/').to_owned()
}

/// Own voice can be attached only when the source actually holds some.
pub(super) fn own_selectable_in(a: &Avail) -> bool {
    match a.source {
        ClipSource::Live | ClipSource::Draft => a.own_frames > 0,
        ClipSource::None => false,
    }
}

/// A frozen attachment is only valid while its source still exists: the live buffer until Leave,
/// a kept draft until it is discarded or expires. When the source is gone, a dialog waiting at
/// Confirm / Failed drops the frozen copy (wiped) and its request id and returns to Details, so
/// the user re-reviews (now without that audio) instead of sending bytes the guarantees no longer
/// cover.
pub(super) fn unfreeze_unbacked(g: &mut Inner) {
    let (epoch, draft_id) = (g.room_epoch, g.draft.as_ref().map(|m| m.id));
    let Some(s) = g.session.as_mut() else {
        return;
    };
    if !matches!(s.step, Step::Confirm | Step::Failed { .. }) {
        return;
    }
    let backed = match s.frozen.as_ref() {
        None => true,
        Some(f) => match f.source {
            ClipSource::None => true,
            ClipSource::Live => f.room_epoch == epoch,
            // Gone (discarded / expired) or replaced by another kept draft.
            ClipSource::Draft => f.draft_id.is_some() && f.draft_id == draft_id,
        },
    };
    if !backed {
        s.frozen = None;
        s.request_id = None;
        s.step = Step::Details;
        s.notice = Some(UNFROZEN_NOTICE.to_owned());
    }
}

/// One picker page (clamped into range) and the total page count.
fn rows_page(recent: &[Recent], page: usize) -> (Vec<RecentRow>, usize, usize) {
    let pages = pages_for(recent.len());
    let page = page.min(pages - 1);
    // Sort references and clone only the rows of this page (the pull runs every 100 ms).
    let rows = sorted_refs(recent)
        .into_iter()
        .skip(page * PICK_ROWS)
        .take(PICK_ROWS)
        .map(row_of)
        .collect();
    (rows, page, pages)
}

/// First 8 chars of a `sub` (display only).
pub fn short(sub: &str) -> String {
    sub.chars().take(8).collect()
}

/// `m:ss` for a countdown.
pub fn clock(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Seconds of audio in `frames` 20 ms frames (the UI prints one decimal).
pub fn frames_secs(frames: usize) -> f32 {
    Duration::from_millis(frames as u64 * FRAME_MS).as_secs_f32()
}
