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

pub(super) const PARTICIPANTS: usize = 30;
/// Cap samples so a long run cannot grow without bound on the rx thread.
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
    /// When false, `on_frame_played` is a no-op (measure window closed).
    collect_latency: AtomicBool,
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
            .map_err(AudioSignError::Wire)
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

#[derive(Debug)]
pub(super) struct ConditionReport {
    pub(super) name: &'static str,
    pub(super) samples: usize,
    pub(super) p50_ms: u32,
    pub(super) p95_ms: u32,
    pub(super) played: u64,
    pub(super) dropout: u64,
    pub(super) bytes_opened: u64,
    pub(super) verify_ns: u64,
    pub(super) verify_count: u64,
    pub(super) measure_secs: f64,
}

fn percentile(sorted: &[u32], p: f64) -> u32 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

pub(super) fn summarize(
    name: &'static str,
    envs: &[Arc<LoadEnv>],
    measure: Duration,
) -> ConditionReport {
    let mut all = Vec::new();
    let mut played = 0u64;
    let mut dropout = 0u64;
    let mut bytes = 0u64;
    let mut verify_ns = 0u64;
    let mut verify_count = 0u64;
    for e in envs {
        all.extend(e.take_latencies());
        played += e.played.swap(0, Ordering::Relaxed);
        dropout += e.not_playable.swap(0, Ordering::Relaxed);
        bytes += e.bytes_opened.swap(0, Ordering::Relaxed);
        verify_ns += e.verify_ns.swap(0, Ordering::Relaxed);
        verify_count += e.verify_count.swap(0, Ordering::Relaxed);
    }
    all.sort_unstable();
    ConditionReport {
        name,
        samples: all.len(),
        p50_ms: percentile(&all, 0.50),
        p95_ms: percentile(&all, 0.95),
        played,
        dropout,
        bytes_opened: bytes,
        verify_ns,
        verify_count,
        measure_secs: measure.as_secs_f64(),
    }
}

pub(super) fn print_report(r: &ConditionReport) {
    // Totals are summed across all RX pipelines; also show per-receiver means for the table.
    let n = PARTICIPANTS as f64;
    let bw_kib_s_total = if r.measure_secs > 0.0 {
        (r.bytes_opened as f64 / 1024.0) / r.measure_secs
    } else {
        0.0
    };
    let bw_kib_s_per_rx = bw_kib_s_total / n;
    let verify_ms = r.verify_ns as f64 / 1_000_000.0;
    let verify_pct_total = if r.measure_secs > 0.0 {
        (verify_ms / 1000.0) / r.measure_secs * 100.0
    } else {
        0.0
    };
    let verify_pct_per_rx = verify_pct_total / n;
    println!(
        "voice-load[{}]: samples={} p50_ms={} p95_ms={} played={} \
         jitter_drops={} (loss shows as fewer played, not here) \
         bytes_opened_sum={} recv_KiB_s_per_rx={bw_kib_s_per_rx:.1} \
         verify_ms_sum={verify_ms:.1} verify_cpu_pct_per_rx≈{verify_pct_per_rx:.1} \
         verify_count_sum={} measure_s={:.1} (rates use measure window only)",
        r.name,
        r.samples,
        r.p50_ms,
        r.p95_ms,
        r.played,
        r.dropout,
        r.bytes_opened,
        r.verify_count,
        r.measure_secs
    );
}

/// Reset per-condition accumulators (latencies + counters) without tearing down buses.
pub(super) fn reset_metrics(envs: &[Arc<LoadEnv>]) {
    for e in envs {
        e.set_collecting(false);
        let _ = e.take_latencies();
        e.played.store(0, Ordering::Relaxed);
        e.not_playable.store(0, Ordering::Relaxed);
        e.bytes_opened.store(0, Ordering::Relaxed);
        e.verify_ns.store(0, Ordering::Relaxed);
        e.verify_count.store(0, Ordering::Relaxed);
    }
}
