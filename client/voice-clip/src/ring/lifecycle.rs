//! [`VoiceClipRingBuffer`] state, queries, room lifecycle, and drop cleanup.

use std::time::Instant;

use alchemy_protocol::ROOM_ID_MAX_BYTES;

use crate::config::VoiceClipConfig;
use crate::draft::ClipDraft;
use crate::error::RingError;
use crate::pool::BufferPool;
use crate::stream::{expired, Origin, StreamState};

/// Test-only: `(frames held, bytes held, draft freed)` observed at the end of `Drop`.
#[cfg(test)]
pub(super) type DropProbe = std::rc::Rc<std::cell::Cell<Option<(usize, usize, bool)>>>;

/// Bounded, RAM-only store of the voice frames (and their checkpoints) the local user adopted for
/// playback or sent, keyed by `(origin, sender_sub, session_pub, epoch)`.
///
/// # Guarantees
/// - Retention is decided by the **local monotonic arrival time** (`Instant`) supplied by the
///   caller, at most [`crate::WINDOW_CEILING`]; the sender's `timestamp_ms` is never consulted.
/// - Hard caps on frames, accounted bytes, streams, and per-stream frames / bytes / checkpoints.
///   Per-stream caps make a flooding stream (even with maximum-size payloads) evict only its own
///   oldest entries; under the global caps the oldest entries overall go first. Bytes are charged
///   by payload buffer **capacity** (always the smallest size class that fits, see `pool`) plus the entry
///   size; a cut is charged by payload length with the same entry size, never more than the ring
///   charged for the same entries, so any subset of a ring within its cap also fits a draft.
/// - 60 s of audio per stream fits the default per-stream byte cap for payloads up to 192 bytes
///   per 20 ms frame (about 76 kbps); a higher-bitrate stream keeps only its newest part.
/// - Nothing is written to disk and nothing leaves the process: there is no I/O in this crate.
///   [`Self::clear`], [`Self::leave_room`], [`Self::sign_out`] and `Drop` release held audio
///   (best-effort byte overwrite first).
/// - Frames stay under the signed context (`room_id`, `sender_sub`, `session_pub`, `epoch`); a cut
///   is a [`alchemy_protocol::VoiceReportClip`] whose frames still verify with
///   `alchemy_protocol::audio_wire::verify_audio_frame`.
/// - A report draft exists only after [`Self::begin_draft`], holds at most one cut, is independent
///   of the live ring, and is freed on release, expiry (max 5 min), sign-out and `Drop`.
///
/// # Non-guarantees
/// - **Callers verify first.** Signatures are *not* checked here (the receive path already did,
///   and the server re-verifies); only structure, room, `sender_sub` charset, key sanity and
///   ordering are checked.
/// - Retention of audio the user did not hear or that was dropped (muted / blocked / expired)
///   before ingest: such frames must not be passed in.
/// - OS swap, crash dumps, and physical erasure of RAM; sender clock accuracy.
/// - Enough room for every concurrent speaker: under the caps, older evidence is evicted. Several
///   flooding identities (each needs a Presence-registered `session_pub`) can still use up the
///   global caps together.
/// - A tight process-memory bound: per-stream `VecDeque` capacity (grown to the high-water mark,
///   up to about twice `max_frames_per_stream` entries), the idle buffer pool (about 76 KiB at
///   most) and `String` keys are not part of the byte caps.
/// - Zero allocation when the frame-size mix shifts between size classes faster than the
///   per-class idle pools rebalance (a stable mix allocates nothing after warm-up; stream
///   creation, `extract` and draft creation always allocate). Allocation is chosen over charging
///   an oversized buffer, which would cost retention.
/// - Replay protection once a stream's state is gone (all entries expired, evicted, or the stream
///   dropped at the stream cap): `seq` monotonicity is only enforced while the stream is held.
///   Replay handling belongs to the receive path (x0151).
/// - Timely release of an expired draft without a timer: it is freed by the next ingest,
///   [`Self::prune`], [`Self::draft`] or [`Self::begin_draft`]; [`Self::has_draft`] reports
///   unexpired only.
///
/// Frames of one stream must be ingested in strictly increasing `seq` (the jitter buffer emits
/// them in order); a duplicate or reordered frame is rejected, never stored.
pub struct VoiceClipRingBuffer {
    pub(super) config: VoiceClipConfig,
    pub(super) room_id: Option<String>,
    pub(super) streams: Vec<StreamState>,
    /// Recycled, size-classed payload buffers (a stable frame-size mix allocates nothing after
    /// warm-up; see the non-guarantees above).
    pub(super) pool: BufferPool,
    pub(super) total_frames: usize,
    pub(super) total_bytes: usize,
    pub(super) last_now: Option<Instant>,
    pub(super) draft: Option<ClipDraft>,
    #[cfg(test)]
    drop_probe: Option<DropProbe>,
}

impl VoiceClipRingBuffer {
    pub fn new(config: VoiceClipConfig) -> Self {
        let config = config.clamped();
        Self {
            config,
            room_id: None,
            streams: Vec::with_capacity(config.max_streams),
            pool: BufferPool::new(),
            total_frames: 0,
            total_bytes: 0,
            last_now: None,
            draft: None,
            #[cfg(test)]
            drop_probe: None,
        }
    }

    pub fn config(&self) -> &VoiceClipConfig {
        &self.config
    }

    /// Frames currently held in the live ring.
    pub fn frame_count(&self) -> usize {
        self.total_frames
    }

    /// Accounted bytes currently held in the live ring.
    pub fn byte_count(&self) -> usize {
        self.total_bytes
    }

    pub fn stream_count(&self) -> usize {
        self.streams.len()
    }

    /// Live ring holds nothing (the draft is separate; see [`Self::has_draft`]).
    pub fn is_empty(&self) -> bool {
        self.streams.is_empty()
    }

    /// A draft is held **and** unexpired at `now`. (An expired draft is still in memory until the
    /// next ingest / [`Self::prune`] / [`Self::draft`] call frees it; drive `prune` from a timer.)
    pub fn has_draft(&self, now: Instant) -> bool {
        let now = self.effective_now(now);
        self.draft
            .as_ref()
            .is_some_and(|d| !d.is_expired(now, self.config.draft_ttl))
    }

    /// A draft is still **in memory**, expired or not (what [`Self::prune`] / [`Self::draft`] /
    /// ingest free). For callers that must confirm the audio is really gone.
    pub fn draft_in_memory(&self) -> bool {
        self.draft.is_some()
    }

    /// Time left before the held draft expires at `now`; `None` without a draft or once expired.
    /// Read-only (an expired draft is freed by the next ingest / `prune` / `draft`).
    pub fn draft_remaining(&self, now: Instant) -> Option<std::time::Duration> {
        let now = self.effective_now(now);
        let draft = self.draft.as_ref()?;
        if draft.is_expired(now, self.config.draft_ttl) {
            return None;
        }
        Some(
            self.config
                .draft_ttl
                .saturating_sub(now.saturating_duration_since(draft.created)),
        )
    }

    /// Frames a cut would select right now, as `(frames of target_sender_sub, frames of the
    /// local user's own sent streams)`. Counts only (no copy), so a UI can show what is held
    /// without cloning audio. Same window rule as [`Self::extract`]; `(0, 0)` without a room.
    pub fn held_frames(&self, target_sender_sub: &str, now: Instant) -> (usize, usize) {
        if self.room_id.is_none() {
            return (0, 0);
        }
        let now = self.effective_now(now);
        let window = self.config.window;
        let (mut target, mut own) = (0usize, 0usize);
        for s in &self.streams {
            // Only streams that count are scanned (a room of 30 holds mostly unrelated ones).
            let counted = match s.origin {
                Origin::Received => s.sender_sub == target_sender_sub,
                Origin::Sent => true,
            };
            if !counted {
                continue;
            }
            let n = s
                .frames
                .iter()
                .filter(|f| !expired(now, f.arrived, window))
                .count();
            match s.origin {
                Origin::Received => target += n,
                Origin::Sent => own += n,
            }
        }
        (target, own)
    }

    pub fn room_id(&self) -> Option<&str> {
        self.room_id.as_deref()
    }

    // ---- room lifecycle -------------------------------------------------------------------

    /// Bind the ring to `room_id`. Switching to a different room frees the live ring first, so
    /// audio of two rooms is never mixed. Setting the same room again is a no-op.
    pub fn set_room(&mut self, room_id: &str) -> Result<(), RingError> {
        if room_id.is_empty() || room_id.len() > ROOM_ID_MAX_BYTES {
            return Err(RingError::BadRoomId);
        }
        if self.room_id.as_deref() != Some(room_id) {
            self.clear();
            self.room_id = Some(room_id.to_owned());
        }
        Ok(())
    }

    /// Room Leave: free the live ring and unbind the room. An explicit draft survives until its
    /// own expiry.
    pub fn leave_room(&mut self) {
        self.clear();
        self.room_id = None;
    }

    /// Sign-out / app exit: free the live ring **and** any draft.
    pub fn sign_out(&mut self) {
        self.leave_room();
        self.release_draft();
    }

    /// Free every live frame / checkpoint (draft untouched, room binding kept).
    pub fn clear(&mut self) {
        for stream in &mut self.streams {
            for frame in &mut stream.frames {
                // Best-effort wipe; see `ClipDraft::wipe`.
                frame.payload.fill(0);
            }
        }
        self.streams.clear();
        self.pool.clear();
        self.total_frames = 0;
        self.total_bytes = 0;
    }

    /// Monotonic clamp: remember the latest `now` and never go backwards.
    pub(super) fn tick(&mut self, now: Instant) -> Instant {
        let now = self.effective_now(now);
        self.last_now = Some(now);
        now
    }

    pub(super) fn effective_now(&self, now: Instant) -> Instant {
        self.last_now.map_or(now, |last| last.max(now))
    }

    #[cfg(test)]
    pub(crate) fn set_drop_probe(&mut self, probe: DropProbe) {
        self.drop_probe = Some(probe);
    }

    #[cfg(test)]
    fn report_drop(&self) {
        if let Some(p) = &self.drop_probe {
            p.set(Some((
                self.total_frames,
                self.total_bytes,
                self.draft.is_none(),
            )));
        }
    }
}

impl Drop for VoiceClipRingBuffer {
    fn drop(&mut self) {
        self.sign_out();
        #[cfg(test)]
        self.report_drop();
    }
}
