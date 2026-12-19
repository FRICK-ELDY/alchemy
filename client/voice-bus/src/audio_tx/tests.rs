use super::*;
use std::sync::Arc;

use alchemy_audio_io::FRAME_SAMPLES;

use crate::test_support::{speech, MockEnv, EPOCH, LOCAL_SUB, ROOM, ROOM_KEY};
use alchemy_audio_io::backend::{BackendKind, DeviceSelector};
use alchemy_audio_io::engine::VoiceIoConfig;
use alchemy_audio_io::null::SimulatedBackend;
use alchemy_protocol::audio_wire::{
    open_audio_envelope_into, parse_session_pub, verify_audio_checkpoint,
    verify_audio_frame_view_with, AudioEnvelopeKind,
};
use alchemy_protocol::decode_limits::{
    decode_audio_checkpoint_checked, decode_audio_frame_view_checked,
};
use alchemy_protocol::wire_crypto::PUBLIC_KEY_LENGTH;

#[derive(Default)]
struct VecSink {
    puts: Vec<Vec<u8>>,
    closed: bool,
    /// Next `put` returns [`SinkError::Failed`] once (Relay loss under test).
    fail_next: bool,
}

impl AudioSink for VecSink {
    fn put(&mut self, envelope: &[u8]) -> Result<(), SinkError> {
        if self.closed {
            return Err(SinkError::Closed);
        }
        if self.fail_next {
            self.fail_next = false;
            return Err(SinkError::Failed);
        }
        self.puts.push(envelope.to_vec());
        Ok(())
    }
}

/// What one published envelope turned out to be.
#[derive(Debug, PartialEq, Eq)]
enum Sent {
    Frame { seq: u64 },
    Checkpoint { start: u64, end: u64, count: u32 },
}

struct Rig {
    env: Arc<MockEnv>,
    io: VoiceIo,
    dev: SimulatedBackend,
    tx: TxPath,
    sink: VecSink,
    t0: Instant,
    k: usize,
}

impl Rig {
    fn new() -> Self {
        let dev = SimulatedBackend::new(BackendKind::Cpal);
        let (io, _report) = VoiceIo::open(
            Box::new(dev.clone()),
            DeviceSelector::Default,
            DeviceSelector::Default,
            VoiceIoConfig::default(),
        );
        Self {
            env: MockEnv::new(),
            io,
            dev,
            tx: TxPath::new().expect("tx"),
            sink: VecSink::default(),
            t0: Instant::now(),
            k: 0,
        }
    }

    /// Mic unmuted and transmit gate approved (what the UI does on an explicit unmute).
    fn go_live(&mut self) {
        self.env.control().set_mic_muted(false);
        self.io.approve_transmit().expect("approve");
    }

    /// `n` ticks; `speaking` selects speech vs digital silence on the mic.
    fn run(&mut self, n: usize, speaking: bool) -> TxStep {
        let mut last = TxStep::Continue;
        for _ in 0..n {
            let pcm = if speaking {
                speech(self.k)
            } else {
                vec![0.0; FRAME_SAMPLES]
            };
            self.dev.with(|b| b.feed_capture(&pcm));
            let now = self.t0 + Duration::from_millis(20) * self.k as u32;
            last = self.tx.step(&mut self.io, &*self.env, &mut self.sink, now);
            self.k += 1;
            if matches!(last, TxStep::Closed | TxStep::RelayLost) {
                break;
            }
        }
        last
    }

    /// Open, decode and verify every published envelope.
    fn sent(&self) -> Vec<Sent> {
        let pubkey: [u8; PUBLIC_KEY_LENGTH] = self.env.signer.verifying_key().to_bytes();
        let vk = parse_session_pub(&pubkey).expect("pub");
        let ctx = AudioStreamCtx {
            room_id: ROOM,
            sender_sub: LOCAL_SUB,
            session_pub: &pubkey,
            epoch: EPOCH,
        };
        let mut buf = Vec::new();
        self.sink
            .puts
            .iter()
            .map(|e| {
                let (kind, epoch) =
                    open_audio_envelope_into(&ROOM_KEY, EPOCH, None, ROOM, e, &mut buf)
                        .expect("sealed with the live key");
                assert_eq!(epoch, EPOCH);
                match kind {
                    AudioEnvelopeKind::Frame => {
                        let v = decode_audio_frame_view_checked(&buf).expect("decode");
                        verify_audio_frame_view_with(&vk, &ctx, &v).expect("signature");
                        Sent::Frame { seq: v.seq }
                    }
                    AudioEnvelopeKind::Checkpoint => {
                        let c = decode_audio_checkpoint_checked(&buf).expect("decode");
                        verify_audio_checkpoint(&ctx, &c).expect("signature");
                        Sent::Checkpoint {
                            start: c.start_seq,
                            end: c.end_seq,
                            count: c.frame_count,
                        }
                    }
                }
            })
            .collect()
    }
}

fn frames(sent: &[Sent]) -> Vec<u64> {
    sent.iter()
        .filter_map(|s| match s {
            Sent::Frame { seq } => Some(*seq),
            _ => None,
        })
        .collect()
}

#[test]
fn muted_microphone_sends_nothing_by_default() {
    let mut rig = Rig::new();
    assert!(rig.env.control().mic_muted());
    rig.io.approve_transmit().expect("approve");
    rig.run(40, true);
    assert!(rig.sink.puts.is_empty());
}

#[test]
fn closed_transmit_gate_sends_nothing_even_when_unmuted() {
    let mut rig = Rig::new();
    rig.env.control().set_mic_muted(false);
    rig.run(40, true);
    assert!(rig.sink.puts.is_empty(), "gate stays closed until approval");
}

#[test]
fn live_speech_is_signed_sealed_and_verifiable() {
    let mut rig = Rig::new();
    rig.go_live();
    rig.run(60, true);
    let sent = rig.sent();
    let seqs = frames(&sent);
    assert!(seqs.len() >= 50, "speech must be sent, got {}", seqs.len());
    assert!(
        seqs.windows(2).all(|w| w[1] == w[0] + 1),
        "seq is consecutive for sent frames"
    );
    let stats = rig.tx.take_stats();
    assert_eq!(stats.frames_sent as usize, seqs.len());
    assert_eq!(
        rig.env.ring_frames(),
        seqs.len(),
        "sent frames mirror into the report ring"
    );
}

#[test]
fn silence_is_not_sent_and_seq_only_counts_sent_frames() {
    let mut rig = Rig::new();
    rig.go_live();
    rig.run(25, true);
    rig.run(80, false);
    let seqs = frames(&rig.sent());
    assert!(!seqs.is_empty());
    assert!(
        seqs.len() < 60,
        "DTX must suppress most silence, sent {}",
        seqs.len()
    );
    assert_eq!(seqs[0], 0);
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1));
    assert!(rig.tx.take_stats().dtx_frames > 0);
}

#[test]
fn checkpoint_closes_after_a_second_over_exactly_the_sent_span() {
    let mut rig = Rig::new();
    rig.go_live();
    rig.run(130, true);
    let sent = rig.sent();
    let ckpts: Vec<_> = sent
        .iter()
        .filter(|s| matches!(s, Sent::Checkpoint { .. }))
        .collect();
    assert!(!ckpts.is_empty(), "a checkpoint per ~second");
    let Sent::Checkpoint { start, end, count } = ckpts[0] else {
        unreachable!()
    };
    assert_eq!(*end - *start + 1, u64::from(*count));
    let seqs = frames(&sent);
    assert!(seqs.contains(start) && seqs.contains(end));
    assert!(*count <= CHECKPOINT_MAX_FRAMES);
}

#[test]
fn muting_stops_publication_immediately() {
    let mut rig = Rig::new();
    rig.go_live();
    rig.run(30, true);
    let frames_before = frames(&rig.sent()).len();
    assert!(frames_before > 0);
    rig.env.control().set_mic_muted(true);
    rig.run(30, true);
    // Only the open span's checkpoint may still go out; no new audio frame does.
    assert_eq!(frames(&rig.sent()).len(), frames_before);
}

#[test]
fn unarmed_voice_publishes_nothing() {
    let mut rig = Rig::new();
    rig.go_live();
    rig.env.set_armed(false);
    rig.run(40, true);
    assert!(rig.sink.puts.is_empty());
}

#[test]
fn generation_change_starts_a_fresh_stream() {
    let mut rig = Rig::new();
    rig.go_live();
    rig.run(30, true);
    let n_before = rig.sink.puts.len();
    assert!(n_before > 0);
    rig.env.bump_generation();
    rig.run(30, true);
    let sent = rig.sent();
    let seqs_after = frames(&sent[n_before..]);
    assert!(
        !seqs_after.is_empty(),
        "voice resumes under the new generation"
    );
    assert_eq!(seqs_after[0], 0, "new stream identity restarts at seq 0");
    // No checkpoint may bridge the generation switch.
    for s in &sent[n_before..] {
        if let Sent::Checkpoint { start, .. } = s {
            assert_eq!(*start, 0);
        }
    }
}

#[test]
fn closed_transport_stops_the_voice_loop() {
    let mut rig = Rig::new();
    rig.go_live();
    rig.sink.closed = true;
    assert_eq!(rig.run(30, true), TxStep::Closed);
}

#[test]
fn live_put_failure_mutes_and_does_not_resume_without_reapprove() {
    // x0154 Phase 2b: a Failed put while live must mute; voice_tick then closes the gate.
    // After the sink recovers, nothing is sent until an explicit unmute + approve.
    use alchemy_audio_io::gate::BlockReason;

    let mut rig = Rig::new();
    rig.go_live();
    assert_eq!(rig.run(20, true), TxStep::Continue);
    let before = frames(&rig.sent()).len();
    assert!(before > 0);

    // Leave a pending approve so on_relay_lost must clear it (not only mute).
    rig.env.control().request_transmit_approval();
    assert!(rig.env.control().transmit_approval_pending());

    rig.sink.fail_next = true;
    assert_eq!(rig.run(5, true), TxStep::RelayLost);
    assert!(
        rig.env.control().mic_muted(),
        "Relay loss must mute the mic"
    );
    assert!(
        !rig.env.control().transmit_approval_pending(),
        "pending approval must be cleared"
    );
    // Same as `voice_tick` on `TxStep::RelayLost` (production closes the gate there).
    rig.io.revoke_transmit(BlockReason::RelayLost);

    // Sink is healthy again (reconnect), but the mic stays muted → no new frames.
    assert_eq!(rig.run(30, true), TxStep::Continue);
    assert_eq!(frames(&rig.sent()).len(), before);

    // Unmute alone is not enough while the gate stays closed.
    rig.env.control().set_mic_muted(false);
    assert_eq!(rig.run(20, true), TxStep::Continue);
    assert_eq!(
        frames(&rig.sent()).len(),
        before,
        "unmute without approve must not send"
    );

    rig.io.approve_transmit().expect("re-approve");
    assert_eq!(rig.run(20, true), TxStep::Continue);
    assert!(
        frames(&rig.sent()).len() > before,
        "explicit re-approve resumes send"
    );
}
