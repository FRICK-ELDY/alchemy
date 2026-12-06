//! Completion criteria 5, 6 and 7: synthetic streams through the real Opus codec, the jitter
//! buffer and the latency instrument, with the headless backend standing in for devices.

use std::time::Instant;

use alchemy_audio_core::jitter::{JitterConfig, PopOutcome};
use alchemy_audio_core::send::SendConfig;
use alchemy_audio_io::backend::{AudioBackend, BackendKind};
use alchemy_audio_io::codec::EncoderConfig;
use alchemy_audio_io::engine::{VoiceIo, VoiceIoConfig};
use alchemy_audio_io::latency::{LatencyReport, TARGET_LOCAL_LATENCY_MS};
use alchemy_audio_io::null::SimulatedBackend;
use alchemy_audio_io::receive::{FecOutcome, PeerReceiver};
use alchemy_audio_io::send::{SendOutcome, VoiceSender};
use alchemy_audio_io::{backend::DeviceSelector, FRAME_SAMPLES};
use alchemy_protocol::decode_limits::MAX_AUDIO_PAYLOAD_BYTES;

fn speech(k: usize) -> Vec<f32> {
    (0..FRAME_SAMPLES)
        .map(|i| {
            let t = (k * FRAME_SAMPLES + i) as f32 / 48_000.0;
            let env = 0.6 + 0.4 * (2.0 * std::f32::consts::PI * 3.0 * t).sin();
            let f0 = 2.0 * std::f32::consts::PI * 180.0 * t;
            env * 0.45 * (f0.sin() + 0.5 * (2.0 * f0).sin() + 0.25 * (3.0 * f0).sin())
        })
        .collect()
}

fn jitter() -> JitterConfig {
    JitterConfig {
        capacity_frames: 16,
        target_delay_frames: 2,
        max_conceal_consecutive: 3,
        conceal_window_frames: 50,
        conceal_window_max: 10,
        idle_reset_frames: 50,
        ..JitterConfig::default()
    }
}

struct Lcg(u32);
impl Lcg {
    fn next_f32(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }
}

fn open_device() -> (VoiceIo, SimulatedBackend) {
    let dev = SimulatedBackend::new(BackendKind::Cpal);
    let (io, _report) = VoiceIo::open(
        Box::new(dev.clone()),
        DeviceSelector::Default,
        DeviceSelector::Default,
        VoiceIoConfig::default(),
    );
    (io, dev)
}

/// Mic → gate → Opus → lossy "network" → jitter buffer → speaker, 20 ms per step.
/// Returns (pop outcomes, receiver, sender, io).
fn run(
    frames: usize,
    loss: f32,
    seed: u32,
) -> (Vec<PopOutcome>, PeerReceiver, VoiceSender, VoiceIo) {
    let (mut io, dev) = open_device();
    io.approve_transmit().unwrap();
    let mut sender = VoiceSender::new(SendConfig::default(), EncoderConfig::default()).unwrap();
    let mut rx = PeerReceiver::new(jitter()).unwrap();
    let mut rng = Lcg(seed);
    let mut outcomes = Vec::new();
    let mut payload = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
    let mut out = vec![0.0f32; FRAME_SAMPLES];
    let mut deadline_worst = std::time::Duration::ZERO;

    for k in 0..frames {
        dev.with(|b| b.feed_capture(&speech(k)));
        if let Some(SendOutcome::Encoded {
            seq,
            capture_tick,
            len,
            ..
        }) = io
            .process_capture(&mut sender, false, &mut payload)
            .unwrap()
        {
            // The first frames are never dropped (talk-spurt start), the rest by `loss`.
            if k < 5 || rng.next_f32() >= loss {
                let _ = rx.on_packet(capture_tick, seq, &payload[..len]);
            }
        }
        let t0 = Instant::now();
        let o = rx.pop_frame(&mut out);
        deadline_worst = deadline_worst.max(t0.elapsed());
        assert!(out.iter().all(|v| v.is_finite()), "frame {k} not finite");
        outcomes.push(o);
        let l = out.clone();
        io.play_stereo(&l, &l);
        dev.with(|b| b.poll_events(&mut Vec::new()));
    }
    assert!(
        deadline_worst.as_millis() < 20,
        "a pop (incl. PLC / fade) must finish within one 20 ms frame, took {deadline_worst:?}"
    );
    (outcomes, rx, sender, io)
}

#[test]
fn lossless_stream_plays_every_frame_without_concealment() {
    let (outcomes, rx, _s, _io) = run(200, 0.0, 1);
    let frames = outcomes.iter().filter(|o| **o == PopOutcome::Frame).count();
    assert_eq!(frames, 200 - 2, "all frames after the 2-frame pre-roll");
    assert_eq!(rx.jitter_stats().concealed, 0);
    assert_eq!(rx.stats().fec_recovered, 0);
}

#[test]
fn lossy_stream_is_mostly_recovered_by_fec_and_otherwise_bounded() {
    let (outcomes, rx, _s, _io) = run(600, 0.10, 7);
    let st = rx.stats();
    let js = rx.jitter_stats();
    assert!(
        st.fec_recovered >= 10,
        "FEC should recover single losses: {st:?}"
    );
    assert_eq!(
        st.fec_skipped_deadline, 0,
        "packets arrive before the deadline in this model"
    );
    // Concealment only for multi-frame bursts, always within the configured budget.
    let concealed = outcomes
        .iter()
        .filter(|o| **o == PopOutcome::Concealed)
        .count() as u64;
    assert_eq!(concealed, js.concealed);
    let bursts_only = outcomes.len() as u64 / 10;
    assert!(
        concealed <= bursts_only,
        "concealed {concealed} of {}",
        outcomes.len()
    );
    // PLC is bounded: never more than `max_conceal_consecutive` (3) Concealed frames in a row,
    // and once the budget is spent the outcome moves on to fade-out / silence.
    let cfg_max = jitter().max_conceal_consecutive as usize;
    let (mut conceal_run, mut worst) = (0usize, 0usize);
    for o in &outcomes {
        if *o == PopOutcome::Concealed {
            conceal_run += 1;
            worst = worst.max(conceal_run);
        } else {
            conceal_run = 0;
        }
    }
    assert!(worst <= cfg_max, "{worst} consecutive Concealed frames");
    assert!(
        outcomes.contains(&PopOutcome::Concealed),
        "the seeded run must contain at least one unrecoverable loss (else the bound is vacuous)"
    );
}

#[test]
fn dtx_gap_and_long_burst_through_the_real_codec() {
    use alchemy_audio_io::codec::OpusEncoder;
    use PopOutcome::*;
    let mut enc = OpusEncoder::new(EncoderConfig {
        expected_loss_percent: 25,
        ..EncoderConfig::default()
    })
    .unwrap();
    let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
    let mut payloads = Vec::new();
    for k in 0..12usize {
        let n = enc.encode(&speech(k), &mut buf).unwrap();
        payloads.push(buf[..n].to_vec());
    }
    let mut out = vec![0.0; FRAME_SAMPLES];

    // DTX: ticks 3..=5 are silence (the sender skipped them), `seq` stays consecutive.
    let mut rx = PeerReceiver::new(jitter()).unwrap();
    for (i, tick) in [0u64, 1, 2, 6, 7, 8].into_iter().enumerate() {
        let o = rx.on_packet(tick, i as u64, &payloads[i]).unwrap();
        assert_ne!(o.fec, FecOutcome::Recovered);
    }
    let seen: Vec<_> = (0..11).map(|_| rx.pop_frame(&mut out)).collect();
    assert_eq!(
        seen,
        vec![
            Priming, Priming, Frame, Frame, Frame, DtxSilence, DtxSilence, DtxSilence, Frame,
            Frame, Frame
        ]
    );
    assert_eq!(rx.jitter_stats().concealed, 0, "DTX is never concealed");

    // Long burst: ticks 3..=7 lost, tick 8 arrives. PLC for the first three, then fade-out and
    // silence; no FEC for a multi-frame gap.
    let mut rx = PeerReceiver::new(jitter()).unwrap();
    for (i, p) in payloads.iter().enumerate().take(3) {
        rx.on_packet(i as u64, i as u64, p).unwrap();
    }
    let o = rx.on_packet(8, 8, &payloads[8]).unwrap();
    assert_eq!(o.fec, FecOutcome::NotApplicable);
    let seen: Vec<_> = (0..11).map(|_| rx.pop_frame(&mut out)).collect();
    assert_eq!(
        seen,
        vec![
            Priming, Priming, Frame, Frame, Frame, Concealed, Concealed, Concealed, Faded, Silence,
            Frame
        ]
    );
    assert!(out.iter().all(|v| v.is_finite()));
}

#[test]
fn fec_distinguishes_in_time_late_burst_and_dtx_cases() {
    // Directly drive the receiver with the four cases the slice names.
    use alchemy_audio_io::codec::OpusEncoder;
    let mut enc = OpusEncoder::new(EncoderConfig {
        expected_loss_percent: 25,
        ..EncoderConfig::default()
    })
    .unwrap();
    let mut pkts = Vec::new();
    let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
    for k in 0..14u64 {
        let n = enc.encode(&speech(k as usize), &mut buf).unwrap();
        pkts.push((k, k, buf[..n].to_vec()));
    }
    let mut rx = PeerReceiver::new(jitter()).unwrap();
    let feed = |rx: &mut PeerReceiver, i: usize| {
        let (t, s, p) = &pkts[i];
        rx.on_packet(*t, *s, p).map(|o| o.fec)
    };
    // 0,1,2 arrive; 3 lost; 4 arrives in time: FEC recovers 3.
    for i in 0..3 {
        feed(&mut rx, i).unwrap();
    }
    assert_eq!(feed(&mut rx, 4).unwrap(), FecOutcome::Recovered);
    // 5 arrives; 6, 7 lost (burst); 8 arrives: no FEC for a 2-frame gap.
    feed(&mut rx, 5).unwrap();
    assert_eq!(feed(&mut rx, 8).unwrap(), FecOutcome::NotApplicable);
    // Play out to tick 9: frames 0..=5 real, 6/7 concealed, 8 real.
    let mut out = vec![0.0; FRAME_SAMPLES];
    let seen: Vec<_> = (0..11).map(|_| rx.pop_frame(&mut out)).collect();
    use PopOutcome::*;
    assert_eq!(
        seen,
        vec![
            Priming, Priming, Frame, Frame, Frame, Frame, Frame, Frame, Concealed, Concealed, Frame
        ]
    );
    // 9 lost, and 10 arrives only after tick 9 was concealed: FEC is too late and is skipped.
    let _ = rx.pop_frame(&mut out); // tick 9 → concealed
    assert_eq!(
        feed(&mut rx, 10).unwrap(),
        FecOutcome::SkippedDeadlinePassed
    );
    assert_eq!(rx.stats().fec_skipped_deadline, 1);
}

#[test]
fn local_latency_is_measured_and_within_the_60ms_target_on_the_headless_path() {
    let (_outcomes, rx, sender, io) = run(300, 0.0, 3);
    let report = LatencyReport::compose(
        io.io_latency(),
        &sender.encode_timing(),
        &rx.decode_timing(),
    );
    eprintln!("x0150 local latency (headless path, WAN excluded): {report:#?}");
    assert!(sender.encode_timing().count() > 200 && rx.decode_timing().count() > 200);
    assert!(report.encode_avg_ms > 0.0 && report.decode_avg_ms > 0.0);
    assert!(
        report.total_avg_ms <= TARGET_LOCAL_LATENCY_MS && report.within_target(),
        "{report:?}"
    );
}

#[test]
fn mic_test_audio_never_enters_the_send_path_or_report_ring_input() {
    let (mut io, dev) = open_device();
    io.approve_transmit().unwrap();
    io.set_mic_test(true);
    let mut sender = VoiceSender::new(SendConfig::default(), EncoderConfig::default()).unwrap();
    let mut payload = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
    let mut encoded = 0;
    for k in 0..100 {
        dev.with(|b| b.feed_capture(&speech(k)));
        if let Some(SendOutcome::Encoded { .. }) = io
            .process_capture(&mut sender, false, &mut payload)
            .unwrap()
        {
            encoded += 1;
        }
        dev.with(|b| b.poll_events(&mut Vec::new()));
    }
    assert_eq!(encoded, 0);
    assert_eq!(sender.next_seq(), 0);
    assert!(
        io.counters().loopback_frames > 90,
        "the local loopback did play"
    );
}
