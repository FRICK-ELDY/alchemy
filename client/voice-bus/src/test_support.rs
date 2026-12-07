//! Test fixtures for the voice bus (x0151 / x0154): a scriptable [`VoiceEnv`], simulated remote
//! speakers that produce real signed + sealed envelopes, and a shareable headless device.
//!
//! Compiled for unit tests and behind the `test-support` feature (integration tests, the Compose
//! voice E2E probe, the client's unit tests). Non-test client code must not call into it (a
//! workspace-wide build may still compile it in, unused). Keys here are fixed public constants.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use alchemy_audio_io::backend::{
    AudioBackend, BackendKind, DeviceEvent, DeviceInfo, DeviceSelector, InputStream, OutputStream,
};
use alchemy_audio_io::codec::{EncoderConfig, OpusEncoder};
use alchemy_audio_io::engine::{VoiceIo, VoiceIoConfig};
use alchemy_audio_io::error::AudioError;
use alchemy_audio_io::null::NullAudioBackend;
use alchemy_audio_io::FRAME_SAMPLES;
use alchemy_protocol::audio_wire::{
    sign_audio_checkpoint, sign_audio_frame, AudioSpanDigest, AudioStreamCtx,
};
use alchemy_protocol::wire_aead::{self, AeadKind, ROOM_KEY_LEN};
use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{audio_key, AudioCheckpoint, AudioCodec, AudioFrame, Message};
use alchemy_voice_clip::{VoiceClipConfig, VoiceClipRingBuffer};

use crate::audio::VoiceIoFactory;
use crate::audio_env::{AudioSignError, VoiceEnv, VoiceFingerprint, VoiceIdentity, VoiceSession};
use crate::audio_rx::{DropReason, RxStats};
/// Receive-pipeline internals, for the allocation-counting integration test only.
pub use crate::audio_rx::{RingSlot, RxConfig, RxPipeline, RxVerdict};
use crate::peer_presence::PeerSession;
use crate::voice_control::{self, VoiceControl};

/// Where a peer stands unless a test scripts otherwise: ordinary conversation distance, outside
/// the 0.6 m personal-space threshold (so existing mix tests hear everyone at full gain).
pub const DEFAULT_DISTANCE_M: f32 = 1.0;

pub const ROOM: &str = "room-1";
pub const WIRE_CAP: &str = "cap0";
pub const LOCAL_SUB: &str = "local-sub";
pub const EPOCH: u64 = 7;
pub const ROOM_KEY: [u8; ROOM_KEY_LEN] = [0x5a; ROOM_KEY_LEN];

// ---- headless device + runtime -------------------------------------------------------------

/// `Send` stand-in for a real device that claims to be hardware (so the transmit gate can be
/// approved) while the caller keeps a handle to feed the "microphone" and read the "speaker".
pub struct SharedDevice(Arc<Mutex<NullAudioBackend>>);

impl SharedDevice {
    fn with<R>(&self, f: impl FnOnce(&mut NullAudioBackend) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(|p| p.into_inner()))
    }
}

impl AudioBackend for SharedDevice {
    fn kind(&self) -> BackendKind {
        BackendKind::Cpal
    }
    fn list_devices(&mut self) -> Result<Vec<DeviceInfo>, AudioError> {
        self.with(|b| b.list_devices())
    }
    fn open_input(
        &mut self,
        sel: &DeviceSelector,
        ring_samples: usize,
    ) -> Result<InputStream, AudioError> {
        self.with(|b| b.open_input(sel, ring_samples))
    }
    fn open_output(
        &mut self,
        sel: &DeviceSelector,
        ring_samples: usize,
    ) -> Result<OutputStream, AudioError> {
        self.with(|b| b.open_output(sel, ring_samples))
    }
    fn close_input(&mut self) {
        self.with(|b| b.close_input());
    }
    fn close_output(&mut self) {
        self.with(|b| b.close_output());
    }
    fn poll_faults(&mut self, out: &mut Vec<DeviceEvent>) {
        self.with(|b| b.poll_faults(out));
    }
    fn poll_events(&mut self, out: &mut Vec<DeviceEvent>) {
        self.with(|b| b.poll_events(out));
    }
    fn device_latency_ms(&self) -> (f32, f32) {
        (0.0, 0.0)
    }
}

/// Device layer for [`crate::audio::spawn_audio_bus_with`] backed by `dev` (feed capture with
/// [`NullAudioBackend::feed_capture`], read playback with [`NullAudioBackend::sunk_samples`]).
pub fn shared_device_factory(dev: Arc<Mutex<NullAudioBackend>>) -> VoiceIoFactory {
    Box::new(move || {
        let (io, _report) = VoiceIo::open(
            Box::new(SharedDevice(dev)),
            DeviceSelector::Default,
            DeviceSelector::Default,
            VoiceIoConfig::default(),
        );
        io
    })
}

/// Voice state a host keeps per account: policy + report ring (the client adds its report flow).
pub struct TestRuntime {
    pub control: VoiceControl,
    pub ring: Arc<Mutex<VoiceClipRingBuffer>>,
}

impl TestRuntime {
    pub fn with_ring(ring: VoiceClipRingBuffer) -> Self {
        Self {
            control: VoiceControl::default(),
            ring: Arc::new(Mutex::new(ring)),
        }
    }

    pub fn on_room_left(&self) {
        voice_control::leave_room(&self.control, &self.ring);
    }
}

// ---- environment ---------------------------------------------------------------------------

/// Scriptable [`VoiceEnv`]: the local identity key signs, Presence is a plain map.
pub struct MockEnv {
    pub sub: String,
    pub signer: SigningKey,
    generation: AtomicU64,
    armed: Mutex<bool>,
    peers: Mutex<HashMap<String, PeerSession>>,
    /// Scripted distance (m) to each remote `sub` (`None` = position unknown). A peer that was
    /// never scripted stands at conversation distance ([`DEFAULT_DISTANCE_M`]).
    distances: Mutex<HashMap<String, Option<f32>>>,
    /// Leave goes through the same [`voice_control::leave_room`] the client calls.
    pub voice: TestRuntime,
    /// Every [`VoiceEnv::on_rx_stats`] hand-over, in order.
    rx_stats: Mutex<Vec<RxStats>>,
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
            voice: TestRuntime::with_ring(ring),
            rx_stats: Mutex::new(Vec::new()),
        })
    }

    /// Frames played, summed over every receive-stats hand-over so far.
    pub fn rx_played(&self) -> u64 {
        self.rx_stats.lock().unwrap().iter().map(|s| s.played).sum()
    }

    /// Drops for `reason`, summed over every receive-stats hand-over so far.
    pub fn rx_dropped(&self, reason: DropReason) -> u64 {
        self.rx_stats
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.dropped(reason))
            .sum()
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

    fn on_rx_stats(&self, stats: &RxStats) {
        self.rx_stats.lock().unwrap().push(*stats);
    }
}

// ---- remote speakers -----------------------------------------------------------------------

/// A remote participant: own session key, signs frames for its `sub`, seals with the Room key.
pub struct Remote {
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
pub fn speech(k: usize) -> Vec<f32> {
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
pub fn opus_packets(n: usize) -> Vec<Vec<u8>> {
    let mut enc = OpusEncoder::new(EncoderConfig::default()).expect("encoder");
    let mut buf = [0u8; 1275];
    (0..n)
        .map(|k| {
            let len = enc.encode(&speech(k), &mut buf).expect("encode");
            buf[..len].to_vec()
        })
        .collect()
}
