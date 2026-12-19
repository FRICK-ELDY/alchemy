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
mod tests;
