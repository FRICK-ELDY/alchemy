use super::*;
use crate::codec::test_signal::voiced_frame;
use crate::codec::{EncoderConfig, OpusEncoder};
use alchemy_protocol::decode_limits::MAX_AUDIO_PAYLOAD_BYTES;

/// A synthetic sender: ticks advance every frame, `seq` only for encoded frames.
struct Stream {
    enc: OpusEncoder,
    tick: u64,
    seq: u64,
    frame: usize,
}

struct Pkt {
    tick: u64,
    seq: u64,
    payload: Vec<u8>,
}

impl Stream {
    fn new() -> Self {
        Self::with_loss(25)
    }

    fn with_loss(expected_loss_percent: u8) -> Self {
        Self {
            enc: OpusEncoder::new(EncoderConfig {
                expected_loss_percent,
                ..EncoderConfig::default()
            })
            .unwrap(),
            tick: 0,
            seq: 0,
            frame: 0,
        }
    }

    fn next(&mut self) -> Pkt {
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        let n = self
            .enc
            .encode(&voiced_frame(self.frame), &mut buf)
            .unwrap();
        let p = Pkt {
            tick: self.tick,
            seq: self.seq,
            payload: buf[..n].to_vec(),
        };
        self.tick += 1;
        self.seq += 1;
        self.frame += 1;
        p
    }

    /// Silence for `n` ticks: ticks advance, `seq` does not (DTX).
    fn dtx(&mut self, n: u64) {
        self.tick += n;
    }
}

fn cfg() -> JitterConfig {
    JitterConfig {
        capacity_frames: 16,
        target_delay_frames: 2,
        max_conceal_consecutive: 2,
        conceal_window_frames: 50,
        conceal_window_max: 10,
        idle_reset_frames: 50,
        ..JitterConfig::default()
    }
}

fn rx() -> PeerReceiver {
    PeerReceiver::new(cfg()).unwrap()
}

fn feed(r: &mut PeerReceiver, p: &Pkt) -> PacketOutcome {
    r.on_packet(p.tick, p.seq, &p.payload).unwrap()
}

fn pop(r: &mut PeerReceiver) -> (PopOutcome, Vec<f32>) {
    let mut out = vec![9.0; FRAME_SAMPLES];
    let o = r.pop_frame(&mut out);
    (o, out)
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

#[test]
fn in_order_stream_plays_every_frame() {
    let mut s = Stream::new();
    let mut r = rx();
    for _ in 0..6 {
        let p = s.next();
        assert_eq!(feed(&mut r, &p).fec, FecOutcome::NotApplicable);
    }
    assert_eq!(pop(&mut r).0, PopOutcome::Priming);
    assert_eq!(pop(&mut r).0, PopOutcome::Priming);
    for _ in 0..6 {
        let (o, out) = pop(&mut r);
        assert_eq!(o, PopOutcome::Frame);
        assert!(out.iter().all(|v| v.is_finite()));
    }
    assert!(r.decode_timing().count() >= 6);
}

#[test]
fn single_loss_is_recovered_by_fec_when_next_packet_is_in_time() {
    let mut s = Stream::new();
    let mut r = rx();
    let mut pkts: Vec<Pkt> = (0..8).map(|_| s.next()).collect();
    let lost = pkts.remove(4);
    for p in &pkts {
        let o = feed(&mut r, p);
        if p.tick == lost.tick + 1 {
            assert_eq!(o.fec, FecOutcome::Recovered);
        }
    }
    assert_eq!(r.stats().fec_recovered, 1);
    pop(&mut r);
    pop(&mut r);
    for tick in 0..8 {
        let (o, out) = pop(&mut r);
        assert_eq!(
            o,
            PopOutcome::Frame,
            "tick {tick} must be real audio, not PLC"
        );
        if tick == lost.tick {
            assert!(rms(&out) > 0.01, "FEC frame carries signal");
        }
    }
    assert_eq!(r.jitter_stats().concealed, 0);
}

#[test]
fn single_loss_with_late_next_packet_is_concealed_and_fec_is_skipped() {
    let mut s = Stream::new();
    let mut r = rx();
    let pkts: Vec<Pkt> = (0..8).map(|_| s.next()).collect();
    for p in &pkts[..4] {
        feed(&mut r, p);
    }
    pop(&mut r);
    pop(&mut r);
    for _ in 0..4 {
        assert_eq!(pop(&mut r).0, PopOutcome::Frame);
    }
    // Tick 4 (packet lost) is due now: nothing buffered → PLC.
    let (o, out) = pop(&mut r);
    assert_eq!(o, PopOutcome::Concealed);
    assert!(out.iter().all(|v| v.is_finite()));
    // The packet after the lost one arrives only now: its tick-1 deadline has passed.
    let o = feed(&mut r, &pkts[5]);
    assert_eq!(o.fec, FecOutcome::SkippedDeadlinePassed);
    assert_eq!(o.main, PushOutcome::Accepted);
    assert_eq!(pop(&mut r).0, PopOutcome::Frame);
    assert_eq!(r.stats().fec_recovered, 0);
    assert_eq!(r.stats().fec_skipped_deadline, 1);
}

#[test]
fn single_loss_without_lbrr_is_concealed_not_passed_off_as_recovered() {
    // Loss 0% => the encoder emits no redundancy: libopus would run PLC for decode_fec and
    // the jitter buffer's conceal budget / fade would be bypassed.
    let mut s = Stream::with_loss(0);
    let mut r = rx();
    let mut pkts: Vec<Pkt> = (0..8).map(|_| s.next()).collect();
    let lost = pkts.remove(4);
    for p in &pkts {
        let o = feed(&mut r, p);
        if p.tick == lost.tick + 1 {
            assert_eq!(o.fec, FecOutcome::SkippedNoRedundancy);
        }
    }
    assert_eq!(r.stats().fec_recovered, 0);
    assert_eq!(r.stats().fec_no_redundancy, 1);
    pop(&mut r);
    pop(&mut r);
    let seen: Vec<_> = (0..8).map(|_| pop(&mut r).0).collect();
    assert_eq!(seen[lost.tick as usize], PopOutcome::Concealed);
    assert_eq!(r.jitter_stats().concealed, 1);
}

#[test]
fn fec_deadline_is_enforced_while_the_jitter_buffer_is_idle() {
    let mut s = Stream::new();
    let mut r = rx();
    let p: Vec<Pkt> = (0..4).map(|_| s.next()).collect();
    feed(&mut r, &p[0]);
    feed(&mut r, &p[1]);
    // Let the stream play out and the buffer go idle (fade, silence, idle reset).
    for _ in 0..200 {
        pop(&mut r);
    }
    // p[2] was lost; p[3] arrives long after tick 2 was due: its LBRR is not recovered
    // into a frame the jitter buffer would reject anyway.
    let o = feed(&mut r, &p[3]);
    assert_eq!(o.fec, FecOutcome::SkippedDeadlinePassed);
    assert_eq!(r.stats().fec_recovered, 0);
}

#[test]
fn flush_forgets_lineage_so_fec_cannot_resurrect_dropped_audio() {
    let mut s = Stream::new();
    let mut r = rx();
    let p: Vec<Pkt> = (0..6).map(|_| s.next()).collect();
    for q in &p[..3] {
        feed(&mut r, q);
    }
    // Mute: p[3] is never delivered; flush on mute. After unmute p[4] arrives with a
    // seq / tick gap of 2 from p[2] and carries LBRR for p[3] - which must stay dropped.
    r.flush().unwrap();
    let o = feed(&mut r, &p[4]);
    assert_eq!(o.fec, FecOutcome::NotApplicable);
    assert_eq!(r.stats().fec_recovered, 0);
    assert_eq!(r.buffered_frames(), 1);
}

#[test]
fn rejected_packet_does_not_queue_a_recovered_frame() {
    // Packet after a 1-packet gap whose payload is structurally invalid: nothing is queued
    // and the ordering state is untouched.
    let mut s = Stream::new();
    let mut r = rx();
    let p: Vec<Pkt> = (0..4).map(|_| s.next()).collect();
    feed(&mut r, &p[0]);
    let before = r.buffered_frames();
    assert!(r.on_packet(2, 2, &[0x03, 0x02, 0x00, 0x00]).is_err());
    assert_eq!(r.buffered_frames(), before);
    assert_eq!(r.stats().fec_recovered, 0);
    // The real packet 2 is still accepted, with FEC for tick 1 available.
    assert_eq!(feed(&mut r, &p[2]).fec, FecOutcome::Recovered);
}
#[test]
fn consecutive_loss_uses_bounded_plc_then_fade_then_silence() {
    let mut s = Stream::new();
    let mut r = rx();
    let pkts: Vec<Pkt> = (0..12).map(|_| s.next()).collect();
    for p in &pkts[..3] {
        feed(&mut r, p);
    }
    // Frames 3..=6 lost; frame 7 arrives after the gap (seq gap of 5: no FEC).
    let o = feed(&mut r, &pkts[7]);
    assert_eq!(o.fec, FecOutcome::NotApplicable);
    pop(&mut r);
    pop(&mut r);
    let mut seen = Vec::new();
    for _ in 0..8 {
        seen.push(pop(&mut r).0);
    }
    use PopOutcome::*;
    assert_eq!(
        seen,
        vec![Frame, Frame, Frame, Concealed, Concealed, Faded, Silence, Frame]
    );
}

#[test]
fn dtx_gap_with_consecutive_seq_is_silence_not_concealment() {
    let mut s = Stream::new();
    let mut r = rx();
    let a: Vec<Pkt> = (0..3).map(|_| s.next()).collect();
    s.dtx(3);
    let b: Vec<Pkt> = (0..3).map(|_| s.next()).collect();
    for p in a.iter().chain(&b) {
        let o = feed(&mut r, p);
        assert_ne!(o.fec, FecOutcome::Recovered);
    }
    pop(&mut r);
    pop(&mut r);
    use PopOutcome::*;
    let seen: Vec<_> = (0..9).map(|_| pop(&mut r).0).collect();
    assert_eq!(
        seen,
        vec![Frame, Frame, Frame, DtxSilence, DtxSilence, DtxSilence, Frame, Frame, Frame]
    );
    assert_eq!(r.jitter_stats().concealed, 0);
}

#[test]
fn loss_across_a_dtx_gap_does_not_use_fec() {
    // seq gap of 2 but tick gap of 5: the redundancy belongs to a frame we cannot place.
    let mut s = Stream::new();
    let mut r = rx();
    let p0 = s.next();
    let _lost = s.next();
    s.dtx(3);
    let p3 = s.next();
    feed(&mut r, &p0);
    assert_eq!(feed(&mut r, &p3).fec, FecOutcome::NotApplicable);
}

#[test]
fn out_of_order_and_duplicate_packets_are_rejected_without_state_damage() {
    let mut s = Stream::new();
    let mut r = rx();
    let p: Vec<Pkt> = (0..4).map(|_| s.next()).collect();
    feed(&mut r, &p[0]);
    feed(&mut r, &p[2]);
    assert_eq!(
        r.on_packet(p[1].tick, p[1].seq, &p[1].payload).unwrap_err(),
        ReceiveError::OutOfOrder
    );
    assert_eq!(
        r.on_packet(p[2].tick, p[2].seq, &p[2].payload).unwrap_err(),
        ReceiveError::OutOfOrder
    );
    assert_eq!(r.stats().rejected_out_of_order, 2);
    // Stream continues normally.
    feed(&mut r, &p[3]);
}

#[test]
fn hostile_payloads_are_errors_and_leave_the_buffer_untouched() {
    let mut r = rx();
    assert_eq!(
        r.on_packet(0, 0, &[]).unwrap_err(),
        ReceiveError::Codec(CodecError::EmptyPayload)
    );
    assert!(matches!(
        r.on_packet(1, 1, &[0xFF; 5]).unwrap_err(),
        ReceiveError::Codec(_)
    ));
    assert_eq!(
        r.on_packet(MAX_TICK + 1, 2, &[0x08]).unwrap_err(),
        ReceiveError::TickOutOfRange
    );
    assert_eq!(r.buffered_frames(), 0);
    assert_eq!(r.stats().decoded, 0);
    // A rejected packet does not advance ordering state: a good one is still accepted.
    let mut s = Stream::new();
    let p = s.next();
    assert_eq!(feed(&mut r, &p).main, PushOutcome::Accepted);
}

#[test]
fn reset_forgets_the_stream_so_a_new_key_may_restart_at_any_tick() {
    let mut s = Stream::new();
    let mut r = rx();
    for _ in 0..3 {
        let p = s.next();
        feed(&mut r, &p);
    }
    r.reset().unwrap();
    let mut s2 = Stream::new();
    let p = s2.next();
    assert_eq!(feed(&mut r, &p).main, PushOutcome::Accepted);
}

#[test]
fn concealment_and_fade_complete_inside_each_popped_frame() {
    // Every pop returns exactly one finite 960-sample frame: no extra latency is added.
    let mut s = Stream::new();
    let mut r = rx();
    for _ in 0..4 {
        let p = s.next();
        feed(&mut r, &p);
    }
    for _ in 0..20 {
        let (_, out) = pop(&mut r);
        assert_eq!(out.len(), FRAME_SAMPLES);
        assert!(out.iter().all(|v| v.is_finite()));
    }
}
