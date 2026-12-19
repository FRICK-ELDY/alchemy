//! Opus encoder / decoder for the voice path: 48 kHz mono, 20 ms (960-sample) frames.
//!
//! # Guarantees
//! - Every input is validated **before** reaching libopus: PCM length and finiteness on encode;
//!   non-empty, size-bounded ([`MAX_AUDIO_PAYLOAD_BYTES`]) payload that is exactly one 20 ms Opus
//!   frame on decode. Malformed or corrupt payloads return `Err`, never panic, and never run
//!   unbounded work.
//! - Encode / decode / FEC / PLC write into caller-provided buffers: no per-frame allocation
//!   in this module (libopus allocates only at construction).
//! - The encoder is configured for voice: VBR, in-band FEC on, DTX **off** (silence is skipped by
//!   [`alchemy_audio_core::send`] before encoding, so Opus-internal DTX would double-handle it).
//! - Decoder output is made finite (`NaN` / `Inf` → 0) before it is returned.
//!
//! # Non-guarantees
//! - Bit-exact output across libopus versions or platforms.
//! - FEC quality: [`OpusDecoder::decode_fec`] only runs when the packet really carries LBRR data
//!   ([`OpusDecoder::has_inband_fec`]); otherwise it returns `NoInbandFec` rather than letting
//!   libopus pass off concealment as recovery.
//! - Authentication of the payload (done by the wire layer before decode).

use alchemy_protocol::decode_limits::MAX_AUDIO_PAYLOAD_BYTES;
use opus::{Application, Bitrate, Channels, Decoder, Encoder};

use crate::error::CodecError;
use crate::{FRAME_SAMPLES, SAMPLE_RATE};

/// Default voice bitrate (the wire contract sizes overhead for 24 kbps, 20 ms frames).
pub const DEFAULT_BITRATE_BPS: i32 = 24_000;

/// Encoder tuning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncoderConfig {
    /// Target bitrate in bits per second (clamped to libopus' accepted range by libopus).
    pub bitrate_bps: i32,
    /// Expected packet loss (`0..=100`), steers how much in-band FEC the encoder spends.
    pub expected_loss_percent: u8,
    /// libopus complexity `0..=10`.
    pub complexity: u8,
}

impl Default for EncoderConfig {
    fn default() -> Self {
        Self {
            bitrate_bps: DEFAULT_BITRATE_BPS,
            expected_loss_percent: 10,
            complexity: 5,
        }
    }
}

/// One 20 ms mono Opus encoder.
pub struct OpusEncoder {
    inner: Encoder,
}

impl std::fmt::Debug for OpusEncoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpusEncoder")
    }
}

impl OpusEncoder {
    pub fn new(cfg: EncoderConfig) -> Result<Self, CodecError> {
        let mut inner = Encoder::new(SAMPLE_RATE, Channels::Mono, Application::Voip)?;
        inner.set_bitrate(Bitrate::Bits(cfg.bitrate_bps))?;
        inner.set_vbr(true)?;
        inner.set_inband_fec(true)?;
        inner.set_dtx(false)?;
        inner.set_packet_loss_perc(i32::from(cfg.expected_loss_percent.min(100)))?;
        inner.set_complexity(i32::from(cfg.complexity.min(10)))?;
        Ok(Self { inner })
    }

    /// Encoder look-ahead in samples at 48 kHz (algorithmic delay beyond the 20 ms frame).
    pub fn lookahead_samples(&mut self) -> Result<u32, CodecError> {
        Ok(self.inner.get_lookahead()?.max(0) as u32)
    }

    /// Encode one 20 ms frame. `out` should be at most [`MAX_AUDIO_PAYLOAD_BYTES`] long (a longer
    /// slice is truncated to that limit). Returns the payload length.
    pub fn encode(&mut self, pcm: &[f32], out: &mut [u8]) -> Result<usize, CodecError> {
        if pcm.len() != FRAME_SAMPLES {
            return Err(CodecError::WrongFrameLen { got: pcm.len() });
        }
        if pcm.iter().any(|s| !s.is_finite()) {
            return Err(CodecError::NonFinitePcm);
        }
        let cap = out.len().min(MAX_AUDIO_PAYLOAD_BYTES);
        let n = self.inner.encode_float(pcm, &mut out[..cap])?;
        // libopus returns `1` for an Opus-internal DTX frame; with DTX disabled that cannot
        // happen, but a 0-length result would be indistinguishable from "lost" downstream.
        if n == 0 {
            return Err(CodecError::EmptyPayload);
        }
        Ok(n)
    }

    /// Clear all signal history (look-ahead samples, LBRR redundancy, predictor state) while
    /// keeping the configuration, so the next frame cannot carry audio from before the reset
    /// (mute, device change). Does not allocate.
    pub fn reset(&mut self) -> Result<(), CodecError> {
        self.inner.reset_state()?;
        Ok(())
    }
}

/// One 20 ms mono Opus decoder (one per remote stream; carries concealment state).
pub struct OpusDecoder {
    inner: Decoder,
    /// libopus keeps the mode of the last decoded frame; after a CELT-only frame it never reads
    /// LBRR data (it conceals instead), whatever the next packet carries.
    last_was_celt: bool,
}

impl std::fmt::Debug for OpusDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpusDecoder")
    }
}

impl OpusDecoder {
    pub fn new() -> Result<Self, CodecError> {
        Ok(Self {
            inner: Decoder::new(SAMPLE_RATE, Channels::Mono)?,
            last_was_celt: false,
        })
    }

    /// Validate a payload without decoding it: non-empty, size-bounded, exactly **one** 20 ms
    /// frame (a packet of several shorter frames that adds up to 960 samples is rejected).
    pub fn validate_payload(payload: &[u8]) -> Result<(), CodecError> {
        if payload.is_empty() {
            return Err(CodecError::EmptyPayload);
        }
        if payload.len() > MAX_AUDIO_PAYLOAD_BYTES {
            return Err(CodecError::PayloadTooLarge { len: payload.len() });
        }
        // `Err` for a bad TOC / truncated multi-frame packet; `Ok(n)` is the total duration.
        match (
            opus::packet::get_nb_frames(payload),
            opus::packet::get_nb_samples(payload, SAMPLE_RATE),
        ) {
            (Ok(1), Ok(FRAME_SAMPLES)) => Ok(()),
            _ => Err(CodecError::NotSingle20msFrame),
        }
    }

    /// `true` when the packet carries in-band FEC (LBRR) data for the **previous** frame.
    ///
    /// Mirrors libopus' `opus_packet_has_lbrr` for a mono single 20 ms frame: SILK / hybrid
    /// frames start with one VAD bit and then the LBRR flag; CELT-only packets have none.
    /// Conservative: anything other than a well-formed code-0 (one frame, no padding) packet
    /// reports `false`. A frame of 0 or 1 byte also reports `false`: libopus treats it as a lost
    /// frame and conceals even when FEC is requested.
    pub fn has_inband_fec(payload: &[u8]) -> bool {
        if Self::validate_payload(payload).is_err() {
            return false;
        }
        let toc = payload[0];
        let is_celt_only = toc & 0x80 != 0;
        let is_stereo = toc & 0x04 != 0;
        let is_code_zero = toc & 0x03 == 0;
        if is_celt_only || is_stereo || !is_code_zero || payload.len() < 3 {
            return false;
        }
        // Bit 7 of the first frame byte is the VAD flag of the (only) 20 ms SILK frame, bit 6
        // the LBRR flag.
        (payload[1] >> 6) & 1 == 1
    }

    /// Forget all decoder history (new stream, or audio was dropped on purpose and must not
    /// leak into what follows).
    pub fn reset(&mut self) -> Result<(), CodecError> {
        self.inner.reset_state()?;
        self.last_was_celt = false;
        Ok(())
    }

    fn check_out(out: &[f32]) -> Result<(), CodecError> {
        if out.len() == FRAME_SAMPLES {
            Ok(())
        } else {
            Err(CodecError::WrongFrameLen { got: out.len() })
        }
    }

    fn sanitize(out: &mut [f32]) {
        for v in out.iter_mut() {
            if !v.is_finite() {
                *v = 0.0;
            }
        }
    }

    /// Decode a received payload into `out` (exactly 960 samples).
    pub fn decode(&mut self, payload: &[u8], out: &mut [f32]) -> Result<(), CodecError> {
        Self::check_out(out)?;
        Self::validate_payload(payload)?;
        // libopus switches its mode *before* decoding the frame, so record it first: after a
        // failed CELT decode the decoder is in CELT mode all the same (refuse FEC, stay safe).
        self.last_was_celt = payload[0] & 0x80 != 0;
        let n = self.inner.decode_float(payload, out, false)?;
        if n != FRAME_SAMPLES {
            out.fill(0.0);
            return Err(CodecError::NotSingle20msFrame);
        }
        Self::sanitize(out);
        Ok(())
    }

    /// Recover the frame **before** the one `next_payload` carries, using its in-band FEC.
    /// Must be called before [`decode`](Self::decode) of `next_payload`. Returns
    /// [`CodecError::NoInbandFec`] when the packet has no redundancy.
    pub fn decode_fec(&mut self, next_payload: &[u8], out: &mut [f32]) -> Result<(), CodecError> {
        Self::check_out(out)?;
        Self::validate_payload(next_payload)?;
        // Without LBRR data libopus would run PLC and hand it back as if it were recovered
        // audio; refuse so callers keep their own concealment budget / fade in force.
        if self.last_was_celt || !Self::has_inband_fec(next_payload) {
            return Err(CodecError::NoInbandFec);
        }
        // The FEC decode puts the decoder in the (non-CELT) mode of `next_payload`, also when it
        // fails part-way.
        self.last_was_celt = false;
        let n = self.inner.decode_float(next_payload, out, true)?;
        if n != FRAME_SAMPLES {
            out.fill(0.0);
            return Err(CodecError::NotSingle20msFrame);
        }
        Self::sanitize(out);
        Ok(())
    }

    /// Packet-loss concealment: synthesize one frame from decoder history.
    pub fn conceal(&mut self, out: &mut [f32]) -> Result<(), CodecError> {
        Self::check_out(out)?;
        let n = self.inner.decode_float(&[], out, false)?;
        if n != FRAME_SAMPLES {
            out.fill(0.0);
            return Err(CodecError::NotSingle20msFrame);
        }
        Self::sanitize(out);
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod test_signal {
    use crate::FRAME_SAMPLES;

    /// Voiced-speech-like test signal: a 180 Hz fundamental with harmonics and a slow amplitude
    /// envelope. Continuous across frames when `frame_index` increases.
    pub fn voiced_frame(frame_index: usize) -> Vec<f32> {
        (0..FRAME_SAMPLES)
            .map(|i| {
                let t = (frame_index * FRAME_SAMPLES + i) as f32 / 48_000.0;
                let env = 0.6 + 0.4 * (2.0 * std::f32::consts::PI * 3.0 * t).sin();
                let f0 = 2.0 * std::f32::consts::PI * 180.0 * t;
                env * 0.3 * (f0.sin() + 0.5 * (2.0 * f0).sin() + 0.25 * (3.0 * f0).sin())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
