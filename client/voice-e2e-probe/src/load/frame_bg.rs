//! Concurrent 30 Hz spatial Frame traffic generator for voice load co-schedule measurement (s-1114).
//!
//! Guarantees:
//! - Publishes Room-key AEAD sealed (`AeadKind::Frame`) payloads on `…/frame` from an `alchemy-host`
//!   mTLS session at the requested Hz, and subscribes from every participant session so Zenoh
//!   routes and fans out Frame traffic alongside voice.
//! - Stops and joins all worker threads cleanly on [`FrameCoRunner::stop`] (and best-effort on
//!   `Drop`).
//!
//! Non-guarantees: full `host-server` physics / XPBD CPU cost or client GPU rendering.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use alchemy_protocol::frame_key;
use alchemy_protocol::wire_aead::{self, AeadKind, ROOM_KEY_LEN};
use anyhow::{anyhow, ensure, Context, Result};
use zenoh::handlers::RingChannel;
use zenoh::qos::CongestionControl;
use zenoh::Wait;

/// Default Frame payload size (~typical 30-entity spatial frame).
pub(super) const DEFAULT_FRAME_BYTES: usize = 4096;
/// Upper bound on synthetic Frame payload size (bytes).
const MAX_FRAME_BYTES: usize = 64 * 1024;
/// Upper bound on synthetic Frame rate (Hz).
const MAX_FRAME_HZ: u32 = 120;
const RX_QUEUE_FRAMES: usize = 64;
const RX_POLL: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FrameCoConfig {
    pub(super) hz: u32,
    pub(super) payload_bytes: usize,
}

impl FrameCoConfig {
    pub(super) fn new(hz: u32, payload_bytes: usize) -> Result<Self> {
        ensure!(
            hz <= MAX_FRAME_HZ,
            "VOICE_LOAD_FRAME_HZ must be <= {MAX_FRAME_HZ} (got {hz})"
        );
        ensure!(
            payload_bytes > 0 && payload_bytes <= MAX_FRAME_BYTES,
            "VOICE_LOAD_FRAME_BYTES must be within 1..={MAX_FRAME_BYTES} (got {payload_bytes})"
        );
        Ok(Self { hz, payload_bytes })
    }

    pub(super) fn is_enabled(&self) -> bool {
        self.hz > 0
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct FrameCoStats {
    pub(super) tx_count: u64,
    pub(super) rx_count: u64,
}

pub(super) struct FrameCoRunner {
    stop: Arc<AtomicBool>,
    collecting: Arc<AtomicBool>,
    tx_count: Arc<AtomicU64>,
    rx_count: Arc<AtomicU64>,
    handles: Vec<JoinHandle<()>>,
}

impl FrameCoRunner {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start(
        host_session: zenoh::Session,
        guest_sessions: &[zenoh::Session],
        room_id: &str,
        wire_cap: &str,
        room_key: [u8; ROOM_KEY_LEN],
        epoch: u64,
        cfg: FrameCoConfig,
    ) -> Result<Self> {
        ensure!(cfg.is_enabled(), "FrameCoRunner::start called with hz == 0");
        let key = frame_key(room_id, wire_cap);
        let publisher = host_session
            .declare_publisher(key.clone())
            .congestion_control(CongestionControl::Drop)
            .wait()
            .map_err(|e| anyhow!("declare_publisher frame failed: {e}"))?;

        let stop = Arc::new(AtomicBool::new(false));
        let collecting = Arc::new(AtomicBool::new(false));
        let tx_count = Arc::new(AtomicU64::new(0));
        let rx_count = Arc::new(AtomicU64::new(0));
        // Construct `runner` before spawning threads so an early `?` runs `Drop` and signals
        // already-spawned workers to exit instead of leaking them.
        let mut runner = Self {
            stop: Arc::clone(&stop),
            collecting: Arc::clone(&collecting),
            tx_count: Arc::clone(&tx_count),
            rx_count: Arc::clone(&rx_count),
            handles: Vec::with_capacity(guest_sessions.len() + 1),
        };

        // Subscribe on every participant session first so fan-out is live before TX starts.
        for (idx, session) in guest_sessions.iter().enumerate() {
            let sub = session
                .declare_subscriber(key.clone())
                .with(RingChannel::new(RX_QUEUE_FRAMES))
                .wait()
                .map_err(|e| anyhow!("declare_subscriber frame[{idx}] failed: {e}"))?;
            let rx_stop = Arc::clone(&stop);
            let rx_collect = Arc::clone(&collecting);
            let rx_counter = Arc::clone(&rx_count);
            let rx_room = room_id.to_owned();
            let handle = thread::Builder::new()
                .name(format!("frame-co-rx-{idx:02}"))
                .spawn(move || {
                    while !rx_stop.load(Ordering::Acquire) {
                        match sub.recv_timeout(RX_POLL) {
                            Ok(Some(sample)) => {
                                let bytes = sample.payload().to_bytes();
                                // Open the AEAD envelope to exercise realistic receive CPU.
                                if wire_aead::open(
                                    &room_key,
                                    &rx_room,
                                    epoch,
                                    AeadKind::Frame,
                                    &bytes,
                                )
                                .is_ok()
                                    && rx_collect.load(Ordering::Acquire)
                                {
                                    rx_counter.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                            Ok(None) => {}
                            Err(_) => break,
                        }
                    }
                })
                .with_context(|| format!("spawn frame-co-rx-{idx:02}"))?;
            runner.handles.push(handle);
        }

        let tx_stop = Arc::clone(&stop);
        let tx_collect = Arc::clone(&collecting);
        let tx_counter = Arc::clone(&tx_count);
        let tx_room = room_id.to_owned();
        let period = Duration::from_nanos(1_000_000_000 / u64::from(cfg.hz));
        let tx_handle = thread::Builder::new()
            .name("frame-co-tx".into())
            .spawn(move || {
                // Keep host_session alive for the publisher lifetime.
                let _host_session = host_session;
                let mut plain = vec![0xA5u8; cfg.payload_bytes];
                let mut seq = 0u64;
                let mut next = Instant::now();
                while !tx_stop.load(Ordering::Acquire) {
                    let now = Instant::now();
                    if now < next {
                        thread::sleep(next - now);
                    }
                    next += period;
                    if Instant::now() > next + period * 4 {
                        next = Instant::now() + period;
                    }
                    let seq_bytes = seq.to_le_bytes();
                    let copy_len = seq_bytes.len().min(plain.len());
                    plain[..copy_len].copy_from_slice(&seq_bytes[..copy_len]);
                    if let Ok(sealed) =
                        wire_aead::seal(&room_key, &tx_room, epoch, AeadKind::Frame, &plain)
                    {
                        if publisher.put(sealed).wait().is_ok()
                            && tx_collect.load(Ordering::Acquire)
                        {
                            tx_counter.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    seq = seq.wrapping_add(1);
                }
            })
            .context("spawn frame-co-tx")?;
        runner.handles.push(tx_handle);

        Ok(runner)
    }

    pub(super) fn set_collecting(&self, on: bool) {
        self.collecting.store(on, Ordering::Release);
    }

    pub(super) fn reset(&self) {
        self.collecting.store(false, Ordering::Release);
        self.tx_count.store(0, Ordering::Relaxed);
        self.rx_count.store(0, Ordering::Relaxed);
    }

    pub(super) fn stats(&self) -> FrameCoStats {
        FrameCoStats {
            tx_count: self.tx_count.load(Ordering::Relaxed),
            rx_count: self.rx_count.load(Ordering::Relaxed),
        }
    }

    pub(super) fn stop(mut self) {
        self.stop.store(true, Ordering::Release);
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

impl Drop for FrameCoRunner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
