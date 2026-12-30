use super::*;

#[test]
fn roundtrip_delta_frame() {
    let mut upsert = entity_trs(
        1,
        1.5,
        0.0,
        -2.0,
        [
            0.0,
            std::f64::consts::FRAC_1_SQRT_2,
            0.0,
            std::f64::consts::FRAC_1_SQRT_2,
        ],
        [2.0, 1.0, 0.5],
        1.0,
        0.2,
        0.1,
        1.0,
    );
    upsert.holder = entity_holder_from_slot(0);
    let frame = RenderFrame {
        tick: 42,
        host_time_ms: 1_000,
        upserts: vec![upsert],
        removes: vec![9],
        host_sig: vec![],
        sim_tick: 84,
        redundancy: 0,
        acked_intent_seq: vec![3, 0, 7],
        scene_rev: 11,
        scene_snapshot: None,
        visual_overrides: vec![],
    };
    let bytes = frame.encode_to_vec();
    let decoded = RenderFrame::decode(bytes.as_slice()).expect("decode");
    assert_eq!(decoded.tick, 42);
    assert_eq!(decoded.sim_tick, 84);
    assert_eq!(decoded.redundancy, 0);
    assert_eq!(decoded.acked_intent_seq, vec![3, 0, 7]);
    assert_eq!(decoded.scene_rev, 11);
    assert_eq!(decoded.upserts.len(), 1);
    assert!((decoded.upserts[0].x - 1.5).abs() < f64::EPSILON);
    assert!((decoded.upserts[0].qw - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-9);
    assert!((decoded.upserts[0].sx - 2.0).abs() < f64::EPSILON);
    assert_eq!(decoded.upserts[0].holder, 1);
    assert_eq!(entity_holder_slot(decoded.upserts[0].holder), Some(0));
    assert_eq!(decoded.removes, vec![9]);
}

#[test]
fn release_velocity_clamped() {
    let (lin, ang) = clamp_release_velocity(
        [100.0, 0.0, 0.0],
        [0.0, 80.0, 0.0],
        RELEASE_LINEAR_SPEED_MAX,
        RELEASE_ANGULAR_SPEED_MAX,
    );
    assert!((lin[0] - RELEASE_LINEAR_SPEED_MAX).abs() < 1e-5);
    assert!(lin[1].abs() < 1e-6 && lin[2].abs() < 1e-6);
    assert!((ang[1] - RELEASE_ANGULAR_SPEED_MAX).abs() < 1e-5);

    let (bad, _) = clamp_release_velocity(
        [f32::NAN, 1.0, 0.0],
        [0.0, 0.0, 0.0],
        RELEASE_LINEAR_SPEED_MAX,
        RELEASE_ANGULAR_SPEED_MAX,
    );
    assert_eq!(bad, [0.0, 0.0, 0.0]);
}

#[test]
fn entity_holder_wire_roundtrip() {
    assert_eq!(entity_holder_from_slot(0), 1);
    assert_eq!(entity_holder_from_slot(31), 32);
    assert_eq!(entity_holder_from_slot(255), ENTITY_HOLDER_NONE);
    assert_eq!(entity_holder_slot(0), None);
    assert_eq!(entity_holder_slot(1), Some(0));
    assert_eq!(entity_holder_slot(33), None);
}

#[test]
fn roundtrip_scene_manifest() {
    let manifest = SceneManifest {
        room_id: "local".into(),
        revision: 1,
        entries: vec![
            SceneEntry {
                entity_id: 1,
                blake3: "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a".into(),
                x: 0.0,
                y: 5.0,
                z: 0.0,
                half_extent: 0.0,
                flags: 0,
                r: 0.2,
                g: 0.9,
                b: 0.4,
                a: 1.0,
                qx: ENTITY_QUAT_IDENTITY[0],
                qy: ENTITY_QUAT_IDENTITY[1],
                qz: ENTITY_QUAT_IDENTITY[2],
                qw: ENTITY_QUAT_IDENTITY[3],
                sx: ENTITY_SCALE_ONE[0],
                sy: ENTITY_SCALE_ONE[1],
                sz: ENTITY_SCALE_ONE[2],
                parent_entity_id: 0,
            },
            SceneEntry {
                entity_id: 10,
                blake3: String::new(),
                x: 0.0,
                y: 0.25,
                z: 3.5,
                half_extent: 0.25,
                flags: SCENE_FLAG_GRABBABLE,
                r: 0.9,
                g: 0.35,
                b: 0.3,
                a: 1.0,
                qx: 0.0,
                qy: 0.3826834323650898,
                qz: 0.0,
                qw: 0.9238795325112867,
                sx: 1.5,
                sy: 1.0,
                sz: 1.0,
                parent_entity_id: 0,
            },
        ],
        locomotion: Some(LocomotionConfig {
            mode: LocomotionMode::Noclip.into(),
            move_speed: 4.0,
        }),
        protocol_pin: PROTOCOL_PIN.into(),
        host_pub: vec![1, 2, 3],
        host_attestation: "eyJ.test.attestation".into(),
        world_seal: "eyJ.test.seal".into(),
        host_generation: 1,
    };
    let bytes = manifest.encode_to_vec();
    let decoded = SceneManifest::decode(bytes.as_slice()).expect("decode");
    assert_eq!(decoded.room_id, "local");
    assert_eq!(decoded.revision, 1);
    assert_eq!(decoded.entries.len(), 2);
    assert_eq!(decoded.entries[0].entity_id, 1);
    assert_eq!(
        decoded.entries[0].blake3,
        "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a"
    );
    assert!(scene_entry_grabbable(decoded.entries[1].flags));
    assert!((decoded.entries[1].half_extent - 0.25).abs() < f32::EPSILON);
    assert!((decoded.entries[1].qw - 0.9238795325112867).abs() < 1e-9);
    assert!((decoded.entries[1].sx - 1.5).abs() < f64::EPSILON);
    assert_eq!(
        scene_entry_quat_xyzw(&SceneEntry::default()),
        ENTITY_QUAT_IDENTITY
    );
    assert_eq!(scene_entry_scale(&SceneEntry::default()), ENTITY_SCALE_ONE);
    assert_eq!(
        scene_entry_scale(&SceneEntry {
            sx: f64::NAN,
            sy: 1.0,
            sz: 1.0,
            ..Default::default()
        }),
        ENTITY_SCALE_ONE
    );
    assert_eq!(
        scene_entry_scale(&SceneEntry {
            sx: 0.0,
            sy: 2.0,
            sz: 0.0,
            ..Default::default()
        }),
        [0.0, 2.0, 0.0],
        "partial zeros are not identity — only all-zero"
    );
    assert!(!scene_entry_is_box(
        &decoded.entries[0].blake3,
        decoded.entries[0].half_extent,
        decoded.entries[0].entity_id
    ));
    assert!(scene_entry_is_box(
        &decoded.entries[1].blake3,
        decoded.entries[1].half_extent,
        decoded.entries[1].entity_id
    ));
    // blake3 wins over half_extent when both set
    assert!(!scene_entry_is_box("deadbeef", 0.25, 99));
    let loco = decoded.locomotion.expect("locomotion");
    assert_eq!(loco.mode, i32::from(LocomotionMode::Noclip));
    assert!((loco.move_speed - 4.0).abs() < f32::EPSILON);
    assert_eq!(decoded.protocol_pin, PROTOCOL_PIN);
    assert_eq!(decoded.host_pub, vec![1, 2, 3]);
    assert_eq!(decoded.world_seal, "eyJ.test.seal");
    assert_eq!(decoded.host_generation, 1);
    let seal_hex = wire_crypto::manifest_seal_blake3_hex(&decoded);
    assert_eq!(seal_hex.len(), 64);
    let mut cleared = decoded.clone();
    cleared.world_seal.clear();
    assert_eq!(
        wire_crypto::manifest_seal_blake3_hex(&cleared),
        seal_hex,
        "world_seal must not affect seal blake3"
    );
}

#[test]
fn roundtrip_input_event() {
    let event = InputEvent {
        room_token: "dummy.jwt".into(),
        client_time_ms: 99,
        move_x: 0.5,
        move_y: -0.25,
        move_z: 0.0,
        buttons: input_buttons::PRIMARY | input_buttons::JUMP | input_buttons::GRAB,
        grab_entity_id: 14,
        aim_x: 1.0,
        aim_y: 1.5,
        aim_z: 3.0,
        leave: false,
        session_pub: vec![0u8; 32],
        intent_seq: 3,
        intent_sig: vec![0u8; 64],
        release_vx: 1.5,
        release_vy: 0.0,
        release_vz: -0.25,
        release_wx: 0.1,
        release_wy: 0.0,
        release_wz: 0.0,
        grab_rot_x: 0.0,
        grab_rot_y: 0.5,
        grab_rot_z: 0.0,
        grab_rot_w: 0.866_025_4,
    };
    let bytes = event.encode_to_vec();
    let decoded = InputEvent::decode(bytes.as_slice()).expect("decode");
    assert_eq!(decoded.room_token, "dummy.jwt");
    assert!((decoded.move_x - 0.5).abs() < f32::EPSILON);
    assert_eq!(
        decoded.buttons,
        input_buttons::PRIMARY | input_buttons::JUMP | input_buttons::GRAB
    );
    assert_eq!(decoded.grab_entity_id, 14);
    assert!((decoded.aim_y - 1.5).abs() < f32::EPSILON);
    assert!(!decoded.leave);
    assert_eq!(decoded.intent_seq, 3);
    assert_eq!(decoded.session_pub.len(), 32);
    assert!((decoded.release_vx - 1.5).abs() < f32::EPSILON);
    assert!((decoded.release_vz - -0.25).abs() < f32::EPSILON);
    assert!((decoded.release_wx - 0.1).abs() < f32::EPSILON);
    assert!((decoded.grab_rot_y - 0.5).abs() < f32::EPSILON);
    assert!((decoded.grab_rot_w - 0.866_025_4).abs() < 1e-6);
}

#[test]
fn roundtrip_input_event_leave() {
    let event = InputEvent {
        room_token: "dummy.jwt".into(),
        client_time_ms: 1,
        move_x: 0.0,
        move_y: 0.0,
        move_z: 0.0,
        buttons: 0,
        grab_entity_id: 0,
        aim_x: 0.0,
        aim_y: 0.0,
        aim_z: 0.0,
        leave: true,
        session_pub: vec![],
        intent_seq: 0,
        intent_sig: vec![],
        ..Default::default()
    };
    let decoded = InputEvent::decode(event.encode_to_vec().as_slice()).expect("decode");
    assert!(decoded.leave);
}

#[test]
fn roundtrip_presence_state() {
    let state = PresenceState {
        revision: 2,
        assignments: vec![
            PresenceAssignment {
                sub: "alice-uuid".into(),
                entity_id: USER_ROOT_ENTITY_FIRST,
                session_pub: vec![0xAA; 32],
            },
            PresenceAssignment {
                sub: "bob-uuid".into(),
                entity_id: USER_ROOT_ENTITY_FIRST + 1,
                ..Default::default()
            },
        ],
        protocol_pin: PROTOCOL_PIN.into(),
        host_sig: vec![],
        host_generation: 1,
    };
    let bytes = state.encode_to_vec();
    let decoded = PresenceState::decode(bytes.as_slice()).expect("decode");
    assert_eq!(decoded.revision, 2);
    assert_eq!(decoded.assignments.len(), 2);
    assert_eq!(decoded.assignments[0].entity_id, USER_ROOT_ENTITY_FIRST);
    assert_eq!(decoded.assignments[1].sub, "bob-uuid");
    assert_eq!(decoded.protocol_pin, PROTOCOL_PIN);
    assert_eq!(decoded.host_generation, 1);
}

#[test]
fn cell_id_segment_roundtrip_and_negatives() {
    assert_eq!(format_cell_id_segment(0, 0, 0), "0_0_0");
    assert_eq!(format_cell_id_segment(-1, 2, 0), "-1_2_0");
    assert_eq!(format_cell_id_segment(-1, -2, 0), "-1_-2_0");
    assert_eq!(parse_cell_id_segment("0_0_0").unwrap(), [0, 0, 0]);
    assert_eq!(parse_cell_id_segment("-1_2_0").unwrap(), [-1, 2, 0]);
    assert_eq!(parse_cell_id_segment("-1_-2_0").unwrap(), [-1, -2, 0]);
    assert_eq!(
        parse_cell_id_segment("").unwrap_err(),
        CellIdSegmentError::Empty
    );
    assert_eq!(
        parse_cell_id_segment("0/0/0").unwrap_err(),
        CellIdSegmentError::ContainsSlash
    );
    assert_eq!(
        parse_cell_id_segment("0_0").unwrap_err(),
        CellIdSegmentError::WrongPartCount
    );
    assert_eq!(
        parse_cell_id_segment("0_0_0_1").unwrap_err(),
        CellIdSegmentError::WrongPartCount
    );
    assert_eq!(
        parse_cell_id_segment("a_0_0").unwrap_err(),
        CellIdSegmentError::InvalidInteger
    );
    assert_eq!(
        parse_cell_id_segment("_0_0").unwrap_err(),
        CellIdSegmentError::InvalidInteger
    );
}

#[test]
fn key_helpers() {
    let cap = LOCAL_WIRE_CAP;
    assert_eq!(frame_key("local", cap), FRAME_KEY_LOCAL);
    assert_eq!(
        frame_cell_key("local", cap, 0, 0, 0),
        FRAME_CELL_KEY_LOCAL_ORIGIN
    );
    assert_ne!(
        frame_cell_key("local", cap, 0, 0, 0),
        frame_key("local", cap)
    );
    assert_eq!(
        frame_cell_key("alpha", cap, -1, -2, 3),
        format!("alchemy/dev/room/alpha/{cap}/frame/cell/-1_-2_3")
    );
    assert_eq!(
        frame_lod_key("local", cap, 0, 0, 0),
        FRAME_LOD_KEY_LOCAL_ORIGIN
    );
    assert_ne!(
        frame_lod_key("local", cap, 0, 0, 0),
        frame_cell_key("local", cap, 0, 0, 0)
    );
    assert_eq!(
        frame_lod_key("alpha", cap, -1, -2, 3),
        format!("alchemy/dev/room/alpha/{cap}/frame/lod/-1_-2_3")
    );
    assert_eq!(
        frame_lod_key_from_cell("local", cap, 0, 0, 0),
        FRAME_LOD_KEY_LOCAL_ORIGIN
    );
    assert_eq!(
        frame_lod_key_from_cell("local", cap, 2, 5, -1),
        frame_lod_key("local", cap, 0, 1, -1)
    );
    assert_eq!(input_key("local", cap), INPUT_KEY_LOCAL);
    assert_eq!(scrub_key("local", cap), SCRUB_KEY_LOCAL);
    assert_eq!(
        visual_overrides_key("local", cap),
        VISUAL_OVERRIDES_KEY_LOCAL
    );
    assert_eq!(
        grab_correct_key("local", cap, 0),
        GRAB_CORRECT_KEY_LOCAL_SLOT0
    );
    assert_eq!(
        grab_correct_wildcard_key("local", cap),
        format!("alchemy/dev/room/local/{cap}/grab_correct/*")
    );
    assert_eq!(manifest_key("local", cap), MANIFEST_KEY_LOCAL);
    assert_eq!(host_control_key("local", cap), HOST_CONTROL_KEY_LOCAL);
    assert_eq!(inventory_spawn_key("local", cap), INVENTORY_SPAWN_KEY_LOCAL);
    assert_eq!(
        inventory_despawn_key("local", cap),
        INVENTORY_DESPAWN_KEY_LOCAL
    );
    assert_eq!(presence_key("local", cap), PRESENCE_KEY_LOCAL);
    assert_eq!(snapshot_key("local", cap), SNAPSHOT_KEY_LOCAL);
    assert_eq!(sim_state_key("local", cap), SIM_STATE_KEY_LOCAL);
    assert_eq!(edit_key("local", cap), EDIT_KEY_LOCAL);
    assert_eq!(
        presence_key("alpha", cap),
        format!("alchemy/dev/room/alpha/{cap}/presence")
    );
    assert_ne!(
        presence_key("alpha", "cap-a"),
        presence_key("alpha", "cap-b")
    );
    assert_eq!(
        liveliness_key("local", cap, "alice-uuid", "jti-1"),
        format!("{LIVELINESS_KEY_LOCAL_PREFIX}/alice-uuid/jti-1")
    );
    assert_eq!(
        liveliness_wildcard("alpha", cap),
        format!("alchemy/dev/room/alpha/{cap}/alive/**")
    );
    assert_eq!(
        liveliness_binding_from_key(&format!(
            "alchemy/dev/room/local/{cap}/alive/alice-uuid/jti-1"
        )),
        Some(("alice-uuid", "jti-1"))
    );
    assert_eq!(
        liveliness_binding_from_key(&format!("alchemy/dev/room/local/{cap}/alive/alice-uuid")),
        None
    );
    assert_eq!(
        liveliness_binding_from_key(&format!("alchemy/dev/room/local/{cap}/alive/a/b/c")),
        None
    );
    assert!(validate_wire_cap(LOCAL_WIRE_CAP).is_ok());
    assert!(protocol_pin_matches(PROTOCOL_PIN));
    assert!(!protocol_pin_matches("alchemy-protocol/0.9.0-x0022"));
    assert!(!protocol_pin_matches(PREVIOUS_PROTOCOL_PIN));
    assert_ne!(PROTOCOL_PIN, PREVIOUS_PROTOCOL_PIN);
}

/// Shared vectors with world `World.RoomId` (x002e). Keep Elixir tests in sync.
#[test]
fn validate_room_id_shared_vectors() {
    let ok = ["local", "alpha", "a", "A_b-9", &"x".repeat(64)];
    for id in ok {
        assert_eq!(validate_room_id(id).unwrap(), id, "accept {id:?}");
    }
    assert_eq!(validate_room_id("").unwrap_err(), RoomIdError::Empty);
    assert_eq!(
        validate_room_id("a/b").unwrap_err(),
        RoomIdError::ContainsSlash
    );
    assert_eq!(
        validate_room_id(&"x".repeat(65)).unwrap_err(),
        RoomIdError::TooLong
    );
    for bad in ["部屋", "a b", "a*b", "a.b", "a@b"] {
        assert_eq!(
            validate_room_id(bad).unwrap_err(),
            RoomIdError::InvalidCharset,
            "reject {bad:?}"
        );
    }
}

#[test]
fn user_root_slots_from_entries_contiguous() {
    let roots: Vec<SceneEntry> = (0..USER_ROOT_SLOTS_MAX)
        .map(|i| SceneEntry {
            entity_id: USER_ROOT_ENTITY_FIRST + i as u32,
            ..Default::default()
        })
        .collect();
    assert_eq!(
        user_root_slots_from_entries(&roots).unwrap(),
        USER_ROOT_SLOTS_MAX
    );
    assert_eq!(user_root_slots_from_entries(&roots[..2]).unwrap(), 2);
    // 5+ rooms are Manifest-width within the DoS ceiling (x009b / P2-13).
    assert_eq!(user_root_slots_from_entries(&roots[..5]).unwrap(), 5);
    assert_eq!(
        user_root_slots_from_entries(&[]).unwrap_err(),
        UserRootSlotsError::Empty
    );
    let gap = vec![
        SceneEntry {
            entity_id: USER_ROOT_ENTITY_FIRST,
            ..Default::default()
        },
        SceneEntry {
            entity_id: USER_ROOT_ENTITY_FIRST + 2,
            ..Default::default()
        },
    ];
    assert_eq!(
        user_root_slots_from_entries(&gap).unwrap_err(),
        UserRootSlotsError::Gap {
            missing_entity_id: USER_ROOT_ENTITY_FIRST + 1
        }
    );
    let dup = vec![
        SceneEntry {
            entity_id: USER_ROOT_ENTITY_FIRST,
            ..Default::default()
        },
        SceneEntry {
            entity_id: USER_ROOT_ENTITY_FIRST,
            ..Default::default()
        },
    ];
    assert_eq!(
        user_root_slots_from_entries(&dup).unwrap_err(),
        UserRootSlotsError::Duplicate {
            entity_id: USER_ROOT_ENTITY_FIRST
        }
    );
    // Legacy low ids are outside the band (pre-x009b DemoScene 3..6).
    assert!(!scene_entry_is_user_root(3));
    assert!(!scene_entry_is_user_root(6));
    assert!(scene_entry_is_user_root(USER_ROOT_ENTITY_FIRST));
    assert!(scene_entry_is_user_root(user_root_entity_last()));
    assert!(!scene_entry_is_user_root(user_root_entity_last() + 1));
}

#[test]
fn host_control_zenoh_defaults_off() {
    assert!(!host_control_zenoh_enabled_from(None));
    assert!(!host_control_zenoh_enabled_from(Some("")));
    assert!(!host_control_zenoh_enabled_from(Some("0")));
    assert!(!host_control_zenoh_enabled_from(Some("false")));
    assert!(host_control_zenoh_enabled_from(Some("1")));
    assert!(host_control_zenoh_enabled_from(Some("true")));
    assert!(host_control_zenoh_enabled_from(Some("YES")));
}

#[test]
#[allow(deprecated)]
fn cell_frame_sub_defaults_off() {
    // Legacy API: historical default off; x00c5 mode selection uses room_frame_*.
    assert!(!cell_frame_sub_enabled_from(None));
    assert!(!cell_frame_sub_enabled_from(Some("0")));
    assert!(cell_frame_sub_enabled_from(Some("1")));
    assert!(cell_frame_sub_enabled_from(Some("true")));
}

#[test]
fn room_frame_sub_defaults_off() {
    assert!(!room_frame_sub_enabled_from(None));
    assert!(!room_frame_sub_enabled_from(Some("0")));
    assert!(!room_frame_sub_enabled_from(Some("false")));
    assert!(room_frame_sub_enabled_from(Some("1")));
    assert!(room_frame_sub_enabled_from(Some("true")));
    assert!(room_frame_sub_enabled_from(Some("YES")));
}

#[test]
fn moore_neighborhood_includes_center_and_has_27() {
    let cells = moore_neighborhood_cells(0, 0, 0);
    assert_eq!(cells.len(), MOORE_NEIGHBORHOOD_LEN);
    assert!(cells.contains(&[0, 0, 0]));
    assert!(cells.contains(&[-1, -1, -1]));
    assert!(cells.contains(&[1, 1, 1]));
    let mut uniq = cells.to_vec();
    uniq.sort_unstable();
    uniq.dedup();
    assert_eq!(uniq.len(), MOORE_NEIGHBORHOOD_LEN);
}

#[test]
fn frame_cell_interest_keyexpr_unions_keys() {
    let cap = LOCAL_WIRE_CAP;
    let cells = [[0, 0, 0], [1, 0, 0]];
    let ke = frame_cell_interest_keyexpr("local", cap, &cells);
    assert_eq!(
        ke,
        format!(
            "{}|{}",
            frame_cell_key("local", cap, 0, 0, 0),
            frame_cell_key("local", cap, 1, 0, 0)
        )
    );
    assert!(!ke.contains("/frame/**"));
    assert!(ke.contains("/frame/cell/0_0_0"));
}

#[test]
fn frame_cell_wildcard_key_is_acl_aligned() {
    let cap = LOCAL_WIRE_CAP;
    let ke = frame_cell_wildcard_key("local", cap);
    assert_eq!(ke, format!("{}/cell/*", frame_key("local", cap)));
    assert!(ke.ends_with("/frame/cell/*"));
    assert!(!ke.contains('|'));
    assert!(!ke.contains("/frame/**"));
}

#[test]
fn cell_to_lod_cell_stride_and_negatives() {
    assert_eq!(LOD_CELL_STRIDE, 3);
    assert_eq!(cell_to_lod_cell(0, 0, 0), [0, 0, 0]);
    assert_eq!(cell_to_lod_cell(2, 2, 2), [0, 0, 0]);
    assert_eq!(cell_to_lod_cell(3, 0, 0), [1, 0, 0]);
    assert_eq!(cell_to_lod_cell(5, -1, 8), [1, -1, 2]);
    // Floor division: truncating toward zero would wrongly map -1 → 0.
    assert_eq!(cell_to_lod_cell(-1, 0, 0), [-1, 0, 0]);
    assert_eq!(cell_to_lod_cell(-3, -4, 0), [-1, -2, 0]);
    assert_eq!(cell_to_lod_cell(-6, 3, -3), [-2, 1, -1]);
}

#[test]
fn frame_lod_wildcard_key_is_acl_aligned() {
    let cap = LOCAL_WIRE_CAP;
    let ke = frame_lod_wildcard_key("local", cap);
    assert_eq!(ke, format!("{}/lod/*", frame_key("local", cap)));
    assert!(ke.ends_with("/frame/lod/*"));
    assert!(!ke.contains('|'));
    assert!(!ke.contains("/frame/**"));
    assert!(!ke.contains("/frame/cell/"));
}

#[test]
fn lod_moore_reuses_neighborhood_helper() {
    let [lx, ly, lz] = cell_to_lod_cell(4, -2, 7);
    let cells = moore_neighborhood_cells(lx, ly, lz);
    assert_eq!(cells.len(), MOORE_NEIGHBORHOOD_LEN);
    assert!(cells.contains(&[lx, ly, lz]));
}

#[test]
fn frame_cell_interest_keyexpr_empty_and_dedup() {
    let cap = LOCAL_WIRE_CAP;
    assert_eq!(frame_cell_interest_keyexpr("local", cap, &[]), "");
    let dup = [[0, 0, 0], [0, 0, 0], [1, 0, 0]];
    let ke = frame_cell_interest_keyexpr("local", cap, &dup);
    assert_eq!(
        ke,
        format!(
            "{}|{}",
            frame_cell_key("local", cap, 0, 0, 0),
            frame_cell_key("local", cap, 1, 0, 0)
        )
    );
    // saturating edge: neighborhood around i32::MAX collapses; keyexpr stays unique.
    let edge = moore_neighborhood_cells(i32::MAX, i32::MAX, i32::MAX);
    let edge_ke = frame_cell_interest_keyexpr("local", cap, &edge);
    assert!(!edge_ke.is_empty());
    let mut parts: Vec<&str> = edge_ke.split('|').collect();
    assert!(parts.len() < MOORE_NEIGHBORHOOD_LEN);
    let before = parts.len();
    parts.sort_unstable();
    parts.dedup();
    assert_eq!(parts.len(), before);
}

#[test]
fn decide_frame_tick_consecutive_and_gap() {
    assert_eq!(
        decide_frame_tick(None, 0, FRAME_TICK_GAP_RESYNC),
        FrameTickDecision::Apply
    );
    assert_eq!(
        decide_frame_tick(Some(10), 11, FRAME_TICK_GAP_RESYNC),
        FrameTickDecision::Apply
    );
    assert_eq!(
        decide_frame_tick(Some(10), 12, FRAME_TICK_GAP_RESYNC),
        FrameTickDecision::ResyncSnapshot
    );
    assert_eq!(
        decide_frame_tick(Some(10), 10, FRAME_TICK_GAP_RESYNC),
        FrameTickDecision::DropStale
    );
    assert_eq!(
        decide_frame_tick(Some(10), 9, FRAME_TICK_GAP_RESYNC),
        FrameTickDecision::DropStale
    );
    // Wider tolerance for tests / future tuning.
    assert_eq!(decide_frame_tick(Some(10), 12, 2), FrameTickDecision::Apply);
    assert_eq!(
        decide_frame_tick(Some(10), 13, 2),
        FrameTickDecision::ResyncSnapshot
    );
}

/// x00c0: Room may re-apply same tick only when previous commit was partial cell.
#[test]
fn decide_room_frame_tick_overrides_partial_cell() {
    assert_eq!(
        decide_room_frame_tick(Some(10), 10, FRAME_TICK_GAP_RESYNC, false),
        FrameTickDecision::Apply
    );
    assert_eq!(
        decide_room_frame_tick(Some(10), 10, FRAME_TICK_GAP_RESYNC, true),
        FrameTickDecision::DropStale
    );
    assert_eq!(
        decide_room_frame_tick(Some(10), 9, FRAME_TICK_GAP_RESYNC, false),
        FrameTickDecision::DropStale
    );
    assert_eq!(
        decide_room_frame_tick(Some(10), 11, FRAME_TICK_GAP_RESYNC, true),
        FrameTickDecision::Apply
    );
}

/// x00c3: cell may re-apply same tick when previous commit was also partial cell.
#[test]
fn decide_cell_frame_tick_merges_partial_cell() {
    assert_eq!(
        decide_cell_frame_tick(Some(10), 10, FRAME_TICK_GAP_RESYNC, false),
        FrameTickDecision::Apply
    );
    assert_eq!(
        decide_cell_frame_tick(Some(10), 10, FRAME_TICK_GAP_RESYNC, true),
        FrameTickDecision::DropStale
    );
    assert_eq!(
        decide_cell_frame_tick(Some(10), 9, FRAME_TICK_GAP_RESYNC, false),
        FrameTickDecision::DropStale
    );
    assert_eq!(
        decide_cell_frame_tick(Some(10), 11, FRAME_TICK_GAP_RESYNC, false),
        FrameTickDecision::Apply
    );
    assert_eq!(
        decide_cell_frame_tick(Some(10), 12, FRAME_TICK_GAP_RESYNC, false),
        FrameTickDecision::ResyncSnapshot
    );
}

#[test]
fn visual_overrides_and_grab_correct_sign_roundtrip() {
    use crate::wire_crypto::{
        generate_signing_key, public_key_bytes, sign_grab_correct, sign_visual_overrides,
        verify_grab_correct, verify_visual_overrides,
    };

    let key = generate_signing_key();
    let host_pub = public_key_bytes(&key);
    let mut ov = VisualOverridesState {
        tick: 4,
        host_time_ms: 10,
        sim_tick: 8,
        visual_overrides: vec![VolatileVisualOverride {
            component_id: 7,
            kind: 1,
            v0: 0.5,
            v1: 0.0,
            v2: 0.0,
        }],
        acked_intent_seq: vec![3, 0],
        host_sig: vec![],
    };
    sign_visual_overrides(&key, &mut ov);
    verify_visual_overrides(&host_pub, &ov).unwrap_or_else(|e| panic!("overrides verify: {e}"));
    ov.visual_overrides.clear();
    assert!(verify_visual_overrides(&host_pub, &ov).is_err());

    let mut grab = GrabCorrect {
        slot: 0,
        tick: 8,
        acked_intent_seq: 3,
        entity_id: 11,
        exists: true,
        holder: entity_holder_from_slot(0),
        x: 1.0,
        y: 2.0,
        z: 3.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
        host_sig: vec![],
    };
    sign_grab_correct(&key, &mut grab);
    verify_grab_correct(&host_pub, &grab).unwrap_or_else(|e| panic!("grab verify: {e}"));
    grab.exists = false;
    assert!(verify_grab_correct(&host_pub, &grab).is_err());
}
