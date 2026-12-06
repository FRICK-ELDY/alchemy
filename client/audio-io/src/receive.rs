//! Per-peer receive path: Opus decode → [`JitterBuffer`], with FEC / PLC / DTX distinguished.
//!
//! Playout deadline model (x0150): a missing frame is recovered, in order of preference, by
//! 1. **in-band FEC** — only when the *next* packet arrives before the lost frame's playout tick
//!    has been played out ([`JitterBuffer::next_playout_tick`]), the sequence/tick gap is exactly
//!    one frame, and the recovered frame is still accepted by the jitter buffer. The playout
//!    deadline is never extended for FEC;
//! 2. **bounded PLC** — [`JitterBuffer`] asks the decoder to conceal, limited per
//!    [`JitterConfig::max_conceal_consecutive`] and per rate window;
//! 3. a one-shot **fade-out**, then silence.
//!
//! A tick gap with consecutive `seq` is DTX silence and is never concealed (x0149).
//!
//! # Guarantees
//! - Untrusted payloads are validated by [`OpusDecoder`] before libopus sees them; errors leave the
//!   jitter buffer untouched.
//! - Hot path (`on_packet`, `pop_frame`) allocates nothing after construction.
//! - Concealment and fade-out finish within the frame being popped (no extra latency).
//!
//! # Non-guarantees
//! - **Concealment quality after a late successor.** Frames are decoded on arrival but concealed at
//!   playout, so when a packet after a gap arrives before the gap is played, PLC extrapolates from
//!   the newest decoded frame rather than the one before the gap (bounded, finite, but audibly
//!   imperfect).
//! - **Reordering across the decoder.** libopus must see packets in stream order, so a packet whose
//!   `seq` is not greater than the last decoded one is dropped as [`ReceiveError::OutOfOrder`]
//!   (its audio may still be recovered by FEC from its successor). The jitter buffer reorders
//!   *decoded* frames only.
//! - Authentication (done upstream) and mixing / spatialization.

use std::time::Instant;

use alchemy_audio_core::jitter::{
    ConcealSource, JitterBuffer, JitterConfig, JitterConfigError, JitterStats, PopOutcome,
    PushOutcome, MAX_TICK,
};

use crate::codec::OpusDecoder;
use crate::error::CodecError;
use crate::latency::DurationStat;
use crate::FRAME_SAMPLES;

/// What happened to the frame before the received one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FecOutcome {
    /// No loss immediately before this packet (or the gap is not recoverable by FEC).
    NotApplicable,
    /// The lost frame was recovered and queued.
    Recovered,
    /// A frame was lost but its tick was already played out (concealed); FEC is not attempted.
    SkippedDeadlinePassed,
    /// Decoded, but the jitter buffer no longer accepts that tick.
    TooLate,
    /// The packet carries no in-band redundancy (no LBRR): the gap is left to bounded PLC / fade.
    SkippedNoRedundancy,
    /// The FEC decode failed (the main frame is still decoded).
    Failed(CodecError),
}

/// Result of accepting one packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacketOutcome {
    /// Jitter buffer outcome of the packet's own frame.
    pub main: PushOutcome,
    pub fec: FecOutcome,
}

/// Why a packet was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiveError {
    /// `seq` or `capture_tick` does not advance past the last decoded packet.
    OutOfOrder,
    /// `capture_tick` exceeds the jitter buffer's accepted range.
    TickOutOfRange,
    Codec(CodecError),
}

impl std::fmt::Display for ReceiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutOfOrder => f.write_str("packet is not newer than the last decoded one"),
            Self::TickOutOfRange => f.write_str("capture_tick out of range"),
            Self::Codec(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ReceiveError {}

/// Counters for diagnostics and tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReceiveStats {
    pub decoded: u64,
    pub fec_recovered: u64,
    pub fec_skipped_deadline: u64,
    pub fec_too_late: u64,
    pub fec_no_redundancy: u64,
    pub rejected_out_of_order: u64,
    pub rejected_codec: u64,
}

struct Plc<'a> {
    decoder: &'a mut OpusDecoder,
}

impl ConcealSource for Plc<'_> {
    fn conceal(&mut self, out: &mut [f32]) -> bool {
        self.decoder.conceal(out).is_ok()
    }
}

/// Receive state for one remote stream `(room, epoch, sender, session_pub)`. Create a new one
/// (or [`reset`](Self::reset)) whenever that tuple changes.
#[derive(Debug)]
pub struct PeerReceiver {
    decoder: OpusDecoder,
    jitter: JitterBuffer,
    scratch: Vec<f32>,
    fec_scratch: Vec<f32>,
    last: Option<(u64, u64)>,
    stats: ReceiveStats,
    decode_timing: DurationStat,
}

impl PeerReceiver {
    /// `cfg.frame_len` is forced to [`FRAME_SAMPLES`].
    pub fn new(mut cfg: JitterConfig) -> Result<Self, ReceiverInitError> {
        cfg.frame_len = FRAME_SAMPLES;
        Ok(Self {
            decoder: OpusDecoder::new().map_err(ReceiverInitError::Codec)?,
            jitter: JitterBuffer::new(cfg).map_err(ReceiverInitError::Jitter)?,
            scratch: vec![0.0; FRAME_SAMPLES],
            fec_scratch: vec![0.0; FRAME_SAMPLES],
            last: None,
            stats: ReceiveStats::default(),
            decode_timing: DurationStat::default(),
        })
    }

    pub fn stats(&self) -> ReceiveStats {
        self.stats
    }

    pub fn jitter_stats(&self) -> JitterStats {
        self.jitter.stats()
    }

    /// Wall time spent in Opus decode (normal and FEC decodes), for the latency instrument.
    pub fn decode_timing(&self) -> DurationStat {
        self.decode_timing
    }

    pub fn buffered_frames(&self) -> usize {
        self.jitter.buffered_frames()
    }

    /// Forget the stream entirely (peer left, key switched): audio, ordering state and decoder
    /// history. Use [`flush`](Self::flush) to drop audio of a stream that continues.
    pub fn reset(&mut self) -> Result<(), CodecError> {
        self.decoder.reset()?;
        self.jitter.clear();
        self.last = None;
        Ok(())
    }

    /// Drop queued audio (mute / block) but keep rejecting already-played ticks.
    ///
    /// Also forgets the packet lineage and the decoder history, so audio that was deliberately
    /// dropped (e.g. packets not delivered while muted) can never be resurrected afterwards by
    /// FEC (which would recover "the frame before" the first packet after the gap) or leak into
    /// concealment.
    pub fn flush(&mut self) -> Result<(), CodecError> {
        self.jitter.flush();
        self.last = None;
        self.decoder.reset()
    }

    /// Accept one verified, decrypted packet.
    ///
    /// All-or-nothing: when the packet is rejected, the jitter buffer and ordering state are
    /// untouched (the decoder may have advanced, which only affects concealment quality).
    pub fn on_packet(
        &mut self,
        capture_tick: u64,
        seq: u64,
        payload: &[u8],
    ) -> Result<PacketOutcome, ReceiveError> {
        if capture_tick > MAX_TICK {
            return Err(ReceiveError::TickOutOfRange);
        }
        let last = self.last;
        if let Some((last_seq, last_tick)) = last {
            if seq <= last_seq || capture_tick <= last_tick {
                self.stats.rejected_out_of_order += 1;
                return Err(ReceiveError::OutOfOrder);
            }
        }
        if let Err(e) = OpusDecoder::validate_payload(payload) {
            self.stats.rejected_codec += 1;
            return Err(ReceiveError::Codec(e));
        }

        // libopus needs the FEC decode *before* the decode of the same packet, so the recovered
        // frame is decoded first into its own buffer and only queued once the main frame decoded.
        let fec = self.decode_fec_frame(last, capture_tick, seq, payload);

        let t0 = Instant::now();
        let decoded = self.decoder.decode(payload, &mut self.scratch);
        self.decode_timing.record(t0.elapsed());
        if let Err(e) = decoded {
            self.stats.rejected_codec += 1;
            return Err(ReceiveError::Codec(e));
        }
        self.stats.decoded += 1;
        self.last = Some((seq, capture_tick));

        let fec = match fec {
            Ok(()) => match self
                .jitter
                .push(capture_tick - 1, seq - 1, &self.fec_scratch)
            {
                PushOutcome::Accepted => {
                    self.stats.fec_recovered += 1;
                    FecOutcome::Recovered
                }
                _ => {
                    self.stats.fec_too_late += 1;
                    FecOutcome::TooLate
                }
            },
            Err(outcome) => {
                match outcome {
                    FecOutcome::SkippedDeadlinePassed => self.stats.fec_skipped_deadline += 1,
                    FecOutcome::SkippedNoRedundancy => self.stats.fec_no_redundancy += 1,
                    _ => {}
                }
                outcome
            }
        };
        let main = self.jitter.push(capture_tick, seq, &self.scratch);
        Ok(PacketOutcome { main, fec })
    }

    /// `Ok(())` when `fec_scratch` holds the recovered frame for `tick - 1`; otherwise the
    /// outcome explaining why nothing was recovered.
    fn decode_fec_frame(
        &mut self,
        last: Option<(u64, u64)>,
        tick: u64,
        seq: u64,
        payload: &[u8],
    ) -> Result<(), FecOutcome> {
        let Some((last_seq, last_tick)) = last else {
            return Err(FecOutcome::NotApplicable);
        };
        // Exactly one packet lost, directly before this one, with no DTX gap in between:
        // only then does the LBRR data of this packet belong to tick - 1 / seq - 1.
        if last_seq.checked_add(2) != Some(seq) || last_tick.checked_add(2) != Some(tick) {
            return Err(FecOutcome::NotApplicable);
        }
        let fec_tick = tick - 1;
        // Idle: the jitter buffer has no cursor, only the stale-tick floor. Active: the lost
        // frame's tick must not have been played out yet.
        let passed = if self.jitter.is_idle() {
            fec_tick < self.jitter.floor_tick()
        } else {
            fec_tick < self.jitter.next_playout_tick()
        };
        if passed {
            return Err(FecOutcome::SkippedDeadlinePassed);
        }
        let t0 = Instant::now();
        let res = self.decoder.decode_fec(payload, &mut self.fec_scratch);
        self.decode_timing.record(t0.elapsed());
        match res {
            Ok(()) => Ok(()),
            // No LBRR in this packet: leave the gap to the jitter buffer's bounded PLC / fade.
            Err(CodecError::NoInbandFec) => Err(FecOutcome::SkippedNoRedundancy),
            Err(e) => Err(FecOutcome::Failed(e)),
        }
    }
    /// Produce the next 20 ms mono frame (`out.len() == 960`), concealing via Opus PLC.
    pub fn pop_frame(&mut self, out: &mut [f32]) -> PopOutcome {
        let mut plc = Plc {
            decoder: &mut self.decoder,
        };
        self.jitter.pop_into(out, &mut plc)
    }
}

/// [`PeerReceiver::new`] failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiverInitError {
    Codec(CodecError),
    Jitter(JitterConfigError),
}

impl std::fmt::Display for ReceiverInitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Codec(e) => e.fmt(f),
            Self::Jitter(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ReceiverInitError {}

#[cfg(test)]
mod tests {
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
}
