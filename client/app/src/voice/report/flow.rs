//! Recent participants, dialog session transitions, draft retention, and Confirm attachment freeze.

use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use alchemy_protocol::{Message, VoiceReportClip};

use super::send_snapshot::{own_selectable_in, unfreeze_unbacked};
use super::state::{
    Avail, ClipSource, DraftMeta, Frozen, Inner, Reason, Recent, RecentRow, Refused, ReportFlow,
    Session, Step, Target, MAX_RECENT, PICK_ROWS,
};

impl ReportFlow {
    // ---- recent participants ---------------------------------------------------------------

    /// Record the peers Presence lists for `room_id` (called on every accepted Presence).
    /// Peers of this room that are no longer listed stay as "left" rows.
    pub fn note_presence<'a>(
        &self,
        room_id: &str,
        subs: impl Iterator<Item = &'a str>,
        now: Instant,
    ) {
        let epoch = self.room_epoch();
        self.note_presence_at(epoch, room_id, subs, now);
    }

    /// The current stay-in-room counter; read it **before** collecting what Presence says and
    /// hand it to [`Self::note_presence_at`].
    pub fn room_epoch(&self) -> u64 {
        self.inner().room_epoch
    }

    /// [`Self::note_presence`] for a Presence read at `epoch`: when the room was left since, the
    /// stale peer list is dropped instead of marking the old room's peers present again.
    pub fn note_presence_at<'a>(
        &self,
        epoch: u64,
        room_id: &str,
        subs: impl Iterator<Item = &'a str>,
        now: Instant,
    ) {
        if room_id.is_empty() {
            return;
        }
        let mut g = self.inner();
        if g.room_epoch != epoch {
            return;
        }
        for r in g.recent.iter_mut().filter(|r| r.room_id == room_id) {
            r.present = false;
        }
        for sub in subs.filter(|s| !s.is_empty()) {
            upsert_recent(&mut g.recent, room_id, sub, now, true);
        }
    }

    /// Leave: nobody is present any more; the metadata stays so a report remains possible. A
    /// dialog that had frozen the live buffer (Confirm / Failed) goes back to Details without
    /// audio: only an explicitly kept draft may outlive the room. (A send already in flight keeps
    /// its bytes until it finishes, at most one HTTP timeout.)
    pub fn on_room_left(&self) {
        let mut g = self.inner();
        g.room_epoch += 1;
        for r in &mut g.recent {
            r.present = false;
        }
        unfreeze_unbacked(&mut g);
    }

    /// Sign-out / account switch: forget everything of the previous account.
    pub fn reset(&self) {
        let mut g = self.inner();
        g.room_epoch += 1;
        g.recent.clear();
        g.draft = None;
        g.session = None; // drops (and wipes) a frozen body
        self.ring().release_draft();
    }

    /// Every remembered participant: present first, then most recently seen. The picker shows
    /// them [`PICK_ROWS`] at a time.
    pub fn recent_rows(&self) -> Vec<RecentRow> {
        sorted_rows(&self.inner().recent)
    }

    /// Picker: next / previous page (only while the picker is showing; clamped).
    pub fn turn_page(&self, forward: bool) -> Result<(), Refused> {
        let mut g = self.inner();
        let pages = pages_for(g.recent.len());
        let s = g.session.as_mut().ok_or(Refused::NoSession)?;
        if s.step != Step::Pick {
            return Err(Refused::WrongStep);
        }
        let cur = s.page.min(pages - 1);
        s.page = if forward {
            (cur + 1).min(pages - 1)
        } else {
            cur.saturating_sub(1)
        };
        Ok(())
    }

    // ---- session ---------------------------------------------------------------------------

    /// Open the report dialog. With a `target` (a selected participant row) it starts at Details,
    /// otherwise at the picker. An open dialog is left as is.
    pub fn open(&self, target: Option<Target>, now: Instant) {
        let mut g = self.inner();
        if g.session.is_some() {
            return;
        }
        if let Some(t) = &target {
            // Keep what Presence reported: a known row keeps its `present` flag. Only a target we
            // have never seen (opened straight from the Voice panel) is recorded as present.
            let known = g
                .recent
                .iter()
                .any(|r| r.room_id == t.room_id && r.sub == t.sub);
            if !known {
                upsert_recent(&mut g.recent, &t.room_id, &t.sub, now, true);
            }
        }
        g.session = Some(Session::new(target));
    }

    /// Pick the target from the picker.
    pub fn select_target(&self, target: Target) -> Result<(), Refused> {
        let mut g = self.inner();
        let s = g.session.as_mut().ok_or(Refused::NoSession)?;
        if s.step != Step::Pick {
            return Err(Refused::WrongStep);
        }
        s.target = Some(target);
        s.step = Step::Details;
        Ok(())
    }

    pub fn set_reason(&self, reason: Reason) -> Result<(), Refused> {
        self.with_details(|s| s.reason = Some(reason))
    }

    pub fn toggle_attach_target(&self) -> Result<(), Refused> {
        self.with_details(|s| {
            s.attach_target = !s.attach_target;
            if !s.attach_target {
                s.include_own = false;
            }
        })
    }

    /// Flip the own-voice choice. Switching it **on** needs the target's voice to be attached
    /// and own audio to be selectable; switching it off is always allowed.
    pub fn toggle_include_own(&self, now: Instant) -> Result<(), Refused> {
        let selectable = {
            let g = self.inner();
            match g.session.as_ref().and_then(|s| s.target.as_ref()) {
                Some(t) => self.own_selectable(&g, t, now),
                None => false,
            }
        };
        self.with_details(|s| {
            if s.include_own {
                s.include_own = false;
            } else if s.attach_target && selectable {
                s.include_own = true;
            }
        })
    }

    fn with_details(&self, f: impl FnOnce(&mut Session)) -> Result<(), Refused> {
        let mut g = self.inner();
        let s = g.session.as_mut().ok_or(Refused::NoSession)?;
        if s.step != Step::Details {
            return Err(Refused::WrongStep);
        }
        f(s);
        Ok(())
    }

    /// Details → Confirm: freeze the attachment and mint the request id. Needs a reason.
    pub fn review(&self, now: Instant) -> Result<(), Refused> {
        let mut g = self.inner();
        let (target, attach, own) = {
            let s = g.session.as_ref().ok_or(Refused::NoSession)?;
            if s.step != Step::Details {
                return Err(Refused::WrongStep);
            }
            if s.reason.is_none() {
                return Err(Refused::NeedReason);
            }
            (
                s.target.clone().ok_or(Refused::WrongStep)?,
                s.attach_target,
                s.include_own,
            )
        };
        let frozen = self.freeze(&mut g, &target, attach, own, now);
        g.ids_minted += 1;
        let request_id = mint_request_id(&target, g.ids_minted);
        let s = g.session.as_mut().ok_or(Refused::NoSession)?;
        s.frozen = Some(frozen);
        s.request_id = Some(request_id);
        s.notice = None;
        s.step = Step::Confirm;
        Ok(())
    }

    /// Confirm / Failed → Details: the frozen bytes and request id are dropped (a later Review
    /// mints a new id, so an edited report is never mistaken for a retry).
    pub fn back(&self) -> Result<(), Refused> {
        let mut g = self.inner();
        let s = g.session.as_mut().ok_or(Refused::NoSession)?;
        match s.step {
            Step::Confirm | Step::Failed { .. } => {
                s.frozen = None;
                s.request_id = None;
                s.notice = None;
                s.step = Step::Details;
                Ok(())
            }
            _ => Err(Refused::WrongStep),
        }
    }

    /// Close the dialog. A kept draft stays (see [`Self::discard_draft`]); a send that is still
    /// in flight finishes in the background (its result only releases the draft on success).
    pub fn close(&self) {
        self.inner().session = None;
    }

    // ---- draft -----------------------------------------------------------------------------

    /// "Keep for report and leave": copy the target's last 60 s (plus own voice if chosen) into
    /// the ring's explicit draft, replacing any earlier draft. Call right before Leave; the
    /// dialog is closed on success. Nothing to keep → [`Refused::NothingToKeep`] (the user can
    /// still leave and report without audio).
    pub fn keep_draft(&self, now: Instant) -> Result<(), Refused> {
        let mut g = self.inner();
        let (target, own) = {
            let s = g.session.as_ref().ok_or(Refused::NoSession)?;
            if !matches!(s.step, Step::Details | Step::Confirm) {
                return Err(Refused::WrongStep);
            }
            if !s.attach_target {
                return Err(Refused::NothingToKeep);
            }
            (s.target.clone().ok_or(Refused::WrongStep)?, s.include_own)
        };
        let mut ring = self.ring();
        let (target_frames, own_frames) = ring.held_frames(&target.sub, now);
        // Validate before touching anything: a failed keep must not cost an earlier draft.
        if ring.room_id() != Some(target.room_id.as_str()) || target_frames == 0 {
            return Err(Refused::NothingToKeep);
        }
        let own = own && own_frames > 0;
        // The ring holds one draft; this replaces the earlier one (a failure here, e.g. the cut
        // being too large, is the only way to lose it).
        ring.release_draft();
        g.draft = None;
        ring.begin_draft(&target.sub, own, now)
            .map_err(|_| Refused::NothingToKeep)?;
        drop(ring);
        g.drafts_kept += 1;
        let id = g.drafts_kept;
        g.draft = Some(DraftMeta {
            id,
            target,
            include_own: own,
            target_frames,
            own_frames: if own { own_frames } else { 0 },
        });
        g.session = None;
        Ok(())
    }

    /// Free the kept draft (explicit discard).
    pub fn discard_draft(&self) {
        let mut g = self.inner();
        g.draft = None;
        self.ring().release_draft();
        unfreeze_unbacked(&mut g);
    }

    // ---- freeze / availability -------------------------------------------------------------

    pub(super) fn draft_for<'a>(
        &self,
        g: &'a Inner,
        t: &Target,
        now: Instant,
    ) -> Option<&'a DraftMeta> {
        let meta = g.draft.as_ref().filter(|m| m.target == *t)?;
        // The ring owns expiry: a draft it no longer holds is gone.
        self.ring().has_draft(now).then_some(meta)
    }

    pub(super) fn avail(&self, g: &Inner, t: &Target, now: Instant) -> Avail {
        if let Some(m) = self.draft_for(g, t, now) {
            return Avail {
                source: ClipSource::Draft,
                target_frames: m.target_frames,
                own_frames: m.own_frames,
            };
        }
        let ring = self.ring();
        if ring.room_id() == Some(t.room_id.as_str()) {
            let (target_frames, own_frames) = ring.held_frames(&t.sub, now);
            if target_frames > 0 {
                return Avail {
                    source: ClipSource::Live,
                    target_frames,
                    own_frames,
                };
            }
        }
        Avail {
            source: ClipSource::None,
            target_frames: 0,
            own_frames: 0,
        }
    }

    fn own_selectable(&self, g: &Inner, t: &Target, now: Instant) -> bool {
        own_selectable_in(&self.avail(g, t, now))
    }

    /// One cut + encode. Never fails: no audio (or an unusable cut) freezes as "no audio".
    fn freeze(
        &self,
        g: &mut Inner,
        target: &Target,
        attach: bool,
        own: bool,
        now: Instant,
    ) -> Frozen {
        let room_epoch = g.room_epoch;
        let none = || Frozen {
            body: Arc::new(Vec::new()),
            source: ClipSource::None,
            draft_id: None,
            room_epoch,
            target_frames: 0,
            own_frames: 0,
        };
        if !attach {
            return none();
        }
        let avail = self.avail(g, target, now);
        let cut: Option<VoiceReportClip> = match avail.source {
            ClipSource::None => None,
            ClipSource::Draft => self.ring().draft(now).cloned(),
            ClipSource::Live => self.ring().extract(&target.sub, own, now),
        };
        let Some(mut clip) = cut else {
            return none();
        };
        if !own {
            // A draft may hold own audio that the user switched off afterwards.
            clip.streams.retain(|s| s.sender_sub == target.sub);
        }
        let (tf, of) = clip_frames(&clip, &target.sub);
        if tf == 0 {
            return none();
        }
        Frozen {
            body: Arc::new(clip.encode_to_vec()),
            source: avail.source,
            draft_id: g
                .draft
                .as_ref()
                .map(|m| m.id)
                .filter(|_| avail.source == ClipSource::Draft),
            room_epoch,
            target_frames: tf,
            own_frames: of,
        }
    }
}

fn upsert_recent(recent: &mut Vec<Recent>, room_id: &str, sub: &str, now: Instant, present: bool) {
    if let Some(r) = recent
        .iter_mut()
        .find(|r| r.room_id == room_id && r.sub == sub)
    {
        r.last_seen = now;
        r.present = present;
        return;
    }
    if recent.len() >= MAX_RECENT {
        // Evict someone who already left, the longest ago; only if everyone is present, the
        // least recently seen present one.
        let victim = recent
            .iter()
            .enumerate()
            .min_by_key(|(_, r)| (r.present, r.last_seen))
            .map(|(i, _)| i);
        if let Some(i) = victim {
            recent.swap_remove(i);
        }
    }
    recent.push(Recent {
        room_id: room_id.to_owned(),
        sub: sub.to_owned(),
        last_seen: now,
        present,
    });
}

/// Number of picker pages for `n` remembered participants (at least one).
pub(super) fn pages_for(n: usize) -> usize {
    n.div_ceil(PICK_ROWS).max(1)
}

pub(super) fn row_of(r: &Recent) -> RecentRow {
    RecentRow {
        room_id: r.room_id.clone(),
        sub: r.sub.clone(),
        present: r.present,
    }
}

/// All remembered participants: present first, then most recently seen.
fn sorted_rows(recent: &[Recent]) -> Vec<RecentRow> {
    sorted_refs(recent).into_iter().map(row_of).collect()
}

pub(super) fn sorted_refs(recent: &[Recent]) -> Vec<&Recent> {
    let mut v: Vec<&Recent> = recent.iter().collect();
    // Present first, then newest first; ties broken by identity so the order is stable.
    v.sort_by(|a, b| {
        b.present
            .cmp(&a.present)
            .then(b.last_seen.cmp(&a.last_seen))
            .then(a.sub.cmp(&b.sub))
            .then(a.room_id.cmp(&b.room_id))
    });
    v
}

/// `(frames of target_sub, frames of every other stream)`.
fn clip_frames(clip: &VoiceReportClip, target_sub: &str) -> (usize, usize) {
    let (mut t, mut o) = (0, 0);
    for s in &clip.streams {
        if s.sender_sub == target_sub {
            t += s.frames.len();
        } else {
            o += s.frames.len();
        }
    }
    (t, o)
}

/// Idempotency key, `[A-Za-z0-9_.-]{8,64}`. Uniqueness (per reporter) is what matters, not
/// secrecy: wall-clock nanoseconds + a per-flow counter + the target, hashed.
pub(super) fn mint_request_id(target: &Target, counter: u64) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut h = blake3::Hasher::new();
    h.update(&nanos.to_le_bytes());
    h.update(&counter.to_le_bytes());
    h.update(&std::process::id().to_le_bytes());
    h.update(target.room_id.as_bytes());
    h.update(&[0]);
    h.update(target.sub.as_bytes());
    let hex = h.finalize().to_hex();
    format!("vr-{}", &hex.as_str()[..32])
}
