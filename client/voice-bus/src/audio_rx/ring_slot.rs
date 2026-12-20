//! Lock-free staging buffer (`RingSlot`) for handing verified voice evidence to the report ring
//! after releasing the pipeline lock.

use std::sync::Arc;
use std::time::Instant;

use alchemy_protocol::audio_wire::{AudioFrameView, AudioStreamCtx};
use alchemy_protocol::decode_limits::MAX_AUDIO_PAYLOAD_BYTES;
use alchemy_protocol::wire_crypto::{PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH};
use alchemy_protocol::{AudioCheckpoint, AudioFrame};
use alchemy_voice_clip::Origin;

use crate::audio_env::{with_current_ring, RingStamp, VoiceEnv, VoiceFingerprint, VoiceSession};

enum Staged {
    Nothing,
    Frame,
    Checkpoint,
}

/// Caller-owned staging buffer for the report ring (x014f).
///
/// The gate fills it while it holds the pipeline lock; the caller calls [`RingSlot::push`] **after
/// releasing that lock**, so a slow ring consumer (report extraction) can never stall the voice
/// thread's mix, which needs the same lock. Buffers are reused, so staging does not allocate in
/// steady state (a checkpoint, about once a second, moves its decoded value in).
pub struct RingSlot {
    staged: Staged,
    frame: AudioFrame,
    ckpt: Option<AudioCheckpoint>,
    sub: String,
    session_pub: [u8; PUBLIC_KEY_LENGTH],
    epoch: u64,
    fp: Option<VoiceFingerprint>,
    /// Lifecycle the staged sample was ingested in (set at the start of every ingest).
    lifecycle: u64,
    /// Flush epoch the sample passed its last audibility check under: a mute -> unmute in
    /// between changes it, and the staged (pre-mute) sample must not reach the ring.
    pub(super) flush_epoch: u64,
    room_id: Option<Arc<str>>,
    now: Option<Instant>,
    /// Entries the ring refused since the last [`RingSlot::take_rejected`].
    rejected: u64,
}

impl Default for RingSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl RingSlot {
    pub fn new() -> Self {
        Self {
            staged: Staged::Nothing,
            frame: AudioFrame {
                payload: Vec::with_capacity(MAX_AUDIO_PAYLOAD_BYTES),
                sig: Vec::with_capacity(SIGNATURE_LENGTH),
                ..AudioFrame::default()
            },
            ckpt: None,
            sub: String::with_capacity(alchemy_protocol::AUDIO_SENDER_SUB_MAX_BYTES),
            session_pub: [0; PUBLIC_KEY_LENGTH],
            epoch: 0,
            fp: None,
            lifecycle: 0,
            flush_epoch: 0,
            room_id: None,
            now: None,
            rejected: 0,
        }
    }

    /// Start of one ingest: forget anything a caller left staged and remember the lifecycle.
    pub(super) fn begin(&mut self, lifecycle: u64) {
        self.staged = Staged::Nothing;
        self.ckpt = None;
        self.lifecycle = lifecycle;
    }

    fn stage_header(&mut self, s: &VoiceSession, ctx: &AudioStreamCtx<'_>, now: Instant) {
        if self
            .room_id
            .as_ref()
            .is_none_or(|r| !Arc::ptr_eq(r, &s.room_id))
        {
            self.room_id = Some(Arc::clone(&s.room_id));
        }
        self.sub.clear();
        self.sub.push_str(ctx.sender_sub);
        self.session_pub.copy_from_slice(ctx.session_pub);
        self.epoch = ctx.epoch;
        self.fp = Some(s.fp);
        self.now = Some(now);
    }

    pub(super) fn stage_frame(
        &mut self,
        s: &VoiceSession,
        ctx: &AudioStreamCtx<'_>,
        view: &AudioFrameView<'_>,
        now: Instant,
    ) {
        self.stage_header(s, ctx, now);
        self.frame.seq = view.seq;
        self.frame.capture_tick = view.capture_tick;
        self.frame.timestamp_ms = view.timestamp_ms;
        self.frame.codec = view.codec;
        self.frame.payload.clear();
        self.frame.payload.extend_from_slice(view.payload);
        self.frame.sig.clear();
        self.frame.sig.extend_from_slice(view.sig);
        self.staged = Staged::Frame;
    }

    pub(super) fn stage_checkpoint(
        &mut self,
        s: &VoiceSession,
        ctx: &AudioStreamCtx<'_>,
        ckpt: AudioCheckpoint,
        now: Instant,
    ) {
        self.stage_header(s, ctx, now);
        self.ckpt = Some(ckpt);
        self.staged = Staged::Checkpoint;
    }

    /// Hand the staged entry (if any) to the report ring. Call without holding the pipeline lock.
    ///
    /// The write happens only if, **under the ring lock**, the lifecycle is still the one the
    /// sample was ingested in, the fingerprint is unchanged and the sender is still audible
    /// (mute / block / Leave that completed after the gate must not leave evidence of audio the
    /// user already silenced or left).
    pub fn push(&mut self, env: &dyn VoiceEnv) {
        let staged = std::mem::replace(&mut self.staged, Staged::Nothing);
        if matches!(staged, Staged::Nothing) {
            return;
        }
        let (Some(room_id), Some(now), Some(fp)) = (self.room_id.as_ref(), self.now, self.fp)
        else {
            return;
        };
        let ctx = AudioStreamCtx {
            room_id,
            sender_sub: &self.sub,
            session_pub: &self.session_pub,
            epoch: self.epoch,
        };
        let stamp = RingStamp {
            lifecycle: self.lifecycle,
            fp,
        };
        let sub = self.sub.as_str();
        let flush_epoch = self.flush_epoch;
        let stored = match staged {
            Staged::Nothing => return,
            Staged::Frame => with_current_ring(env, &stamp, |ring| {
                let a = env.control().peer_audibility(sub);
                if a.silenced || a.flush_epoch != flush_epoch {
                    return Ok(false);
                }
                ring.push_frame(Origin::Received, &ctx, &self.frame.view(), now)
                    .map(|_| true)
            }),
            Staged::Checkpoint => match self.ckpt.take() {
                Some(c) => with_current_ring(env, &stamp, |ring| {
                    let a = env.control().peer_audibility(sub);
                    if a.silenced || a.flush_epoch != flush_epoch {
                        return Ok(false);
                    }
                    ring.push_checkpoint(Origin::Received, &ctx, &c, now)
                        .map(|_| true)
                }),
                None => return,
            },
        };
        if matches!(stored, Some(Err(_))) {
            self.rejected += 1;
        }
    }

    /// Ring refusals since the last call (aggregated logging only).
    pub fn take_rejected(&mut self) -> u64 {
        std::mem::take(&mut self.rejected)
    }
}
