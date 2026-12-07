//! Party-initiated voice report flow (x0154): recent participants, the two-step confirmation,
//! the frozen attachment and the asynchronous, idempotent send. UI-free: [`ReportFlow`] is the
//! single source of truth, the Dash panels only paint [`ReportSnapshot`] and call its methods.
//!
//! Guarantees:
//! - **Nothing is sent without an explicit final confirmation.** The only network path is
//!   [`ReportFlow::begin_send`], reachable from the Confirm step (or a retry of a failed
//!   attempt); opening, picking, choosing a reason or reviewing never touches the network.
//! - **What the confirm screen shows is what is sent.** Entering Confirm *freezes* the attachment
//!   (one cut + encode) together with a request id; the send and every retry reuse those exact
//!   bytes and id, so a retry cannot create a second case (server: `(reporter, request_id)` +
//!   content fingerprint). Going Back discards the frozen bytes; a new Confirm mints a new id.
//! - The target's voice and the user's own voice are separate choices; own voice defaults to
//!   **off** and can be attached only together with the target's voice. A report without audio is
//!   always possible: recent participants are metadata only (bounded, in memory, per sign-in).
//! - A kept draft (explicit [`ReportFlow::keep_draft`], "keep for report and leave") is the only
//!   audio that outlives Leave, for at most the ring's draft TTL (5 min); it is released on send
//!   success, [`ReportFlow::discard_draft`], expiry and [`ReportFlow::reset`] (sign-out).
//! - Memory is bounded: [`MAX_RECENT`] participants, one session, one frozen body (≤ the server
//!   body limit is enforced by `voice_report_api`).
//!
//! Non-guarantees: that the user actually heard or was near the target (the server checks session
//! overlap, not hearing), persistence across restarts, notification of the review result,
//! multiple concurrent reports, and wiping of copies the OS already made of the buffers.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use alchemy_protocol::{Message, VoiceReportClip};
use alchemy_voice_clip::VoiceClipRingBuffer;

use crate::voice_report_api::{self, Receipt, ReportRequest, SubmitFailure};

/// Remembered participants (room + `sub` metadata only). Above the 30-participant load target of
/// x0154 so a full room does not evict anyone who has just left; a few bytes per entry.
pub const MAX_RECENT: usize = 64;
/// Rows one picker page shows (what fits the fixed Dash canvas); the picker pages beyond it.
pub const PICK_ROWS: usize = 6;
/// Duration of one voice frame (20 ms Opus, x0149).
pub const FRAME_MS: u64 = 20;

/// Why the user reports (wire strings are the world-server's accepted set).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    GroomingMinor,
    ExtortionCrime,
    Harassment,
    NsfwInAllAges,
}

impl Reason {
    pub const ALL: [Reason; 4] = [
        Reason::GroomingMinor,
        Reason::ExtortionCrime,
        Reason::Harassment,
        Reason::NsfwInAllAges,
    ];

    pub fn wire(self) -> &'static str {
        match self {
            Self::GroomingMinor => "grooming_minor",
            Self::ExtortionCrime => "extortion_crime",
            Self::Harassment => "harassment",
            Self::NsfwInAllAges => "nsfw_in_all_ages",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::GroomingMinor => "Targeting a minor",
            Self::ExtortionCrime => "Extortion / crime",
            Self::Harassment => "Harassment",
            Self::NsfwInAllAges => "Sexual content in an all-ages room",
        }
    }
}

/// Whom to report: the room the encounter happened in and the participant's `sub`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub room_id: String,
    pub sub: String,
}

/// Where an attachment would come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipSource {
    /// Nothing held: the report goes without audio.
    None,
    /// The live 60 s ring (still in that room).
    Live,
    /// A draft kept with "keep for report and leave".
    Draft,
}

/// What is held for the target right now (no copy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Avail {
    pub source: ClipSource,
    pub target_frames: usize,
    pub own_frames: usize,
}

/// A remembered participant row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentRow {
    pub room_id: String,
    pub sub: String,
    /// Still listed by the current room's Presence.
    pub present: bool,
}

#[derive(Debug, Clone)]
struct Recent {
    room_id: String,
    sub: String,
    last_seen: Instant,
    present: bool,
}

/// Metadata of the draft held by the ring (the audio itself lives in the ring).
#[derive(Debug, Clone, PartialEq, Eq)]
struct DraftMeta {
    /// Identifies this kept draft, so a late send result can only release the draft it used.
    id: u64,
    target: Target,
    include_own: bool,
    target_frames: usize,
    own_frames: usize,
}

/// The attachment as frozen at Confirm (and exactly what a send / retry uses).
struct Frozen {
    /// Encoded `VoiceReportClip`; empty = report without audio.
    body: Arc<Vec<u8>>,
    source: ClipSource,
    /// `DraftMeta::id` of the kept draft this was cut from (`source == Draft`).
    draft_id: Option<u64>,
    /// `Inner::room_epoch` when cut: a live cut is only valid within that stay in the room.
    room_epoch: u64,
    target_frames: usize,
    own_frames: usize,
}

impl Drop for Frozen {
    fn drop(&mut self) {
        // Best-effort wipe when no send thread still holds the bytes (not a guarantee).
        if let Some(v) = Arc::get_mut(&mut self.body) {
            v.fill(0);
        }
    }
}

/// Summary of a frozen attachment for painting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrozenView {
    pub source: ClipSource,
    pub target_frames: usize,
    pub own_frames: usize,
    pub bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Pick,
    Details,
    Confirm,
    Sending,
    Failed {
        retryable: bool,
        summary: String,
    },
    Done {
        has_clip: bool,
        integrity: Option<String>,
    },
}

struct Session {
    target: Option<Target>,
    reason: Option<Reason>,
    attach_target: bool,
    include_own: bool,
    step: Step,
    request_id: Option<String>,
    frozen: Option<Frozen>,
    /// `Inner::attempts` value of the send this session is waiting for (0 = none yet). Taken from
    /// a counter that outlives sessions, so a late worker of a closed session can never match
    /// the attempt of a later one.
    attempt: u64,
    /// Picker page (0-based); clamped when read.
    page: usize,
    /// One-line reason shown on Details (e.g. the chosen audio is no longer available).
    notice: Option<String>,
}

impl Session {
    fn new(target: Option<Target>) -> Self {
        Self {
            page: 0,
            notice: None,
            step: if target.is_some() {
                Step::Details
            } else {
                Step::Pick
            },
            target,
            reason: None,
            attach_target: true,
            include_own: false,
            request_id: None,
            frozen: None,
            attempt: 0,
        }
    }
}

#[derive(Default)]
struct Inner {
    recent: Vec<Recent>,
    draft: Option<DraftMeta>,
    session: Option<Session>,
    ids_minted: u64,
    /// Monotone across sessions (see `Session::attempt`).
    attempts: u64,
    /// Monotone id source for kept drafts (see `DraftMeta::id`).
    drafts_kept: u64,
    /// Bumped on every Leave / sign-out. Live cuts and Presence reads carry the value they were
    /// taken at, so neither can outlive the stay in the room they belong to.
    room_epoch: u64,
}

/// Step shown by the modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepView {
    Pick,
    Details,
    Confirm,
    Sending,
    Failed {
        retryable: bool,
        summary: String,
    },
    Done {
        has_clip: bool,
        integrity: Option<String>,
    },
}

/// Everything the modal paints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportView {
    pub step: StepView,
    pub target: Option<Target>,
    pub target_present: bool,
    pub reason: Option<Reason>,
    pub attach_target: bool,
    pub include_own: bool,
    /// Own voice can be switched on (live ring holds some, or the kept draft contains it).
    pub own_selectable: bool,
    pub avail: Avail,
    /// Seconds left of a kept draft for this target.
    pub draft_secs: Option<u64>,
    /// Still in the target's room (the live ring can be kept / cut).
    pub in_room: bool,
    pub frozen: Option<FrozenView>,
    pub dest: String,
    /// Picker rows of the current page (Pick step).
    pub rows: Vec<RecentRow>,
    /// Current picker page (0-based) and the total number of pages (≥ 1).
    pub page: usize,
    pub pages: usize,
    /// Why the dialog went back to Details by itself (the audio it had frozen is gone).
    pub notice: Option<String>,
}

/// What the always-visible entry (Settings → Safety) paints.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReportEntry {
    pub recents: usize,
    /// `(short target label, seconds left)` of a kept draft.
    pub draft: Option<(String, u64)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReportSnapshot {
    pub entry: ReportEntry,
    pub modal: Option<ReportView>,
}

/// Why an operation was refused (the UI shows nothing for these; the button simply does not
/// advance).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    NoSession,
    WrongStep,
    NeedReason,
    NothingToKeep,
}

/// A prepared send (state already moved to Sending).
pub struct SendJob {
    request: OwnedRequest,
    body: Arc<Vec<u8>>,
    attempt: u64,
    /// Id of the kept draft the body was cut from; only that draft is released on success.
    used_draft: Option<u64>,
}

struct OwnedRequest {
    world_url: String,
    access_token: String,
    room_id: String,
    target_sub: String,
    reason: &'static str,
    request_id: String,
}

/// The report flow shared by Desktop and XR.
pub struct ReportFlow {
    inner: Mutex<Inner>,
    ring: Arc<Mutex<VoiceClipRingBuffer>>,
}

impl ReportFlow {
    pub fn new(ring: Arc<Mutex<VoiceClipRingBuffer>>) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            ring,
        }
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        // Plain data: a poisoned lock still holds a consistent state machine.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn ring(&self) -> MutexGuard<'_, VoiceClipRingBuffer> {
        self.ring.lock().unwrap_or_else(|p| p.into_inner())
    }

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

    fn draft_for<'a>(&self, g: &'a Inner, t: &Target, now: Instant) -> Option<&'a DraftMeta> {
        let meta = g.draft.as_ref().filter(|m| m.target == *t)?;
        // The ring owns expiry: a draft it no longer holds is gone.
        self.ring().has_draft(now).then_some(meta)
    }

    fn avail(&self, g: &Inner, t: &Target, now: Instant) -> Avail {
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
        let result = voice_report_api::submit(&req, &self.body);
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

// ---- helpers -------------------------------------------------------------------------------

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

/// The destination as painted: `scheme://host[:port]/path` without userinfo, query or fragment
/// (a custom endpoint may carry credentials; they must never reach the screen).
fn display_dest(url: &str) -> String {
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

/// Shown on Details after the audio a dialog had frozen disappeared.
const UNFROZEN_NOTICE: &str =
    "The audio chosen for this report is no longer available. Review again to send without it.";

/// Own voice can be attached only when the source actually holds some.
fn own_selectable_in(a: &Avail) -> bool {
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
fn unfreeze_unbacked(g: &mut Inner) {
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

/// Number of picker pages for `n` remembered participants (at least one).
fn pages_for(n: usize) -> usize {
    n.div_ceil(PICK_ROWS).max(1)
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

fn row_of(r: &Recent) -> RecentRow {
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

fn sorted_refs(recent: &[Recent]) -> Vec<&Recent> {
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
fn mint_request_id(target: &Target, counter: u64) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::audio_wire::{sign_audio_frame, AudioStreamCtx};
    use alchemy_protocol::wire_crypto::generate_signing_key;
    use alchemy_protocol::{AudioCodec, AudioFrame};
    use alchemy_voice_clip::{Origin, VoiceClipConfig};

    const ROOM: &str = "room-a";

    struct Rig {
        flow: Arc<ReportFlow>,
        ring: Arc<Mutex<VoiceClipRingBuffer>>,
        t0: Instant,
    }

    fn rig() -> Rig {
        let ring = Arc::new(Mutex::new(VoiceClipRingBuffer::new(
            VoiceClipConfig::default(),
        )));
        ring.lock().unwrap().set_room(ROOM).unwrap();
        Rig {
            flow: Arc::new(ReportFlow::new(Arc::clone(&ring))),
            ring,
            t0: Instant::now(),
        }
    }

    /// Feed `n` signed 20 ms frames of `sub` (received) or the local user (sent).
    fn feed(r: &Rig, sub: &str, origin: Origin, n: u64) {
        let key = generate_signing_key();
        let pk = key.verifying_key().to_bytes();
        let ctx = AudioStreamCtx {
            room_id: ROOM,
            sender_sub: sub,
            session_pub: &pk,
            epoch: 1,
        };
        let mut ring = r.ring.lock().unwrap();
        for seq in 0..n {
            let mut f = AudioFrame {
                seq,
                capture_tick: seq,
                timestamp_ms: 0,
                codec: AudioCodec::Opus as i32,
                payload: vec![7; 60],
                sig: Vec::new(),
            };
            sign_audio_frame(&key, ROOM, sub, 1, &mut f).unwrap();
            ring.push_frame(
                origin,
                &ctx,
                &f.view(),
                r.t0 + Duration::from_millis(seq * 20),
            )
            .unwrap();
        }
    }

    fn bob() -> Target {
        Target {
            room_id: ROOM.into(),
            sub: "bob".into(),
        }
    }

    fn at(r: &Rig, ms: u64) -> Instant {
        r.t0 + Duration::from_millis(ms)
    }

    fn step(r: &Rig, now: Instant) -> StepView {
        r.flow
            .snapshot("http://w/", now)
            .modal
            .expect("dialog")
            .step
    }

    fn to_confirm(r: &Rig, now: Instant) {
        r.flow.open(Some(bob()), now);
        r.flow.set_reason(Reason::Harassment).unwrap();
        r.flow.review(now).unwrap();
    }

    #[test]
    fn open_does_not_send_anything_and_review_needs_a_reason() {
        let r = rig();
        let now = at(&r, 1_000);
        r.flow.open(Some(bob()), now);
        assert_eq!(step(&r, now), StepView::Details);
        assert_eq!(r.flow.review(now), Err(Refused::NeedReason));
        // Nothing can be sent before Confirm.
        assert!(matches!(
            r.flow.begin_send("http://w".into(), "t".into()),
            Err(Refused::WrongStep)
        ));
        r.flow.set_reason(Reason::Harassment).unwrap();
        r.flow.review(now).unwrap();
        assert_eq!(step(&r, now), StepView::Confirm);
    }

    #[test]
    fn picker_flow_selects_a_recent_participant() {
        let r = rig();
        let now = at(&r, 0);
        r.flow
            .note_presence(ROOM, ["bob", "carol"].into_iter(), now);
        r.flow.open(None, now);
        assert_eq!(step(&r, now), StepView::Pick);
        let snap = r.flow.snapshot("w", now).modal.unwrap();
        assert_eq!(snap.rows.len(), 2);
        r.flow.select_target(bob()).unwrap();
        assert_eq!(step(&r, now), StepView::Details);
        assert_eq!(r.flow.select_target(bob()), Err(Refused::WrongStep));
    }

    #[test]
    fn confirm_freezes_the_target_voice_only_by_default() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        feed(&r, "me_sub", Origin::Sent, 30);
        let now = at(&r, 1_200);
        to_confirm(&r, now);
        let v = r.flow.snapshot("w", now).modal.unwrap();
        let f = v.frozen.expect("frozen");
        assert_eq!(f.source, ClipSource::Live);
        assert_eq!(f.target_frames, 50);
        assert_eq!(f.own_frames, 0, "own voice is off by default");
        assert!(f.bytes > 0);
        assert!(!v.include_own);
    }

    #[test]
    fn own_voice_is_a_separate_explicit_choice_and_needs_the_target_attached() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        feed(&r, "me_sub", Origin::Sent, 30);
        let now = at(&r, 1_200);
        r.flow.open(Some(bob()), now);
        assert!(r.flow.snapshot("w", now).modal.unwrap().own_selectable);
        r.flow.toggle_include_own(now).unwrap();
        assert!(r.flow.snapshot("w", now).modal.unwrap().include_own);
        // Detaching the target's voice also drops the own voice.
        r.flow.toggle_attach_target().unwrap();
        let v = r.flow.snapshot("w", now).modal.unwrap();
        assert!(!v.attach_target && !v.include_own);
        r.flow.toggle_include_own(now).unwrap();
        assert!(
            !r.flow.snapshot("w", now).modal.unwrap().include_own,
            "cannot attach own voice alone"
        );
        r.flow.toggle_attach_target().unwrap();
        r.flow.toggle_include_own(now).unwrap();
        r.flow.set_reason(Reason::Harassment).unwrap();
        r.flow.review(now).unwrap();
        let f = r.flow.snapshot("w", now).modal.unwrap().frozen.unwrap();
        assert_eq!((f.target_frames, f.own_frames), (50, 30));
    }

    #[test]
    fn no_audio_held_freezes_an_empty_attachment_and_the_report_still_goes() {
        let r = rig();
        let now = at(&r, 1_000);
        to_confirm(&r, now);
        let f = r.flow.snapshot("w", now).modal.unwrap().frozen.unwrap();
        assert_eq!((f.source, f.bytes), (ClipSource::None, 0));
        assert!(r.flow.begin_send("http://w".into(), "t".into()).is_ok());
    }

    #[test]
    fn detaching_the_target_voice_sends_without_audio_even_when_audio_is_held() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        let now = at(&r, 1_200);
        r.flow.open(Some(bob()), now);
        r.flow.toggle_attach_target().unwrap();
        r.flow.set_reason(Reason::GroomingMinor).unwrap();
        r.flow.review(now).unwrap();
        let f = r.flow.snapshot("w", now).modal.unwrap().frozen.unwrap();
        assert_eq!((f.source, f.bytes), (ClipSource::None, 0));
    }

    #[test]
    fn the_target_leaving_still_allows_a_report_from_the_live_ring_and_metadata() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        r.flow
            .note_presence(ROOM, ["bob"].into_iter(), at(&r, 1_000));
        // Bob leaves: Presence no longer lists him, the ring still holds his last seconds.
        r.flow
            .note_presence(ROOM, std::iter::empty(), at(&r, 2_000));
        let rows = r.flow.recent_rows();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].present);
        let now = at(&r, 3_000);
        r.flow.open(Some(bob()), now);
        let v = r.flow.snapshot("w", now).modal.unwrap();
        assert!(!v.target_present);
        assert_eq!(v.avail.source, ClipSource::Live);
    }

    #[test]
    fn leaving_without_a_draft_leaves_a_report_without_audio_from_metadata() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        r.flow
            .note_presence(ROOM, ["bob"].into_iter(), at(&r, 1_000));
        // Production Leave: ring cleared + room unbound, presence marked absent.
        r.ring.lock().unwrap().leave_room();
        r.flow.on_room_left();
        let now = at(&r, 5_000);
        r.flow.open(None, now);
        let rows = r.flow.recent_rows();
        assert_eq!(
            rows,
            vec![RecentRow {
                room_id: ROOM.into(),
                sub: "bob".into(),
                present: false
            }]
        );
        r.flow.select_target(bob()).unwrap();
        r.flow.set_reason(Reason::ExtortionCrime).unwrap();
        r.flow.review(now).unwrap();
        let v = r.flow.snapshot("w", now).modal.unwrap();
        assert_eq!(v.avail.source, ClipSource::None);
        assert_eq!(v.frozen.unwrap().bytes, 0);
        assert!(!v.in_room);
        assert!(r.flow.begin_send("http://w".into(), "t".into()).is_ok());
    }

    #[test]
    fn keep_and_leave_holds_the_draft_for_a_later_report_then_it_expires() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        let now = at(&r, 1_200);
        r.flow.open(Some(bob()), now);
        r.flow.keep_draft(now).unwrap();
        assert!(r.flow.snapshot("w", now).modal.is_none(), "dialog closed");
        let entry = r.flow.snapshot("w", now).entry;
        assert_eq!(entry.draft.as_ref().map(|d| d.0.as_str()), Some("bob"));
        // Leave: the live ring is gone, the draft stays.
        r.ring.lock().unwrap().leave_room();
        r.flow.on_room_left();
        let later = at(&r, 60_000);
        r.flow.open(Some(bob()), later);
        let v = r.flow.snapshot("w", later).modal.unwrap();
        assert_eq!(v.avail.source, ClipSource::Draft);
        assert_eq!(v.avail.target_frames, 50);
        assert!(v.draft_secs.is_some() && !v.in_room);
        r.flow.set_reason(Reason::Harassment).unwrap();
        r.flow.review(later).unwrap();
        let f = r.flow.snapshot("w", later).modal.unwrap().frozen.unwrap();
        assert_eq!((f.source, f.target_frames), (ClipSource::Draft, 50));
        r.flow.close();

        // Past the TTL: no audio, metadata-only report.
        let expired =
            at(&r, 1_200) + alchemy_voice_clip::DRAFT_TTL_CEILING + Duration::from_secs(1);
        r.flow.open(Some(bob()), expired);
        let v = r.flow.snapshot("w", expired).modal.unwrap();
        assert_eq!(v.avail.source, ClipSource::None);
        assert_eq!(v.draft_secs, None);
        assert_eq!(r.flow.snapshot("w", expired).entry.draft, None);
    }

    #[test]
    fn keep_replaces_an_earlier_draft_and_refuses_when_nothing_is_held() {
        let r = rig();
        let now = at(&r, 1_000);
        r.flow.open(Some(bob()), now);
        assert_eq!(r.flow.keep_draft(now), Err(Refused::NothingToKeep));
        r.flow.close();
        feed(&r, "bob", Origin::Received, 10);
        feed(&r, "carol", Origin::Received, 20);
        let now = at(&r, 1_000);
        r.flow.open(Some(bob()), now);
        r.flow.keep_draft(now).unwrap();
        r.flow.open(
            Some(Target {
                room_id: ROOM.into(),
                sub: "carol".into(),
            }),
            now,
        );
        r.flow.keep_draft(now).unwrap();
        let entry = r.flow.snapshot("w", now).entry;
        assert_eq!(entry.draft.map(|d| d.0), Some("carol".to_owned()));
    }

    #[test]
    fn a_draft_with_own_audio_can_be_stripped_of_it_at_confirm() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        feed(&r, "me_sub", Origin::Sent, 30);
        let now = at(&r, 1_200);
        r.flow.open(Some(bob()), now);
        r.flow.toggle_include_own(now).unwrap();
        r.flow.keep_draft(now).unwrap();
        r.ring.lock().unwrap().leave_room();
        r.flow.on_room_left();
        r.flow.open(Some(bob()), now);
        // Draft contains own audio, the dialog starts with own off: switching on is allowed.
        assert!(r.flow.snapshot("w", now).modal.unwrap().own_selectable);
        r.flow.set_reason(Reason::Harassment).unwrap();
        r.flow.review(now).unwrap();
        let f = r.flow.snapshot("w", now).modal.unwrap().frozen.unwrap();
        assert_eq!((f.target_frames, f.own_frames), (50, 0), "own stays off");
    }

    #[test]
    fn retry_reuses_the_frozen_bytes_and_request_id_and_success_releases_the_draft() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        let now = at(&r, 1_200);
        r.flow.open(Some(bob()), now);
        r.flow.keep_draft(now).unwrap();
        r.ring.lock().unwrap().leave_room();
        r.flow.open(Some(bob()), now);
        r.flow.set_reason(Reason::Harassment).unwrap();
        r.flow.review(now).unwrap();

        let first = r.flow.begin_send("http://w".into(), "t".into()).unwrap();
        // A double click while sending does not start a second send.
        assert!(matches!(
            r.flow.begin_send("http://w".into(), "t".into()),
            Err(Refused::WrongStep)
        ));
        r.flow.finish(
            first.attempt,
            first.used_draft,
            Err(SubmitFailure {
                retryable: true,
                summary: "down".into(),
            }),
        );
        assert!(matches!(
            step(&r, now),
            StepView::Failed {
                retryable: true,
                ..
            }
        ));
        assert!(
            r.flow.snapshot("w", now).entry.draft.is_some(),
            "a failed send keeps the draft"
        );
        let second = r.flow.begin_send("http://w".into(), "t2".into()).unwrap();
        assert_eq!(first.request_id(), second.request_id());
        assert!(Arc::ptr_eq(&first.body, &second.body), "same bytes");

        r.flow.finish(
            second.attempt,
            second.used_draft,
            Ok(Receipt {
                report_id: Some("r".into()),
                has_clip: true,
                integrity: None,
            }),
        );
        assert!(matches!(
            step(&r, now),
            StepView::Done { has_clip: true, .. }
        ));
        assert_eq!(r.flow.snapshot("w", now).entry.draft, None);
        assert!(!r.ring.lock().unwrap().has_draft(now));
    }

    #[test]
    fn a_stale_result_never_lands_on_a_newer_attempt() {
        let r = rig();
        let now = at(&r, 1_000);
        to_confirm(&r, now);
        let first = r.flow.begin_send("w".into(), "t".into()).unwrap();
        r.flow.finish(
            first.attempt,
            None,
            Err(SubmitFailure {
                retryable: true,
                summary: "x".into(),
            }),
        );
        let second = r.flow.begin_send("w".into(), "t".into()).unwrap();
        // The first worker reports again late: ignored.
        r.flow.finish(
            first.attempt,
            None,
            Err(SubmitFailure {
                retryable: false,
                summary: "late".into(),
            }),
        );
        assert_eq!(step(&r, now), StepView::Sending);
        assert_eq!(second.attempt, first.attempt + 1);
    }

    #[test]
    fn a_final_failure_offers_no_retry_and_back_mints_a_new_request_id() {
        let r = rig();
        let now = at(&r, 1_000);
        to_confirm(&r, now);
        let job = r.flow.begin_send("w".into(), "t".into()).unwrap();
        let first_id = job.request_id().to_owned();
        r.flow.finish(
            job.attempt,
            None,
            Err(SubmitFailure {
                retryable: false,
                summary: "no".into(),
            }),
        );
        assert!(r.flow.begin_send("w".into(), "t".into()).is_err(), "final");
        r.flow.back().unwrap();
        assert_eq!(step(&r, now), StepView::Details);
        r.flow.review(now).unwrap();
        let again = r.flow.begin_send("w".into(), "t".into()).unwrap();
        assert_ne!(first_id, again.request_id());
    }

    #[test]
    fn closing_while_sending_still_releases_the_draft_on_success() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 20);
        let now = at(&r, 500);
        r.flow.open(Some(bob()), now);
        r.flow.keep_draft(now).unwrap();
        r.flow.open(Some(bob()), now);
        r.flow.set_reason(Reason::Harassment).unwrap();
        r.flow.review(now).unwrap();
        let job = r.flow.begin_send("w".into(), "t".into()).unwrap();
        r.flow.close();
        r.flow.finish(
            job.attempt,
            job.used_draft,
            Ok(Receipt {
                report_id: None,
                has_clip: true,
                integrity: None,
            }),
        );
        assert!(r.flow.snapshot("w", now).modal.is_none());
        assert!(!r.ring.lock().unwrap().has_draft(now));
    }

    #[test]
    fn the_periodic_pull_frees_an_expired_draft_after_leave() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        let now = at(&r, 1_200);
        r.flow.open(Some(bob()), now);
        r.flow.keep_draft(now).unwrap();
        r.ring.lock().unwrap().leave_room();
        r.flow.on_room_left();
        assert!(r.flow.snapshot("w", now).entry.draft.is_some());
        assert!(r.ring.lock().unwrap().draft_in_memory());
        let late = now + Duration::from_secs(6 * 60);
        // Only the UI pull runs here (the audio threads that normally prune are gone).
        assert_eq!(r.flow.snapshot("w", late).entry.draft, None);
        // Freed, not merely hidden.
        assert!(!r.ring.lock().unwrap().draft_in_memory());
    }

    #[test]
    fn leaving_drops_a_frozen_live_copy_but_keeps_a_frozen_draft_until_it_expires() {
        // Live freeze at Confirm, then the room is left (kick / host end): back to Details.
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        let now = at(&r, 1_200);
        to_confirm(&r, now);
        let f = r.flow.snapshot("w", now).modal.unwrap().frozen.unwrap();
        assert_eq!(f.source, ClipSource::Live);
        r.ring.lock().unwrap().leave_room();
        r.flow.on_room_left();
        let v = r.flow.snapshot("w", now).modal.unwrap();
        assert_eq!(v.step, StepView::Details, "the live copy is not kept");
        assert!(v.frozen.is_none());
        assert_eq!(
            v.notice.as_deref(),
            Some(UNFROZEN_NOTICE),
            "the user is told why"
        );
        assert!(matches!(
            r.flow.begin_send("w".into(), "t".into()),
            Err(Refused::WrongStep)
        ));
        // Reviewing again clears the notice (and now freezes "no audio").
        r.flow.review(now).unwrap();
        let v = r.flow.snapshot("w", now).modal.unwrap();
        assert_eq!(v.notice, None);
        assert_eq!(v.frozen.map(|f| f.source), Some(ClipSource::None));

        // A kept draft frozen at Confirm survives the leave, but not its own expiry.
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        r.flow.open(Some(bob()), now);
        r.flow.keep_draft(now).unwrap();
        r.ring.lock().unwrap().leave_room();
        r.flow.on_room_left();
        to_confirm(&r, now);
        assert_eq!(step(&r, now), StepView::Confirm);
        let late = now + Duration::from_secs(6 * 60);
        let v = r.flow.snapshot("w", late).modal.unwrap();
        assert_eq!(
            v.step,
            StepView::Details,
            "the expired draft takes its copy along"
        );
        assert!(v.frozen.is_none());
    }

    #[test]
    fn the_destination_never_shows_credentials_or_a_query() {
        assert_eq!(display_dest("https://world.test/"), "https://world.test");
        assert_eq!(
            display_dest("https://user:secret@world.test:8443/api/?token=abc#x"),
            "https://world.test:8443/api"
        );
        assert_eq!(display_dest("http://w"), "http://w");
        assert_eq!(
            display_dest("user:secret@world.test/api"),
            "world.test/api",
            "also without a scheme"
        );
        // Userinfo is never located structurally: odd characters in it must not leak a prefix.
        for odd in [
            "//user:pass@host/api",
            "user:pa/ss@host",
            "https://u:p?x#y@host",
            "https://u:p://x@host",
        ] {
            let shown = display_dest(odd);
            assert!(
                !shown.contains("user") && !shown.contains("pa/ss") && !shown.contains("u:p"),
                "{odd} -> {shown}"
            );
            assert!(shown.contains("host"), "{odd} -> {shown}");
        }
    }
    #[test]
    fn a_live_copy_does_not_survive_a_leave_that_happened_while_it_was_sending() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        let now = at(&r, 1_200);
        to_confirm(&r, now);
        let job = r.flow.begin_send("w".into(), "t".into()).unwrap();
        // Kicked mid-send: nothing to unfreeze yet (the bytes are in flight).
        r.ring.lock().unwrap().leave_room();
        r.flow.on_room_left();
        assert_eq!(step(&r, now), StepView::Sending);
        // The send then fails: the copy of the room we are no longer in goes with it.
        job.abort(
            &r.flow,
            SubmitFailure {
                retryable: true,
                summary: "down".into(),
            },
        );
        let v = r.flow.snapshot("w", now).modal.unwrap();
        assert_eq!(v.step, StepView::Details);
        assert!(v.frozen.is_none());
        assert!(matches!(
            r.flow.begin_send("w".into(), "t".into()),
            Err(Refused::WrongStep)
        ));
    }

    #[test]
    fn a_retry_that_beats_the_pull_still_cannot_send_a_stale_live_copy() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        let now = at(&r, 1_200);
        to_confirm(&r, now);
        let job = r.flow.begin_send("w".into(), "t".into()).unwrap();
        r.ring.lock().unwrap().leave_room();
        r.flow.on_room_left();
        job.abort(
            &r.flow,
            SubmitFailure {
                retryable: true,
                summary: "down".into(),
            },
        );
        // No snapshot in between: begin_send itself refuses.
        assert!(matches!(
            r.flow.begin_send("w".into(), "t".into()),
            Err(Refused::WrongStep)
        ));
    }

    #[test]
    fn a_presence_read_before_a_leave_does_not_mark_the_old_room_present_again() {
        let r = rig();
        r.flow.note_presence(ROOM, ["bob"].into_iter(), at(&r, 0));
        let epoch = r.flow.room_epoch();
        r.flow.on_room_left();
        // The peer list read at `epoch` arrives after the Leave.
        r.flow
            .note_presence_at(epoch, ROOM, ["bob"].into_iter(), at(&r, 10));
        let rows = r.flow.recent_rows();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].present, "stale Presence is dropped");
        // A fresh read after the Leave is accepted again.
        r.flow.note_presence(ROOM, ["bob"].into_iter(), at(&r, 20));
        assert!(r.flow.recent_rows()[0].present);
    }

    #[test]
    fn a_draft_the_ring_already_freed_cannot_be_sent_before_the_next_pull() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        let now = at(&r, 1_200);
        r.flow.open(Some(bob()), now);
        r.flow.keep_draft(now).unwrap();
        r.ring.lock().unwrap().leave_room();
        r.flow.on_room_left();
        to_confirm(&r, now);
        assert_eq!(step(&r, now), StepView::Confirm);
        // The ring frees the expired draft on its own clock (e.g. housekeeping on ingest).
        r.ring
            .lock()
            .unwrap()
            .prune(now + Duration::from_secs(6 * 60));
        assert!(matches!(
            r.flow.begin_send("w".into(), "t".into()),
            Err(Refused::WrongStep)
        ));
        assert_eq!(step(&r, now), StepView::Details);
    }

    #[test]
    fn a_failed_keep_does_not_cost_an_earlier_draft() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        let now = at(&r, 1_200);
        r.flow.open(Some(bob()), now);
        r.flow.keep_draft(now).unwrap();
        // Someone with no audio in the ring: nothing to keep, the old draft stays.
        let carol = Target {
            room_id: ROOM.into(),
            sub: "carol".into(),
        };
        r.flow.open(Some(carol), now);
        assert_eq!(r.flow.keep_draft(now), Err(Refused::NothingToKeep));
        assert!(r.flow.snapshot("w", now).entry.draft.is_some());
        assert!(r.ring.lock().unwrap().has_draft(now));
    }

    #[test]
    fn a_late_result_of_a_closed_session_never_lands_on_the_next_one() {
        let r = rig();
        let now = at(&r, 1_000);
        to_confirm(&r, now);
        let old = r.flow.begin_send("w".into(), "t".into()).unwrap();
        r.flow.close();
        to_confirm(&r, now);
        let new = r.flow.begin_send("w".into(), "t".into()).unwrap();
        assert_ne!(old.attempt, new.attempt, "attempts outlive sessions");
        r.flow.finish(
            old.attempt,
            old.used_draft,
            Ok(Receipt {
                report_id: None,
                has_clip: false,
                integrity: None,
            }),
        );
        assert_eq!(
            step(&r, now),
            StepView::Sending,
            "the new send is untouched"
        );
    }

    #[test]
    fn a_late_success_releases_only_the_draft_its_send_used() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 50);
        let now = at(&r, 1_200);
        r.flow.open(Some(bob()), now);
        r.flow.keep_draft(now).unwrap();
        r.ring.lock().unwrap().leave_room();
        to_confirm(&r, now);
        let job = r.flow.begin_send("w".into(), "t".into()).unwrap();
        assert!(job.used_draft.is_some());
        r.flow.close();
        // A newer draft is kept while the first send is still in flight.
        r.ring.lock().unwrap().set_room(ROOM).unwrap();
        feed(&r, "bob", Origin::Received, 50);
        r.flow.open(Some(bob()), now);
        r.flow.keep_draft(now).unwrap();
        r.flow.finish(
            job.attempt,
            job.used_draft,
            Ok(Receipt {
                report_id: None,
                has_clip: true,
                integrity: None,
            }),
        );
        assert!(
            r.flow.snapshot("w", now).entry.draft.is_some(),
            "the newer draft stays"
        );
        assert!(r.ring.lock().unwrap().has_draft(now));
    }

    #[test]
    fn request_ids_satisfy_the_server_charset_and_are_unique() {
        let t = bob();
        let a = mint_request_id(&t, 1);
        let b = mint_request_id(&t, 2);
        assert_ne!(a, b);
        for id in [&a, &b] {
            assert!((8..=64).contains(&id.len()));
            assert!(id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')));
        }
    }

    #[test]
    fn recent_participants_are_bounded_and_evict_those_who_left_first() {
        let r = rig();
        let subs: Vec<String> = (0..MAX_RECENT + 8).map(|i| format!("p{i}")).collect();
        for (i, s) in subs.iter().enumerate() {
            r.flow
                .note_presence(ROOM, [s.as_str()].into_iter(), at(&r, i as u64));
        }
        assert_eq!(r.flow.snapshot("w", at(&r, 0)).entry.recents, MAX_RECENT);
        // Everyone listed at once is also bounded, and the newest are the ones kept.
        let all: Vec<&str> = subs.iter().map(String::as_str).collect();
        r.flow.note_presence(ROOM, all.into_iter(), at(&r, 1_000));
        assert_eq!(r.flow.snapshot("w", at(&r, 0)).entry.recents, MAX_RECENT);
        assert_eq!(r.flow.recent_rows().len(), MAX_RECENT);
    }

    #[test]
    fn a_full_30_person_room_keeps_everyone_who_leaves_and_the_picker_pages_to_them() {
        let r = rig();
        let subs: Vec<String> = (0..30).map(|i| format!("p{i:02}")).collect();
        let all = || subs.iter().map(String::as_str);
        r.flow.note_presence(ROOM, all(), at(&r, 0));
        // p00 leaves first; the other 29 are still in the room and hide it on page one.
        r.flow
            .note_presence(ROOM, all().filter(|s| *s != "p00"), at(&r, 100));
        assert_eq!(r.flow.recent_rows().len(), 30, "nobody was evicted");

        r.flow.open(None, at(&r, 200));
        let v = r.flow.snapshot("w", at(&r, 200)).modal.unwrap();
        assert_eq!((v.page, v.pages, v.rows.len()), (0, 5, PICK_ROWS));
        assert!(v.rows.iter().all(|x| x.sub != "p00"));
        for _ in 0..10 {
            r.flow.turn_page(true).unwrap();
        }
        let v = r.flow.snapshot("w", at(&r, 200)).modal.unwrap();
        assert_eq!((v.page, v.pages), (4, 5), "clamped at the last page");
        assert_eq!(v.rows.len(), 30 - 4 * PICK_ROWS);
        assert!(
            v.rows.iter().any(|x| x.sub == "p00" && !x.present),
            "the one who left is reachable"
        );
        for _ in 0..10 {
            r.flow.turn_page(false).unwrap();
        }
        assert_eq!(r.flow.snapshot("w", at(&r, 200)).modal.unwrap().page, 0);
    }

    #[test]
    fn paging_only_works_in_the_picker() {
        let r = rig();
        assert_eq!(r.flow.turn_page(true), Err(Refused::NoSession));
        r.flow.open(Some(bob()), at(&r, 0));
        assert_eq!(r.flow.turn_page(true), Err(Refused::WrongStep));
    }

    #[test]
    fn rows_list_present_people_first_then_the_most_recent() {
        let r = rig();
        r.flow.note_presence(ROOM, ["old"].into_iter(), at(&r, 0));
        r.flow.note_presence(ROOM, ["mid"].into_iter(), at(&r, 100));
        // `old` and `mid` left; `new` arrives.
        r.flow.note_presence(ROOM, ["new"].into_iter(), at(&r, 200));
        let rows = r.flow.recent_rows();
        let order: Vec<_> = rows.iter().map(|x| (x.sub.as_str(), x.present)).collect();
        assert_eq!(order, vec![("new", true), ("mid", false), ("old", false)]);
    }

    #[test]
    fn sign_out_forgets_participants_draft_and_dialog() {
        let r = rig();
        feed(&r, "bob", Origin::Received, 10);
        let now = at(&r, 500);
        r.flow.note_presence(ROOM, ["bob"].into_iter(), now);
        r.flow.open(Some(bob()), now);
        r.flow.keep_draft(now).unwrap();
        r.flow.open(Some(bob()), now);
        r.flow.reset();
        let s = r.flow.snapshot("w", now);
        assert_eq!(s, ReportSnapshot::default());
        assert!(!r.ring.lock().unwrap().has_draft(now));
    }

    #[test]
    fn end_to_end_send_against_a_fake_world_server_accepts_and_finishes() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut len = 0usize;
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                let h = h.trim_end().to_ascii_lowercase();
                if h.is_empty() {
                    break;
                }
                if let Some(v) = h.strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body).unwrap();
            let reply = r#"{"report":{"report_id":"r-9","has_clip":true,"integrity":"verified"}}"#;
            let resp = format!(
                "HTTP/1.1 201 Created\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
            (line, body.len())
        });

        let r = rig();
        feed(&r, "bob", Origin::Received, 25);
        let now = at(&r, 600);
        to_confirm(&r, now);
        let job = r.flow.begin_send(url, "tok".into()).unwrap();
        job.run(&r.flow);
        let (line, body_len) = server.join().unwrap();
        assert!(line.contains("target_sub=bob") && line.contains("reason=harassment"));
        assert!(body_len > 0, "the clip travelled");
        assert!(matches!(
            step(&r, now),
            StepView::Done {
                has_clip: true,
                integrity: Some(_)
            }
        ));
    }
}
