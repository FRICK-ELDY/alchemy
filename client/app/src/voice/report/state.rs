//! State types, frozen-body wipe guard, view snapshots, and [`ReportFlow`] container.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use alchemy_voice_clip::VoiceClipRingBuffer;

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
pub(super) struct Recent {
    pub(super) room_id: String,
    pub(super) sub: String,
    pub(super) last_seen: Instant,
    pub(super) present: bool,
}

/// Metadata of the draft held by the ring (the audio itself lives in the ring).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DraftMeta {
    /// Identifies this kept draft, so a late send result can only release the draft it used.
    pub(super) id: u64,
    pub(super) target: Target,
    pub(super) include_own: bool,
    pub(super) target_frames: usize,
    pub(super) own_frames: usize,
}

/// The attachment as frozen at Confirm (and exactly what a send / retry uses).
pub(super) struct Frozen {
    /// Encoded `VoiceReportClip`; empty = report without audio.
    pub(super) body: Arc<Vec<u8>>,
    pub(super) source: ClipSource,
    /// `DraftMeta::id` of the kept draft this was cut from (`source == Draft`).
    pub(super) draft_id: Option<u64>,
    /// `Inner::room_epoch` when cut: a live cut is only valid within that stay in the room.
    pub(super) room_epoch: u64,
    pub(super) target_frames: usize,
    pub(super) own_frames: usize,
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
pub(super) enum Step {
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

pub(super) struct Session {
    pub(super) target: Option<Target>,
    pub(super) reason: Option<Reason>,
    pub(super) attach_target: bool,
    pub(super) include_own: bool,
    pub(super) step: Step,
    pub(super) request_id: Option<String>,
    pub(super) frozen: Option<Frozen>,
    /// `Inner::attempts` value of the send this session is waiting for (0 = none yet). Taken from
    /// a counter that outlives sessions, so a late worker of a closed session can never match
    /// the attempt of a later one.
    pub(super) attempt: u64,
    /// Picker page (0-based); clamped when read.
    pub(super) page: usize,
    /// One-line reason shown on Details (e.g. the chosen audio is no longer available).
    pub(super) notice: Option<String>,
}

impl Session {
    pub(super) fn new(target: Option<Target>) -> Self {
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
pub(super) struct Inner {
    pub(super) recent: Vec<Recent>,
    pub(super) draft: Option<DraftMeta>,
    pub(super) session: Option<Session>,
    pub(super) ids_minted: u64,
    /// Monotone across sessions (see `Session::attempt`).
    pub(super) attempts: u64,
    /// Monotone id source for kept drafts (see `DraftMeta::id`).
    pub(super) drafts_kept: u64,
    /// Bumped on every Leave / sign-out. Live cuts and Presence reads carry the value they were
    /// taken at, so neither can outlive the stay in the room they belong to.
    pub(super) room_epoch: u64,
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
    pub(super) request: OwnedRequest,
    pub(super) body: Arc<Vec<u8>>,
    pub(super) attempt: u64,
    /// Id of the kept draft the body was cut from; only that draft is released on success.
    pub(super) used_draft: Option<u64>,
}

pub(super) struct OwnedRequest {
    pub(super) world_url: String,
    pub(super) access_token: String,
    pub(super) room_id: String,
    pub(super) target_sub: String,
    pub(super) reason: &'static str,
    pub(super) request_id: String,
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

    pub(super) fn inner(&self) -> MutexGuard<'_, Inner> {
        // Plain data: a poisoned lock still holds a consistent state machine.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) fn ring(&self) -> MutexGuard<'_, VoiceClipRingBuffer> {
        self.ring.lock().unwrap_or_else(|p| p.into_inner())
    }
}
