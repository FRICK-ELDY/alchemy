//! Per-participant [`VoiceEnv`] and latency / bandwidth / CPU metrics aggregation for load mode.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alchemy_protocol::audio_wire::sign_audio_frame;
use alchemy_protocol::wire_aead::ROOM_KEY_LEN;
use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{AudioCheckpoint, AudioFrame};
use alchemy_voice_bus::audio_env::{
    AudioSignError, VoiceEnv, VoiceFingerprint, VoiceIdentity, VoiceSession,
};
use alchemy_voice_bus::peer_presence::PeerSession;
use alchemy_voice_bus::test_support::TestRuntime;
use alchemy_voice_bus::{DropReason, RxStats};
use alchemy_voice_clip::{VoiceClipConfig, VoiceClipRingBuffer};
use anyhow::{anyhow, Result};

use crate::http::client_time_ms;
use crate::participant::Participant;

use super::fault::FaultConfig;
use super::frame_bg::{FrameCoConfig, FrameCoStats};
use super::report::{
    build_profile, cpu_count, percentile_nearest_rank, LoadReport, LATENCY_TARGET_MS,
};

/// Default peer count (seeded `voice01`..`voice30`).
pub(super) const DEFAULT_PARTICIPANTS: usize = 30;
/// Maximum peer count supported by the hermetic seed accounts (`voice01`..`voice30`).
pub(super) const MAX_PARTICIPANTS: usize = 30;
/// Cap samples per receiver so a long run cannot grow without bound on the rx thread.
const MAX_LATENCY_SAMPLES: usize = 50_000;

pub(super) struct LoadEnv {
    sub: String,
    signer: SigningKey,
    room_id: Arc<str>,
    wire_cap: Arc<str>,
    room_key: Mutex<Arc<[u8; ROOM_KEY_LEN]>>,
    epoch: AtomicU64,
    armed: AtomicBool,
    generation: AtomicU64,
    peers: Mutex<HashMap<String, PeerSession>>,
    pub(super) voice: TestRuntime,
    /// Preallocated lock-free latency slots (rx thread must stay cheap).
    lat_slots: Box<[AtomicU32]>,
    lat_len: AtomicUsize,
    /// When false, `on_frame_played` / TX counters ignore warmup/drain traffic.
    collect_latency: AtomicBool,
    sent_frames: AtomicU64,
    injected_tx_drops: AtomicU64,
    played: AtomicU64,
    not_playable: AtomicU64,
    bytes_opened: AtomicU64,
    verify_ns: AtomicU64,
    verify_count: AtomicU64,
}

impl LoadEnv {
    pub(super) fn new(p: &Participant) -> Result<Arc<Self>> {
        let mut ring = VoiceClipRingBuffer::new(VoiceClipConfig::default());
        ring.set_room(&p.room_id)
            .map_err(|e| anyhow!("ring set_room: {e}"))?;
        let lat_slots = (0..MAX_LATENCY_SAMPLES)
            .map(|_| AtomicU32::new(0))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Ok(Arc::new(Self {
            sub: p.sub.clone(),
            signer: p.signer.clone(),
            room_id: Arc::from(p.room_id.as_str()),
            wire_cap: Arc::from(p.wire_cap.as_str()),
            room_key: Mutex::new(Arc::new(p.room_key)),
            epoch: AtomicU64::new(p.epoch),
            armed: AtomicBool::new(true),
            generation: AtomicU64::new(1),
            peers: Mutex::new(HashMap::new()),
            voice: TestRuntime::with_ring(ring),
            lat_slots,
            lat_len: AtomicUsize::new(0),
            collect_latency: AtomicBool::new(false),
            sent_frames: AtomicU64::new(0),
            injected_tx_drops: AtomicU64::new(0),
            played: AtomicU64::new(0),
            not_playable: AtomicU64::new(0),
            bytes_opened: AtomicU64::new(0),
            verify_ns: AtomicU64::new(0),
            verify_count: AtomicU64::new(0),
        }))
    }

    pub(super) fn add_peer(&self, p: &Participant) {
        self.peers.lock().unwrap_or_else(|e| e.into_inner()).insert(
            p.sub.clone(),
            PeerSession {
                entity_id: 0,
                session_pub: p.session_pub(),
            },
        );
    }

    pub(super) fn set_collecting(&self, on: bool) {
        self.collect_latency.store(on, Ordering::Release);
    }

    /// Envelopes dropped at the TX sink boundary by synthetic loss injection (includes both
    /// `AudioFrame` and periodic ~1 s `AudioCheckpoint` envelopes).
    pub(super) fn record_injected_tx_drop(&self) {
        if self.collect_latency.load(Ordering::Acquire) {
            self.injected_tx_drops.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(super) fn take_latencies(&self) -> Vec<u32> {
        let n = self
            .lat_len
            .swap(0, Ordering::AcqRel)
            .min(MAX_LATENCY_SAMPLES);
        let mut out = Vec::with_capacity(n);
        for slot in self.lat_slots.iter().take(n) {
            out.push(slot.load(Ordering::Relaxed));
        }
        out
    }
}

impl VoiceEnv for LoadEnv {
    fn fingerprint(&self) -> VoiceFingerprint {
        let gen = self.generation.load(Ordering::Acquire);
        VoiceFingerprint {
            armed: self.armed.load(Ordering::Acquire),
            generation: gen,
            host_generation: gen,
            epoch: self.epoch.load(Ordering::Acquire),
            session_pub: self.signer.verifying_key().to_bytes(),
        }
    }

    fn session(&self) -> Option<Arc<VoiceSession>> {
        let fp = self.fingerprint();
        if !fp.armed {
            return None;
        }
        Some(Arc::new(VoiceSession {
            fp,
            room_id: Arc::clone(&self.room_id),
            wire_cap: Arc::clone(&self.wire_cap),
            local_sub: self.sub.clone(),
            room_key: Arc::clone(&self.room_key.lock().unwrap_or_else(|e| e.into_inner())),
            epoch: self.epoch.load(Ordering::Acquire),
            session_pub: self.signer.verifying_key().to_bytes(),
        }))
    }

    fn identity(&self) -> Option<VoiceIdentity> {
        Some(VoiceIdentity {
            room_id: Arc::clone(&self.room_id),
            wire_cap: Arc::clone(&self.wire_cap),
            local_sub: self.sub.clone(),
        })
    }

    fn peer_session(&self, sub: &str) -> Option<PeerSession> {
        self.peers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(sub)
            .copied()
    }

    fn sign_frame(&self, s: &VoiceSession, frame: &mut AudioFrame) -> Result<(), AudioSignError> {
        sign_audio_frame(&self.signer, &s.room_id, &s.local_sub, s.epoch, frame)
            .map_err(AudioSignError::Wire)?;
        if self.collect_latency.load(Ordering::Acquire) {
            self.sent_frames.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    fn sign_checkpoint(
        &self,
        s: &VoiceSession,
        ckpt: &mut AudioCheckpoint,
    ) -> Result<(), AudioSignError> {
        alchemy_protocol::audio_wire::sign_audio_checkpoint(
            &self.signer,
            &s.room_id,
            &s.local_sub,
            s.epoch,
            ckpt,
        )
        .map_err(AudioSignError::Wire)
    }

    fn control(&self) -> &alchemy_voice_bus::voice_control::VoiceControl {
        &self.voice.control
    }

    fn ring(&self) -> &Mutex<VoiceClipRingBuffer> {
        &self.voice.ring
    }

    fn peer_distance_m(&self, _sub: &str) -> Option<f32> {
        Some(1.0)
    }

    fn on_rx_stats(&self, stats: &RxStats) {
        self.played.fetch_add(stats.played, Ordering::Relaxed);
        self.not_playable.fetch_add(
            stats.dropped(DropReason::NotPlayable)
                + stats.dropped(DropReason::OutOfOrder)
                + stats.dropped(DropReason::Codec),
            Ordering::Relaxed,
        );
        self.bytes_opened
            .fetch_add(stats.bytes_opened, Ordering::Relaxed);
        self.verify_ns.fetch_add(stats.verify_ns, Ordering::Relaxed);
        self.verify_count
            .fetch_add(stats.verify_count, Ordering::Relaxed);
    }

    fn on_frame_played(&self, timestamp_ms: u64) {
        if !self.collect_latency.load(Ordering::Acquire) {
            return;
        }
        let now = client_time_ms();
        if now < timestamp_ms {
            return;
        }
        let d = (now - timestamp_ms).min(u32::MAX as u64) as u32;
        let i = self.lat_len.fetch_add(1, Ordering::Relaxed);
        if i < MAX_LATENCY_SAMPLES {
            self.lat_slots[i].store(d, Ordering::Relaxed);
        }
    }
}

pub(super) struct SummaryParams {
    pub(super) run_id: String,
    pub(super) condition: String,
    pub(super) participants: usize,
    pub(super) speakers: usize,
    pub(super) warmup_secs: u64,
    pub(super) measure: Duration,
    pub(super) fault: FaultConfig,
    pub(super) frame: FrameCoConfig,
    pub(super) frame_stats: FrameCoStats,
}

pub(super) fn summarize(params: SummaryParams, envs: &[Arc<LoadEnv>]) -> LoadReport {
    let mut all = Vec::new();
    let mut sent_frames = 0u64;
    let mut injected_tx_drops = 0u64;
    let mut played = 0u64;
    let mut jitter_drops = 0u64;
    let mut bytes_opened_sum = 0u64;
    let mut verify_ns_sum = 0u64;
    let mut verify_count_sum = 0u64;
    for e in envs {
        all.extend(e.take_latencies());
        sent_frames += e.sent_frames.swap(0, Ordering::Relaxed);
        injected_tx_drops += e.injected_tx_drops.swap(0, Ordering::Relaxed);
        played += e.played.swap(0, Ordering::Relaxed);
        jitter_drops += e.not_playable.swap(0, Ordering::Relaxed);
        bytes_opened_sum += e.bytes_opened.swap(0, Ordering::Relaxed);
        verify_ns_sum += e.verify_ns.swap(0, Ordering::Relaxed);
        verify_count_sum += e.verify_count.swap(0, Ordering::Relaxed);
    }
    all.sort_unstable();
    let over_200ms_count = all.iter().filter(|&&ms| ms > LATENCY_TARGET_MS).count();
    let max_ms = all.last().copied().unwrap_or(0);
    let receivers_per_speaker = params.participants.saturating_sub(1) as u64;
    let expected_rx_frames = sent_frames.saturating_mul(receivers_per_speaker);
    let received_frames = played.saturating_add(jitter_drops);
    let undelivered_frames = expected_rx_frames.saturating_sub(received_frames);
    let measure_secs = params.measure.as_secs_f64();
    let per = params.participants.max(1) as f64;
    let recv_kib_s_per_rx = if measure_secs > 0.0 {
        (bytes_opened_sum as f64 / 1024.0) / measure_secs / per
    } else {
        0.0
    };
    let verify_cpu_pct_per_rx = if measure_secs > 0.0 {
        (verify_ns_sum as f64 / 1_000_000_000.0) / measure_secs * 100.0 / per
    } else {
        0.0
    };

    LoadReport {
        run_id: params.run_id,
        condition: params.condition,
        build_profile: build_profile(),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        cpu_count: cpu_count(),
        participants: params.participants,
        speakers: params.speakers,
        warmup_secs: params.warmup_secs,
        measure_secs,
        fault_seed: params.fault.seed,
        injected_loss_pct: params.fault.loss_pct,
        injected_jitter_ms: params.fault.jitter_ms,
        frame_hz: params.frame.hz,
        frame_bytes: params.frame.payload_bytes,
        sent_frames,
        injected_tx_drops,
        expected_rx_frames,
        received_frames,
        played,
        jitter_drops,
        undelivered_frames,
        samples: all.len(),
        p50_ms: percentile_nearest_rank(&all, 0.50),
        p95_ms: percentile_nearest_rank(&all, 0.95),
        p99_ms: percentile_nearest_rank(&all, 0.99),
        max_ms,
        over_200ms_count,
        bytes_opened_sum,
        recv_kib_s_per_rx,
        verify_ns_sum,
        verify_cpu_pct_per_rx,
        verify_count_sum,
        frame_tx_count: params.frame_stats.tx_count,
        frame_rx_count: params.frame_stats.rx_count,
        status: "ok",
    }
}

/// Reset per-condition accumulators (latencies + counters) without tearing down buses.
pub(super) fn reset_metrics(envs: &[Arc<LoadEnv>]) {
    for e in envs {
        e.set_collecting(false);
        let _ = e.take_latencies();
        e.sent_frames.store(0, Ordering::Relaxed);
        e.injected_tx_drops.store(0, Ordering::Relaxed);
        e.played.store(0, Ordering::Relaxed);
        e.not_playable.store(0, Ordering::Relaxed);
        e.bytes_opened.store(0, Ordering::Relaxed);
        e.verify_ns.store(0, Ordering::Relaxed);
        e.verify_count.store(0, Ordering::Relaxed);
    }
}
