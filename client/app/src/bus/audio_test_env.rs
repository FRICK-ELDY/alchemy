//! Test fixtures for the voice bus (x0151): a scriptable [`VoiceEnv`], simulated remote
//! speakers that produce real signed + sealed envelopes, and an allocation counter.
//!
//! Test-only (`#[cfg(test)]` in `bus/mod.rs`). Keys here are fixed public constants.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use alchemy_audio_io::codec::{EncoderConfig, OpusEncoder};
use alchemy_audio_io::FRAME_SAMPLES;
use alchemy_protocol::audio_wire::{
    sign_audio_checkpoint, sign_audio_frame, AudioSpanDigest, AudioStreamCtx,
};
use alchemy_protocol::wire_aead::{self, AeadKind, ROOM_KEY_LEN};
use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{audio_key, AudioCheckpoint, AudioCodec, AudioFrame, Message};
use alchemy_voice_clip::{VoiceClipConfig, VoiceClipRingBuffer};

use super::audio_env::{VoiceEnv, VoiceFingerprint, VoiceIdentity, VoiceSession};
use crate::intent_session::AudioSignError;
use crate::peer_presence::PeerSession;
use crate::voice_control::{VoiceControl, VoiceRuntime};

/// Where a peer stands unless a test scripts otherwise: ordinary conversation distance, outside
/// the 0.6 m personal-space threshold (so existing mix tests hear everyone at full gain).
pub const DEFAULT_DISTANCE_M: f32 = 1.0;

pub(crate) const ROOM: &str = "room-1";
pub(crate) const WIRE_CAP: &str = "cap0";
pub(crate) const LOCAL_SUB: &str = "local-sub";
pub(crate) const EPOCH: u64 = 7;
pub(crate) const ROOM_KEY: [u8; ROOM_KEY_LEN] = [0x5a; ROOM_KEY_LEN];

// ---- allocation counter (thread-local, so parallel tests do not disturb each other) ----------

thread_local! {
    // `const` init + no destructor: accessing this never allocates.
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAlloc;

// SAFETY: every method forwards unchanged to `System`, which upholds the `GlobalAlloc`
// contract; the only extra work is bumping a thread-local, non-allocating counter.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        // SAFETY: caller guarantees `layout` is valid per `GlobalAlloc::alloc`.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` / `layout` come from a matching `alloc` call forwarded to `System`.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        // SAFETY: forwarded unchanged; caller upholds `GlobalAlloc::realloc` requirements.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        // SAFETY: caller guarantees `layout` is valid per `GlobalAlloc::alloc_zeroed`.
        unsafe { System.alloc_zeroed(layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

/// Allocations performed by **this thread** so far.
pub(crate) fn allocs() -> usize {
    ALLOCS.with(Cell::get)
}

// ---- environment ---------------------------------------------------------------------------

/// Scriptable [`VoiceEnv`]: the local identity key signs, Presence is a plain map.
pub(crate) struct MockEnv {
    pub sub: String,
    pub signer: SigningKey,
    generation: AtomicU64,
    armed: Mutex<bool>,
    peers: Mutex<HashMap<String, PeerSession>>,
    /// Scripted distance (m) to each remote `sub` (`None` = position unknown). A peer that was
    /// never scripted stands at conversation distance ([`DEFAULT_DISTANCE_M`]).
    distances: Mutex<HashMap<String, Option<f32>>>,
    /// The production runtime type, so Leave is exercised through `on_room_left`.
    pub voice: VoiceRuntime,
}

impl MockEnv {
    pub fn new() -> Arc<Self> {
        Self::build(LOCAL_SUB, 0x11, VoiceClipConfig::default())
    }

    pub fn with_ring(cfg: VoiceClipConfig) -> Arc<Self> {
        Self::build(LOCAL_SUB, 0x11, cfg)
    }

    /// A second local client with its own `sub` and session key.
    pub fn as_client(sub: &str, seed: u8) -> Arc<Self> {
        Self::build(sub, seed, VoiceClipConfig::default())
    }

    fn build(sub: &str, seed: u8, cfg: VoiceClipConfig) -> Arc<Self> {
        let mut ring = VoiceClipRingBuffer::new(cfg);
        ring.set_room(ROOM).expect("room id");
        Arc::new(Self {
            sub: sub.to_owned(),
            signer: SigningKey::from_bytes(&[seed; 32]),
            generation: AtomicU64::new(1),
            armed: Mutex::new(true),
            peers: Mutex::new(HashMap::new()),
            distances: Mutex::new(HashMap::new()),
            voice: VoiceRuntime {
                control: VoiceControl::default(),
                ring: Mutex::new(ring),
            },
        })
    }

    /// This client as seen by another client's Presence.
    pub fn as_remote(&self) -> Remote {
        Remote {
            sub: self.sub.clone(),
            signer: self.signer.clone(),
        }
    }

    pub fn add_peer(&self, peer: &Remote) {
        self.peers.lock().unwrap().insert(
            peer.sub.clone(),
            PeerSession {
                entity_id: 1,
                session_pub: peer.signer.verifying_key().to_bytes(),
            },
        );
    }

    pub fn remove_peer(&self, sub: &str) {
        self.peers.lock().unwrap().remove(sub);
    }

    /// Place `sub` at `distance_m` from the local listener.
    pub fn set_distance(&self, sub: &str, distance_m: f32) {
        self.distances
            .lock()
            .unwrap()
            .insert(sub.to_owned(), Some(distance_m));
    }

    /// The listener has no position for `sub` (not in the world frame yet).
    pub fn set_unknown_distance(&self, sub: &str) {
        self.distances.lock().unwrap().insert(sub.to_owned(), None);
    }

    pub fn set_armed(&self, armed: bool) {
        *self.armed.lock().unwrap() = armed;
    }

    /// Key rotation / host generation change: every fingerprint input moves.
    pub fn bump_generation(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    pub fn ring_frames(&self) -> usize {
        self.voice.ring.lock().unwrap().frame_count()
    }

    fn is_armed(&self) -> bool {
        *self.armed.lock().unwrap()
    }

    pub fn key_expr(&self, sub: &str) -> String {
        audio_key(ROOM, WIRE_CAP, sub)
    }
}

impl VoiceEnv for MockEnv {
    fn fingerprint(&self) -> VoiceFingerprint {
        VoiceFingerprint {
            armed: self.is_armed(),
            generation: self.generation.load(Ordering::SeqCst),
            host_generation: 1,
            epoch: EPOCH,
            session_pub: self.signer.verifying_key().to_bytes(),
        }
    }

    fn session(&self) -> Option<Arc<VoiceSession>> {
        self.is_armed().then(|| {
            Arc::new(VoiceSession {
                fp: self.fingerprint(),
                room_id: Arc::from(ROOM),
                wire_cap: Arc::from(WIRE_CAP),
                local_sub: self.sub.clone(),
                room_key: Arc::new(ROOM_KEY),
                epoch: EPOCH,
                session_pub: self.signer.verifying_key().to_bytes(),
            })
        })
    }

    fn identity(&self) -> Option<VoiceIdentity> {
        Some(VoiceIdentity {
            room_id: Arc::from(ROOM),
            wire_cap: Arc::from(WIRE_CAP),
            local_sub: self.sub.clone(),
        })
    }

    fn peer_session(&self, sub: &str) -> Option<PeerSession> {
        self.peers.lock().unwrap().get(sub).copied()
    }

    fn sign_frame(&self, s: &VoiceSession, frame: &mut AudioFrame) -> Result<(), AudioSignError> {
        sign_audio_frame(&self.signer, &s.room_id, &s.local_sub, s.epoch, frame)
            .map_err(AudioSignError::Wire)
    }

    fn sign_checkpoint(
        &self,
        s: &VoiceSession,
        ckpt: &mut AudioCheckpoint,
    ) -> Result<(), AudioSignError> {
        sign_audio_checkpoint(&self.signer, &s.room_id, &s.local_sub, s.epoch, ckpt)
            .map_err(AudioSignError::Wire)
    }

    fn control(&self) -> &VoiceControl {
        &self.voice.control
    }

    fn ring(&self) -> &Mutex<VoiceClipRingBuffer> {
        &self.voice.ring
    }

    fn peer_distance_m(&self, sub: &str) -> Option<f32> {
        self.distances
            .lock()
            .unwrap()
            .get(sub)
            .copied()
            .unwrap_or(Some(DEFAULT_DISTANCE_M))
    }
}

// ---- remote speakers -----------------------------------------------------------------------

/// A remote participant: own session key, signs frames for its `sub`, seals with the Room key.
pub(crate) struct Remote {
    pub sub: String,
    pub signer: SigningKey,
}

impl Remote {
    pub fn new(sub: &str, seed: u8) -> Self {
        Self {
            sub: sub.to_owned(),
            signer: SigningKey::from_bytes(&[seed; 32]),
        }
    }

    pub fn frame(&self, seq: u64, payload: &[u8]) -> AudioFrame {
        self.frame_signed_as(&self.signer, &self.sub, seq, payload)
    }

    /// Frame signed by `signer` as if it were `sender_sub` (forgery helper).
    pub fn frame_signed_as(
        &self,
        signer: &SigningKey,
        sender_sub: &str,
        seq: u64,
        payload: &[u8],
    ) -> AudioFrame {
        let mut f = AudioFrame {
            seq,
            capture_tick: seq,
            timestamp_ms: 1_700_000_000_000 + seq * 20,
            codec: AudioCodec::Opus as i32,
            payload: payload.to_vec(),
            sig: Vec::new(),
        };
        sign_audio_frame(signer, ROOM, sender_sub, EPOCH, &mut f).expect("sign");
        f
    }

    pub fn seal_frame(&self, f: &AudioFrame) -> Vec<u8> {
        let mut plain = Vec::new();
        f.encode(&mut plain).expect("encode");
        let mut out = Vec::new();
        wire_aead::seal_into(&ROOM_KEY, ROOM, EPOCH, AeadKind::Audio, &plain, &mut out)
            .expect("seal");
        out
    }

    /// Signed + sealed envelope for `seq`.
    pub fn envelope(&self, seq: u64, payload: &[u8]) -> Vec<u8> {
        self.seal_frame(&self.frame(seq, payload))
    }

    pub fn seal_checkpoint(&self, frames: &[AudioFrame]) -> Vec<u8> {
        let pubkey = self.signer.verifying_key().to_bytes();
        let ctx = AudioStreamCtx {
            room_id: ROOM,
            sender_sub: &self.sub,
            session_pub: &pubkey,
            epoch: EPOCH,
        };
        let mut span = AudioSpanDigest::new();
        for f in frames {
            span.push_frame(&ctx, f).expect("push");
        }
        let mut ckpt = span.to_checkpoint().expect("checkpoint");
        sign_audio_checkpoint(&self.signer, ROOM, &self.sub, EPOCH, &mut ckpt).expect("sign");
        let mut plain = Vec::new();
        ckpt.encode(&mut plain).expect("encode");
        let mut out = Vec::new();
        wire_aead::seal_into(
            &ROOM_KEY,
            ROOM,
            EPOCH,
            AeadKind::AudioCheckpoint,
            &plain,
            &mut out,
        )
        .expect("seal");
        out
    }
}

// ---- audio ---------------------------------------------------------------------------------

/// Voiced-speech-like mic frame `k` (continuous across `k`).
pub(crate) fn speech(k: usize) -> Vec<f32> {
    (0..FRAME_SAMPLES)
        .map(|i| {
            let t = (k * FRAME_SAMPLES + i) as f32 / 48_000.0;
            let env = 0.6 + 0.4 * (2.0 * std::f32::consts::PI * 3.0 * t).sin();
            let f0 = 2.0 * std::f32::consts::PI * 180.0 * t;
            env * 0.45 * (f0.sin() + 0.5 * (2.0 * f0).sin() + 0.25 * (3.0 * f0).sin())
        })
        .collect()
}

/// `n` consecutive Opus packets of [`speech`].
pub(crate) fn opus_packets(n: usize) -> Vec<Vec<u8>> {
    let mut enc = OpusEncoder::new(EncoderConfig::default()).expect("encoder");
    let mut buf = [0u8; 1275];
    (0..n)
        .map(|k| {
            let len = enc.encode(&speech(k), &mut buf).expect("encode");
            buf[..len].to_vec()
        })
        .collect()
}
