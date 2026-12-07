//! [`VoiceClipRingBuffer`]: live 60 s RAM ring + explicit report draft (x014f).

use std::time::Instant;

use alchemy_protocol::audio_wire::{parse_session_pub, AudioFrameView, AudioStreamCtx};
use alchemy_protocol::decode_limits::{MAX_AUDIO_CHECKPOINT_FRAMES, MAX_AUDIO_PAYLOAD_BYTES};
use alchemy_protocol::wire_crypto::{PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH};
use alchemy_protocol::{
    validate_audio_sender_sub, AudioCheckpoint, AudioCodec, AudioFrame, VoiceReportClip,
    VoiceReportStream, ROOM_ID_MAX_BYTES,
};

use crate::config::VoiceClipConfig;
use crate::draft::{clip_cost, ClipDraft};
use crate::error::{DraftError, RingError};
use crate::pool::BufferPool;
use crate::stream::{expired, frame_cost, CkptEntry, FrameEntry, Origin, StreamState, CKPT_COST};

/// Test-only: `(frames held, bytes held, draft freed)` observed at the end of `Drop`.
#[cfg(test)]
type DropProbe = std::rc::Rc<std::cell::Cell<Option<(usize, usize, bool)>>>;

#[derive(Clone, Copy)]
enum EntryKind {
    Frame,
    Ckpt,
}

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
///   is a [`VoiceReportClip`] whose frames still verify with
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
    config: VoiceClipConfig,
    room_id: Option<String>,
    streams: Vec<StreamState>,
    /// Recycled, size-classed payload buffers (a stable frame-size mix allocates nothing after
    /// warm-up; see the non-guarantees above).
    pool: BufferPool,
    total_frames: usize,
    total_bytes: usize,
    last_now: Option<Instant>,
    draft: Option<ClipDraft>,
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

    // ---- ingest ---------------------------------------------------------------------------

    /// Store one verified frame under `ctx`. `now` is the caller's local monotonic clock; a value
    /// earlier than a previously seen one is treated as equal (the ring never goes backwards).
    ///
    /// The payload is copied once into a recycled buffer (the receive buffer will be reused).
    pub fn push_frame(
        &mut self,
        origin: Origin,
        ctx: &AudioStreamCtx<'_>,
        frame: &AudioFrameView<'_>,
        now: Instant,
    ) -> Result<(), RingError> {
        self.check_ctx(ctx)?;
        if frame.payload.len() > MAX_AUDIO_PAYLOAD_BYTES {
            return Err(RingError::PayloadTooLarge(frame.payload.len()));
        }
        let sig: [u8; SIGNATURE_LENGTH] = frame
            .sig
            .try_into()
            .map_err(|_| RingError::BadSigLen(frame.sig.len()))?;
        if !matches!(AudioCodec::try_from(frame.codec), Ok(AudioCodec::Opus)) {
            return Err(RingError::UnknownCodec(frame.codec));
        }
        let now = self.tick(now);
        self.housekeeping(now);
        let idx = self.stream_index(origin, ctx)?;
        if let Some(last) = self.streams[idx].last_frame_seq {
            if frame.seq <= last {
                return Err(RingError::NotIncreasing {
                    last,
                    next: frame.seq,
                });
            }
        }

        // `take` returns an empty buffer with capacity >= the payload (length checked above).
        let mut payload = self.pool.take(frame.payload.len());
        payload.extend_from_slice(frame.payload);
        // Charge what is actually held (a pooled buffer can be larger than the payload).
        let cost = frame_cost(payload.capacity());

        let stream = &mut self.streams[idx];
        stream.frames.push_back(FrameEntry {
            arrived: now,
            seq: frame.seq,
            capture_tick: frame.capture_tick,
            timestamp_ms: frame.timestamp_ms,
            codec: frame.codec,
            sig,
            payload,
        });
        stream.last_frame_seq = Some(frame.seq);
        stream.bytes += cost;
        self.total_frames += 1;
        self.total_bytes += cost;

        self.enforce_stream_caps(idx);
        self.enforce_caps();
        Ok(())
    }

    /// Store one verified checkpoint under `ctx` (`start_seq` strictly increasing per stream).
    pub fn push_checkpoint(
        &mut self,
        origin: Origin,
        ctx: &AudioStreamCtx<'_>,
        ckpt: &AudioCheckpoint,
        now: Instant,
    ) -> Result<(), RingError> {
        self.check_ctx(ctx)?;
        let sig: [u8; SIGNATURE_LENGTH] = ckpt
            .sig
            .as_slice()
            .try_into()
            .map_err(|_| RingError::BadSigLen(ckpt.sig.len()))?;
        let digest = ckpt
            .frames_digest
            .as_slice()
            .try_into()
            .map_err(|_| RingError::BadCheckpoint)?;
        let span = ckpt
            .end_seq
            .checked_sub(ckpt.start_seq)
            .and_then(|d| d.checked_add(1));
        if ckpt.frame_count == 0
            || ckpt.frame_count > MAX_AUDIO_CHECKPOINT_FRAMES
            || span != Some(u64::from(ckpt.frame_count))
        {
            return Err(RingError::BadCheckpoint);
        }
        let now = self.tick(now);
        self.housekeeping(now);
        let idx = self.stream_index(origin, ctx)?;
        if let Some(last) = self.streams[idx].last_ckpt_start {
            if ckpt.start_seq <= last {
                return Err(RingError::NotIncreasing {
                    last,
                    next: ckpt.start_seq,
                });
            }
        }

        let stream = &mut self.streams[idx];
        stream.ckpts.push_back(CkptEntry {
            arrived: now,
            start_seq: ckpt.start_seq,
            end_seq: ckpt.end_seq,
            frame_count: ckpt.frame_count,
            digest,
            sig,
        });
        stream.last_ckpt_start = Some(ckpt.start_seq);
        stream.bytes += CKPT_COST;
        self.total_bytes += CKPT_COST;

        self.enforce_stream_caps(idx);
        self.enforce_caps();
        Ok(())
    }

    /// Drop everything older than the window (live ring and draft). Ingest also prunes; call this
    /// from a timer so audio does not linger while nothing arrives.
    pub fn prune(&mut self, now: Instant) {
        let now = self.tick(now);
        self.housekeeping(now);
    }

    // ---- cut / draft ----------------------------------------------------------------------

    /// Cut the retained window for `target_sender_sub` (received streams) and, independently,
    /// the local user's own sent streams when `include_own`. Streams are separate per
    /// `(sender_sub, session_pub, epoch)` and ordered by when their audio started; frames and
    /// checkpoints are in time (`seq`) order. Returns `None` without a room or without audio.
    ///
    /// Copies the selected bytes (the live ring keeps rolling); nothing is retained by this call.
    pub fn extract(
        &self,
        target_sender_sub: &str,
        include_own: bool,
        now: Instant,
    ) -> Option<VoiceReportClip> {
        let room_id = self.room_id.as_deref()?;
        let now = self.effective_now(now);
        let window = self.config.window;

        let mut picked: Vec<(Instant, VoiceReportStream)> = Vec::new();
        for s in &self.streams {
            let wanted = match s.origin {
                Origin::Received => s.sender_sub == target_sender_sub,
                Origin::Sent => include_own,
            };
            if !wanted {
                continue;
            }
            let mut retained = s.frames.iter().filter(|f| !expired(now, f.arrived, window));
            let Some(first) = retained.next() else {
                continue;
            };
            let first_arrival = first.arrived;
            let first_seq = first.seq;
            let last_seq = retained.next_back().map_or(first_seq, |f| f.seq);

            let frames = s
                .frames
                .iter()
                .filter(|f| !expired(now, f.arrived, window))
                .map(|f| AudioFrame {
                    seq: f.seq,
                    capture_tick: f.capture_tick,
                    timestamp_ms: f.timestamp_ms,
                    codec: f.codec,
                    payload: f.payload.clone(),
                    sig: f.sig.to_vec(),
                })
                .collect();
            // A checkpoint is useful when it overlaps the cut: audit then reports Verified /
            // Incomplete honestly instead of the clip silently losing its anchor.
            let checkpoints = s
                .ckpts
                .iter()
                .filter(|c| {
                    !expired(now, c.arrived, window)
                        && c.start_seq <= last_seq
                        && c.end_seq >= first_seq
                })
                .map(|c| AudioCheckpoint {
                    start_seq: c.start_seq,
                    end_seq: c.end_seq,
                    frame_count: c.frame_count,
                    frames_digest: c.digest.to_vec(),
                    sig: c.sig.to_vec(),
                })
                .collect();
            picked.push((
                first_arrival,
                VoiceReportStream {
                    sender_sub: s.sender_sub.clone(),
                    session_pub: s.session_pub.to_vec(),
                    epoch: s.epoch,
                    frames,
                    checkpoints,
                },
            ));
        }
        if picked.is_empty() {
            return None;
        }
        picked.sort_by_key(|(first_arrival, _)| *first_arrival);
        Some(VoiceReportClip {
            room_id: room_id.to_owned(),
            streams: picked.into_iter().map(|(_, s)| s).collect(),
        })
    }

    /// Explicit user action: copy the cut selected by [`Self::extract`] into the single draft
    /// slot. The draft survives [`Self::leave_room`] (until `draft_ttl`) and is independent of the
    /// live ring.
    pub fn begin_draft(
        &mut self,
        target_sender_sub: &str,
        include_own: bool,
        now: Instant,
    ) -> Result<(), DraftError> {
        let now = self.tick(now);
        self.expire_draft(now);
        if self.draft.is_some() {
            return Err(DraftError::AlreadyActive);
        }
        let clip = self
            .extract(target_sender_sub, include_own, now)
            .ok_or(DraftError::Empty)?;
        if clip_cost(&clip) > self.config.max_bytes {
            ClipDraft { clip, created: now }.wipe();
            return Err(DraftError::TooLarge);
        }
        self.draft = Some(ClipDraft { clip, created: now });
        Ok(())
    }

    /// The held draft, or `None` when there is none or it has expired (an expired draft is freed).
    pub fn draft(&mut self, now: Instant) -> Option<&VoiceReportClip> {
        let now = self.tick(now);
        self.expire_draft(now);
        self.draft.as_ref().map(|d| &d.clip)
    }

    /// Free the draft: call after a successful send or when the user discards it.
    pub fn release_draft(&mut self) {
        if let Some(d) = self.draft.take() {
            d.wipe();
        }
    }

    // ---- internals ------------------------------------------------------------------------

    /// Monotonic clamp: remember the latest `now` and never go backwards.
    fn tick(&mut self, now: Instant) -> Instant {
        let now = self.effective_now(now);
        self.last_now = Some(now);
        now
    }

    fn effective_now(&self, now: Instant) -> Instant {
        self.last_now.map_or(now, |last| last.max(now))
    }

    fn check_ctx(&self, ctx: &AudioStreamCtx<'_>) -> Result<(), RingError> {
        let room = self.room_id.as_deref().ok_or(RingError::NoRoom)?;
        if ctx.room_id != room {
            return Err(RingError::RoomMismatch);
        }
        // Same rule the report intake applies (`check_voice_report_clip`), so a stored stream can
        // always be submitted.
        validate_audio_sender_sub(ctx.sender_sub).map_err(|_| RingError::BadSenderSub)?;
        if ctx.session_pub.len() != PUBLIC_KEY_LENGTH {
            return Err(RingError::BadSessionPub);
        }
        Ok(())
    }

    /// Index of the stream for `(origin, ctx)`, creating it (and evicting the stalest stream at
    /// the stream cap) when new. A new stream's key is checked once (weak / invalid points).
    fn stream_index(
        &mut self,
        origin: Origin,
        ctx: &AudioStreamCtx<'_>,
    ) -> Result<usize, RingError> {
        if let Some(i) = self.streams.iter().position(|s| s.matches(origin, ctx)) {
            return Ok(i);
        }
        let session_pub = parse_session_pub(ctx.session_pub)
            .map_err(|_| RingError::BadSessionPub)?
            .to_bytes();
        if self.streams.len() >= self.config.max_streams {
            self.drop_stalest_stream();
        }
        self.streams
            .push(StreamState::new(origin, ctx, session_pub));
        Ok(self.streams.len() - 1)
    }

    fn drop_stalest_stream(&mut self) {
        let stalest = self
            .streams
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.newest().map(|t| (t, i)))
            .min()
            .map(|(_, i)| i);
        // An empty stream (no `newest`) is dropped first; otherwise the least recently active.
        let idx = self
            .streams
            .iter()
            .position(StreamState::is_empty)
            .or(stalest);
        if let Some(idx) = idx {
            while !self.streams[idx].frames.is_empty() {
                self.pop_frame(idx);
            }
            while !self.streams[idx].ckpts.is_empty() {
                self.pop_ckpt(idx);
            }
            self.streams.swap_remove(idx);
        }
    }

    fn pop_frame(&mut self, idx: usize) {
        if let Some(frame) = self.streams[idx].frames.pop_front() {
            let cost = frame_cost(frame.payload.capacity());
            self.streams[idx].bytes -= cost;
            self.total_frames -= 1;
            self.total_bytes -= cost;
            // Wiped, then kept for the next frame (see `BufferPool::recycle`).
            self.pool.recycle(frame.payload);
        }
    }

    fn pop_ckpt(&mut self, idx: usize) {
        if self.streams[idx].ckpts.pop_front().is_some() {
            self.streams[idx].bytes -= CKPT_COST;
            self.total_bytes -= CKPT_COST;
        }
    }

    /// Expire old live entries and an expired draft.
    fn housekeeping(&mut self, now: Instant) {
        self.expire(now);
        self.expire_draft(now);
    }

    /// Per-stream caps (frame count, checkpoint count, accounted bytes): one stream, however it
    /// floods, can only evict its own oldest entries. Over the byte cap, the stream's oldest
    /// entry goes, frame or checkpoint (the same rule as the global byte cap).
    fn enforce_stream_caps(&mut self, idx: usize) {
        while self.streams[idx].ckpts.len() > self.config.max_checkpoints_per_stream {
            self.pop_ckpt(idx);
        }
        loop {
            let s = &self.streams[idx];
            if s.frames.len() > self.config.max_frames_per_stream {
                self.pop_frame(idx);
            } else if s.bytes > self.config.max_bytes_per_stream {
                match (s.frames.front(), s.ckpts.front()) {
                    (Some(f), Some(c)) if c.arrived < f.arrived => self.pop_ckpt(idx),
                    (Some(_), _) => self.pop_frame(idx),
                    (None, Some(_)) => self.pop_ckpt(idx),
                    // Over the byte cap with nothing held cannot happen (`bytes` tracks entries).
                    (None, None) => break,
                }
            } else {
                break;
            }
        }
    }

    /// Time eviction: nothing older than `window` (by local arrival) stays.
    fn expire(&mut self, now: Instant) {
        let window = self.config.window;
        for idx in 0..self.streams.len() {
            while self.streams[idx]
                .frames
                .front()
                .is_some_and(|f| expired(now, f.arrived, window))
            {
                self.pop_frame(idx);
            }
            while self.streams[idx]
                .ckpts
                .front()
                .is_some_and(|c| expired(now, c.arrived, window))
            {
                self.pop_ckpt(idx);
            }
        }
        self.streams.retain(|s| !s.is_empty());
    }

    fn expire_draft(&mut self, now: Instant) {
        let ttl = self.config.draft_ttl;
        if self.draft.as_ref().is_some_and(|d| d.is_expired(now, ttl)) {
            self.release_draft();
        }
    }

    /// Capacity eviction, oldest first across all streams, until both hard caps hold.
    fn enforce_caps(&mut self) {
        loop {
            let over_frames = self.total_frames > self.config.max_frames;
            let over_bytes = self.total_bytes > self.config.max_bytes;
            if !over_frames && !over_bytes {
                break;
            }
            // Over the frame cap only frames help; over the byte cap anything oldest does.
            let Some((idx, kind)) = self.oldest_entry(over_frames) else {
                break;
            };
            match kind {
                EntryKind::Frame => self.pop_frame(idx),
                EntryKind::Ckpt => self.pop_ckpt(idx),
            }
        }
        self.streams.retain(|s| !s.is_empty());
    }

    fn oldest_entry(&self, frames_only: bool) -> Option<(usize, EntryKind)> {
        let mut best: Option<(Instant, usize, EntryKind)> = None;
        let mut consider = |t: Instant, idx: usize, kind: EntryKind| {
            if best.is_none_or(|(bt, _, _)| t < bt) {
                best = Some((t, idx, kind));
            }
        };
        for (idx, s) in self.streams.iter().enumerate() {
            if let Some(f) = s.frames.front() {
                consider(f.arrived, idx, EntryKind::Frame);
            }
            if !frames_only {
                if let Some(c) = s.ckpts.front() {
                    consider(c.arrived, idx, EntryKind::Ckpt);
                }
            }
        }
        best.map(|(_, idx, kind)| (idx, kind))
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use alchemy_protocol::wire_crypto::generate_signing_key;

    use super::*;

    #[test]
    fn drop_releases_live_ring_and_draft() {
        let key = generate_signing_key();
        let pubkey = key.verifying_key().to_bytes();
        let ctx = AudioStreamCtx {
            room_id: "room",
            sender_sub: "alice",
            session_pub: &pubkey,
            epoch: 1,
        };
        let t0 = Instant::now();
        let probe = Rc::new(Cell::new(None));

        let mut ring = VoiceClipRingBuffer::new(VoiceClipConfig::default());
        ring.set_drop_probe(Rc::clone(&probe));
        ring.set_room("room").unwrap();
        let payload = [7u8; 60];
        let sig = [1u8; 64];
        for seq in 0..10u64 {
            let view = AudioFrameView {
                seq,
                capture_tick: seq,
                timestamp_ms: 0,
                codec: AudioCodec::Opus as i32,
                payload: &payload,
                sig: &sig,
            };
            ring.push_frame(
                Origin::Received,
                &ctx,
                &view,
                t0 + Duration::from_millis(20 * seq),
            )
            .unwrap();
        }
        ring.begin_draft("alice", false, t0 + Duration::from_secs(1))
            .unwrap();
        assert_eq!(ring.frame_count(), 10);
        assert!(ring.has_draft(t0 + Duration::from_secs(1)));

        drop(ring);
        // (frames held, bytes held, draft freed) observed at the end of `Drop`.
        assert_eq!(probe.get(), Some((0, 0, true)));
    }
}
