//! Frame / checkpoint ingest, window expiry, and per-stream / global cap enforcement.

use std::time::Instant;

use alchemy_protocol::audio_wire::{parse_session_pub, AudioFrameView, AudioStreamCtx};
use alchemy_protocol::decode_limits::{MAX_AUDIO_CHECKPOINT_FRAMES, MAX_AUDIO_PAYLOAD_BYTES};
use alchemy_protocol::wire_crypto::{PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH};
use alchemy_protocol::{validate_audio_sender_sub, AudioCheckpoint, AudioCodec};

use crate::error::RingError;
use crate::stream::{expired, frame_cost, CkptEntry, FrameEntry, Origin, StreamState, CKPT_COST};

use super::lifecycle::VoiceClipRingBuffer;

#[derive(Clone, Copy)]
enum EntryKind {
    Frame,
    Ckpt,
}

impl VoiceClipRingBuffer {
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

    pub(super) fn expire_draft(&mut self, now: Instant) {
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
}
