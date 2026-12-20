use super::test_vector as tv;
use super::*;
use crate::decode_limits::{MAX_AUDIO_CHECKPOINT_FRAMES, MAX_AUDIO_PAYLOAD_BYTES};
use crate::wire_aead::{self, AeadKind, WireAeadError, AEAD_OVERHEAD};
use crate::wire_crypto::{SigningKey, WireCryptoError, SIGNATURE_LENGTH};
use crate::{AudioCheckpoint, AudioCodec, AudioFrame, ROOM_ID_MAX_BYTES};
use prost::Message;

fn key() -> SigningKey {
    SigningKey::from_bytes(&tv::SEED)
}

fn ctx_for<'a>(pub_bytes: &'a [u8; 32]) -> AudioStreamCtx<'a> {
    AudioStreamCtx {
        room_id: tv::ROOM_ID,
        sender_sub: tv::SENDER_SUB,
        session_pub: pub_bytes,
        epoch: tv::EPOCH,
    }
}

fn signed_frame(seq: u64, tick: u64) -> AudioFrame {
    let mut f = tv::frame(seq, tick);
    sign_audio_frame(&key(), tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut f).unwrap();
    f
}

fn read_hex(name: &str) -> Vec<u8> {
    let path = format!("{}/testdata/audio/{name}", env!("CARGO_MANIFEST_DIR"));
    let s = std::fs::read_to_string(path).unwrap();
    hex::decode(s.trim()).unwrap()
}

fn sign_checkpoint_vector() -> (AudioCheckpoint, [u8; 32]) {
    let k = key();
    let pub_bytes = k.verifying_key().to_bytes();
    let ctx = ctx_for(&pub_bytes);
    let mut span = AudioSpanDigest::new();
    for (seq, tick) in tv::CKPT_FRAMES {
        span.push_frame(&ctx, &tv::frame(seq, tick)).unwrap();
    }
    let mut ckpt = span.to_checkpoint().unwrap();
    sign_audio_checkpoint(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut ckpt).unwrap();
    (ckpt, pub_bytes)
}

#[test]
fn frame_sign_verify_roundtrip() {
    let f = signed_frame(42, 1000);
    let pub_bytes = key().verifying_key().to_bytes();
    verify_audio_frame(&ctx_for(&pub_bytes), &f).unwrap();
    assert_eq!(f.sig.len(), SIGNATURE_LENGTH);
}

#[test]
fn frame_tamper_fails() {
    let f = signed_frame(42, 1000);
    let pub_bytes = key().verifying_key().to_bytes();
    let good = ctx_for(&pub_bytes);

    for mutate in [
        (|f: &mut AudioFrame| f.seq += 1) as fn(&mut AudioFrame),
        |f| f.capture_tick += 1,
        |f| f.timestamp_ms += 1,
        |f| f.payload[0] ^= 1,
        |f| f.payload.push(0),
    ] {
        let mut t = f.clone();
        mutate(&mut t);
        assert_eq!(
            verify_audio_frame(&good, &t),
            Err(AudioWireError::Crypto(WireCryptoError::VerifyFailed))
        );
    }

    let bad_room = AudioStreamCtx {
        room_id: "other-room",
        ..good
    };
    let bad_sub = AudioStreamCtx {
        sender_sub: "11111111-2222-3333-4444-555555555556",
        ..good
    };
    let bad_epoch = AudioStreamCtx {
        epoch: tv::EPOCH + 1,
        ..good
    };
    for ctx in [bad_room, bad_sub, bad_epoch] {
        assert_eq!(
            verify_audio_frame(&ctx, &f),
            Err(AudioWireError::Crypto(WireCryptoError::VerifyFailed))
        );
    }

    let other = crate::wire_crypto::generate_signing_key();
    let other_pub = other.verifying_key().to_bytes();
    assert!(verify_audio_frame(&ctx_for(&other_pub), &f).is_err());
}

#[test]
fn frame_rejects_bad_inputs() {
    let pub_bytes = key().verifying_key().to_bytes();
    let ctx = ctx_for(&pub_bytes);
    let mut f = tv::frame(1, 1);
    f.codec = AudioCodec::Unspecified as i32;
    assert_eq!(
        sign_audio_frame(&key(), tv::ROOM_ID, tv::SENDER_SUB, 0, &mut f),
        Err(AudioWireError::UnknownCodec(0))
    );
    let mut big = tv::frame(1, 1);
    big.payload = vec![0; MAX_AUDIO_PAYLOAD_BYTES + 1];
    assert!(matches!(
        verify_audio_frame(&ctx, &big),
        Err(AudioWireError::FieldTooLong {
            field: "payload",
            ..
        })
    ));
    let short = AudioStreamCtx {
        session_pub: &pub_bytes[..31],
        ..ctx
    };
    assert_eq!(
        verify_audio_frame(&short, &tv::frame(1, 1)),
        Err(AudioWireError::BadSessionPubLen(31))
    );
}

#[test]
fn canonical_bytes_layout_is_fixed() {
    let pub_bytes = key().verifying_key().to_bytes();
    let ctx = ctx_for(&pub_bytes);
    let f = tv::frame(42, 1000);
    let bytes = audio_frame_signing_bytes(&ctx, &f).unwrap();
    let mut want = Vec::new();
    want.extend_from_slice(b"alchemy/audio/v1|");
    want.extend_from_slice(&(tv::ROOM_ID.len() as u16).to_le_bytes());
    want.extend_from_slice(tv::ROOM_ID.as_bytes());
    want.extend_from_slice(&(tv::SENDER_SUB.len() as u16).to_le_bytes());
    want.extend_from_slice(tv::SENDER_SUB.as_bytes());
    want.extend_from_slice(&pub_bytes);
    want.extend_from_slice(&3u64.to_le_bytes());
    want.extend_from_slice(&42u64.to_le_bytes());
    want.extend_from_slice(&1000u64.to_le_bytes());
    want.extend_from_slice(&1_700_000_000_123u64.to_le_bytes());
    want.extend_from_slice(&1i32.to_le_bytes());
    want.extend_from_slice(&60u32.to_le_bytes());
    want.extend((0u8..60).collect::<Vec<_>>());
    assert_eq!(bytes, want);
}

#[test]
fn golden_vector_matches_testdata() {
    let k = key();
    let pub_bytes = k.verifying_key().to_bytes();
    let ctx = ctx_for(&pub_bytes);
    let f = signed_frame(42, 1000);
    assert_eq!(read_hex("session_pub.hex"), pub_bytes);
    assert_eq!(
        read_hex("frame_canonical.hex"),
        audio_frame_signing_bytes(&ctx, &f).unwrap()
    );
    assert_eq!(read_hex("frame_sig.hex"), f.sig);

    let (ckpt, _) = sign_checkpoint_vector();
    assert_eq!(
        read_hex("checkpoint_canonical.hex"),
        audio_checkpoint_signing_bytes(&ctx, &ckpt).unwrap()
    );
    assert_eq!(read_hex("checkpoint_sig.hex"), ckpt.sig);
    assert_eq!(read_hex("checkpoint_digest.hex"), ckpt.frames_digest);
}

#[test]
fn frame_and_checkpoint_domains_are_separated() {
    assert!(AUDIO_FRAME_SIGN_DOMAIN.starts_with(b"alchemy/audio/v1|"));
    assert!(AUDIO_CHECKPOINT_SIGN_DOMAIN.starts_with(b"alchemy/audio-ckpt/v1|"));
    // A checkpoint signature must not verify as a frame signature (different domain/layout).
    let (ckpt, pub_bytes) = sign_checkpoint_vector();
    let mut f = tv::frame(42, 1000);
    f.sig = ckpt.sig.clone();
    assert!(verify_audio_frame(&ctx_for(&pub_bytes), &f).is_err());
}

#[test]
fn checkpoint_audit_four_outcomes() {
    let (ckpt, pub_bytes) = sign_checkpoint_vector();
    let ctx = ctx_for(&pub_bytes);
    verify_audio_checkpoint(&ctx, &ckpt).unwrap();

    // Verified: all frames, same bytes.
    let mut all = AudioSpanDigest::new();
    for (seq, tick) in tv::CKPT_FRAMES {
        all.push_frame(&ctx, &tv::frame(seq, tick)).unwrap();
    }
    assert_eq!(
        audit_checkpoint(Some(&ckpt), &all, &ctx),
        CheckpointAudit::Verified
    );

    // No checkpoint.
    assert_eq!(
        audit_checkpoint(None, &all, &ctx),
        CheckpointAudit::NoCheckpoint
    );

    // Incomplete: one frame missing.
    let mut part = AudioSpanDigest::new();
    for (seq, tick) in [tv::CKPT_FRAMES[0], tv::CKPT_FRAMES[2]] {
        part.push_frame(&ctx, &tv::frame(seq, tick)).unwrap();
    }
    assert_eq!(
        audit_checkpoint(Some(&ckpt), &part, &ctx),
        CheckpointAudit::Incomplete {
            expected: 3,
            collected: 2
        }
    );

    // Digest mismatch: right count, one frame's bytes differ.
    let mut tampered = AudioSpanDigest::new();
    for (i, (seq, tick)) in tv::CKPT_FRAMES.into_iter().enumerate() {
        let mut f = tv::frame(seq, tick);
        if i == 1 {
            f.payload[0] ^= 0xFF;
        }
        tampered.push_frame(&ctx, &f).unwrap();
    }
    assert_eq!(
        audit_checkpoint(Some(&ckpt), &tampered, &ctx),
        CheckpointAudit::DigestMismatch
    );

    // Caller error, not sender evidence: an out-of-span frame was collected too
    // (count exceeds the signed count) …
    let mut extra = AudioSpanDigest::new();
    for (seq, tick) in tv::CKPT_FRAMES {
        extra.push_frame(&ctx, &tv::frame(seq, tick)).unwrap();
    }
    extra.push_frame(&ctx, &tv::frame(45, 1006)).unwrap();
    assert_eq!(
        audit_checkpoint(Some(&ckpt), &extra, &ctx),
        CheckpointAudit::SpanMismatch
    );
    // … or the right count but a shifted span (frames 43..=45).
    let mut shifted = AudioSpanDigest::new();
    for (seq, tick) in [(43, 1001), (44, 1005), (45, 1006)] {
        shifted.push_frame(&ctx, &tv::frame(seq, tick)).unwrap();
    }
    assert_eq!(
        audit_checkpoint(Some(&ckpt), &shifted, &ctx),
        CheckpointAudit::SpanMismatch
    );
}

#[test]
fn checkpoint_epoch_change_invalidates() {
    let (ckpt, pub_bytes) = sign_checkpoint_vector();
    let other_epoch = AudioStreamCtx {
        epoch: tv::EPOCH + 1,
        ..ctx_for(&pub_bytes)
    };
    assert_eq!(
        verify_audio_checkpoint(&other_epoch, &ckpt),
        Err(AudioWireError::Crypto(WireCryptoError::VerifyFailed))
    );
    // Frames signed under another epoch also hash differently.
    let mut a = AudioSpanDigest::new();
    let mut b = AudioSpanDigest::new();
    let f = tv::frame(1, 1);
    a.push_frame(&ctx_for(&pub_bytes), &f).unwrap();
    b.push_frame(&other_epoch, &f).unwrap();
    assert_ne!(a.digest(), b.digest());
}

#[test]
fn checkpoint_shape_rejected() {
    let (mut ckpt, pub_bytes) = sign_checkpoint_vector();
    ckpt.frame_count = 2;
    assert_eq!(
        verify_audio_checkpoint(&ctx_for(&pub_bytes), &ckpt),
        Err(AudioWireError::InvalidSpan)
    );
    let mut empty = AudioSpanDigest::new();
    assert_eq!(empty.to_checkpoint(), Err(AudioWireError::EmptySpan));
    let ctx = ctx_for(&pub_bytes);
    empty.push_frame(&ctx, &tv::frame(1, 1)).unwrap();
    empty.push_frame(&ctx, &tv::frame(3, 3)).unwrap();
    assert_eq!(empty.to_checkpoint(), Err(AudioWireError::InvalidSpan));
    // Full-range span must not overflow `end - start + 1`.
    let mut huge = AudioSpanDigest::new();
    huge.push_frame(&ctx, &tv::frame(0, 1)).unwrap();
    huge.push_frame(&ctx, &tv::frame(u64::MAX, 2)).unwrap();
    assert_eq!(huge.to_checkpoint(), Err(AudioWireError::InvalidSpan));
    assert_eq!(
        empty.push_frame(&ctx, &tv::frame(3, 4)),
        Err(AudioWireError::SeqNotIncreasing { last: 3, next: 3 })
    );
}

#[test]
fn dtx_gap_vs_missing_frames() {
    // Vector: 42@1000 → 43@1001 → 44@1005 (DTX silence, seq not consumed).
    let [(s0, t0), (s1, t1), (s2, t2)] = tv::CKPT_FRAMES;
    assert_eq!(classify_seq_step(s0, t0, s1, t1), SeqStep::Contiguous);
    assert_eq!(
        classify_seq_step(s1, t1, s2, t2),
        SeqStep::DtxSilence { silent_ticks: 3 }
    );
    // Real loss: seq jumps.
    assert_eq!(
        classify_seq_step(42, 1000, 45, 1003),
        SeqStep::MissingFrames { missing: 2 }
    );
    assert_eq!(classify_seq_step(42, 1000, 42, 1001), SeqStep::Stale);
    assert_eq!(classify_seq_step(42, 1000, 43, 1000), SeqStep::Stale);
    assert_eq!(classify_seq_step(u64::MAX, 5, u64::MAX, 6), SeqStep::Stale);
}

#[test]
fn aead_audio_kinds_cross_reject() {
    let key32 = [0x42u8; 32];
    let pt = b"audio-frame";
    let env = wire_aead::seal(&key32, "demo-room", 3, AeadKind::Audio, pt).unwrap();
    assert_eq!(
        wire_aead::open(&key32, "demo-room", 3, AeadKind::Audio, &env).unwrap(),
        pt
    );
    for other in [
        AeadKind::AudioCheckpoint,
        AeadKind::Frame,
        AeadKind::Input,
        AeadKind::Presence,
        AeadKind::Snapshot,
        AeadKind::InspectorScrub,
    ] {
        assert_eq!(
            wire_aead::open(&key32, "demo-room", 3, other, &env),
            Err(wire_aead::WireAeadError::CryptographicFailure)
        );
    }
    // And the reverse: other kinds do not open as Audio.
    let frame_env = wire_aead::seal(&key32, "demo-room", 3, AeadKind::Frame, pt).unwrap();
    assert!(wire_aead::open(&key32, "demo-room", 3, AeadKind::Audio, &frame_env).is_err());
    // Epoch / room binding.
    assert!(wire_aead::open(&key32, "demo-room", 4, AeadKind::Audio, &env).is_err());
    assert!(wire_aead::open(&key32, "other", 3, AeadKind::Audio, &env).is_err());
}

#[test]
fn buffer_seal_open_roundtrip_with_fixed_capacity() {
    let key32 = [0x42u8; 32];
    let f = signed_frame(42, 1000);
    let plain = f.encode_to_vec();
    let mut sealed = Vec::with_capacity(plain.len() + AEAD_OVERHEAD);
    let mut opened = Vec::with_capacity(plain.len());
    let sealed_ptr = sealed.as_ptr();
    let opened_ptr = opened.as_ptr();

    for _ in 0..4 {
        wire_aead::seal_into(&key32, "demo-room", 3, AeadKind::Audio, &plain, &mut sealed).unwrap();
        assert_eq!(sealed.len(), plain.len() + AEAD_OVERHEAD);
        wire_aead::open_into(
            &key32,
            "demo-room",
            3,
            AeadKind::Audio,
            &sealed,
            &mut opened,
        )
        .unwrap();
        assert_eq!(opened, plain);
    }
    // Buffers were reused (no reallocation).
    assert_eq!(sealed.as_ptr(), sealed_ptr);
    assert_eq!(opened.as_ptr(), opened_ptr);

    // Interop with the allocating API.
    let env = wire_aead::seal(&key32, "demo-room", 3, AeadKind::Audio, &plain).unwrap();
    wire_aead::open_into(&key32, "demo-room", 3, AeadKind::Audio, &env, &mut opened).unwrap();
    assert_eq!(opened, plain);
    assert_eq!(
        wire_aead::open(&key32, "demo-room", 3, AeadKind::Audio, &sealed).unwrap(),
        plain
    );
}

#[test]
fn buffer_open_fails_closed_and_clears() {
    let key32 = [0x42u8; 32];
    let mut sealed = Vec::new();
    wire_aead::seal_into(&key32, "r", 1, AeadKind::Audio, b"secret", &mut sealed).unwrap();
    let mut out = Vec::from(&b"stale"[..]);
    // Wrong kind.
    assert!(wire_aead::open_into(&key32, "r", 1, AeadKind::Frame, &sealed, &mut out).is_err());
    assert!(out.is_empty());
    // Flipped ciphertext byte.
    let mut bad = sealed.clone();
    bad[wire_aead::AEAD_NONCE_LEN] ^= 1;
    assert!(wire_aead::open_into(&key32, "r", 1, AeadKind::Audio, &bad, &mut out).is_err());
    assert!(out.is_empty());
    // Truncated.
    assert_eq!(
        wire_aead::open_into(&key32, "r", 1, AeadKind::Audio, &sealed[..10], &mut out),
        Err(wire_aead::WireAeadError::CiphertextTooShort(10))
    );
    // Oversized room_id does not fit the AAD stack buffer; `out` is cleared on seal errors.
    let long_room = "x".repeat(200);
    assert!(!sealed.is_empty());
    assert!(matches!(
        wire_aead::seal_into(&key32, &long_room, 1, AeadKind::Audio, b"p", &mut sealed),
        Err(wire_aead::WireAeadError::RoomIdTooLong(200))
    ));
    assert!(
        sealed.is_empty(),
        "stale ciphertext must not survive an error"
    );
    sealed.extend_from_slice(b"stale");
    assert!(matches!(
        wire_aead::seal_into(&[0u8; 5], "r", 1, AeadKind::Audio, b"p", &mut sealed),
        Err(wire_aead::WireAeadError::BadKeyLen(5))
    ));
    assert!(sealed.is_empty());
}

#[test]
fn buffer_api_enforces_per_kind_ceilings_before_work() {
    use crate::decode_limits::{MAX_AUDIO_CHECKPOINT_BYTES, MAX_AUDIO_FRAME_BYTES};
    let key32 = [0x42u8; 32];
    let mut out = Vec::new();
    // seal: plaintext over the kind ceiling.
    let too_big = vec![0u8; MAX_AUDIO_CHECKPOINT_BYTES + 1];
    assert!(matches!(
        wire_aead::seal_into(
            &key32,
            "r",
            1,
            AeadKind::AudioCheckpoint,
            &too_big,
            &mut out
        ),
        Err(wire_aead::WireAeadError::TooLarge { .. })
    ));
    // open: envelope over the kind ceiling is rejected without touching `out`'s capacity.
    let envelope = vec![0u8; MAX_AUDIO_FRAME_BYTES + AEAD_OVERHEAD + 1];
    let mut reuse = Vec::with_capacity(8);
    let cap = reuse.capacity();
    assert!(matches!(
        wire_aead::open_into(&key32, "r", 1, AeadKind::Audio, &envelope, &mut reuse),
        Err(wire_aead::WireAeadError::TooLarge { .. })
    ));
    assert_eq!(reuse.capacity(), cap);
}

#[test]
fn open_audio_envelope_discriminates_kind_and_reports_epoch() {
    let cur = [0x42u8; 32];
    let prev = [0x43u8; 32];
    let mut sealed = Vec::new();
    let mut out = Vec::new();

    // Frame under the current epoch.
    wire_aead::seal_into(&cur, "r", 5, AeadKind::Audio, b"frame", &mut sealed).unwrap();
    assert_eq!(
        open_audio_envelope_into(&cur, 5, Some((&prev, 4)), "r", &sealed, &mut out),
        Ok((AudioEnvelopeKind::Frame, 5))
    );
    assert_eq!(out, b"frame");

    // Checkpoint under the previous epoch (grace).
    wire_aead::seal_into(
        &prev,
        "r",
        4,
        AeadKind::AudioCheckpoint,
        b"ckpt",
        &mut sealed,
    )
    .unwrap();
    assert_eq!(
        open_audio_envelope_into(&cur, 5, Some((&prev, 4)), "r", &sealed, &mut out),
        Ok((AudioEnvelopeKind::Checkpoint, 4))
    );
    assert_eq!(out, b"ckpt");

    // Wrong room / no previous key / other kind: rejected and cleared.
    assert_eq!(
        open_audio_envelope_into(&cur, 5, None, "r", &sealed, &mut out),
        Err(WireAeadError::CryptographicFailure)
    );
    assert!(out.is_empty());
    wire_aead::seal_into(&cur, "r", 5, AeadKind::Frame, b"x", &mut sealed).unwrap();
    assert_eq!(
        open_audio_envelope_into(&cur, 5, None, "r", &sealed, &mut out),
        Err(WireAeadError::CryptographicFailure)
    );
    // Oversize (> frame ceiling) is rejected before decryption.
    let huge = vec![0u8; crate::decode_limits::MAX_AUDIO_FRAME_BYTES + AEAD_OVERHEAD + 1];
    assert!(matches!(
        open_audio_envelope_into(&cur, 5, None, "r", &huge, &mut out),
        Err(WireAeadError::TooLarge { .. })
    ));
    // Between the checkpoint and frame ceilings and not a frame: plain auth failure.
    let mid = vec![0u8; crate::decode_limits::MAX_AUDIO_CHECKPOINT_BYTES + AEAD_OVERHEAD + 1];
    assert_eq!(
        open_audio_envelope_into(&cur, 5, None, "r", &mid, &mut out),
        Err(WireAeadError::CryptographicFailure)
    );
}

#[test]
fn span_is_bound_to_one_stream_context() {
    let pub_bytes = key().verifying_key().to_bytes();
    let ctx = ctx_for(&pub_bytes);
    let mut span = AudioSpanDigest::new();
    span.push_frame(&ctx, &tv::frame(1, 1)).unwrap();
    // Same span, epoch switched mid-way (grace period straddle): rejected, not absorbed.
    let next_epoch = AudioStreamCtx {
        epoch: tv::EPOCH + 1,
        ..ctx
    };
    assert_eq!(
        span.push_frame(&ctx_for_other_sub(&pub_bytes), &tv::frame(2, 2)),
        Err(AudioWireError::ContextMismatch)
    );
    assert_eq!(
        span.push_frame(&next_epoch, &tv::frame(2, 2)),
        Err(AudioWireError::ContextMismatch)
    );
    assert_eq!(span.count(), 1);
    span.push_frame(&ctx, &tv::frame(2, 2)).unwrap();

    // Auditing the same frames under another context is a caller error, never `DigestMismatch`.
    let mut ckpt = span.to_checkpoint().unwrap();
    sign_audio_checkpoint(&key(), tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut ckpt).unwrap();
    assert_eq!(
        audit_checkpoint(Some(&ckpt), &span, &ctx),
        CheckpointAudit::Verified
    );
    assert_eq!(
        audit_checkpoint(Some(&ckpt), &span, &next_epoch),
        CheckpointAudit::ContextMismatch
    );
    // reset() releases the binding.
    span.reset();
    span.push_frame(&next_epoch, &tv::frame(1, 1)).unwrap();
}

fn ctx_for_other_sub<'a>(pub_bytes: &'a [u8; 32]) -> AudioStreamCtx<'a> {
    AudioStreamCtx {
        sender_sub: "someone-else",
        ..ctx_for(pub_bytes)
    }
}

#[test]
fn equivocation_is_digest_mismatch_but_same_seq_twice_is_rejected() {
    let k = key();
    let pub_bytes = k.verifying_key().to_bytes();
    let ctx = ctx_for(&pub_bytes);
    let vk = parse_session_pub(&pub_bytes).unwrap();

    // The sender checkpoints content A for seq 10..=11 …
    let (a10, a11) = (signed_frame(10, 10), signed_frame(11, 11));
    let mut sent = AudioSpanDigest::new();
    sent.verify_and_push_frame_view(&vk, &ctx, &a10.view())
        .unwrap();
    sent.verify_and_push_frame_view(&vk, &ctx, &a11.view())
        .unwrap();
    let mut ckpt = sent.to_checkpoint().unwrap();
    sign_audio_checkpoint(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut ckpt).unwrap();

    // … but a receiver holds a *validly signed* different seq 11 (equivocation).
    let mut other11 = tv::frame(11, 11);
    other11.payload[0] ^= 0xFF;
    sign_audio_frame(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut other11).unwrap();
    let mut got = AudioSpanDigest::new();
    got.verify_and_push_frame_view(&vk, &ctx, &a10.view())
        .unwrap();
    got.verify_and_push_frame_view(&vk, &ctx, &other11.view())
        .unwrap();
    assert_eq!(
        audit_checkpoint(Some(&ckpt), &got, &ctx),
        CheckpointAudit::DigestMismatch
    );

    // Two validly signed frames with the same seq can never both enter one span.
    assert_eq!(
        got.verify_and_push_frame_view(&vk, &ctx, &a11.view()),
        Err(AudioWireError::SeqNotIncreasing { last: 11, next: 11 })
    );
}

#[test]
fn verify_and_push_absorbs_nothing_on_failure() {
    let k = key();
    let pub_bytes = k.verifying_key().to_bytes();
    let ctx = ctx_for(&pub_bytes);
    let vk = parse_session_pub(&pub_bytes).unwrap();
    let mut span = AudioSpanDigest::new();
    let mut bad = signed_frame(1, 1);
    bad.payload[0] ^= 1;
    assert_eq!(
        span.verify_and_push_frame_view(&vk, &ctx, &bad.view()),
        Err(AudioWireError::Crypto(WireCryptoError::VerifyFailed))
    );
    assert_eq!(span.count(), 0);
    assert_eq!(span.span(), None);
    // Key / context mismatch is rejected before any hashing.
    let other = parse_session_pub(
        &crate::wire_crypto::generate_signing_key()
            .verifying_key()
            .to_bytes(),
    )
    .unwrap();
    assert_eq!(
        span.verify_and_push_frame_view(&other, &ctx, &signed_frame(1, 1).view()),
        Err(AudioWireError::SessionPubMismatch)
    );
    assert_eq!(span.count(), 0);
    span.verify_and_push_frame_view(&vk, &ctx, &signed_frame(1, 1).view())
        .unwrap();
    assert_eq!(span.count(), 1);
}

#[test]
fn checkpoint_ceiling_is_enforced_on_the_sender_too() {
    let k = key();
    let pub_bytes = k.verifying_key().to_bytes();
    let ctx = ctx_for(&pub_bytes);
    let max = MAX_AUDIO_CHECKPOINT_FRAMES as u64;
    let mut span = AudioSpanDigest::new();
    for seq in 1..=max {
        span.push_frame(&ctx, &tv::frame(seq, seq)).unwrap();
    }
    let mut ok = span.to_checkpoint().unwrap();
    sign_audio_checkpoint(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut ok).unwrap();
    span.push_frame(&ctx, &tv::frame(max + 1, max + 1)).unwrap();
    assert_eq!(span.to_checkpoint(), Err(AudioWireError::SpanTooLong));
    // Even a hand-built over-long checkpoint cannot be signed or verified.
    let mut over = ok.clone();
    over.end_seq += 1;
    over.frame_count += 1;
    assert_eq!(
        sign_audio_checkpoint(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut over),
        Err(AudioWireError::SpanTooLong)
    );
    assert_eq!(
        verify_audio_checkpoint(&ctx, &over),
        Err(AudioWireError::SpanTooLong)
    );
}

#[test]
fn seq_jump_larger_than_tick_advance_is_not_trusted_as_loss() {
    // 2 frames "lost" but only 1 tick elapsed: impossible for an honest sender.
    assert_eq!(classify_seq_step(10, 100, 13, 101), SeqStep::Stale);
    assert_eq!(
        classify_seq_step(10, 100, 13, 103),
        SeqStep::MissingFrames { missing: 2 }
    );
}

#[test]
fn weak_session_pub_is_rejected() {
    // Identity point (y = 1): small-order, accepted by naive OTP verify, refused here.
    let mut identity = [0u8; 32];
    identity[0] = 1;
    assert_eq!(
        parse_session_pub(&identity).err(),
        Some(AudioWireError::WeakSessionPub)
    );
}

#[test]
fn cached_verifying_key_path_matches() {
    let f = signed_frame(42, 1000);
    let pub_bytes = key().verifying_key().to_bytes();
    let ctx = ctx_for(&pub_bytes);
    let vk = parse_session_pub(&pub_bytes).unwrap();
    verify_audio_frame_with(&vk, &ctx, &f).unwrap();
    let mut t = f.clone();
    t.seq += 1;
    assert!(verify_audio_frame_with(&vk, &ctx, &t).is_err());
    // A key that does not match ctx.session_pub fails closed.
    let other = parse_session_pub(
        &crate::wire_crypto::generate_signing_key()
            .verifying_key()
            .to_bytes(),
    )
    .unwrap();
    assert_eq!(
        verify_audio_frame_with(&other, &ctx, &f),
        Err(AudioWireError::SessionPubMismatch)
    );
    // Wrong-length keys are rejected at parse time (small-order keys fail `verify_strict`).
    assert!(parse_session_pub(&[0u8; 31]).is_err());
}

#[test]
fn stack_aad_matches_string_aad() {
    let key32 = [0x42u8; 32];
    // Cross-open between the allocating (String AAD) and buffer (stack AAD) paths proves
    // the AAD bytes are identical for max-width epoch and max-length room_id.
    let room = "r".repeat(ROOM_ID_MAX_BYTES);
    let mut sealed = Vec::new();
    wire_aead::seal_into(
        &key32,
        &room,
        u64::MAX,
        AeadKind::AudioCheckpoint,
        b"x",
        &mut sealed,
    )
    .unwrap();
    assert_eq!(
        wire_aead::open(&key32, &room, u64::MAX, AeadKind::AudioCheckpoint, &sealed).unwrap(),
        b"x"
    );
}

#[test]
fn wire_frame_has_no_stream_identity_and_overhead_is_pinned() {
    let k = key();
    let key32 = [0x42u8; 32];

    // Realistic counters: 24 kbps / 20 ms Opus = 60-byte payload.
    let mut f = tv::frame((1 << 28) - 1, (1 << 28) - 1);
    sign_audio_frame(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut f).unwrap();
    let plain = f.encode_to_vec();
    // No identity strings / session_pub on the wire.
    for needle in [
        tv::ROOM_ID.as_bytes(),
        tv::SENDER_SUB.as_bytes(),
        &k.verifying_key().to_bytes()[..],
    ] {
        assert!(!plain.windows(needle.len()).any(|w| w == needle));
    }
    let sealed = wire_aead::seal(&key32, tv::ROOM_ID, tv::EPOCH, AeadKind::Audio, &plain).unwrap();
    let overhead = sealed.len() - f.payload.len();
    assert!(
        overhead <= AUDIO_FRAME_OVERHEAD_REALISTIC_MAX,
        "overhead {overhead}"
    );
    // Exact pin: seq(1+4) + tick(1+4) + ts(1+6) + codec(2) + payload tag/len(2) + sig(2+64)
    // + AEAD 40 = 127.
    assert_eq!(overhead, 127);

    // Worst case: u64::MAX counters (10-byte varints).
    let mut w = tv::frame(u64::MAX, u64::MAX);
    w.timestamp_ms = u64::MAX;
    sign_audio_frame(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut w).unwrap();
    let worst = wire_aead::seal(
        &key32,
        tv::ROOM_ID,
        tv::EPOCH,
        AeadKind::Audio,
        &w.encode_to_vec(),
    )
    .unwrap();
    assert!(worst.len() - w.payload.len() <= AUDIO_FRAME_OVERHEAD_WORST_MAX);
    assert_eq!(AUDIO_AEAD_OVERHEAD, 40);
}

#[test]
fn max_size_frame_fits_wire_class() {
    let k = key();
    let mut f = tv::frame(u64::MAX, u64::MAX);
    f.timestamp_ms = u64::MAX;
    f.payload = vec![0xAB; MAX_AUDIO_PAYLOAD_BYTES];
    sign_audio_frame(&k, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, &mut f).unwrap();
    assert!(f.encode_to_vec().len() <= crate::decode_limits::MAX_AUDIO_FRAME_BYTES);
}
