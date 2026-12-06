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
mod tests {
    use super::test_signal::voiced_frame;
    use super::*;

    fn enc() -> OpusEncoder {
        OpusEncoder::new(EncoderConfig::default()).unwrap()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// Mean squared error after removing the codec's constant delay is not needed: both
    /// signals are compared frame-aligned through the same decoder, so compare energy-ratio.
    fn mse(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>() / a.len() as f32
    }

    #[test]
    fn round_trip_preserves_a_voiced_signal() {
        let mut e = enc();
        let mut d = OpusDecoder::new().unwrap();
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        let mut out = vec![0.0; FRAME_SAMPLES];
        let mut energy_in = 0.0;
        let mut energy_out = 0.0;
        for k in 0..60 {
            let pcm = voiced_frame(k);
            let n = e.encode(&pcm, &mut buf).unwrap();
            assert!(n > 1 && n <= MAX_AUDIO_PAYLOAD_BYTES);
            d.decode(&buf[..n], &mut out).unwrap();
            assert!(out.iter().all(|v| v.is_finite()));
            if k >= 10 {
                energy_in += rms(&pcm);
                energy_out += rms(&out);
            }
        }
        let ratio = energy_out / energy_in;
        assert!((0.6..1.4).contains(&ratio), "energy ratio {ratio}");
    }

    #[test]
    fn payload_stays_within_the_24kbps_budget() {
        let mut e = enc();
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        let mut max = 0;
        for k in 0..100 {
            max = max.max(e.encode(&voiced_frame(k), &mut buf).unwrap());
        }
        // 24 kbps * 20 ms = 60 bytes nominal; VBR + FEC may exceed it but stays far below the cap.
        assert!(max < 200, "max payload {max}");
    }

    #[test]
    fn encode_rejects_bad_pcm() {
        let mut e = enc();
        let mut buf = [0u8; 400];
        assert_eq!(
            e.encode(&[0.0; 100], &mut buf).unwrap_err(),
            CodecError::WrongFrameLen { got: 100 }
        );
        let mut pcm = vec![0.0; FRAME_SAMPLES];
        pcm[5] = f32::NAN;
        assert_eq!(
            e.encode(&pcm, &mut buf).unwrap_err(),
            CodecError::NonFinitePcm
        );
    }

    #[test]
    fn decode_rejects_malformed_payloads_without_panicking() {
        let mut d = OpusDecoder::new().unwrap();
        let mut out = vec![0.0; FRAME_SAMPLES];
        assert_eq!(
            d.decode(&[], &mut out).unwrap_err(),
            CodecError::EmptyPayload
        );
        assert_eq!(
            d.decode(&vec![0u8; MAX_AUDIO_PAYLOAD_BYTES + 1], &mut out)
                .unwrap_err(),
            CodecError::PayloadTooLarge {
                len: MAX_AUDIO_PAYLOAD_BYTES + 1
            }
        );
        assert_eq!(
            d.decode(&[0x08], &mut [0.0; 10]).unwrap_err(),
            CodecError::WrongFrameLen { got: 10 }
        );
        // Deterministic garbage of every length: must be Err or a finite 960-sample frame.
        let mut seed = 0x1234_5678u32;
        for len in 1..=300usize {
            let payload: Vec<u8> = (0..len)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8
                })
                .collect();
            if d.decode(&payload, &mut out).is_ok() {
                assert!(out.iter().all(|v| v.is_finite()));
            }
            let _ = d.decode_fec(&payload, &mut out);
        }
    }

    #[test]
    fn decode_rejects_other_frame_durations() {
        // TOC 0x00 = SILK NB 10 ms, one frame: valid Opus, but not our 20 ms contract.
        let mut d = OpusDecoder::new().unwrap();
        let mut out = vec![0.0; FRAME_SAMPLES];
        assert_eq!(
            d.decode(&[0x00, 0x00, 0x00], &mut out).unwrap_err(),
            CodecError::NotSingle20msFrame
        );
    }

    #[test]
    fn multi_frame_packets_summing_to_20ms_are_rejected() {
        // TOC 0x03 = SILK NB 10 ms, code 3; count byte 0x02 = two CBR frames of 1 byte each:
        // 2 x 10 ms = 960 samples in total, but not one 20 ms frame.
        let packet = [0x03, 0x02, 0x00, 0x00];
        assert_eq!(
            opus::packet::get_nb_samples(&packet, SAMPLE_RATE).ok(),
            Some(960)
        );
        assert_eq!(
            OpusDecoder::validate_payload(&packet).unwrap_err(),
            CodecError::NotSingle20msFrame
        );
        let mut d = OpusDecoder::new().unwrap();
        let mut out = vec![0.0; FRAME_SAMPLES];
        assert_eq!(
            d.decode(&packet, &mut out).unwrap_err(),
            CodecError::NotSingle20msFrame
        );
        assert_eq!(
            d.decode_fec(&packet, &mut out).unwrap_err(),
            CodecError::NotSingle20msFrame
        );
    }

    #[test]
    fn lbrr_detection_matches_the_encoder_setting_and_gates_decode_fec() {
        let mut out = vec![0.0; FRAME_SAMPLES];
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        for (loss, expect_fec) in [(0u8, false), (25u8, true)] {
            let mut e = OpusEncoder::new(EncoderConfig {
                expected_loss_percent: loss,
                ..EncoderConfig::default()
            })
            .unwrap();
            let mut d = OpusDecoder::new().unwrap();
            let mut with_fec = 0;
            for k in 0..60 {
                let n = e.encode(&voiced_frame(k), &mut buf).unwrap();
                let p = &buf[..n];
                d.decode(p, &mut out).unwrap();
                if k >= 10 {
                    with_fec += usize::from(OpusDecoder::has_inband_fec(p));
                }
            }
            if expect_fec {
                assert!(with_fec > 25, "loss {loss}%: only {with_fec}/50 carry LBRR");
            } else {
                assert_eq!(with_fec, 0, "loss 0% must not emit LBRR");
            }
        }
    }

    #[test]
    fn detected_lbrr_really_changes_the_decoder_output() {
        // Independent oracle: whenever `has_inband_fec` is true, libopus' FEC output differs
        // from its own pure PLC output for the same history (so it did read redundancy).
        let mut e = OpusEncoder::new(EncoderConfig {
            expected_loss_percent: 25,
            ..EncoderConfig::default()
        })
        .unwrap();
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        let payloads: Vec<Vec<u8>> = (0..50)
            .map(|k| {
                let n = e.encode(&voiced_frame(k), &mut buf).unwrap();
                buf[..n].to_vec()
            })
            .collect();
        let mut checked = 0;
        for k in 20..50 {
            if !OpusDecoder::has_inband_fec(&payloads[k]) {
                continue;
            }
            let (mut a, mut b) = (OpusDecoder::new().unwrap(), OpusDecoder::new().unwrap());
            let mut tmp = vec![0.0; FRAME_SAMPLES];
            for p in &payloads[..k] {
                a.decode(p, &mut tmp).unwrap();
                b.decode(p, &mut tmp).unwrap();
            }
            let (mut fec, mut plc) = (vec![0.0; FRAME_SAMPLES], vec![0.0; FRAME_SAMPLES]);
            a.decode_fec(&payloads[k], &mut fec).unwrap();
            b.conceal(&mut plc).unwrap();
            assert!(mse(&fec, &plc) > 1e-10, "frame {k}: FEC output equals PLC");
            checked += 1;
        }
        assert!(checked >= 5, "only {checked} LBRR packets checked");
    }

    #[test]
    fn has_inband_fec_table() {
        let has = OpusDecoder::has_inband_fec;
        // SILK WB 20 ms (config 9 -> TOC 0x48), code 0, mono. Bit 6 of the first frame byte is LBRR.
        assert!(has(&[0x48, 0x40, 0x00]));
        assert!(!has(&[0x48, 0x00, 0x00]), "LBRR bit clear");
        // 1-byte frame: libopus treats it as lost and conceals even when asked for FEC.
        assert!(!has(&[0x48, 0x40]));
        assert!(!has(&[0x48]));
        // Stereo TOC, CELT-only (config 31 -> 0xF8), code 3 single frame: never reported.
        assert!(!has(&[0x4C, 0x40, 0x00]));
        assert!(!has(&[0xF8, 0x40, 0x00]));
        assert!(!has(&[0x4B, 0x01, 0x40, 0x00]));
        // Hybrid FB 20 ms (config 15 -> 0x78) uses the same SILK-first bit layout.
        assert!(has(&[0x78, 0x40, 0x00]));
        // Wrong duration (SILK NB 10 ms) is not our contract.
        assert!(!has(&[0x00, 0x40, 0x00]));
    }

    #[test]
    fn fec_is_refused_after_a_celt_frame_and_for_one_byte_frames() {
        let mut out = vec![0.0; FRAME_SAMPLES];
        let lbrr = [0x48, 0x40, 0x00, 0x00, 0x00, 0x00];
        // libopus never reads LBRR after a CELT-only frame (it would conceal instead).
        let mut d = OpusDecoder::new().unwrap();
        d.decode(&[0xF8, 0, 0, 0, 0, 0, 0, 0, 0, 0], &mut out)
            .unwrap();
        assert_eq!(
            d.decode_fec(&lbrr, &mut out).unwrap_err(),
            CodecError::NoInbandFec
        );
        // After a SILK frame the same packet is accepted, and reset clears the CELT memory.
        d.decode(&[0x48, 0x00, 0x00, 0x00, 0x00, 0x00], &mut out)
            .unwrap();
        d.decode_fec(&lbrr, &mut out).unwrap();
        d.decode(&[0xF8, 0, 0, 0, 0, 0, 0, 0, 0, 0], &mut out)
            .unwrap();
        d.reset().unwrap();
        d.decode_fec(&lbrr, &mut out).unwrap();
        // A 1-byte frame is concealed by libopus: refused.
        assert_eq!(
            d.decode_fec(&[0x48, 0x40], &mut out).unwrap_err(),
            CodecError::NoInbandFec
        );
    }

    #[test]
    fn encoder_reset_drops_look_ahead_audio() {
        let silence = vec![0.0; FRAME_SAMPLES];
        let tail_energy = |reset: bool| {
            let mut e = enc();
            let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
            for k in 0..20 {
                e.encode(&voiced_frame(k), &mut buf).unwrap();
            }
            if reset {
                e.reset().unwrap();
            }
            let mut d = OpusDecoder::new().unwrap();
            let mut out = vec![0.0; FRAME_SAMPLES];
            let n = e.encode(&silence, &mut buf).unwrap();
            d.decode(&buf[..n], &mut out).unwrap();
            rms(&out)
        };
        let (kept, cleared) = (tail_energy(false), tail_energy(true));
        // Control: without a reset the look-ahead / predictor still carries the speech.
        assert!(kept > 0.01, "control: expected residual speech, got {kept}");
        assert!(
            cleared < kept / 4.0 && cleared < 0.005,
            "no pre-reset audio after reset: cleared {cleared} vs kept {kept}"
        );
    }

    #[test]
    fn decoder_reset_forgets_history() {
        let mut e = enc();
        let mut d = OpusDecoder::new().unwrap();
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        let mut out = vec![0.0; FRAME_SAMPLES];
        for k in 0..20 {
            let n = e.encode(&voiced_frame(k), &mut buf).unwrap();
            d.decode(&buf[..n], &mut out).unwrap();
        }
        d.reset().unwrap();
        d.conceal(&mut out).unwrap();
        assert!(
            rms(&out) < 0.01,
            "PLC after reset has no history to extrapolate"
        );
    }

    #[test]
    fn corrupt_real_payload_is_err_or_finite() {
        let mut e = enc();
        let mut d = OpusDecoder::new().unwrap();
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        let mut out = vec![0.0; FRAME_SAMPLES];
        let n = e.encode(&voiced_frame(0), &mut buf).unwrap();
        for flip in 0..n {
            let mut p = buf[..n].to_vec();
            p[flip] ^= 0xFF;
            if d.decode(&p, &mut out).is_ok() {
                assert!(out.iter().all(|v| v.is_finite()));
            }
        }
        for cut in 1..n {
            let _ = d.decode(&buf[..cut], &mut out);
        }
    }

    #[test]
    fn conceal_produces_a_finite_frame_from_history() {
        let mut e = enc();
        let mut d = OpusDecoder::new().unwrap();
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        let mut out = vec![0.0; FRAME_SAMPLES];
        for k in 0..20 {
            let n = e.encode(&voiced_frame(k), &mut buf).unwrap();
            d.decode(&buf[..n], &mut out).unwrap();
        }
        d.conceal(&mut out).unwrap();
        assert!(out.iter().all(|v| v.is_finite()));
        assert!(rms(&out) > 0.01, "PLC should continue the voiced signal");
        assert_eq!(
            d.conceal(&mut [0.0; 5]).unwrap_err(),
            CodecError::WrongFrameLen { got: 5 }
        );
    }

    #[test]
    fn fec_recovers_a_lost_frame_better_than_plc() {
        // Drop frame LOST of a stream and compare (a) FEC from the next packet with (b) PLC.
        const LOST: usize = 40;
        let mut e = OpusEncoder::new(EncoderConfig {
            expected_loss_percent: 25,
            ..EncoderConfig::default()
        })
        .unwrap();
        let mut payloads = Vec::new();
        let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
        for k in 0..=LOST + 1 {
            let n = e.encode(&voiced_frame(k), &mut buf).unwrap();
            payloads.push(buf[..n].to_vec());
        }
        // Reference: the same decoder without any loss gives the "ideal" lost frame.
        let mut reference = OpusDecoder::new().unwrap();
        let mut out = vec![0.0; FRAME_SAMPLES];
        let mut ideal = vec![0.0; FRAME_SAMPLES];
        for (k, p) in payloads.iter().enumerate().take(LOST + 1) {
            reference.decode(p, &mut out).unwrap();
            if k == LOST {
                ideal.copy_from_slice(&out);
            }
        }

        let decode_until_lost = |dec: &mut OpusDecoder| {
            let mut tmp = vec![0.0; FRAME_SAMPLES];
            for p in payloads.iter().take(LOST) {
                dec.decode(p, &mut tmp).unwrap();
            }
        };

        let mut fec_dec = OpusDecoder::new().unwrap();
        decode_until_lost(&mut fec_dec);
        let mut fec_out = vec![0.0; FRAME_SAMPLES];
        fec_dec
            .decode_fec(&payloads[LOST + 1], &mut fec_out)
            .unwrap();

        let mut plc_dec = OpusDecoder::new().unwrap();
        decode_until_lost(&mut plc_dec);
        let mut plc_out = vec![0.0; FRAME_SAMPLES];
        plc_dec.conceal(&mut plc_out).unwrap();

        let fec_err = mse(&fec_out, &ideal);
        let plc_err = mse(&plc_out, &ideal);
        assert!(rms(&fec_out) > 0.01, "FEC frame must carry signal");
        assert!(
            fec_err < plc_err,
            "FEC error {fec_err} should beat PLC error {plc_err}"
        );
    }
}
