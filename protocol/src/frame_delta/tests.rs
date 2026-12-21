use std::error::Error;

use alchemy_protocol_fb::{
    root_as_frame_delta_with_opts, EntityPose, FrameDelta, FrameDeltaArgs, Quatd, Rgba32, Vec3d,
    VisualOverride,
};
use flatbuffers::FlatBufferBuilder;

use crate::decode_limits::{
    DecodeLimitError, MAX_FRAME_BYTES, MAX_FRAME_REMOVES, MAX_FRAME_UPSERTS, MAX_VISUAL_OVERRIDES,
};
use crate::wire_crypto::{public_key_bytes, SigningKey, WireCryptoError};
use crate::USER_ROOT_SLOTS_MAX;

use super::decode::{
    check_frame_delta, decode_frame_delta_payload_checked, parse_host_pub,
    verify_and_decode_frame_delta, verify_and_decode_frame_delta_with_key,
};
use super::encode::{
    build_frame_delta_payload, encode_signed_frame_delta_into, sign_frame_delta_into,
    FrameDeltaInput,
};
use super::envelope::{
    frame_delta_verifier_options, FrameDeltaError, FRAME_DELTA_DOMAIN, FRAME_DELTA_HEADER_LEN,
    FRAME_DELTA_SIG_LEN,
};
use super::test_vector as tv;

type TestResult = Result<(), Box<dyn Error>>;

fn read_golden_hex(name: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    let path = format!(
        "{}/testdata/frame_delta/{}",
        env!("CARGO_MANIFEST_DIR"),
        name
    );
    let text = std::fs::read_to_string(&path)?;
    Ok(hex::decode(text.trim())?)
}

#[test]
fn roundtrip_full_envelope_preserves_all_fields() -> TestResult {
    let key = tv::key();
    let host_pub = public_key_bytes(&key);
    let envelope = tv::encode_full_envelope()?;

    assert!(envelope.len() >= FRAME_DELTA_HEADER_LEN);
    assert_eq!(
        &envelope[FRAME_DELTA_SIG_LEN..FRAME_DELTA_HEADER_LEN],
        &FRAME_DELTA_DOMAIN
    );

    let delta = verify_and_decode_frame_delta(&host_pub, &envelope)?;
    assert_eq!(delta.tick(), 42);
    assert_eq!(delta.host_time_ms(), 1_700_000_001_234);
    assert_eq!(delta.sim_tick(), 84);
    assert_eq!(delta.scene_rev(), 7);
    assert_eq!(delta.redundancy(), 2);

    let upserts = delta.upserts().ok_or("missing upserts")?;
    assert_eq!(upserts.len(), 2);
    assert_eq!(upserts.get(0).id(), 7);
    assert_eq!(upserts.get(0).holder(), 1);
    assert_eq!(upserts.get(0).pos().x(), 1.5);
    assert_eq!(upserts.get(1).id(), 42);
    assert_eq!(upserts.get(1).holder(), 0);

    let removes = delta.removes().ok_or("missing removes")?;
    assert_eq!(removes.len(), 2);
    assert_eq!(removes.get(0), 99);
    assert_eq!(removes.get(1), 100);

    let acked = delta.acked_intent_seq().ok_or("missing acked_intent_seq")?;
    assert_eq!(acked.len(), 3);
    assert_eq!(acked.get(0), 10);
    assert_eq!(acked.get(1), 0);
    assert_eq!(acked.get(2), 42);

    let overrides = delta.visual_overrides().ok_or("missing visual_overrides")?;
    assert_eq!(overrides.len(), 2);
    assert_eq!(overrides.get(0).component_id(), 1001);
    assert_eq!(overrides.get(0).kind(), 1);
    assert_eq!(overrides.get(1).component_id(), 2002);
    assert_eq!(overrides.get(1).kind(), 2);
    Ok(())
}

#[test]
fn rejects_truncated_envelopes_and_payloads() -> TestResult {
    let key = tv::key();
    let vk = parse_host_pub(&public_key_bytes(&key))?;

    for short_len in [0usize, 1, 63, 64, 71] {
        let buf = vec![0u8; short_len];
        let err = verify_and_decode_frame_delta_with_key(&vk, &buf);
        assert!(
            matches!(err, Err(FrameDeltaError::EnvelopeTooShort { len, min: 72 }) if len == short_len),
            "len={short_len} should fail with EnvelopeTooShort, got {err:?}"
        );
    }

    // Validly signed empty fb_payload (72B total) must fail Verifier.
    let mut empty_fb = Vec::new();
    sign_frame_delta_into(&key, &[], &mut empty_fb)?;
    assert!(matches!(
        verify_and_decode_frame_delta_with_key(&vk, &empty_fb),
        Err(FrameDeltaError::InvalidFlatBuffer(_))
    ));

    // Truncated signed fb_payload must fail Verifier.
    let mut builder = FlatBufferBuilder::with_capacity(256);
    let full_fb = build_frame_delta_payload(
        &mut builder,
        &FrameDeltaInput {
            tick: 9,
            upserts: &[tv::sample_pose_primary()],
            ..Default::default()
        },
    );
    let truncated_fb = &full_fb[..full_fb.len() / 2];
    let mut env = Vec::new();
    sign_frame_delta_into(&key, truncated_fb, &mut env)?;
    assert!(matches!(
        verify_and_decode_frame_delta_with_key(&vk, &env),
        Err(FrameDeltaError::InvalidFlatBuffer(_))
    ));
    Ok(())
}

#[test]
fn rejects_invalid_domain_header_before_signature_check() -> TestResult {
    let key = tv::key();
    let vk = parse_host_pub(&public_key_bytes(&key))?;
    let mut env = tv::encode_minimal_envelope()?;
    env[FRAME_DELTA_SIG_LEN..FRAME_DELTA_HEADER_LEN].copy_from_slice(b"ALCHFD02");

    let err = verify_and_decode_frame_delta_with_key(&vk, &env);
    assert!(matches!(
        err,
        Err(FrameDeltaError::InvalidDomainHeader(got)) if got == *b"ALCHFD02"
    ));

    // Even if re-signed with the wrong domain header, receiver must still reject it.
    use ed25519_dalek::Signer;
    let sig = key.sign(&env[FRAME_DELTA_SIG_LEN..]).to_bytes();
    env[..FRAME_DELTA_SIG_LEN].copy_from_slice(&sig);
    let err2 = verify_and_decode_frame_delta_with_key(&vk, &env);
    assert!(matches!(
        err2,
        Err(FrameDeltaError::InvalidDomainHeader(got)) if got == *b"ALCHFD02"
    ));
    Ok(())
}

#[test]
fn rejects_signature_bit_flips_and_wrong_key() -> TestResult {
    let key = tv::key();
    let vk = parse_host_pub(&public_key_bytes(&key))?;
    let env = tv::encode_full_envelope()?;

    for bit_pos in [0usize, 31, 63, FRAME_DELTA_HEADER_LEN, env.len() - 1] {
        let mut tampered = env.clone();
        tampered[bit_pos] ^= 0x01;
        let err = verify_and_decode_frame_delta_with_key(&vk, &tampered);
        assert!(
            matches!(
                err,
                Err(FrameDeltaError::Crypto(WireCryptoError::VerifyFailed))
            ),
            "bit flip at {bit_pos} must fail signature verification, got {err:?}"
        );
    }

    let other_key = SigningKey::from_bytes(&[0x99; 32]);
    let other_pub = public_key_bytes(&other_key);
    assert!(matches!(
        verify_and_decode_frame_delta(&other_pub, &env),
        Err(FrameDeltaError::Crypto(WireCryptoError::VerifyFailed))
    ));
    assert!(matches!(
        verify_and_decode_frame_delta(&[0u8; 16], &env),
        Err(FrameDeltaError::Crypto(WireCryptoError::BadPublicKeyLen(
            16
        )))
    ));
    Ok(())
}

#[test]
fn rejects_missing_or_wrong_file_identifier() -> TestResult {
    let mut builder = FlatBufferBuilder::with_capacity(256);
    let root = FrameDelta::create(&mut builder, &FrameDeltaArgs::default());
    builder.finish(root, None);
    let no_id = builder.finished_data().to_vec();
    assert!(matches!(
        decode_frame_delta_payload_checked(&no_id),
        Err(FrameDeltaError::MissingFileIdentifier)
    ));

    builder.reset();
    let root2 = FrameDelta::create(&mut builder, &FrameDeltaArgs::default());
    builder.finish(root2, Some("XXXX"));
    let wrong_id = builder.finished_data().to_vec();
    assert!(matches!(
        decode_frame_delta_payload_checked(&wrong_id),
        Err(FrameDeltaError::MissingFileIdentifier)
    ));
    Ok(())
}

#[test]
fn rejects_out_of_bounds_offsets_and_crafted_tables() {
    // 1. Root offset pointing past end of buffer, with valid ALFD file identifier.
    let mut oob_root = vec![0u8; 16];
    oob_root[0..4].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    oob_root[4..8].copy_from_slice(b"ALFD");
    assert!(matches!(
        decode_frame_delta_payload_checked(&oob_root),
        Err(FrameDeltaError::InvalidFlatBuffer(_))
    ));

    // 2. Out-of-bounds vtable soffset (points before buffer start / past buffer end).
    let mut oob_vtable = vec![0u8; 32];
    oob_vtable[0..4].copy_from_slice(&16u32.to_le_bytes()); // root at offset 16
    oob_vtable[4..8].copy_from_slice(b"ALFD");
    oob_vtable[16..20].copy_from_slice(&(-1024i32).to_le_bytes());
    assert!(matches!(
        decode_frame_delta_payload_checked(&oob_vtable),
        Err(FrameDeltaError::InvalidFlatBuffer(_))
    ));

    // 3. Crafted table with valid vtable pointing `removes` (field 6, vtable byte 16) to a
    // self-overlapping / out-of-bounds vector length (0x7fff_ffff).
    let mut crafted_vec = vec![0u8; 64];
    crafted_vec[0..4].copy_from_slice(&32u32.to_le_bytes()); // root table at 32
    crafted_vec[4..8].copy_from_slice(b"ALFD");
    // vtable at offset 12 (soffset = 32 - 12 = 20):
    // vtable_size = 18 (header 4 + 7 fields * 2 = 18), object_size = 8
    crafted_vec[12..14].copy_from_slice(&18u16.to_le_bytes());
    crafted_vec[14..16].copy_from_slice(&8u16.to_le_bytes());
    // field 6 (`removes`) at vtable offset 4 + 6*2 = 16 -> table field offset 4
    crafted_vec[28..30].copy_from_slice(&4u16.to_le_bytes());
    // table at 32: soffset = 20 (points to vtable at 12)
    crafted_vec[32..36].copy_from_slice(&20i32.to_le_bytes());
    // field `removes` at 36: uoffset = 4 -> vector starts at 40
    crafted_vec[36..40].copy_from_slice(&4u32.to_le_bytes());
    // vector length at 40: huge count overflowing buffer
    crafted_vec[40..44].copy_from_slice(&0x7fff_ffffu32.to_le_bytes());
    assert!(matches!(
        decode_frame_delta_payload_checked(&crafted_vec),
        Err(FrameDeltaError::InvalidFlatBuffer(_))
    ));
}

#[test]
fn rejects_payload_and_vector_count_limits() -> TestResult {
    let key = tv::key();
    let vk = parse_host_pub(&public_key_bytes(&key))?;

    // Oversize envelope (> MAX_FRAME_BYTES).
    let oversize_env = vec![0u8; MAX_FRAME_BYTES + 1];
    assert!(matches!(
        verify_and_decode_frame_delta_with_key(&vk, &oversize_env),
        Err(FrameDeltaError::PayloadTooLarge { .. })
    ));

    // Oversize raw fb_payload.
    let oversize_fb = vec![0u8; MAX_FRAME_BYTES + 1];
    assert!(matches!(
        decode_frame_delta_payload_checked(&oversize_fb),
        Err(FrameDeltaError::PayloadTooLarge { .. })
    ));

    // Signer also fails closed if total envelope would exceed MAX_FRAME_BYTES.
    let mut out = Vec::new();
    let near_max_fb = vec![0u8; MAX_FRAME_BYTES - FRAME_DELTA_HEADER_LEN + 1];
    assert!(matches!(
        sign_frame_delta_into(&key, &near_max_fb, &mut out),
        Err(FrameDeltaError::PayloadTooLarge { .. })
    ));
    assert!(out.is_empty());

    let mut builder = FlatBufferBuilder::with_capacity(128 * 1024);

    // removes > MAX_FRAME_REMOVES
    let removes = vec![1u32; MAX_FRAME_REMOVES + 1];
    let fb = build_frame_delta_payload(
        &mut builder,
        &FrameDeltaInput {
            removes: &removes,
            ..Default::default()
        },
    );
    assert!(matches!(
        decode_frame_delta_payload_checked(fb),
        Err(FrameDeltaError::Limit(DecodeLimitError::TooManyEntries {
            field: "removes",
            ..
        }))
    ));

    // acked_intent_seq > USER_ROOT_SLOTS_MAX
    let acked = vec![0u64; USER_ROOT_SLOTS_MAX + 1];
    let fb = build_frame_delta_payload(
        &mut builder,
        &FrameDeltaInput {
            acked_intent_seq: &acked,
            ..Default::default()
        },
    );
    assert!(matches!(
        decode_frame_delta_payload_checked(fb),
        Err(FrameDeltaError::Limit(DecodeLimitError::TooManyEntries {
            field: "acked_intent_seq",
            ..
        }))
    ));

    // visual_overrides > MAX_VISUAL_OVERRIDES
    let overrides = vec![VisualOverride::new(1, 1, 0.0, 0.0, 0.0); MAX_VISUAL_OVERRIDES + 1];
    let fb = build_frame_delta_payload(
        &mut builder,
        &FrameDeltaInput {
            visual_overrides: &overrides,
            ..Default::default()
        },
    );
    assert!(matches!(
        decode_frame_delta_payload_checked(fb),
        Err(FrameDeltaError::Limit(DecodeLimitError::TooManyEntries {
            field: "visual_overrides",
            ..
        }))
    ));

    // holder > USER_ROOT_SLOTS_MAX
    let bad_holder = EntityPose::new(
        1,
        (USER_ROOT_SLOTS_MAX as u32) + 1,
        &Vec3d::new(0.0, 0.0, 0.0),
        &Quatd::new(0.0, 0.0, 0.0, 1.0),
        &Vec3d::new(1.0, 1.0, 1.0),
        &Rgba32::new(1.0, 1.0, 1.0, 1.0),
    );
    let fb = build_frame_delta_payload(
        &mut builder,
        &FrameDeltaInput {
            upserts: &[bad_holder],
            ..Default::default()
        },
    );
    assert!(matches!(
        decode_frame_delta_payload_checked(fb),
        Err(FrameDeltaError::Limit(DecodeLimitError::ValueOutOfRange {
            field: "entity.holder",
            ..
        }))
    ));
    Ok(())
}

#[test]
fn rejects_non_finite_floats_and_zero_quaternion() -> TestResult {
    let mut builder = FlatBufferBuilder::with_capacity(512);

    let nan_pos = EntityPose::new(
        1,
        0,
        &Vec3d::new(f64::NAN, 0.0, 0.0),
        &Quatd::new(0.0, 0.0, 0.0, 1.0),
        &Vec3d::new(1.0, 1.0, 1.0),
        &Rgba32::new(1.0, 1.0, 1.0, 1.0),
    );
    let fb = build_frame_delta_payload(
        &mut builder,
        &FrameDeltaInput {
            upserts: &[nan_pos],
            ..Default::default()
        },
    );
    assert!(matches!(
        decode_frame_delta_payload_checked(fb),
        Err(FrameDeltaError::NonFiniteEntity { index: 0 })
    ));

    let inf_color = EntityPose::new(
        2,
        0,
        &Vec3d::new(0.0, 0.0, 0.0),
        &Quatd::new(0.0, 0.0, 0.0, 1.0),
        &Vec3d::new(1.0, 1.0, 1.0),
        &Rgba32::new(1.0, f32::INFINITY, 1.0, 1.0),
    );
    let fb = build_frame_delta_payload(
        &mut builder,
        &FrameDeltaInput {
            upserts: &[tv::sample_pose_primary(), inf_color],
            ..Default::default()
        },
    );
    assert!(matches!(
        decode_frame_delta_payload_checked(fb),
        Err(FrameDeltaError::NonFiniteEntity { index: 1 })
    ));

    let zero_quat = EntityPose::new(
        3,
        0,
        &Vec3d::new(0.0, 0.0, 0.0),
        &Quatd::new(0.0, 0.0, 0.0, 0.0),
        &Vec3d::new(1.0, 1.0, 1.0),
        &Rgba32::new(1.0, 1.0, 1.0, 1.0),
    );
    let fb = build_frame_delta_payload(
        &mut builder,
        &FrameDeltaInput {
            upserts: &[zero_quat],
            ..Default::default()
        },
    );
    assert!(matches!(
        decode_frame_delta_payload_checked(fb),
        Err(FrameDeltaError::ZeroQuaternion { index: 0 })
    ));

    let tiny_quat = EntityPose::new(
        4,
        0,
        &Vec3d::new(0.0, 0.0, 0.0),
        &Quatd::new(1e-13, 0.0, 0.0, 0.0),
        &Vec3d::new(1.0, 1.0, 1.0),
        &Rgba32::new(1.0, 1.0, 1.0, 1.0),
    );
    let fb = build_frame_delta_payload(
        &mut builder,
        &FrameDeltaInput {
            upserts: &[tiny_quat],
            ..Default::default()
        },
    );
    assert!(matches!(
        decode_frame_delta_payload_checked(fb),
        Err(FrameDeltaError::ZeroQuaternion { index: 0 })
    ));

    let nan_override = VisualOverride::new(5, 1, 1.0, f32::NAN, 0.0);
    let fb = build_frame_delta_payload(
        &mut builder,
        &FrameDeltaInput {
            visual_overrides: &[nan_override],
            ..Default::default()
        },
    );
    assert!(matches!(
        decode_frame_delta_payload_checked(fb),
        Err(FrameDeltaError::NonFiniteVisualOverride { index: 0 })
    ));

    let mut env = Vec::new();
    let key = tv::key();
    encode_signed_frame_delta_into(
        &key,
        &mut builder,
        &FrameDeltaInput {
            visual_overrides: &[VisualOverride::new(5, 1, 0.0, 0.0, f32::NEG_INFINITY)],
            ..Default::default()
        },
        &mut env,
    )?;
    assert!(matches!(
        verify_and_decode_frame_delta(&public_key_bytes(&key), &env),
        Err(FrameDeltaError::NonFiniteVisualOverride { index: 0 })
    ));
    Ok(())
}

#[test]
fn golden_vectors_match_and_verify() -> TestResult {
    let key = tv::key();
    let expected_pub = public_key_bytes(&key);

    let host_pub = read_golden_hex("host_pub.hex")?;
    let minimal = read_golden_hex("frame_delta_minimal.bin.hex")?;
    let full = read_golden_hex("frame_delta_full.bin.hex")?;

    assert_eq!(host_pub, expected_pub);
    assert_eq!(minimal, tv::encode_minimal_envelope()?);
    assert_eq!(full, tv::encode_full_envelope()?);

    let d_min = verify_and_decode_frame_delta(&host_pub, &minimal)?;
    assert_eq!(d_min.tick(), 1);
    assert!(d_min.upserts().is_none());

    let d_full = verify_and_decode_frame_delta(&host_pub, &full)?;
    assert_eq!(d_full.tick(), 42);
    assert_eq!(d_full.upserts().map(|v| v.len()), Some(2));
    assert_eq!(d_full.visual_overrides().map(|v| v.len()), Some(2));
    Ok(())
}

#[test]
fn rejects_weak_host_public_key() {
    // Compressed Ed25519 identity point (order 1, weak key).
    let mut identity = [0u8; 32];
    identity[0] = 1;
    assert_eq!(
        parse_host_pub(&identity),
        Err(WireCryptoError::BadPublicKey)
    );
}

#[test]
fn rejects_dag_amplification_exceeding_max_apparent_size() {
    // Buffer itself is ~140 KiB (< MAX_FRAME_BYTES = 256 KiB), but two vectors
    // (`upserts` + `visual_overrides`) alias the same ~135 KiB slice so apparent
    // size exceeds `max_apparent_size` (256 KiB).
    let shared_vec_pos: usize = 64;
    let buf_len = 150 * 1024;
    let mut buf = vec![0u8; buf_len];
    buf[0..4].copy_from_slice(&36u32.to_le_bytes()); // root table at 36
    buf[4..8].copy_from_slice(b"ALFD");
    // vtable at offset 12 (soffset = 36 - 12 = 24):
    // vtable_size = 22 (header 4 + 9 fields * 2), object_size = 12
    buf[12..14].copy_from_slice(&22u16.to_le_bytes());
    buf[14..16].copy_from_slice(&12u16.to_le_bytes());
    // field 5 (`upserts`) at vtable offset 14 (byte 26) -> table offset 4
    buf[26..28].copy_from_slice(&4u16.to_le_bytes());
    // field 8 (`visual_overrides`) at vtable offset 20 (byte 32) -> table offset 8
    buf[32..34].copy_from_slice(&8u16.to_le_bytes());
    // table at 36: soffset = 24 -> vtable at 12
    buf[36..40].copy_from_slice(&24i32.to_le_bytes());
    // field `upserts` at 40: uoffset points to `shared_vec_pos` (64)
    let upserts_uoff = (shared_vec_pos - 40) as u32;
    buf[40..44].copy_from_slice(&upserts_uoff.to_le_bytes());
    // field `visual_overrides` at 44: uoffset points to `shared_vec_pos + 8` (72)
    let ov_pos = shared_vec_pos + 8;
    let ov_uoff = (ov_pos - 44) as u32;
    buf[44..48].copy_from_slice(&ov_uoff.to_le_bytes());
    // vector 1 (`upserts`) at 64: len = 1400 (1400 * 104 = 145,600B)
    buf[shared_vec_pos..shared_vec_pos + 4].copy_from_slice(&1_400u32.to_le_bytes());
    // vector 2 (`visual_overrides`) at 72: len = 5000 (5000 * 24 = 120,000B) -> total apparent 265,600B > 262,144B
    buf[ov_pos..ov_pos + 4].copy_from_slice(&5_000u32.to_le_bytes());

    let err = decode_frame_delta_payload_checked(&buf);
    assert!(
        matches!(
            err,
            Err(FrameDeltaError::InvalidFlatBuffer(
                flatbuffers::InvalidFlatbuffer::ApparentSizeTooLarge
            ))
        ),
        "expected ApparentSizeTooLarge, got {err:?}"
    );
}

#[test]
fn check_frame_delta_rejects_too_many_upserts() -> TestResult {
    let mut builder = FlatBufferBuilder::with_capacity(512 * 1024);
    let upserts = vec![tv::sample_pose_primary(); MAX_FRAME_UPSERTS + 1];
    let fb = build_frame_delta_payload(
        &mut builder,
        &FrameDeltaInput {
            upserts: &upserts,
            ..Default::default()
        },
    );
    let mut relaxed_opts = frame_delta_verifier_options();
    relaxed_opts.max_apparent_size = 1024 * 1024;
    let delta = root_as_frame_delta_with_opts(&relaxed_opts, fb)?;
    let err = check_frame_delta(&delta);
    assert!(matches!(
        err,
        Err(FrameDeltaError::Limit(DecodeLimitError::TooManyEntries {
            field: "upserts",
            ..
        }))
    ));
    Ok(())
}
