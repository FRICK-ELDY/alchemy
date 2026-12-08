//! Voice receive gate + per-peer playback state + final mix (x0151).
//!
//! Gate order for one `…/audio/{sub}` sample (each step drops and counts, never logs a frame):
//! 1. key-expression shape / own echo
//! 2. **Fast Discard** — `sub` silenced (mute / block / out of range): dropped before AEAD,
//!    decode, DSP or the report ring
//! 3. Presence-known peer (cheap map lookup, done early so unknown subs cannot allocate state)
//!    and the room / per-peer verification budgets
//! 4. ciphertext ceiling + audio-only AEAD open with the **live** key (no dual-open)
//! 5. decode limits (borrowed view, no allocation)
//! 6. Ed25519 against the **key-segment `sub`'s Presence `session_pub`** and the opened epoch
//! 7. bounded replay window + playout deadline (state is updated only after step 6)
//! 8. audibility re-check on the verified `sub`, then Opus decode → jitter buffer → report ring
//!
//! Guarantees:
//! - A frame signed by anyone other than the Presence `session_pub` of the key-segment `sub`
//!   fails step 6: a muted peer cannot slip through by using someone else's key expression.
//! - Per-peer state (decoder, jitter buffer, replay window) is created only after a signature
//!   verified, and at most [`MAX_PEERS`] exist.
//! - [`RxPipeline::mix_frame`] re-reads the silence state for every peer on every tick; a peer
//!   silenced meanwhile contributes nothing and its queued audio is flushed (also when it was
//!   un-silenced again before the mix ran, see [`crate::voice_control`]).
//! - Steady-state ingest + mix (open → decode view → verify → jitter → report ring → mix) reuses
//!   buffers and does not allocate per frame once pools / queues are warm (pinned by a test with
//!   fixed-size packets; the report ring's size-class pool may allocate once when a packet first
//!   lands in a new class).
//! - Overload drops: the room queue is a drop-oldest ring (see `audio`), and the room / per-peer
//!   token buckets reject excess frames **before** AEAD / signature work.
//!
//! Non-guarantees: sender identity beyond host-signed Presence, reordering of already decoded
//! packets (see `audio-io::receive`), loss recovery guarantees, and protection of a peer's
//! per-peer budget from a flood that spoofs its key segment (the room budget still bounds CPU).

use std::borrow::Cow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alchemy_audio_core::jitter::{JitterConfig, PushOutcome};
use alchemy_audio_core::limiter::LimiterConfig;
use alchemy_audio_core::mixer::{Mixer, MixerConfig, PeerFrame, PeerMixParams};
use alchemy_audio_core::spatial::SpatialGains;
use alchemy_audio_io::receive::{PeerReceiver, ReceiveError};
use alchemy_audio_io::FRAME_SAMPLES;
use alchemy_protocol::audio_sender_sub_from_key;
use alchemy_protocol::audio_wire::{
    open_audio_envelope_into, parse_session_pub, verify_audio_checkpoint,
    verify_audio_frame_view_with, AudioEnvelopeKind, AudioFrameView, AudioStreamCtx,
};
use alchemy_protocol::decode_limits::{
    decode_audio_checkpoint_checked, decode_audio_frame_view_checked, MAX_AUDIO_PAYLOAD_BYTES,
};
use alchemy_protocol::wire_aead::{max_aead_envelope_bytes, AeadKind};
use alchemy_protocol::wire_crypto::{VerifyingKey, PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH};
use alchemy_protocol::{AudioCheckpoint, AudioFrame};
use alchemy_voice_clip::Origin;

use crate::audio_env::{with_current_ring, RingStamp, VoiceEnv, VoiceFingerprint, VoiceSession};

/// Upper bound of simultaneously tracked remote speakers (mixer slots).
pub const MAX_PEERS: usize = 64;
/// Frames per second one peer may submit for verification (normal speech is 50).
const PEER_FRAMES_PER_SEC: u32 = 100;
/// Frames per second the whole room may submit for verification (≈ 20 full-rate speakers).
const ROOM_FRAMES_PER_SEC: u32 = 1_000;
/// Frames per second accepted from peers that have no verified stream yet.
const STRANGER_FRAMES_PER_SEC: u32 = 100;
/// A stream with no accepted frame for this long (and nothing buffered) is released.
const PEER_IDLE_RELEASE: Duration = Duration::from_secs(30);
/// Tombstones kept so a delayed signed duplicate cannot restart a released stream's window.
const MAX_RETIRED: usize = 2 * MAX_PEERS;

/// Why a sample did not reach playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropReason {
    /// Not a valid `…/audio/{sub}` key for this room.
    BadKey,
    /// Our own publication echoed back.
    OwnEcho,
    /// Not armed (join / key / generation not settled).
    NotArmed,
    /// Fast Discard: sub is muted / blocked / out of range (before AEAD).
    Silenced,
    /// Sub not announced by verified Presence.
    UnknownPeer,
    BudgetRoom,
    BudgetPeer,
    Aead,
    /// Generation changed while the sample was being processed.
    Generation,
    Decode,
    BadPeerKey,
    BadSig,
    PeerCap,
    Replay,
    /// Silenced between Fast Discard and playback hand-off.
    SilencedLate,
    OutOfOrder,
    Codec,
    /// Valid but not playable (late / duplicate in the jitter buffer).
    NotPlayable,
    /// Checkpoint without a matching verified stream.
    NoStream,
    /// Payload longer than any valid audio envelope (rejected before it is copied).
    TooLarge,
}

impl DropReason {
    const COUNT: usize = 20;
    const fn index(self) -> usize {
        self as usize
    }
}

/// Outcome of [`RxPipeline::ingest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RxVerdict {
    /// Frame handed to the jitter buffer (and the report ring).
    Played,
    /// Checkpoint verified and stored.
    Checkpoint,
    Dropped(DropReason),
}

/// Aggregated counters; logged periodically, never per frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RxStats {
    pub played: u64,
    pub checkpoints: u64,
    /// Wire bytes of envelopes that reached AEAD open (admitted past Fast Discard / budgets).
    pub bytes_opened: u64,
    /// Nanoseconds spent in Ed25519 frame / checkpoint verify this interval.
    pub verify_ns: u64,
    /// Ed25519 verify **attempts** this interval (frames + checkpoints; includes failures).
    pub verify_count: u64,
    dropped: [u64; DropReason::COUNT],
}

impl Default for RxStats {
    fn default() -> Self {
        Self {
            played: 0,
            checkpoints: 0,
            bytes_opened: 0,
            verify_ns: 0,
            verify_count: 0,
            dropped: [0; DropReason::COUNT],
        }
    }
}

impl RxStats {
    pub fn dropped(&self, reason: DropReason) -> u64 {
        self.dropped[reason.index()]
    }

    /// Sum of drops excluding our own echo (which is expected, not a rejection).
    pub fn rejected_total(&self) -> u64 {
        self.dropped
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != DropReason::OwnEcho.index())
            .map(|(_, n)| *n)
            .sum()
    }
}

/// Token bucket (rate per second, 250 ms burst).
#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f32,
    cap: f32,
    rate: f32,
    last: Instant,
}

impl Bucket {
    fn new(rate_per_sec: u32, now: Instant) -> Self {
        let rate = rate_per_sec as f32;
        let cap = (rate * 0.25).max(2.0);
        Self {
            tokens: cap,
            cap,
            rate,
            last: now,
        }
    }

    fn try_take(&mut self, now: Instant) -> bool {
        let dt = now.saturating_duration_since(self.last).as_secs_f32();
        self.last = self.last.max(now);
        self.tokens = (self.tokens + dt * self.rate).min(self.cap);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// 64-entry sliding replay window. Bit `i` set = `hi - i` was accepted.
#[derive(Debug, Clone, Copy)]
struct ReplayWindow {
    hi: Option<u64>,
    mask: u64,
}

impl ReplayWindow {
    const fn new() -> Self {
        Self { hi: None, mask: 0 }
    }

    /// Everything up to `hi` counts as seen (released stream resumed).
    const fn seen_through(hi: u64) -> Self {
        Self {
            hi: Some(hi),
            mask: u64::MAX,
        }
    }

    /// Everything accepted so far counts as seen and stays so (a flush: a delayed pre-flush
    /// frame must not be admitted behind the high-water mark afterwards).
    fn close(&mut self) {
        if self.hi.is_some() {
            self.mask = u64::MAX;
        }
    }

    /// `true` and record when `seq` is new and inside the window; `false` for a replay or a
    /// sequence number older than the window.
    fn admit(&mut self, seq: u64) -> bool {
        let Some(hi) = self.hi else {
            self.hi = Some(seq);
            self.mask = 1;
            return true;
        };
        if seq > hi {
            let shift = seq - hi;
            self.mask = if shift >= 64 { 0 } else { self.mask << shift };
            self.mask |= 1;
            self.hi = Some(seq);
            true
        } else {
            let back = hi - seq;
            if back >= 64 || self.mask & (1u64 << back) != 0 {
                false
            } else {
                self.mask |= 1u64 << back;
                true
            }
        }
    }
}

struct Retired {
    sub: String,
    session_pub: [u8; PUBLIC_KEY_LENGTH],
    epoch: u64,
    hi: u64,
}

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
    flush_epoch: u64,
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
    fn begin(&mut self, lifecycle: u64) {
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

    fn stage_frame(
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

    fn stage_checkpoint(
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

struct PeerStream {
    sub: String,
    session_pub: [u8; PUBLIC_KEY_LENGTH],
    vk: VerifyingKey,
    epoch: u64,
    receiver: PeerReceiver,
    window: ReplayWindow,
    bucket: Bucket,
    /// Latest popped frame for the mixer.
    pcm: Vec<f32>,
    /// `false` when the peer is silenced this tick (mixer gets no samples).
    audible: bool,
    /// Last flush epoch applied (see `voice_control`).
    seen_flush: u64,
    last_accept: Instant,
}

/// Tunables (defaults are the production values).
#[derive(Debug, Clone, Copy)]
pub struct RxConfig {
    pub jitter: JitterConfig,
    pub peer_frames_per_sec: u32,
    pub room_frames_per_sec: u32,
    pub stranger_frames_per_sec: u32,
}

impl Default for RxConfig {
    fn default() -> Self {
        Self {
            jitter: JitterConfig {
                capacity_frames: 16,
                target_delay_frames: 3,
                max_conceal_consecutive: 3,
                conceal_window_frames: 50,
                conceal_window_max: 10,
                idle_reset_frames: 50,
                ..JitterConfig::default()
            },
            peer_frames_per_sec: PEER_FRAMES_PER_SEC,
            room_frames_per_sec: ROOM_FRAMES_PER_SEC,
            stranger_frames_per_sec: STRANGER_FRAMES_PER_SEC,
        }
    }
}

/// Receive pipeline: one per room bus, shared by the Zenoh subscriber thread and the voice
/// thread (`Mutex`).
pub struct RxPipeline {
    cfg: RxConfig,
    session: Option<Arc<VoiceSession>>,
    fp: Option<VoiceFingerprint>,
    open_buf: Vec<u8>,
    streams: Vec<Option<PeerStream>>,
    retired: Vec<Retired>,
    room_bucket: Bucket,
    stranger_bucket: Bucket,
    mixer: Mixer,
    frames_buf: Vec<PeerFrame<'static>>,
    /// Set whenever queued audio was invalidated (flush / stream release): the voice thread must
    /// also retract what it already mixed into the device queue ([`Self::take_playback_flush`]).
    playback_flush: bool,
    stats: RxStats,
}

/// Centered, full-distance gains: stereo placement / distance rolloff are not applied yet; only
/// the personal-space shield (x0152) shapes the per-peer gain.
const CENTER: SpatialGains = SpatialGains {
    distance_m: 0.0,
    distance_gain: 1.0,
    left: std::f32::consts::FRAC_1_SQRT_2,
    right: std::f32::consts::FRAC_1_SQRT_2,
};

impl RxPipeline {
    pub fn new(cfg: RxConfig) -> Self {
        let now = Instant::now();
        Self {
            cfg,
            session: None,
            fp: None,
            open_buf: Vec::with_capacity(alchemy_protocol::decode_limits::MAX_AUDIO_FRAME_BYTES),
            streams: Vec::with_capacity(MAX_PEERS),
            retired: Vec::with_capacity(MAX_RETIRED),
            room_bucket: Bucket::new(cfg.room_frames_per_sec, now),
            stranger_bucket: Bucket::new(cfg.stranger_frames_per_sec, now),
            mixer: Mixer::new(
                MixerConfig {
                    frame_len: FRAME_SAMPLES,
                    max_peers: MAX_PEERS,
                },
                LimiterConfig::default(),
            ),
            frames_buf: Vec::with_capacity(MAX_PEERS),
            playback_flush: false,
            stats: RxStats::default(),
        }
    }

    /// Counters since the last call.
    pub fn take_stats(&mut self) -> RxStats {
        std::mem::take(&mut self.stats)
    }

    /// Number of verified peer streams currently held.
    #[cfg(any(test, feature = "test-support"))]
    pub fn stream_count(&self) -> usize {
        self.streams.iter().flatten().count()
    }

    /// Re-evaluate the armed state. A changed fingerprint drops **every** stream (audio, decoder,
    /// replay window) before anything of the new generation is accepted; the session is only
    /// recorded once it could be built coherently.
    fn sync(&mut self, env: &dyn VoiceEnv) -> Option<Arc<VoiceSession>> {
        let fp = env.fingerprint();
        if self.fp != Some(fp) {
            self.release_all();
            self.session = None;
            self.fp = None;
            if fp.armed {
                // A snapshot built under a different fingerprint (something moved while it was
                // read) is not used; the next sample retries.
                if let Some(s) = env.session().filter(|s| s.fp == fp) {
                    // Voice only opens the live epoch: tombstones of other epochs can never match.
                    self.retired.retain(|r| r.epoch == s.epoch);
                    self.session = Some(s);
                    self.fp = Some(fp);
                }
            } else {
                self.fp = Some(fp);
            }
        }
        self.session.clone()
    }

    /// `true` once after queued audio was invalidated; the voice thread then retracts the mixed
    /// audio already waiting for the device (`VoiceIo::silence_playback`).
    pub fn take_playback_flush(&mut self) -> bool {
        std::mem::take(&mut self.playback_flush)
    }

    /// Apply the current fingerprint without ingesting (voice thread tick).
    pub fn refresh(&mut self, env: &dyn VoiceEnv) {
        let _ = self.sync(env);
    }

    fn release_all(&mut self) {
        for slot in 0..self.streams.len() {
            self.release(slot);
        }
        self.open_buf.clear();
    }

    /// Free `slot`, leaving a tombstone so a delayed signed duplicate stays rejected.
    fn release(&mut self, slot: usize) {
        let Some(st) = self.streams.get_mut(slot).and_then(Option::take) else {
            return;
        };
        self.mixer.reset_slot(slot);
        self.playback_flush = true;
        if let Some(hi) = st.window.hi {
            // One tombstone per stream identity (the high-water mark only ever moves forward), so
            // churn of the same peer cannot push other peers' tombstones out.
            if let Some(r) = self
                .retired
                .iter_mut()
                .find(|r| r.sub == st.sub && r.session_pub == st.session_pub && r.epoch == st.epoch)
            {
                r.hi = r.hi.max(hi);
                return;
            }
            if self.retired.len() >= MAX_RETIRED {
                // `gc` already drops tombstones of peers that left Presence; this only fires in a
                // burst of releases between two `gc` passes.
                self.retired.remove(0);
            }
            self.retired.push(Retired {
                sub: st.sub,
                session_pub: st.session_pub,
                epoch: st.epoch,
                hi,
            });
        }
    }

    fn find(&self, sub: &str) -> Option<usize> {
        self.streams
            .iter()
            .position(|s| s.as_ref().is_some_and(|s| s.sub == sub))
    }

    /// Apply a pending flush epoch to `sub`'s stream (mute / re-mute drops queued audio).
    fn sync_flush(&mut self, sub: &str, flush_epoch: u64) {
        let Some(slot) = self.find(sub) else {
            return;
        };
        let failed = match self.streams[slot].as_mut() {
            Some(st) if st.seen_flush != flush_epoch => {
                st.seen_flush = flush_epoch;
                st.window.close();
                self.playback_flush = true;
                st.receiver.flush().is_err()
            }
            _ => false,
        };
        if failed {
            // Cannot prove the decoder history is gone: fail closed.
            self.release(slot);
        }
    }

    fn drop_sample(&mut self, reason: DropReason) -> RxVerdict {
        self.stats.dropped[reason.index()] += 1;
        RxVerdict::Dropped(reason)
    }

    /// Run one received sample through the gate. `envelope` is the raw Zenoh payload.
    /// A frame / checkpoint that reached playback is staged in `slot` for the report ring; the
    /// caller pushes it **after releasing the pipeline lock** ([`RingSlot::push`]).
    #[cfg(any(test, feature = "test-support"))]
    pub fn ingest(
        &mut self,
        env: &dyn VoiceEnv,
        key_expr: &str,
        envelope: &[u8],
        now: Instant,
        slot: &mut RingSlot,
    ) -> RxVerdict {
        self.ingest_lazy(
            env,
            key_expr,
            envelope.len(),
            || Cow::Borrowed(envelope),
            now,
            slot,
        )
    }

    /// [`Self::ingest`] where the payload is materialised by `fetch` only after the cheap gates
    /// (key shape, Fast Discard, Presence, budgets, length ceiling) passed — a silenced or
    /// over-budget sender never makes us copy its bytes (`ZBytes::to_bytes` may allocate).
    pub fn ingest_lazy<'p>(
        &mut self,
        env: &dyn VoiceEnv,
        key_expr: &str,
        payload_len: usize,
        fetch: impl FnOnce() -> Cow<'p, [u8]>,
        now: Instant,
        slot: &mut RingSlot,
    ) -> RxVerdict {
        slot.begin(env.control().lifecycle());
        let Some(s) = self.sync(env) else {
            return self.drop_sample(DropReason::NotArmed);
        };
        let Some(sub) = audio_sender_sub_from_key(&s.room_id, &s.wire_cap, key_expr) else {
            return self.drop_sample(DropReason::BadKey);
        };
        if sub == s.local_sub {
            return self.drop_sample(DropReason::OwnEcho);
        }

        // 2. Fast Discard: nothing below runs for a silenced sub.
        let control = env.control();
        let audibility = control.peer_audibility(sub);
        self.sync_flush(sub, audibility.flush_epoch);
        if audibility.silenced {
            return self.drop_sample(DropReason::Silenced);
        }

        // 3. Known peer, length ceiling and budgets (all before copying or cryptography).
        let Some(peer) = env.peer_session(sub) else {
            return self.drop_sample(DropReason::UnknownPeer);
        };
        if payload_len > max_aead_envelope_bytes(AeadKind::Audio) {
            return self.drop_sample(DropReason::TooLarge);
        }
        if !self.room_bucket.try_take(now) {
            return self.drop_sample(DropReason::BudgetRoom);
        }
        let known = self.find(sub);
        let within_budget = match known.and_then(|i| self.streams[i].as_mut()) {
            Some(st) => st.bucket.try_take(now),
            None => self.stranger_bucket.try_take(now),
        };
        if !within_budget {
            return self.drop_sample(DropReason::BudgetPeer);
        }

        // 4. Audio-only AEAD, live key only. `open_buf` is moved out so the decoded view can
        // borrow it while per-peer state is mutated.
        let payload = fetch();
        let wire_bytes = payload.len() as u64;
        let mut buf = std::mem::take(&mut self.open_buf);
        let verdict = match open_audio_envelope_into(
            &s.room_key[..],
            s.epoch,
            None,
            &s.room_id,
            &payload,
            &mut buf,
        ) {
            Err(_) => self.drop_sample(DropReason::Aead),
            // Anything that moved while we decrypted (key switch, rotation in flight, host
            // generation, session key) invalidates this sample.
            Ok(_) if env.fingerprint() != s.fp => self.drop_sample(DropReason::Generation),
            Ok((kind, epoch)) => {
                self.stats.bytes_opened += wire_bytes;
                match kind {
                    AudioEnvelopeKind::Frame => {
                        self.on_frame(env, &s, sub, &peer.session_pub, epoch, &buf, now, slot)
                    }
                    AudioEnvelopeKind::Checkpoint => {
                        self.on_checkpoint(env, &s, sub, &peer.session_pub, epoch, &buf, now, slot)
                    }
                }
            }
        };
        buf.clear();
        self.open_buf = buf;
        verdict
    }

    /// Time an Ed25519 verify and fold the cost into [`RxStats`] (x0154 Phase 2c).
    /// `Instant::now` stays on the default path: its cost is negligible next to the verify itself,
    /// and the Compose load probe must observe CPU without a separate feature build.
    fn verify_frame_view(
        &mut self,
        vk: &VerifyingKey,
        ctx: &AudioStreamCtx<'_>,
        view: &AudioFrameView<'_>,
    ) -> bool {
        let started = Instant::now();
        let ok = verify_audio_frame_view_with(vk, ctx, view).is_ok();
        self.stats.verify_ns += started.elapsed().as_nanos() as u64;
        self.stats.verify_count = self.stats.verify_count.saturating_add(1);
        ok
    }

    #[allow(clippy::too_many_arguments)]
    fn on_frame(
        &mut self,
        env: &dyn VoiceEnv,
        s: &VoiceSession,
        sub: &str,
        session_pub: &[u8; PUBLIC_KEY_LENGTH],
        epoch: u64,
        plain: &[u8],
        now: Instant,
        slot_out: &mut RingSlot,
    ) -> RxVerdict {
        // 5. decode limits (borrowed view; nothing allocated).
        let Ok(view) = decode_audio_frame_view_checked(plain) else {
            return self.drop_sample(DropReason::Decode);
        };
        let ctx = AudioStreamCtx {
            room_id: &s.room_id,
            sender_sub: sub,
            session_pub,
            epoch,
        };

        // 6. Ed25519 against Presence's `session_pub` for the key-segment sub.
        let existing = self.find(sub).filter(|&i| {
            self.streams[i]
                .as_ref()
                .is_some_and(|st| st.session_pub == *session_pub && st.epoch == epoch)
        });
        let slot = match existing {
            Some(slot) => {
                // Copy `vk` so the timed verify does not hold a borrow across `&mut self`.
                let verified = {
                    let Some(st) = self.streams[slot].as_ref() else {
                        return self.drop_sample(DropReason::Codec);
                    };
                    let vk = st.vk;
                    self.verify_frame_view(&vk, &ctx, &view)
                };
                if !verified {
                    return self.drop_sample(DropReason::BadSig);
                }
                slot
            }
            None => {
                let Ok(vk) = parse_session_pub(session_pub) else {
                    return self.drop_sample(DropReason::BadPeerKey);
                };
                if !self.verify_frame_view(&vk, &ctx, &view) {
                    return self.drop_sample(DropReason::BadSig);
                }
                // A verified frame the retired stream already covered is a replay: refuse it
                // before it can cost a decoder + jitter buffer and a `MAX_PEERS` slot.
                if self.retired.iter().any(|r| {
                    r.sub == sub
                        && r.session_pub == *session_pub
                        && r.epoch == epoch
                        && view.seq <= r.hi
                }) {
                    return self.drop_sample(DropReason::Replay);
                }
                // Verified: only now may per-peer state exist.
                if let Some(old) = self.find(sub) {
                    self.release(old);
                }
                match self.create_stream(env, sub, *session_pub, vk, epoch, now) {
                    Some(slot) => slot,
                    None => return self.drop_sample(DropReason::PeerCap),
                }
            }
        };

        // 7. replay window — updated only after the signature verified.
        let admitted = self.streams[slot]
            .as_mut()
            .is_some_and(|st| st.window.admit(view.seq));
        if !admitted {
            return self.drop_sample(DropReason::Replay);
        }

        // 8. audibility on the verified sub, then decode + jitter. A flush failure releases the
        // stream (fail closed), which the lookup below reports as a codec drop.
        let again = env.control().peer_audibility(sub);
        self.sync_flush(sub, again.flush_epoch);
        if again.silenced {
            return self.drop_sample(DropReason::SilencedLate);
        }
        let Some(st) = self.streams[slot].as_mut() else {
            return self.drop_sample(DropReason::Codec);
        };
        match st
            .receiver
            .on_packet(view.capture_tick, view.seq, view.payload)
        {
            Ok(outcome) if outcome.main == PushOutcome::Accepted => {
                st.last_accept = now;
                self.stats.played += 1;
                // Only audio that actually entered playback is report evidence (x014f).
                slot_out.flush_epoch = again.flush_epoch;
                slot_out.stage_frame(s, &ctx, &view, now);
                env.on_frame_played(view.timestamp_ms);
                RxVerdict::Played
            }
            Ok(_) => self.drop_sample(DropReason::NotPlayable),
            Err(ReceiveError::OutOfOrder) => self.drop_sample(DropReason::OutOfOrder),
            Err(_) => self.drop_sample(DropReason::Codec),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_checkpoint(
        &mut self,
        env: &dyn VoiceEnv,
        s: &VoiceSession,
        sub: &str,
        session_pub: &[u8; PUBLIC_KEY_LENGTH],
        epoch: u64,
        plain: &[u8],
        now: Instant,
        slot_out: &mut RingSlot,
    ) -> RxVerdict {
        // Checkpoints only extend a stream that frames already verified.
        let live = self.find(sub).is_some_and(|i| {
            self.streams[i]
                .as_ref()
                .is_some_and(|st| st.session_pub == *session_pub && st.epoch == epoch)
        });
        if !live {
            return self.drop_sample(DropReason::NoStream);
        }
        let Ok(ckpt) = decode_audio_checkpoint_checked(plain) else {
            return self.drop_sample(DropReason::Decode);
        };
        let ctx = AudioStreamCtx {
            room_id: &s.room_id,
            sender_sub: sub,
            session_pub,
            epoch,
        };
        let started = Instant::now();
        let ckpt_ok = verify_audio_checkpoint(&ctx, &ckpt).is_ok();
        self.stats.verify_ns += started.elapsed().as_nanos() as u64;
        self.stats.verify_count = self.stats.verify_count.saturating_add(1);
        if !ckpt_ok {
            return self.drop_sample(DropReason::BadSig);
        }
        let again = env.control().peer_audibility(sub);
        self.sync_flush(sub, again.flush_epoch);
        if again.silenced {
            return self.drop_sample(DropReason::SilencedLate);
        }
        // A flush failure above released the stream: no evidence for a stream we dropped.
        if self.find(sub).is_none() {
            return self.drop_sample(DropReason::NoStream);
        }
        slot_out.flush_epoch = again.flush_epoch;
        slot_out.stage_checkpoint(s, &ctx, ckpt, now);
        self.stats.checkpoints += 1;
        RxVerdict::Checkpoint
    }

    fn create_stream(
        &mut self,
        env: &dyn VoiceEnv,
        sub: &str,
        session_pub: [u8; PUBLIC_KEY_LENGTH],
        vk: VerifyingKey,
        epoch: u64,
        now: Instant,
    ) -> Option<usize> {
        let slot = match self.streams.iter().position(Option::is_none) {
            Some(i) => i,
            None if self.streams.len() < MAX_PEERS => {
                self.streams.push(None);
                self.streams.len() - 1
            }
            None => return None,
        };
        let receiver = PeerReceiver::new(self.cfg.jitter).ok()?;
        let window = match self
            .retired
            .iter()
            .position(|r| r.sub == sub && r.session_pub == session_pub && r.epoch == epoch)
        {
            Some(i) => ReplayWindow::seen_through(self.retired.remove(i).hi),
            None => ReplayWindow::new(),
        };
        self.mixer.reset_slot(slot);
        self.streams[slot] = Some(PeerStream {
            sub: sub.to_owned(),
            session_pub,
            vk,
            epoch,
            receiver,
            window,
            bucket: Bucket::new(self.cfg.peer_frames_per_sec, now),
            pcm: vec![0.0; FRAME_SAMPLES],
            audible: false,
            seen_flush: env.control().peer_audibility(sub).flush_epoch,
            last_accept: now,
        });
        Some(slot)
    }

    /// Release streams whose peer left Presence, changed key, or went idle. Call about once a
    /// second.
    pub fn gc(&mut self, env: &dyn VoiceEnv, now: Instant) {
        for slot in 0..self.streams.len() {
            let stale = match self.streams[slot].as_ref() {
                Some(st) => {
                    let presence_ok = env
                        .peer_session(&st.sub)
                        .is_some_and(|p| p.session_pub == st.session_pub);
                    let idle = now.saturating_duration_since(st.last_accept) > PEER_IDLE_RELEASE
                        && st.receiver.buffered_frames() == 0;
                    !presence_ok || idle
                }
                None => false,
            };
            if stale {
                self.release(slot);
            }
        }
        // Tombstones of peers that left (or changed key) are the first to go, and only under
        // pressure: while there is room they keep rejecting delayed duplicates, even across a
        // short Presence flap.
        if self.retired.len() > MAX_RETIRED / 2 {
            self.retired.retain(|r| {
                env.peer_session(&r.sub)
                    .is_some_and(|p| p.session_pub == r.session_pub)
            });
        }
    }

    /// Pop one frame from every peer and mix them into `out_l` / `out_r`. Returns whether any
    /// peer stream exists (the caller plays the result only then).
    ///
    /// Silence state is read per peer **here**, so mute / block / range changes reach the final
    /// mix even when the peer's frames were already buffered.
    pub fn mix_frame(
        &mut self,
        env: &dyn VoiceEnv,
        master_volume: f32,
        out_l: &mut [f32],
        out_r: &mut [f32],
    ) -> bool {
        let control = env.control();
        let mut any = false;
        let mut failed: [bool; MAX_PEERS] = [false; MAX_PEERS];
        for (slot, entry) in self.streams.iter_mut().enumerate() {
            let Some(st) = entry.as_mut() else {
                continue;
            };
            any = true;
            let a = control.peer_audibility(&st.sub);
            if st.seen_flush != a.flush_epoch {
                st.seen_flush = a.flush_epoch;
                st.window.close();
                self.playback_flush = true;
                if st.receiver.flush().is_err() {
                    failed[slot] = true;
                    st.audible = false;
                    continue;
                }
            }
            if a.silenced {
                st.audible = false;
                continue;
            }
            st.receiver.pop_frame(&mut st.pcm);
            st.audible = true;
        }
        for (slot, f) in failed.iter().enumerate() {
            if *f {
                self.release(slot);
            }
        }

        let mut frames = std::mem::take(&mut self.frames_buf);
        let result = {
            let mut view: Vec<PeerFrame<'_>> = frames;
            view.clear();
            let now = Instant::now();
            for (slot, entry) in self.streams.iter().enumerate() {
                let Some(st) = entry.as_ref() else {
                    continue;
                };
                // Personal-space shield (x0152): friend status, viewer tier and distance are read
                // **per tick**, so a peer walking up to the listener (or a friend answer
                // expiring) changes the very next frame; the mixer ramps the gain.
                let shield_gain = if st.audible {
                    control
                        .peer_shield(&st.sub, env.peer_distance_m(&st.sub), now)
                        .voice_gain
                } else {
                    1.0
                };
                let user_volume = control.peer_user_volume(&st.sub);
                if st.audible && alchemy_audio_core::speaking::pcm_indicates_speech(&st.pcm) {
                    control.note_peer_speaking(&st.sub, now);
                }
                view.push(PeerFrame {
                    slot,
                    samples: if st.audible { &st.pcm } else { &[] },
                    params: PeerMixParams {
                        user_volume,
                        spatial: CENTER,
                        shield_gain,
                        muted: !st.audible,
                    },
                });
            }
            let r = self.mixer.mix_frame(&view, master_volume, out_l, out_r);
            frames = recycle(view);
            r
        };
        self.frames_buf = frames;
        if result.is_err() {
            out_l.fill(0.0);
            out_r.fill(0.0);
        }
        any
    }
}

/// Empty `v` and hand its allocation back with a `'static` lifetime (the vector holds no
/// elements, so nothing can dangle; the in-place collect reuses the buffer).
fn recycle(mut v: Vec<PeerFrame<'_>>) -> Vec<PeerFrame<'static>> {
    v.clear();
    v.into_iter()
        .map(|_| -> PeerFrame<'static> { unreachable!("vector is empty") })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{opus_packets, MockEnv, Remote, EPOCH, LOCAL_SUB, ROOM, WIRE_CAP};
    use crate::voice_control::SilenceReason;
    use alchemy_protocol::audio_key;

    const STEP: Duration = Duration::from_millis(20);

    struct Rig {
        env: Arc<MockEnv>,
        rx: RxPipeline,
        t0: Instant,
        pkts: Vec<Vec<u8>>,
        out_l: Vec<f32>,
        out_r: Vec<f32>,
        slot: RingSlot,
    }

    impl Rig {
        fn new() -> Self {
            Self::with(RxConfig::default(), MockEnv::new())
        }

        fn with(cfg: RxConfig, env: Arc<MockEnv>) -> Self {
            Self {
                env,
                rx: RxPipeline::new(cfg),
                t0: Instant::now(),
                pkts: opus_packets(24),
                out_l: vec![0.0; FRAME_SAMPLES],
                out_r: vec![0.0; FRAME_SAMPLES],
                slot: RingSlot::new(),
            }
        }

        fn at(&self, k: u32) -> Instant {
            self.t0 + STEP * k
        }

        fn ingest(&mut self, sub: &str, envelope: &[u8], k: u32) -> RxVerdict {
            let key = self.env.key_expr(sub);
            let at = self.at(k);
            let v = self
                .rx
                .ingest(&*self.env, &key, envelope, at, &mut self.slot);
            self.slot.push(&*self.env);
            v
        }

        fn peer(&self, sub: &str, seed: u8) -> Remote {
            let r = Remote::new(sub, seed);
            self.env.add_peer(&r);
            r
        }

        fn play(&mut self, r: &Remote, seqs: std::ops::Range<u64>) {
            for seq in seqs {
                let env = r.envelope(seq, &self.pkts[seq as usize]);
                let v = self.ingest(&r.sub, &env, seq as u32);
                assert_eq!(v, RxVerdict::Played, "seq {seq}");
            }
        }

        /// Mix `n` frames and return the largest absolute sample seen.
        fn mix_peak(&mut self, n: usize) -> f32 {
            let mut peak = 0.0f32;
            for _ in 0..n {
                self.rx
                    .mix_frame(&*self.env, 1.0, &mut self.out_l, &mut self.out_r);
                for v in self.out_l.iter().chain(self.out_r.iter()) {
                    peak = peak.max(v.abs());
                }
            }
            peak
        }

        fn dropped(&mut self, reason: DropReason) -> u64 {
            let s = self.rx.stats;
            s.dropped(reason)
        }
    }

    #[test]
    fn drop_reason_count_matches_the_enum() {
        assert_eq!(DropReason::TooLarge.index() + 1, DropReason::COUNT);
    }

    #[test]
    fn verified_frames_are_played_and_recorded() {
        let mut rig = Rig::new();
        let alice = rig.peer("alice", 1);
        rig.play(&alice, 0..6);
        assert_eq!(rig.rx.stream_count(), 1);
        assert_eq!(rig.env.ring_frames(), 6, "played audio is report evidence");
        assert!(rig.mix_peak(6) > 0.01, "playback must carry audio");
    }

    #[test]
    fn checkpoint_extends_a_verified_stream_only() {
        let mut rig = Rig::new();
        let alice = rig.peer("alice", 1);
        let frames: Vec<_> = (0..3u64)
            .map(|s| alice.frame(s, &rig.pkts[s as usize]))
            .collect();
        // No frame verified yet → no stream.
        let ckpt = alice.seal_checkpoint(&frames);
        assert_eq!(
            rig.ingest("alice", &ckpt, 0),
            RxVerdict::Dropped(DropReason::NoStream)
        );
        rig.play(&alice, 0..3);
        assert_eq!(rig.ingest("alice", &ckpt, 3), RxVerdict::Checkpoint);
        assert_eq!(rig.rx.stats.checkpoints, 1);
    }

    #[test]
    fn fast_discard_runs_before_aead_and_creates_no_state() {
        let mut rig = Rig::new();
        let _alice = rig.peer("alice", 1);
        rig.env.control().silence("alice", SilenceReason::Muted);
        // Not even a valid envelope: Fast Discard must not reach AEAD.
        let v = rig.ingest("alice", &[0xde, 0xad, 0xbe, 0xef], 0);
        assert_eq!(v, RxVerdict::Dropped(DropReason::Silenced));
        assert_eq!(rig.dropped(DropReason::Aead), 0);
        assert_eq!(rig.rx.stream_count(), 0);
        assert_eq!(rig.env.ring_frames(), 0);
    }

    #[test]
    fn unknown_peer_is_dropped_before_any_crypto() {
        let mut rig = Rig::new();
        let v = rig.ingest("stranger", &[1, 2, 3], 0);
        assert_eq!(v, RxVerdict::Dropped(DropReason::UnknownPeer));
        assert_eq!(rig.dropped(DropReason::Aead), 0);
    }

    #[test]
    fn key_segment_and_own_echo_are_filtered() {
        let mut rig = Rig::new();
        let own = audio_key(ROOM, WIRE_CAP, LOCAL_SUB);
        let at = rig.at(0);
        let v = rig.rx.ingest(&*rig.env, &own, &[0], at, &mut rig.slot);
        assert_eq!(v, RxVerdict::Dropped(DropReason::OwnEcho));
        let v = rig.rx.ingest(
            &*rig.env,
            "alchemy/dev/room/x/y/audio/z",
            &[0],
            at,
            &mut rig.slot,
        );
        assert_eq!(v, RxVerdict::Dropped(DropReason::BadKey));
    }

    #[test]
    fn frame_signed_by_someone_else_is_rejected() {
        let mut rig = Rig::new();
        let alice = rig.peer("alice", 1);
        let mallory = rig.peer("mallory", 2);
        let _bob = rig.peer("bob", 3);
        let pkt = rig.pkts[0].clone();

        // Mallory signs as alice and publishes on alice's key.
        let f = mallory.frame_signed_as(&mallory.signer, "alice", 0, &pkt);
        let env = alice.seal_frame(&f);
        assert_eq!(
            rig.ingest("alice", &env, 0),
            RxVerdict::Dropped(DropReason::BadSig)
        );
        // Alice's valid frame replayed under bob's key expression: bound to bob's Presence key.
        let env = alice.envelope(0, &pkt);
        assert_eq!(
            rig.ingest("bob", &env, 0),
            RxVerdict::Dropped(DropReason::BadSig)
        );
        assert_eq!(rig.rx.stream_count(), 0, "no state for unverified frames");
        assert_eq!(rig.env.ring_frames(), 0);
    }

    #[test]
    fn muted_peer_cannot_bypass_through_another_key_expression() {
        let mut rig = Rig::new();
        let alice = rig.peer("alice", 1);
        let mallory = rig.peer("mallory", 2);
        rig.env.control().silence("alice", SilenceReason::Muted);
        let pkt = rig.pkts[0].clone();

        // (a) On alice's own key: Fast Discard.
        let env = alice.envelope(0, &pkt);
        assert_eq!(
            rig.ingest("alice", &env, 0),
            RxVerdict::Dropped(DropReason::Silenced)
        );
        // (b) Alice's signed frame smuggled in on mallory's key: verified against mallory's key.
        assert_eq!(
            rig.ingest("mallory", &env, 0),
            RxVerdict::Dropped(DropReason::BadSig)
        );
        // (c) Mallory signing "as alice" on mallory's key: signature context is alice's sub.
        let f = mallory.frame_signed_as(&mallory.signer, "alice", 0, &pkt);
        let env = mallory.seal_frame(&f);
        assert_eq!(
            rig.ingest("mallory", &env, 0),
            RxVerdict::Dropped(DropReason::BadSig)
        );
        assert_eq!(rig.rx.stream_count(), 0);
        assert!(rig.mix_peak(4) == 0.0);
    }

    #[test]
    fn quick_mute_unmute_never_revives_queued_audio() {
        // Control run: without a mute the queued audio plays.
        let mut control = Rig::new();
        let alice = control.peer("alice", 1);
        control.play(&alice, 0..6);
        assert!(control.mix_peak(6) > 0.01, "control must be audible");

        let mut rig = Rig::new();
        let alice = rig.peer("alice", 1);
        rig.play(&alice, 0..6);
        rig.env.control().silence("alice", SilenceReason::Muted);
        rig.env.control().restore("alice", SilenceReason::Muted);
        assert_eq!(
            rig.mix_peak(6),
            0.0,
            "audio queued before the mute must not come back after unmute"
        );
        // New audio after the unmute flows again.
        let env = alice.envelope(6, &rig.pkts[6]);
        assert_eq!(rig.ingest("alice", &env, 6), RxVerdict::Played);
    }

    #[test]
    fn a_delayed_pre_mute_frame_is_not_admitted_after_unmute() {
        let mut rig = Rig::new();
        let alice = rig.peer("alice", 1);
        rig.play(&alice, 0..1);
        // Frame 1 is delayed in the network; frame 2 overtakes it and is played.
        let e2 = alice.envelope(2, &rig.pkts[2]);
        assert_eq!(rig.ingest("alice", &e2, 2), RxVerdict::Played);
        rig.env.control().silence("alice", SilenceReason::Muted);
        rig.env.control().restore("alice", SilenceReason::Muted);
        let late = alice.envelope(1, &rig.pkts[1]);
        assert_eq!(
            rig.ingest("alice", &late, 3),
            RxVerdict::Dropped(DropReason::Replay),
            "the flush closes the replay window behind the high-water mark"
        );
        let fresh = alice.envelope(3, &rig.pkts[3]);
        assert_eq!(rig.ingest("alice", &fresh, 4), RxVerdict::Played);
    }

    #[test]
    fn a_flush_asks_the_voice_thread_to_retract_mixed_playback_once() {
        let mut rig = Rig::new();
        let alice = rig.peer("alice", 1);
        rig.play(&alice, 0..3);
        assert!(!rig.rx.take_playback_flush(), "nothing invalidated yet");
        rig.env.control().silence("alice", SilenceReason::Muted);
        rig.mix_peak(1);
        assert!(rig.rx.take_playback_flush());
        assert!(!rig.rx.take_playback_flush(), "reported once");
    }

    #[test]
    fn a_retired_stream_cannot_be_revived_by_a_replayed_frame() {
        let mut rig = Rig::new();
        let alice = rig.peer("alice", 1);
        rig.play(&alice, 0..3);
        rig.env.remove_peer("alice");
        rig.rx.gc(&*rig.env, rig.at(4));
        assert_eq!(rig.rx.stream_count(), 0);
        rig.env.add_peer(&alice);
        let old = alice.envelope(1, &rig.pkts[1]);
        assert_eq!(
            rig.ingest("alice", &old, 5),
            RxVerdict::Dropped(DropReason::Replay)
        );
        assert_eq!(rig.rx.stream_count(), 0, "no decoder / slot for a replay");
    }

    #[test]
    fn a_mute_or_leave_after_the_gate_keeps_the_frame_out_of_the_ring() {
        for leave in [false, true] {
            let mut rig = Rig::new();
            let alice = rig.peer("alice", 1);
            let env = alice.envelope(0, &rig.pkts[0]);
            let key = rig.env.key_expr("alice");
            let mut slot = RingSlot::new();
            let at = rig.at(0);
            let v = rig.rx.ingest(&*rig.env, &key, &env, at, &mut slot);
            assert_eq!(v, RxVerdict::Played);
            // Between the gate and the ring write the user mutes / leaves.
            if leave {
                rig.env.control().end_lifecycle();
            } else {
                rig.env.control().silence("alice", SilenceReason::Muted);
            }
            slot.push(&*rig.env);
            assert_eq!(rig.env.ring_frames(), 0, "leave={leave}");
        }
    }

    #[test]
    fn a_quick_mute_unmute_after_the_gate_keeps_the_frame_out_of_the_ring() {
        let mut rig = Rig::new();
        let alice = rig.peer("alice", 1);
        let env = alice.envelope(0, &rig.pkts[0]);
        let key = rig.env.key_expr("alice");
        let mut slot = RingSlot::new();
        let at = rig.at(0);
        let v = rig.rx.ingest(&*rig.env, &key, &env, at, &mut slot);
        assert_eq!(v, RxVerdict::Played);
        rig.env.control().silence("alice", SilenceReason::Muted);
        rig.env.control().restore("alice", SilenceReason::Muted);
        slot.push(&*rig.env);
        assert_eq!(
            rig.env.ring_frames(),
            0,
            "pre-mute audio must not be recorded after the unmute"
        );
    }

    #[test]
    fn silencing_buffered_audio_removes_it_from_the_final_mix() {
        let mut rig = Rig::new();
        let alice = rig.peer("alice", 1);
        rig.play(&alice, 0..6);
        rig.env.control().silence("alice", SilenceReason::Blocked);
        assert_eq!(rig.mix_peak(6), 0.0);
    }

    /// Peak of the final mix of one speaker `bob` standing `distance_m` away (`None` = unknown),
    /// after `tweak` adjusted the viewer / friend state.
    fn shielded_peak(distance_m: Option<f32>, tweak: impl FnOnce(&MockEnv)) -> f32 {
        let mut rig = Rig::new();
        let bob = rig.peer("bob", 2);
        match distance_m {
            Some(d) => rig.env.set_distance("bob", d),
            None => rig.env.set_unknown_distance("bob"),
        }
        tweak(&rig.env);
        rig.play(&bob, 0..12);
        rig.mix_peak(12)
    }

    fn make_friend(env: &MockEnv, sub: &str) {
        let c = &env.voice.control;
        let tok = c.friends.begin_fetch();
        assert!(c
            .friends
            .commit(tok, &[sub.to_owned()], &[sub.to_owned()], Instant::now()));
    }

    #[test]
    fn a_non_friend_inside_personal_space_is_attenuated_in_the_final_mix() {
        let reference = shielded_peak(Some(1.0), |_| {});
        assert!(reference > 0.01, "conversation distance is audible");
        let near = shielded_peak(Some(0.3), |_| {});
        assert!(
            near < reference * 0.6,
            "near non-friend must be quieter: {near} vs {reference}"
        );
        let touching = shielded_peak(Some(0.0), |_| {});
        assert!(
            touching < 0.01,
            "inside the body the voice is gone: {touching}"
        );
    }

    #[test]
    fn conversation_distance_and_friends_are_not_attenuated() {
        let reference = shielded_peak(Some(2.0), |_| {});
        let at_0_6 = shielded_peak(Some(0.6), |_| {});
        let at_1_0 = shielded_peak(Some(1.0), |_| {});
        assert!((at_0_6 - reference).abs() < reference * 0.02, "0.6 m edge");
        assert!((at_1_0 - reference).abs() < reference * 0.02, "1.0 m");
        let friend = shielded_peak(Some(0.0), |e| make_friend(e, "bob"));
        assert!(
            (friend - reference).abs() < reference * 0.02,
            "friends are never attenuated: {friend} vs {reference}"
        );
    }

    #[test]
    fn an_unknown_position_is_silent_for_non_friends_and_audible_for_friends() {
        // A host that withholds positions must not switch the shield off.
        let unknown = shielded_peak(None, |_| {});
        assert!(unknown < 0.01, "non-friend, unknown position: {unknown}");
        let reference = shielded_peak(Some(2.0), |_| {});
        let friend = shielded_peak(None, |e| make_friend(e, "bob"));
        assert!(
            (friend - reference).abs() < reference * 0.02,
            "friend: {friend} vs {reference}"
        );
    }

    #[test]
    fn an_expired_friend_answer_attenuates_again_while_the_peer_is_close() {
        // Friend answer older than MAX_AGE (committed in the past): fail-closed.
        let stale = shielded_peak(Some(0.0), |e| {
            let c = &e.voice.control;
            let tok = c.friends.begin_fetch();
            let long_ago = Instant::now()
                .checked_sub(crate::friend_cache::MAX_AGE + Duration::from_secs(1))
                .expect("monotonic clock has enough history");
            assert!(c
                .friends
                .commit(tok, &["bob".to_owned()], &["bob".to_owned()], long_ago));
        });
        assert!(stale < 0.01, "stale friend answer must not exempt: {stale}");
    }

    #[test]
    fn a_minor_keeps_the_shield_even_after_an_opt_out_request() {
        let minor = shielded_peak(Some(0.0), |e| {
            e.voice.control.set_shield_enabled(false);
        });
        assert!(minor < 0.01, "minor lock: {minor}");
        let adult = shielded_peak(Some(0.0), |e| {
            e.voice
                .control
                .set_viewer_tier(crate::voice_control::AgeTier::Adult);
            e.voice.control.set_shield_enabled(false);
        });
        assert!(adult > 0.01, "an adult may opt out: {adult}");
    }

    #[test]
    fn output_volume_scales_the_final_mix() {
        fn peak_at(pct: u8) -> f32 {
            let mut rig = Rig::new();
            let bob = rig.peer("bob", 2);
            rig.play(&bob, 0..12);
            rig.env.control().set_output_volume_pct(pct);
            let master = rig.env.control().master_volume();
            let mut peak = 0.0f32;
            for _ in 0..12 {
                rig.rx
                    .mix_frame(&*rig.env, master, &mut rig.out_l, &mut rig.out_r);
                for v in rig.out_l.iter().chain(rig.out_r.iter()) {
                    peak = peak.max(v.abs());
                }
            }
            peak
        }
        let full = peak_at(100);
        let half = peak_at(50);
        assert!(full > 0.01, "full {full}");
        assert!(
            half < full * 0.75,
            "half {half} must be well below full {full}"
        );
        assert_eq!(peak_at(0), 0.0, "volume 0 is silence");
    }

    #[test]
    fn peer_volume_scales_the_final_mix() {
        fn peak_at(pct: u8) -> f32 {
            let mut rig = Rig::new();
            let bob = rig.peer("bob", 2);
            rig.play(&bob, 0..12);
            rig.env.control().set_peer_volume_pct("bob", pct);
            let master = rig.env.control().master_volume();
            let mut peak = 0.0f32;
            for _ in 0..12 {
                rig.rx
                    .mix_frame(&*rig.env, master, &mut rig.out_l, &mut rig.out_r);
                for v in rig.out_l.iter().chain(rig.out_r.iter()) {
                    peak = peak.max(v.abs());
                }
            }
            peak
        }
        let full = peak_at(100);
        let half = peak_at(50);
        assert!(full > 0.01, "full {full}");
        assert!(
            half < full * 0.75,
            "half {half} must be well below full {full}"
        );
        assert_eq!(peak_at(0), 0.0, "peer volume 0 is silence");
    }

    #[test]
    fn replayed_and_tombstoned_frames_are_rejected() {
        let mut rig = Rig::new();
        let alice = rig.peer("alice", 1);
        rig.play(&alice, 0..4);
        let dup = alice.envelope(2, &rig.pkts[2]);
        assert_eq!(
            rig.ingest("alice", &dup, 5),
            RxVerdict::Dropped(DropReason::Replay)
        );

        // Peer leaves Presence → stream released; a delayed signed duplicate stays rejected.
        rig.env.remove_peer("alice");
        rig.rx.gc(&*rig.env, rig.at(6));
        assert_eq!(rig.rx.stream_count(), 0);
        rig.env.add_peer(&alice);
        assert_eq!(
            rig.ingest("alice", &dup, 7),
            RxVerdict::Dropped(DropReason::Replay)
        );
        let fresh = alice.envelope(10, &rig.pkts[10]);
        assert_eq!(rig.ingest("alice", &fresh, 8), RxVerdict::Played);
    }

    #[test]
    fn per_peer_budget_rejects_before_crypto() {
        let cfg = RxConfig {
            peer_frames_per_sec: 10,
            ..RxConfig::default()
        };
        let mut rig = Rig::with(cfg, MockEnv::new());
        let alice = rig.peer("alice", 1);
        let mut over = 0;
        for seq in 0..20u64 {
            let env = alice.envelope(seq, &rig.pkts[seq as usize]);
            // Same instant: no tokens are refilled between frames.
            if rig.ingest("alice", &env, 0) == RxVerdict::Dropped(DropReason::BudgetPeer) {
                over += 1;
            }
        }
        assert!(over >= 15, "burst must be capped, rejected {over}");
        assert_eq!(rig.dropped(DropReason::Aead), 0);
    }

    #[test]
    fn room_budget_bounds_work_across_peers() {
        let cfg = RxConfig {
            room_frames_per_sec: 8,
            ..RxConfig::default()
        };
        let mut rig = Rig::with(cfg, MockEnv::new());
        let _alice = rig.peer("alice", 1);
        for _ in 0..10 {
            rig.ingest("alice", &[9, 9, 9], 0);
        }
        assert_eq!(
            rig.dropped(DropReason::Aead),
            2,
            "burst capacity = 2 frames"
        );
        assert_eq!(rig.dropped(DropReason::BudgetRoom), 8);
    }

    #[test]
    fn peer_count_is_capped() {
        let cfg = RxConfig {
            peer_frames_per_sec: 1_000,
            room_frames_per_sec: 100_000,
            stranger_frames_per_sec: 100_000,
            ..RxConfig::default()
        };
        let mut rig = Rig::with(cfg, MockEnv::new());
        let pkt = rig.pkts[0].clone();
        let mut last = RxVerdict::Played;
        for i in 0..=MAX_PEERS {
            let r = rig.peer(&format!("p{i}"), (i + 1) as u8);
            last = rig.ingest(&r.sub, &r.envelope(0, &pkt), 0);
            if i < MAX_PEERS {
                assert_eq!(last, RxVerdict::Played, "peer {i}");
            }
        }
        assert_eq!(last, RxVerdict::Dropped(DropReason::PeerCap));
        assert_eq!(rig.rx.stream_count(), MAX_PEERS);
    }

    #[test]
    fn generation_change_drops_every_stream() {
        let mut rig = Rig::new();
        let alice = rig.peer("alice", 1);
        rig.play(&alice, 0..3);
        assert_eq!(rig.rx.stream_count(), 1);

        rig.env.bump_generation();
        rig.rx.refresh(&*rig.env);
        assert_eq!(rig.rx.stream_count(), 0, "no audio crosses a generation");
        assert_eq!(rig.mix_peak(3), 0.0);

        // The old lineage stays rejected, new audio plays under the new generation.
        let old = alice.envelope(1, &rig.pkts[1]);
        assert_eq!(
            rig.ingest("alice", &old, 4),
            RxVerdict::Dropped(DropReason::Replay)
        );
        let new = alice.envelope(8, &rig.pkts[8]);
        assert_eq!(rig.ingest("alice", &new, 5), RxVerdict::Played);
    }

    #[test]
    fn unarmed_voice_drops_everything() {
        let mut rig = Rig::new();
        let alice = rig.peer("alice", 1);
        rig.play(&alice, 0..2);
        rig.env.set_armed(false);
        let env = alice.envelope(5, &rig.pkts[5]);
        assert_eq!(
            rig.ingest("alice", &env, 5),
            RxVerdict::Dropped(DropReason::NotArmed)
        );
        assert_eq!(rig.rx.stream_count(), 0);
        let _ = EPOCH;
    }
}
