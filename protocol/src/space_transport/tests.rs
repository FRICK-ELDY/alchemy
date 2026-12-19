use super::*;

#[test]
fn shared_carriage_vectors() {
    assert_shared_carriage_vectors();
}

#[test]
fn control_never_datagram() {
    assert_eq!(
        required_carriage(KIND_CONTROL, 8, 1200).unwrap(),
        Carriage::ControlStream
    );
    assert_eq!(
        assert_inbound_carriage(KIND_ECHO_CONTROL, 4, 1200, Carriage::Datagram),
        Err(CarriageError::CarriageMismatch)
    );
}

#[test]
fn datagram_echo_rejects_oversized() {
    assert!(matches!(
        required_carriage(KIND_ECHO_DATAGRAM, 2000, 1200),
        Err(CarriageError::DatagramTooLarge { .. })
    ));
}

#[test]
fn frame_delta_splits_to_uni_when_large() {
    assert_eq!(
        required_carriage(KIND_FRAME_DELTA, 100, 1200).unwrap(),
        Carriage::Datagram
    );
    // wire = 1194 + 6 == 1200 → still Datagram; 1195 + 6 == 1201 → UniStream
    assert_eq!(
        required_carriage(KIND_FRAME_DELTA, 1194, 1200).unwrap(),
        Carriage::Datagram
    );
    assert_eq!(
        required_carriage(KIND_FRAME_DELTA, 1195, 1200).unwrap(),
        Carriage::UniStream
    );
    assert_eq!(
        required_carriage(KIND_FRAME_DELTA, 2000, 1200).unwrap(),
        Carriage::UniStream
    );
}

#[test]
fn echo_keys_under_prefix() {
    let p = "alchemy/dev/room/r1/wirecap01abcdef/";
    assert_eq!(echo_control_key(p), format!("{p}echo/control"));
    assert_eq!(echo_datagram_key(p), format!("{p}echo/datagram"));
}

#[test]
fn narrow_join_keys_match_native_room_keys() {
    let room = "r1";
    let cap = "wirecap01abcdef";
    let p = format!("alchemy/dev/room/{room}/{cap}/");
    assert_eq!(input_bus_key(&p), crate::input_key(room, cap));
    assert_eq!(frame_bus_key(&p), crate::frame_key(room, cap));
    assert_eq!(
        frame_cell_bus_key(&p, 0, 0, 0),
        crate::frame_cell_key(room, cap, 0, 0, 0)
    );
    assert_eq!(snapshot_bus_key(&p), crate::snapshot_key(room, cap));
    assert_eq!(manifest_bus_key(&p), crate::manifest_key(room, cap));
}

#[test]
fn input_rejects_oversized_like_audio() {
    assert!(matches!(
        required_carriage(KIND_INPUT, 2000, 1200),
        Err(CarriageError::DatagramTooLarge { .. })
    ));
    assert_eq!(
        required_carriage(KIND_INPUT, 100, 1200).unwrap(),
        Carriage::Datagram
    );
}

#[test]
fn snapshot_query_is_control_stream_only() {
    assert_eq!(
        required_carriage(KIND_SNAPSHOT_QUERY, 0, 1200).unwrap(),
        Carriage::ControlStream
    );
    assert_eq!(
        assert_inbound_carriage(KIND_SNAPSHOT_QUERY, 0, 1200, Carriage::Datagram),
        Err(CarriageError::CarriageMismatch)
    );
}

#[test]
fn space_frame_roundtrip() {
    let enc = encode_space_frame(KIND_ECHO_CONTROL, b"ping").unwrap();
    let (k, p) = decode_space_frame(&enc).unwrap();
    assert_eq!(k, KIND_ECHO_CONTROL);
    assert_eq!(p, b"ping");
}

#[test]
fn guest_control_prefix_accepts_split_and_coalesced_frames() {
    let frame = encode_space_frame(KIND_INPUT_BIND, &vec![7; 1600]).unwrap();
    for split in 0..frame.len() {
        assert_eq!(
            guest_control_frame_prefix(&frame[..split]),
            Err(FrameError::Truncated)
        );
    }
    let query = encode_space_frame(KIND_MANIFEST_QUERY, b"").unwrap();
    let mut combined = frame.clone();
    combined.extend_from_slice(&query);
    assert_eq!(guest_control_frame_prefix(&combined), Ok(frame.as_slice()));
    assert_eq!(
        guest_control_frame_prefix(&combined[frame.len()..]),
        Ok(query.as_slice())
    );
    assert_eq!(
        decode_space_frame(&combined),
        Err(FrameError::TrailingBytes)
    );

    // A near-limit legacy request and its successor can share a read. The ceiling
    // applies to each payload rather than the aggregate chunk.
    let snapshot =
        encode_space_frame(KIND_SNAPSHOT_QUERY, &vec![0; MAX_SPACE_PAYLOAD_BYTES]).unwrap();
    let mut combined = snapshot.clone();
    combined.extend_from_slice(&query);
    assert_eq!(
        guest_control_frame_prefix(&combined),
        Ok(snapshot.as_slice())
    );
}

#[test]
fn per_kind_limits_are_checked_before_waiting_for_a_body() {
    for (kind, max) in [
        (KIND_ECHO_CONTROL, MAX_SPACE_PAYLOAD_BYTES),
        (KIND_FRAME_DELTA, 262_184),
        (KIND_SNAPSHOT_QUERY, 262_184),
        (KIND_MANIFEST_QUERY, 1_048_616),
        (KIND_INPUT_BIND, 32_808),
        (KIND_JOIN_READY, 0),
    ] {
        let payload = vec![0; max];
        let encoded = encode_space_frame(kind, &payload).expect("inclusive limit");
        assert_eq!(
            decode_space_frame(&encoded).unwrap(),
            (kind, payload.as_slice())
        );
        let too_large = max + 1;
        let mut header = encoded[..SPACE_FRAME_HEADER_BYTES].to_vec();
        header[2..].copy_from_slice(&(too_large as u32).to_be_bytes());
        assert_eq!(
            decode_space_frame_header(&header),
            Err(FrameError::PayloadTooLarge { len: too_large })
        );
        assert_eq!(
            encode_space_frame(kind, &vec![0; too_large]),
            Err(FrameError::PayloadTooLarge { len: too_large })
        );
    }
    // These sizes are allowed on Gateway replies but must not enlarge the Guest parser.
    for (kind, len) in [(KIND_MANIFEST_QUERY, 1u32), (KIND_SNAPSHOT_QUERY, 65_537)] {
        let header = [kind.to_be_bytes().as_slice(), &len.to_be_bytes()].concat();
        assert!(decode_space_frame_header(&header).is_ok());
        assert_eq!(
            guest_control_frame_prefix(&header),
            Err(FrameError::PayloadTooLarge { len: len as usize })
        );
    }
}

#[test]
fn native_messages_larger_than_legacy_cap_fit_room_envelopes() {
    use prost::Message as _;

    let frame = crate::RenderFrame {
        upserts: (1..=1400)
            .map(|id| crate::Entity {
                id,
                x: 1.0,
                y: 1.0,
                z: 1.0,
                qw: 1.0,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let manifest = crate::SceneManifest {
        entries: (1..=1400)
            .map(|entity_id| crate::SceneEntry {
                entity_id,
                blake3: "1".repeat(64),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let frame = frame.encode_to_vec();
    let manifest = manifest.encode_to_vec();
    assert!(crate::decode_limits::decode_frame_checked(&frame).is_ok());
    assert!(crate::decode_limits::decode_manifest_checked(&manifest).is_ok());
    for (kind, aead, plaintext) in [
        (KIND_FRAME_DELTA, AeadKind::Frame, &frame),
        (KIND_SNAPSHOT_QUERY, AeadKind::Snapshot, &frame),
        (KIND_MANIFEST_QUERY, AeadKind::Manifest, &manifest),
    ] {
        let sealed = crate::wire_aead::seal(&[1; 32], "room", 1, aead, plaintext).unwrap();
        assert!(
            sealed.len() > MAX_SPACE_PAYLOAD_BYTES,
            "fixture kind {kind} below legacy cap"
        );
        let encoded = encode_space_frame(kind, &sealed).unwrap();
        assert_eq!(
            decode_space_frame(&encoded).unwrap(),
            (kind, sealed.as_slice())
        );
    }
}

#[test]
fn kind_constants_match_design_hex() {
    assert_eq!(KIND_CONTROL, 0x0010);
    assert_eq!(KIND_EDIT, 0x0011);
    assert_eq!(KIND_FRAME_DELTA, 0x0012);
    assert_eq!(KIND_AUDIO, 0x0013);
    assert_eq!(KIND_INPUT, 0x0014);
    assert_eq!(KIND_SNAPSHOT_QUERY, 0x0015);
    assert_eq!(KIND_MANIFEST_QUERY, 0x0018);
    assert_eq!(KIND_INPUT_BIND, 0x0019);
    assert_eq!(KIND_JOIN_READY, 0x001A);
    assert_eq!(KIND_ECHO_CONTROL, 0x00E0);
    assert_eq!(KIND_ECHO_DATAGRAM, 0x00E1);
    assert_eq!(SPACE_FRAME_HEADER_BYTES, 6);
}
