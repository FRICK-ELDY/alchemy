//! x0149: wire contract tests via the public API (keys, Presence `session_pub`, prost round-trip,
//! decode limits, WireClass gates).

use alchemy_protocol::decode_limits::*;
use alchemy_protocol::wire_aead::{check_aead_envelope_bytes, AeadKind, AEAD_OVERHEAD};
use alchemy_protocol::wire_crypto::{generate_signing_key, sign_presence, verify_presence};
use alchemy_protocol::*;

fn ok_frame() -> AudioFrame {
    AudioFrame {
        seq: 1,
        capture_tick: 1,
        timestamp_ms: 1,
        codec: AudioCodec::Opus as i32,
        payload: vec![0; 60],
        sig: vec![0; 64],
    }
}

fn ok_ckpt() -> AudioCheckpoint {
    AudioCheckpoint {
        start_seq: 10,
        end_seq: 59,
        frame_count: 50,
        frames_digest: vec![0; AUDIO_DIGEST_BYTES],
        sig: vec![0; 64],
    }
}

#[test]
fn audio_keys_shape() {
    assert_eq!(
        audio_key("local", "wc", "abc-123"),
        "alchemy/dev/room/local/wc/audio/abc-123"
    );
    assert_eq!(
        audio_wildcard_key("local", "wc"),
        "alchemy/dev/room/local/wc/audio/*"
    );
}

#[test]
fn audio_sender_sub_roundtrip_from_key() {
    let sub = "11111111-2222-3333-4444-555555555555";
    let key = audio_key("local", "wc", sub);
    assert_eq!(audio_sender_sub_from_key("local", "wc", &key), Some(sub));
    // Pinned to this exact room / wire_cap.
    assert_eq!(audio_sender_sub_from_key("other", "wc", &key), None);
    assert_eq!(audio_sender_sub_from_key("local", "wc2", &key), None);
    assert_eq!(audio_sender_sub_from_key("loc", "wc", &key), None);
}

#[test]
fn audio_sender_sub_from_key_rejects_bad_shapes() {
    for key in [
        "alchemy/dev/room/local/wc/frame",
        "alchemy/dev/room/local/wc/audio/",
        "alchemy/dev/room/local/wc/audio/*",
        "alchemy/dev/room/local/wc/audio/a/b",
        "alchemy/dev/room/local/wc/audio/a*",
        "alchemy/dev/room/local/wc/audio/a$b",
        "alchemy/dev/room/local/wc/audio/a?b",
        "alchemy/dev/room/local/wc/audio/a#b",
        "alchemy/dev/room/local/wc/audio/a b",
        "/audio/abc",
        "audio/abc",
    ] {
        assert_eq!(audio_sender_sub_from_key("local", "wc", key), None, "{key}");
    }
    let long = "a".repeat(AUDIO_SENDER_SUB_MAX_BYTES + 1);
    assert_eq!(
        audio_sender_sub_from_key("local", "wc", &audio_key("local", "wc", &long)),
        None
    );
    assert_eq!(
        validate_audio_sender_sub(&long),
        Err(AudioSenderSubError::TooLong)
    );
    assert_eq!(
        validate_audio_sender_sub(""),
        Err(AudioSenderSubError::Empty)
    );
    assert_eq!(
        validate_audio_sender_sub("a/b"),
        Err(AudioSenderSubError::InvalidCharset)
    );
}

#[test]
fn presence_session_pub_roundtrips_and_is_signed() {
    let key = generate_signing_key();
    let host_pub = key.verifying_key().to_bytes();
    let mut state = PresenceState {
        revision: 1,
        assignments: vec![PresenceAssignment {
            sub: "alice-uuid".into(),
            entity_id: USER_ROOT_ENTITY_FIRST,
            session_pub: vec![0xAA; 32],
        }],
        protocol_pin: PROTOCOL_PIN.into(),
        ..Default::default()
    };
    sign_presence(&key, &mut state);
    let decoded = PresenceState::decode(state.encode_to_vec().as_slice()).unwrap();
    assert_eq!(decoded.assignments[0].session_pub, vec![0xAA; 32]);
    verify_presence(&host_pub, &decoded).unwrap();
    // session_pub is covered by host_sig.
    let mut forged = decoded;
    forged.assignments[0].session_pub = vec![0xBB; 32];
    assert!(verify_presence(&host_pub, &forged).is_err());
}

#[test]
fn audio_messages_roundtrip() {
    let frame = ok_frame();
    assert_eq!(
        AudioFrame::decode(frame.encode_to_vec().as_slice()).unwrap(),
        frame
    );
    let ckpt = ok_ckpt();
    assert_eq!(
        AudioCheckpoint::decode(ckpt.encode_to_vec().as_slice()).unwrap(),
        ckpt
    );
    let clip = VoiceReportClip {
        room_id: "local".into(),
        streams: vec![VoiceReportStream {
            sender_sub: "alice-uuid".into(),
            session_pub: vec![0xAA; 32],
            epoch: 2,
            frames: vec![frame],
            checkpoints: vec![ckpt],
        }],
    };
    assert_eq!(
        VoiceReportClip::decode(clip.encode_to_vec().as_slice()).unwrap(),
        clip
    );
}

#[test]
fn pin_is_bumped_for_x0149() {
    // Bumped from 0.27.0-x0149 to 0.28.0-s562 when InputEvent gained signed `grab_rot_*`.
    assert_eq!(PROTOCOL_PIN, "alchemy-protocol/0.28.0-s562");
}

#[test]
fn audio_wire_class_gates() {
    assert!(check_payload_bytes(WireClass::Audio, MAX_AUDIO_FRAME_BYTES).is_ok());
    assert!(matches!(
        check_payload_bytes(WireClass::Audio, MAX_AUDIO_FRAME_BYTES + 1),
        Err(DecodeLimitError::PayloadTooLarge {
            class: WireClass::Audio,
            ..
        })
    ));
    assert!(check_payload_bytes(WireClass::AudioCheckpoint, MAX_AUDIO_CHECKPOINT_BYTES).is_ok());
    assert!(matches!(
        check_payload_bytes(WireClass::AudioCheckpoint, MAX_AUDIO_CHECKPOINT_BYTES + 1),
        Err(DecodeLimitError::PayloadTooLarge {
            class: WireClass::AudioCheckpoint,
            ..
        })
    ));
    // AEAD envelope ceiling = plaintext ceiling + 40, per kind.
    assert!(
        check_aead_envelope_bytes(AeadKind::Audio, MAX_AUDIO_FRAME_BYTES + AEAD_OVERHEAD).is_ok()
    );
    assert!(
        check_aead_envelope_bytes(AeadKind::Audio, MAX_AUDIO_FRAME_BYTES + AEAD_OVERHEAD + 1)
            .is_err()
    );
    assert!(check_aead_envelope_bytes(
        AeadKind::AudioCheckpoint,
        MAX_AUDIO_CHECKPOINT_BYTES + AEAD_OVERHEAD + 1
    )
    .is_err());
    // Frames and checkpoints have distinct, per-kind ceilings.
    assert!(MAX_AUDIO_CHECKPOINT_BYTES < MAX_AUDIO_FRAME_BYTES);
}

#[test]
fn decode_audio_frame_checked_gates() {
    let bytes = ok_frame().encode_to_vec();
    assert_eq!(decode_audio_frame_checked(&bytes).unwrap(), ok_frame());
    assert!(matches!(
        decode_audio_frame_checked(&vec![0u8; MAX_AUDIO_FRAME_BYTES + 1]),
        Err(CheckedDecodeError::Limit(
            DecodeLimitError::PayloadTooLarge { .. }
        ))
    ));
    let mut big = ok_frame();
    big.payload = vec![0; MAX_AUDIO_PAYLOAD_BYTES + 1];
    assert!(matches!(
        decode_audio_frame_checked(&big.encode_to_vec()),
        Err(CheckedDecodeError::Limit(DecodeLimitError::BytesTooLong {
            field: "payload",
            ..
        }))
    ));
    let mut bad_codec = ok_frame();
    bad_codec.codec = 0;
    assert!(check_audio_frame(&bad_codec).is_err());
    bad_codec.codec = 99;
    assert!(check_audio_frame(&bad_codec).is_err());
    let mut long_sig = ok_frame();
    long_sig.sig = vec![0; 65];
    assert!(check_audio_frame(&long_sig).is_err());
    long_sig.sig = vec![0; 63];
    assert!(check_audio_frame(&long_sig).is_err());
    long_sig.sig = vec![];
    assert!(check_audio_frame(&long_sig).is_err());
}

#[test]
fn decode_audio_checkpoint_checked_gates() {
    let bytes = ok_ckpt().encode_to_vec();
    assert_eq!(decode_audio_checkpoint_checked(&bytes).unwrap(), ok_ckpt());
    for mutate in [
        (|c: &mut AudioCheckpoint| c.frame_count = 49) as fn(&mut AudioCheckpoint),
        |c| c.end_seq = c.start_seq - 1,
        |c| c.frames_digest = vec![0; 33],
        |c| c.frames_digest = vec![],
        |c| c.sig = vec![0; 65],
        |c| c.sig = vec![],
    ] {
        let mut c = ok_ckpt();
        mutate(&mut c);
        assert!(check_audio_checkpoint(&c).is_err());
    }
    // Max-width checkpoint still fits its class ceiling.
    let wide = AudioCheckpoint {
        start_seq: 0,
        end_seq: u64::from(u32::MAX) - 1,
        frame_count: u32::MAX,
        frames_digest: vec![0xFF; 32],
        sig: vec![0xFF; 64],
    };
    assert!(wide.encode_to_vec().len() <= MAX_AUDIO_CHECKPOINT_BYTES);
    // …but a count beyond the ~1 s ceiling is rejected.
    assert!(check_audio_checkpoint(&wide).is_err());
    let mut max_ok = ok_ckpt();
    max_ok.start_seq = 0;
    max_ok.end_seq = u64::from(MAX_AUDIO_CHECKPOINT_FRAMES) - 1;
    max_ok.frame_count = MAX_AUDIO_CHECKPOINT_FRAMES;
    assert!(check_audio_checkpoint(&max_ok).is_ok());
    max_ok.end_seq += 1;
    max_ok.frame_count += 1;
    assert!(check_audio_checkpoint(&max_ok).is_err());
}

#[test]
fn presence_session_pub_ceiling() {
    let mut state = PresenceState {
        assignments: vec![PresenceAssignment {
            sub: "a".into(),
            entity_id: 1,
            session_pub: vec![0; MAX_SESSION_PUB_BYTES],
        }],
        ..Default::default()
    };
    assert!(check_presence(&state).is_ok());
    state.assignments[0].session_pub = vec![0; MAX_SESSION_PUB_BYTES + 1];
    assert!(matches!(
        check_presence(&state),
        Err(DecodeLimitError::BytesTooLong {
            field: "assignment.session_pub",
            ..
        })
    ));
}

#[test]
fn voice_report_clip_limits() {
    let stream = VoiceReportStream {
        sender_sub: "alice".into(),
        session_pub: vec![0; 32],
        epoch: 1,
        frames: vec![ok_frame()],
        checkpoints: vec![ok_ckpt()],
    };
    let clip = |streams: Vec<VoiceReportStream>| VoiceReportClip {
        room_id: "local".into(),
        streams,
    };
    assert!(check_voice_report_clip(&clip(vec![stream.clone()])).is_ok());
    assert!(
        check_voice_report_clip(&clip(vec![stream.clone(); MAX_VOICE_REPORT_STREAMS + 1])).is_err()
    );

    let mut s = stream.clone();
    s.frames = vec![ok_frame(); MAX_VOICE_REPORT_FRAMES_PER_STREAM + 1];
    assert!(check_voice_report_clip(&clip(vec![s])).is_err());

    let mut s = stream.clone();
    s.checkpoints = vec![ok_ckpt(); MAX_VOICE_REPORT_CHECKPOINTS_PER_STREAM + 1];
    assert!(check_voice_report_clip(&clip(vec![s])).is_err());

    let mut s = stream.clone();
    s.frames[0].codec = 0;
    assert!(check_voice_report_clip(&clip(vec![s])).is_err());

    // Stream identity: exact 32-byte session_pub, valid key-segment sender_sub.
    let mut s = stream.clone();
    s.session_pub = vec![0; 31];
    assert!(check_voice_report_clip(&clip(vec![s])).is_err());
    let mut s = stream.clone();
    s.session_pub = vec![];
    assert!(check_voice_report_clip(&clip(vec![s])).is_err());
    let mut s = stream;
    s.sender_sub = "a/b".into();
    assert!(check_voice_report_clip(&clip(vec![s])).is_err());
}

#[test]
fn voice_report_clip_checked_decode_gates_bytes_first() {
    let stream = VoiceReportStream {
        sender_sub: "alice".into(),
        session_pub: vec![0; 32],
        epoch: 1,
        frames: vec![ok_frame()],
        checkpoints: vec![ok_ckpt()],
    };
    let clip = VoiceReportClip {
        room_id: "local".into(),
        streams: vec![stream],
    };
    assert_eq!(
        decode_voice_report_clip_checked(&clip.encode_to_vec()).unwrap(),
        clip
    );
    assert!(matches!(
        decode_voice_report_clip_checked(&vec![0u8; MAX_VOICE_REPORT_BYTES + 1]),
        Err(CheckedDecodeError::Limit(
            DecodeLimitError::PayloadTooLarge {
                class: WireClass::VoiceReport,
                ..
            }
        ))
    ));
}

#[test]
fn view_decode_matches_prost_and_is_zero_copy() {
    for (seq, tick, ts, plen) in [
        (0u64, 0u64, 0u64, 0usize),
        (1, 1, 1, 60),
        (u64::MAX, u64::MAX, u64::MAX, 1275),
        (1 << 28, 5, 1_700_000_000_123, 127),
        (7, 9, 11, 128),
    ] {
        let f = AudioFrame {
            seq,
            capture_tick: tick,
            timestamp_ms: ts,
            codec: AudioCodec::Opus as i32,
            payload: (0..plen).map(|i| i as u8).collect(),
            sig: vec![0x5A; 64],
        };
        let bytes = f.encode_to_vec();
        let v = decode_audio_frame_view_checked(&bytes).unwrap();
        assert_eq!(v, f.view());
        // Zero-copy: the slices point into the input buffer.
        let range = bytes.as_ptr_range();
        assert!(plen == 0 || range.contains(&v.payload.as_ptr()));
        assert!(range.contains(&v.sig.as_ptr()));
    }
}

#[test]
fn view_decode_rejects_like_checked_decode() {
    // Oversize before parse.
    assert!(matches!(
        decode_audio_frame_view_checked(&vec![0u8; MAX_AUDIO_FRAME_BYTES + 1]),
        Err(CheckedDecodeError::Limit(
            DecodeLimitError::PayloadTooLarge { .. }
        ))
    ));
    // Limits.
    let mut f = ok_frame();
    f.codec = 0;
    assert!(matches!(
        decode_audio_frame_view_checked(&f.encode_to_vec()),
        Err(CheckedDecodeError::Limit(
            DecodeLimitError::ValueOutOfRange { field: "codec", .. }
        ))
    ));
    let mut f = ok_frame();
    f.payload = vec![0; MAX_AUDIO_PAYLOAD_BYTES + 1];
    assert!(decode_audio_frame_view_checked(&f.encode_to_vec()).is_err());
    let mut f = ok_frame();
    f.sig = vec![0; 63];
    assert!(decode_audio_frame_view_checked(&f.encode_to_vec()).is_err());

    // Malformed wire bytes.
    let good = ok_frame().encode_to_vec();
    for cut in 1..good.len() {
        // Every strict prefix either parses to something that fails limits or is malformed;
        // it must never succeed with a different, fully valid frame.
        if let Ok(v) = decode_audio_frame_view_checked(&good[..cut]) {
            panic!("prefix of {cut} bytes unexpectedly valid: {v:?}");
        }
    }
    // Field tag 0, wrong wire type on a known field, groups, truncated varint.
    for bad in [
        &[0x00u8, 0x00][..],
        &[0x08, 0x01, 0x28, 0x01][..], // field 5 (payload) as varint
        &[0x0B][..],                   // start-group
        &[0x08, 0x80][..],             // truncated varint
        &[0x2A, 0x05, 0x01][..],       // payload length beyond buffer
    ] {
        assert!(
            matches!(
                decode_audio_frame_view_checked(bad),
                Err(CheckedDecodeError::Malformed(_))
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn view_decode_follows_prost_semantics_for_unknown_and_duplicate_fields() {
    let f = ok_frame();
    let mut bytes = f.encode_to_vec();
    // Unknown fields of every skippable wire type are ignored (prost parity).
    bytes.extend_from_slice(&[0x78, 0x07]); // field 15 varint
    bytes.extend_from_slice(&[0x79, 1, 2, 3, 4, 5, 6, 7, 8]); // field 15 fixed64
    bytes.extend_from_slice(&[0x7A, 0x02, 0xAA, 0xBB]); // field 15 len-delimited
    bytes.extend_from_slice(&[0x7D, 1, 2, 3, 4]); // field 15 fixed32
    assert_eq!(AudioFrame::decode(bytes.as_slice()).unwrap(), f);
    assert_eq!(decode_audio_frame_view_checked(&bytes).unwrap(), f.view());
    // Last occurrence wins for scalars.
    bytes.extend_from_slice(&[0x08, 0x2A]); // seq = 42
    let prost = AudioFrame::decode(bytes.as_slice()).unwrap();
    assert_eq!(prost.seq, 42);
    assert_eq!(
        decode_audio_frame_view_checked(&bytes).unwrap().seq,
        prost.seq
    );
}

#[test]
fn view_decode_key_overflow_and_group_policy() {
    let f = ok_frame();
    // A field key above u32::MAX is rejected by prost and by the view (parity).
    let mut bad_key = f.encode_to_vec();
    bad_key.extend_from_slice(&[0x80, 0x80, 0x80, 0x80, 0x20, 0x00]); // key = 2^32 (field 2^29, wt 0)
    assert!(AudioFrame::decode(bad_key.as_slice()).is_err());
    assert!(matches!(
        decode_audio_frame_view_checked(&bad_key),
        Err(CheckedDecodeError::Malformed(_))
    ));
    // Documented divergence: prost skips unknown group fields, the view rejects them
    // (stricter; no encoder of this contract emits groups).
    let mut grouped = f.encode_to_vec();
    grouped.extend_from_slice(&[0x7B, 0x7C]); // field 15 start-group / end-group
    assert!(AudioFrame::decode(grouped.as_slice()).is_ok());
    assert!(decode_audio_frame_view_checked(&grouped).is_err());
}

#[test]
fn voice_report_counts_are_enforced_before_prost_allocates() {
    // 16-bit streams of empty frames: each `AudioFrame` is the 2 bytes `0x22 0x00`.
    let mut stream = Vec::new();
    stream.extend_from_slice(&[0x0A, 0x01, b'a']); // sender_sub = "a"
    for _ in 0..=MAX_VOICE_REPORT_FRAMES_PER_STREAM {
        stream.extend_from_slice(&[0x22, 0x00]); // frames (field 4), empty
    }
    let mut clip = vec![0x12];
    // len varint of the stream body
    let mut n = stream.len();
    while n >= 0x80 {
        clip.push((n as u8 & 0x7F) | 0x80);
        n >>= 7;
    }
    clip.push(n as u8);
    clip.extend_from_slice(&stream);
    assert!(clip.len() < MAX_VOICE_REPORT_BYTES);
    assert!(matches!(
        decode_voice_report_clip_checked(&clip),
        Err(CheckedDecodeError::Limit(
            DecodeLimitError::TooManyEntries {
                field: "stream.frames",
                ..
            }
        ))
    ));

    // Too many streams: 65 empty streams (`0x12 0x00`).
    let streams: Vec<u8> = (0..=MAX_VOICE_REPORT_STREAMS)
        .flat_map(|_| [0x12u8, 0x00])
        .collect();
    assert!(matches!(
        decode_voice_report_clip_checked(&streams),
        Err(CheckedDecodeError::Limit(
            DecodeLimitError::TooManyEntries {
                field: "streams",
                ..
            }
        ))
    ));

    // Wrong wire type for `streams` / `frames`, and truncation, are malformed.
    for bad in [
        &[0x10u8, 0x01][..],           // streams (field 2) as varint
        &[0x12, 0x02, 0x20, 0x01][..], // frames (field 4) as varint inside a stream
        &[0x12, 0x05, 0x22][..],       // stream body truncated
    ] {
        assert!(
            matches!(
                decode_voice_report_clip_checked(bad),
                Err(CheckedDecodeError::Malformed(_))
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn presence_session_pub_must_be_empty_or_32_bytes() {
    let mk = |len: usize| PresenceState {
        assignments: vec![PresenceAssignment {
            sub: "a".into(),
            entity_id: 1,
            session_pub: vec![0; len],
        }],
        ..Default::default()
    };
    assert!(check_presence(&mk(0)).is_ok());
    assert!(check_presence(&mk(32)).is_ok());
    for len in [1, 31, 33] {
        assert!(check_presence(&mk(len)).is_err(), "len {len}");
    }
}
