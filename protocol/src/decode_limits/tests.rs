use prost::Message;

use super::*;
use crate::{
    GrabCorrect, InputEvent, PresenceAssignment, PresenceState, RenderFrame, SceneEntry,
    SceneManifest, SimState, USER_ROOT_ENTITY_FIRST, USER_ROOT_SLOTS_MAX,
};

#[test]
fn payload_byte_gate() {
    assert!(check_payload_bytes(WireClass::Frame, MAX_FRAME_BYTES).is_ok());
    assert!(matches!(
        check_payload_bytes(WireClass::Frame, MAX_FRAME_BYTES + 1),
        Err(DecodeLimitError::PayloadTooLarge { .. })
    ));
    assert!(matches!(
        check_payload_bytes(WireClass::Manifest, MAX_MANIFEST_BYTES + 1),
        Err(DecodeLimitError::PayloadTooLarge { .. })
    ));
    assert!(matches!(
        check_payload_bytes(WireClass::Input, MAX_INPUT_BYTES + 1),
        Err(DecodeLimitError::PayloadTooLarge { .. })
    ));
    assert!(matches!(
        check_payload_bytes(WireClass::Presence, MAX_PRESENCE_BYTES + 1),
        Err(DecodeLimitError::PayloadTooLarge { .. })
    ));
    assert!(check_payload_bytes(WireClass::SimState, MAX_SIM_STATE_BYTES).is_ok());
    assert!(matches!(
        check_payload_bytes(WireClass::SimState, MAX_SIM_STATE_BYTES + 1),
        Err(DecodeLimitError::PayloadTooLarge { .. })
    ));
}

#[test]
fn decode_frame_checked_rejects_oversize_before_decode() {
    let junk = vec![0u8; MAX_FRAME_BYTES + 1];
    assert!(matches!(
        decode_frame_checked(&junk),
        Err(CheckedDecodeError::Limit(
            DecodeLimitError::PayloadTooLarge { .. }
        ))
    ));
}

#[test]
fn decode_input_checked_rejects_oversize_session_pub() {
    let event = InputEvent {
        session_pub: vec![0u8; MAX_SESSION_PUB_BYTES + 1],
        ..Default::default()
    };
    let bytes = event.encode_to_vec();
    assert!(
        bytes.len() <= MAX_INPUT_BYTES,
        "test fixture must fit pre-decode byte gate"
    );
    assert!(matches!(
        decode_input_checked(&bytes),
        Err(CheckedDecodeError::Limit(DecodeLimitError::BytesTooLong {
            field: "session_pub",
            ..
        }))
    ));
}

#[test]
fn decode_manifest_presence_checked_empty_ok() {
    assert!(decode_manifest_checked(&SceneManifest::default().encode_to_vec()).is_ok());
    assert!(decode_presence_checked(&PresenceState::default().encode_to_vec()).is_ok());
}

#[test]
fn decode_manifest_checked_rejects_oversize_before_decode() {
    let junk = vec![0u8; MAX_MANIFEST_BYTES + 1];
    assert!(matches!(
        decode_manifest_checked(&junk),
        Err(CheckedDecodeError::Limit(
            DecodeLimitError::PayloadTooLarge { .. }
        ))
    ));
}

#[test]
fn manifest_rejects_too_many_entries() {
    let manifest = SceneManifest {
        entries: (0..=MAX_MANIFEST_ENTRIES)
            .map(|i| SceneEntry {
                entity_id: i as u32,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    assert!(matches!(
        check_manifest(&manifest),
        Err(DecodeLimitError::TooManyEntries {
            field: "entries",
            ..
        })
    ));
}

#[test]
fn manifest_rejects_long_blake3() {
    let manifest = SceneManifest {
        entries: vec![SceneEntry {
            blake3: "a".repeat(MAX_BLAKE3_HEX_BYTES + 1),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(matches!(
        check_manifest(&manifest),
        Err(DecodeLimitError::StringTooLong {
            field: "entry.blake3",
            ..
        })
    ));
}

#[test]
fn frame_rejects_too_many_upserts() {
    let frame = RenderFrame {
        upserts: (0..=MAX_FRAME_UPSERTS)
            .map(|i| crate::Entity {
                id: i as u32,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    assert!(matches!(
        check_frame(&frame),
        Err(DecodeLimitError::TooManyEntries {
            field: "upserts",
            ..
        })
    ));
}

#[test]
fn frame_rejects_too_many_removes() {
    let frame = RenderFrame {
        removes: (0..=MAX_FRAME_REMOVES as u32).collect(),
        ..Default::default()
    };
    assert!(matches!(
        check_frame(&frame),
        Err(DecodeLimitError::TooManyEntries {
            field: "removes",
            ..
        })
    ));
}

#[test]
fn presence_rejects_too_many_assignments() {
    let state = PresenceState {
        assignments: (0..=MAX_PRESENCE_ASSIGNMENTS)
            .map(|i| PresenceAssignment {
                sub: format!("user-{i}"),
                entity_id: USER_ROOT_ENTITY_FIRST + i as u32,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    assert!(matches!(
        check_presence(&state),
        Err(DecodeLimitError::TooManyEntries {
            field: "assignments",
            ..
        })
    ));
}

#[test]
fn input_rejects_long_room_token() {
    let event = InputEvent {
        room_token: "x".repeat(MAX_JWT_STRING_BYTES + 1),
        ..Default::default()
    };
    assert!(matches!(
        check_input(&event),
        Err(DecodeLimitError::StringTooLong {
            field: "room_token",
            ..
        })
    ));
}

#[test]
fn input_rejects_long_intent_sig() {
    let event = InputEvent {
        intent_sig: vec![0u8; MAX_INTENT_SIG_BYTES + 1],
        ..Default::default()
    };
    assert!(matches!(
        check_input(&event),
        Err(DecodeLimitError::BytesTooLong {
            field: "intent_sig",
            ..
        })
    ));
}

#[test]
fn empty_messages_ok() {
    assert!(check_manifest(&SceneManifest::default()).is_ok());
    assert!(check_frame(&RenderFrame::default()).is_ok());
    assert!(check_presence(&PresenceState::default()).is_ok());
    assert!(check_input(&InputEvent::default()).is_ok());
}

#[test]
fn frame_rejects_too_many_acked_intent_seq() {
    let frame = RenderFrame {
        acked_intent_seq: vec![0; USER_ROOT_SLOTS_MAX + 1],
        ..Default::default()
    };
    assert!(matches!(
        check_frame(&frame),
        Err(DecodeLimitError::TooManyEntries {
            field: "acked_intent_seq",
            ..
        })
    ));
}

#[test]
fn frame_rejects_holder_out_of_range() {
    let frame = RenderFrame {
        upserts: vec![crate::Entity {
            holder: USER_ROOT_SLOTS_MAX as u32 + 1,
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(matches!(
        check_frame(&frame),
        Err(DecodeLimitError::ValueOutOfRange {
            field: "entity.holder",
            ..
        })
    ));
    let ok = RenderFrame {
        upserts: vec![crate::Entity {
            holder: USER_ROOT_SLOTS_MAX as u32,
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(check_frame(&ok).is_ok());
}

#[test]
fn scene_snapshot_enforces_op_chain_hash_and_prop_ceilings() {
    let bad_hash = RenderFrame {
        scene_snapshot: Some(crate::SceneSnapshot {
            op_chain_hash: vec![1u8; 16],
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(matches!(
        check_frame(&bad_hash),
        Err(DecodeLimitError::BytesTooShort {
            field: "scene_snapshot.op_chain_hash",
            ..
        })
    ));

    let too_many_props = RenderFrame {
        scene_snapshot: Some(crate::SceneSnapshot {
            nodes: vec![crate::SceneSnapshotNode {
                entity_id: 1,
                parent_entity_id: 0,
                props: (0..=MAX_SCENE_SNAPSHOT_PROPS_PER_ITEM)
                    .map(|i| crate::SceneSnapshotProp {
                        prop_key: i as u32,
                        value: Some(crate::scene_snapshot_prop::Value::U32Val(1)),
                    })
                    .collect(),
            }],
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(matches!(
        check_frame(&too_many_props),
        Err(DecodeLimitError::TooManyEntries {
            field: "scene_snapshot.item.props",
            ..
        })
    ));

    let oversize_bytes = SimState {
        scene_snapshot: Some(crate::SceneSnapshot {
            nodes: vec![crate::SceneSnapshotNode {
                entity_id: 1,
                parent_entity_id: 0,
                props: vec![crate::SceneSnapshotProp {
                    prop_key: 1,
                    value: Some(crate::scene_snapshot_prop::Value::BytesVal(vec![
                        0u8;
                        MAX_SCENE_SNAPSHOT_PROP_BYTES
                            + 1
                    ])),
                }],
            }],
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(matches!(
        check_sim_state(&oversize_bytes),
        Err(DecodeLimitError::BytesTooLong {
            field: "scene_snapshot.prop.bytes_val",
            ..
        })
    ));
}

#[test]
fn sim_state_rejects_out_of_range_formula_value_type() {
    let bad_val = SimState {
        dual_ast_states: vec![crate::DualAstNodeState {
            component_id: 42,
            is_formula_node: true,
            has_formula_value: true,
            formula_value_type: MAX_FORMULA_VALUE_TYPE + 1,
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(matches!(
        check_sim_state(&bad_val),
        Err(DecodeLimitError::ValueOutOfRange {
            field: "dual_ast_state.formula_value_type",
            ..
        })
    ));

    let bad_last = SimState {
        dual_ast_states: vec![crate::DualAstNodeState {
            component_id: 43,
            is_formula_node: true,
            has_last_applied_formula_value: true,
            last_applied_formula_value_type: MAX_FORMULA_VALUE_TYPE + 1,
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(matches!(
        check_sim_state(&bad_last),
        Err(DecodeLimitError::ValueOutOfRange {
            field: "dual_ast_state.last_applied_formula_value_type",
            ..
        })
    ));

    let ok_state = SimState {
        dual_ast_states: vec![crate::DualAstNodeState {
            component_id: 44,
            is_formula_node: true,
            has_formula_value: true,
            formula_value_type: MAX_FORMULA_VALUE_TYPE,
            has_last_applied_formula_value: true,
            last_applied_formula_value_type: 0,
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(check_sim_state(&ok_state).is_ok());
}

#[test]
fn sim_state_rejects_excessive_pending_delay_sec_entries() {
    let ok = SimState {
        dual_ast_states: vec![crate::DualAstNodeState {
            component_id: 50,
            is_formula_node: true,
            pending_delay_sec: vec![0.5; MAX_PENDING_DELAYS_PER_NODE],
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(check_sim_state(&ok).is_ok());

    let too_many = SimState {
        dual_ast_states: vec![crate::DualAstNodeState {
            component_id: 51,
            is_formula_node: true,
            pending_delay_sec: vec![0.5; MAX_PENDING_DELAYS_PER_NODE + 1],
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(matches!(
        check_sim_state(&too_many),
        Err(DecodeLimitError::TooManyEntries {
            field: "dual_ast_state.pending_delay_sec",
            ..
        })
    ));
}

#[test]
fn sim_state_accepts_formula_prev_contact_and_gaze_and_rejects_legacy_non_formula() {
    let ok = SimState {
        dual_ast_states: vec![crate::DualAstNodeState {
            component_id: 60,
            is_formula_node: true,
            prev_contact: true,
            prev_gaze: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(check_sim_state(&ok).is_ok());

    let bad_contact = SimState {
        dual_ast_states: vec![crate::DualAstNodeState {
            component_id: 61,
            is_formula_node: false,
            prev_contact: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(matches!(
        check_sim_state(&bad_contact),
        Err(DecodeLimitError::ValueOutOfRange {
            field: "dual_ast_state.prev_contact_or_gaze",
            ..
        })
    ));

    let bad_gaze = SimState {
        dual_ast_states: vec![crate::DualAstNodeState {
            component_id: 62,
            is_formula_node: false,
            prev_gaze: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(matches!(
        check_sim_state(&bad_gaze),
        Err(DecodeLimitError::ValueOutOfRange {
            field: "dual_ast_state.prev_contact_or_gaze",
            ..
        })
    ));
}

#[test]
fn grab_correct_rejects_non_finite_or_zero_quat_when_exists() {
    let ok = GrabCorrect {
        slot: 0,
        exists: true,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        ..Default::default()
    };
    assert!(check_grab_correct(&ok).is_ok());
    let missing = GrabCorrect {
        exists: false,
        ..Default::default()
    };
    assert!(check_grab_correct(&missing).is_ok());
    let nan = GrabCorrect {
        x: f64::NAN,
        ..ok.clone()
    };
    assert!(matches!(
        check_grab_correct(&nan),
        Err(DecodeLimitError::NonFinite {
            field: "grab_correct.pose",
        })
    ));
    let zero_quat = GrabCorrect { qw: 0.0, ..ok };
    assert!(matches!(
        check_grab_correct(&zero_quat),
        Err(DecodeLimitError::NonFinite {
            field: "grab_correct.pose",
        })
    ));
}
