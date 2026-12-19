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
