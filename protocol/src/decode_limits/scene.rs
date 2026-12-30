use prost::Message;

use crate::wire_crypto::{PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH};
use crate::{
    GrabCorrect, InputEvent, InspectorPosScrub, PresenceState, RenderFrame, SceneManifest,
    SimState, VisualOverridesState, ROOM_ID_MAX_BYTES, USER_ROOT_SLOTS_MAX,
};

use super::ceilings::{
    check_bytes, check_count, check_exact_bytes, check_payload_bytes, check_str,
    CheckedDecodeError, DecodeLimitError, WireClass, MAX_BLAKE3_HEX_BYTES, MAX_DUAL_AST_STATES,
    MAX_FORMULA_VALUE_TYPE, MAX_FRAME_REMOVES, MAX_FRAME_UPSERTS, MAX_INTENT_SIG_BYTES,
    MAX_JWT_STRING_BYTES, MAX_MANIFEST_ENTRIES, MAX_PENDING_DELAYS_PER_NODE,
    MAX_PRESENCE_ASSIGNMENTS, MAX_PRESENCE_SUB_BYTES, MAX_PROTOCOL_PIN_BYTES,
    MAX_SCENE_SNAPSHOT_BLAKE3_BYTES, MAX_SCENE_SNAPSHOT_COMPONENTS, MAX_SCENE_SNAPSHOT_NODES,
    MAX_SCENE_SNAPSHOT_OP_CHAIN_HASH_BYTES, MAX_SCENE_SNAPSHOT_PROPS_PER_ITEM,
    MAX_SCENE_SNAPSHOT_PROP_BYTES, MAX_SCENE_SNAPSHOT_TOTAL_PROPS, MAX_SESSION_PUB_BYTES,
    MAX_SIM_STATE_ENTITIES, MAX_VISUAL_OVERRIDES,
};

/// Post-decode Manifest structural limits (entries + strings).
pub fn check_manifest(manifest: &SceneManifest) -> Result<(), DecodeLimitError> {
    check_str("room_id", &manifest.room_id, ROOM_ID_MAX_BYTES)?;
    check_str(
        "protocol_pin",
        &manifest.protocol_pin,
        MAX_PROTOCOL_PIN_BYTES,
    )?;
    check_str(
        "host_attestation",
        &manifest.host_attestation,
        MAX_JWT_STRING_BYTES,
    )?;
    check_str("world_seal", &manifest.world_seal, MAX_JWT_STRING_BYTES)?;
    check_count("entries", manifest.entries.len(), MAX_MANIFEST_ENTRIES)?;
    for entry in &manifest.entries {
        check_str("entry.blake3", &entry.blake3, MAX_BLAKE3_HEX_BYTES)?;
    }
    Ok(())
}

fn check_scene_snapshot_props(
    props: &[crate::SceneSnapshotProp],
    total_props: &mut usize,
) -> Result<(), DecodeLimitError> {
    check_count(
        "scene_snapshot.item.props",
        props.len(),
        MAX_SCENE_SNAPSHOT_PROPS_PER_ITEM,
    )?;
    *total_props = total_props.saturating_add(props.len());
    check_count(
        "scene_snapshot.total_props",
        *total_props,
        MAX_SCENE_SNAPSHOT_TOTAL_PROPS,
    )?;
    for prop in props {
        if let Some(ref v) = prop.value {
            match v {
                crate::scene_snapshot_prop::Value::BytesVal(b) => {
                    check_bytes(
                        "scene_snapshot.prop.bytes_val",
                        b,
                        MAX_SCENE_SNAPSHOT_PROP_BYTES,
                    )?;
                }
                crate::scene_snapshot_prop::Value::Blake3Val(b) => {
                    check_bytes(
                        "scene_snapshot.prop.blake3_val",
                        b,
                        MAX_SCENE_SNAPSHOT_BLAKE3_BYTES,
                    )?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn check_scene_snapshot(snap: &crate::SceneSnapshot) -> Result<(), DecodeLimitError> {
    if !snap.op_chain_hash.is_empty()
        && snap.op_chain_hash.len() != MAX_SCENE_SNAPSHOT_OP_CHAIN_HASH_BYTES
    {
        if snap.op_chain_hash.len() > MAX_SCENE_SNAPSHOT_OP_CHAIN_HASH_BYTES {
            return Err(DecodeLimitError::BytesTooLong {
                field: "scene_snapshot.op_chain_hash",
                len: snap.op_chain_hash.len(),
                max: MAX_SCENE_SNAPSHOT_OP_CHAIN_HASH_BYTES,
            });
        }
        return Err(DecodeLimitError::BytesTooShort {
            field: "scene_snapshot.op_chain_hash",
            len: snap.op_chain_hash.len(),
            min: MAX_SCENE_SNAPSHOT_OP_CHAIN_HASH_BYTES,
        });
    }
    check_count(
        "scene_snapshot.nodes",
        snap.nodes.len(),
        MAX_SCENE_SNAPSHOT_NODES,
    )?;
    check_count(
        "scene_snapshot.components",
        snap.components.len(),
        MAX_SCENE_SNAPSHOT_COMPONENTS,
    )?;
    check_count(
        "scene_snapshot.duplicate_origins",
        snap.duplicate_origins.len(),
        MAX_SCENE_SNAPSHOT_NODES,
    )?;
    let mut total_props: usize = 0;
    for node in &snap.nodes {
        check_scene_snapshot_props(&node.props, &mut total_props)?;
    }
    for comp in &snap.components {
        check_scene_snapshot_props(&comp.props, &mut total_props)?;
    }
    Ok(())
}

/// Post-decode Frame upserts / removes / ack-seq ceilings / holder range.
pub fn check_frame(frame: &RenderFrame) -> Result<(), DecodeLimitError> {
    check_count("upserts", frame.upserts.len(), MAX_FRAME_UPSERTS)?;
    check_count("removes", frame.removes.len(), MAX_FRAME_REMOVES)?;
    check_count(
        "acked_intent_seq",
        frame.acked_intent_seq.len(),
        USER_ROOT_SLOTS_MAX,
    )?;
    check_count(
        "visual_overrides",
        frame.visual_overrides.len(),
        MAX_VISUAL_OVERRIDES,
    )?;
    if let Some(ref snap) = frame.scene_snapshot {
        check_scene_snapshot(snap)?;
    }
    let holder_max = USER_ROOT_SLOTS_MAX as u64;
    for e in &frame.upserts {
        if u64::from(e.holder) > holder_max {
            return Err(DecodeLimitError::ValueOutOfRange {
                field: "entity.holder",
                value: u64::from(e.holder),
                max: holder_max,
            });
        }
    }
    Ok(())
}

/// Post-decode SimState entity / string / holder ceilings (x00b0 / S12).
pub fn check_sim_state(state: &SimState) -> Result<(), DecodeLimitError> {
    check_str("protocol_pin", &state.protocol_pin, MAX_PROTOCOL_PIN_BYTES)?;
    check_str("room_id", &state.room_id, ROOM_ID_MAX_BYTES)?;
    check_count("entities", state.entities.len(), MAX_SIM_STATE_ENTITIES)?;
    check_count(
        "dual_ast_states",
        state.dual_ast_states.len(),
        MAX_DUAL_AST_STATES,
    )?;
    for st in &state.dual_ast_states {
        if st.has_formula_value && st.formula_value_type > MAX_FORMULA_VALUE_TYPE {
            return Err(DecodeLimitError::ValueOutOfRange {
                field: "dual_ast_state.formula_value_type",
                value: u64::from(st.formula_value_type),
                max: u64::from(MAX_FORMULA_VALUE_TYPE),
            });
        }
        if st.has_last_applied_formula_value
            && st.last_applied_formula_value_type > MAX_FORMULA_VALUE_TYPE
        {
            return Err(DecodeLimitError::ValueOutOfRange {
                field: "dual_ast_state.last_applied_formula_value_type",
                value: u64::from(st.last_applied_formula_value_type),
                max: u64::from(MAX_FORMULA_VALUE_TYPE),
            });
        }
        check_count(
            "dual_ast_state.pending_delay_sec",
            st.pending_delay_sec.len(),
            MAX_PENDING_DELAYS_PER_NODE,
        )?;
        if !st.is_formula_node && (st.prev_contact || st.prev_gaze) {
            return Err(DecodeLimitError::ValueOutOfRange {
                field: "dual_ast_state.prev_contact_or_gaze",
                value: 1,
                max: 0,
            });
        }
    }
    if let Some(ref snap) = state.scene_snapshot {
        check_scene_snapshot(snap)?;
    }
    check_bytes("host_sig", &state.host_sig, SIGNATURE_LENGTH)?;
    let holder_max = USER_ROOT_SLOTS_MAX as u64;
    for e in &state.entities {
        if u64::from(e.holder) > holder_max {
            return Err(DecodeLimitError::ValueOutOfRange {
                field: "sim_entity.holder",
                value: u64::from(e.holder),
                max: holder_max,
            });
        }
    }
    Ok(())
}

/// Post-decode Presence assignment / string ceilings.
pub fn check_presence(state: &PresenceState) -> Result<(), DecodeLimitError> {
    check_str("protocol_pin", &state.protocol_pin, MAX_PROTOCOL_PIN_BYTES)?;
    check_count(
        "assignments",
        state.assignments.len(),
        MAX_PRESENCE_ASSIGNMENTS,
    )?;
    for a in &state.assignments {
        check_str("assignment.sub", &a.sub, MAX_PRESENCE_SUB_BYTES)?;
        // Empty = not announced (x014d); otherwise exactly an Ed25519 public key.
        if !a.session_pub.is_empty() {
            check_exact_bytes("assignment.session_pub", &a.session_pub, PUBLIC_KEY_LENGTH)?;
        }
    }
    Ok(())
}

/// Post-decode Input token / session key ceilings (before host authorize).
pub fn check_input(event: &InputEvent) -> Result<(), DecodeLimitError> {
    check_str("room_token", &event.room_token, MAX_JWT_STRING_BYTES)?;
    check_bytes("session_pub", &event.session_pub, MAX_SESSION_PUB_BYTES)?;
    check_bytes("intent_sig", &event.intent_sig, MAX_INTENT_SIG_BYTES)?;
    Ok(())
}

/// Post-decode Inspector POS scrub ceilings (x012a; before host authorize).
pub fn check_inspector_pos_scrub(scrub: &InspectorPosScrub) -> Result<(), DecodeLimitError> {
    check_str("room_id", &scrub.room_id, ROOM_ID_MAX_BYTES)?;
    check_bytes("session_pub", &scrub.session_pub, MAX_SESSION_PUB_BYTES)?;
    check_bytes("sig", &scrub.sig, MAX_INTENT_SIG_BYTES)?;
    if scrub.entity_id == 0 {
        return Err(DecodeLimitError::ValueOutOfRange {
            field: "entity_id",
            value: 0,
            max: u64::from(u32::MAX),
        });
    }
    if scrub.dirty_mask & crate::scrub_dirty::ANY == 0 {
        return Err(DecodeLimitError::ValueOutOfRange {
            field: "dirty_mask",
            value: u64::from(scrub.dirty_mask),
            max: u64::from(crate::scrub_dirty::ANY),
        });
    }
    if scrub.dirty_mask & !crate::scrub_dirty::ANY != 0 {
        return Err(DecodeLimitError::ValueOutOfRange {
            field: "dirty_mask",
            value: u64::from(scrub.dirty_mask),
            max: u64::from(crate::scrub_dirty::ANY),
        });
    }
    Ok(())
}

/// Post-decode visual-override table ceilings (s-1205).
pub fn check_visual_overrides_state(state: &VisualOverridesState) -> Result<(), DecodeLimitError> {
    check_count(
        "visual_overrides",
        state.visual_overrides.len(),
        MAX_VISUAL_OVERRIDES,
    )?;
    check_count(
        "acked_intent_seq",
        state.acked_intent_seq.len(),
        USER_ROOT_SLOTS_MAX,
    )?;
    check_bytes("host_sig", &state.host_sig, SIGNATURE_LENGTH)?;
    Ok(())
}

/// Post-decode grab-correction ceilings (s-1205).
pub fn check_grab_correct(sample: &GrabCorrect) -> Result<(), DecodeLimitError> {
    let holder_max = USER_ROOT_SLOTS_MAX as u64;
    if u64::from(sample.slot) >= holder_max {
        return Err(DecodeLimitError::ValueOutOfRange {
            field: "grab_correct.slot",
            value: u64::from(sample.slot),
            max: holder_max.saturating_sub(1),
        });
    }
    if u64::from(sample.holder) > holder_max {
        return Err(DecodeLimitError::ValueOutOfRange {
            field: "grab_correct.holder",
            value: u64::from(sample.holder),
            max: holder_max,
        });
    }
    check_bytes("host_sig", &sample.host_sig, SIGNATURE_LENGTH)?;
    // Missing objects publish a default pose; only `exists=true` carries a usable TRS.
    if sample.exists && !grab_correct_pose_finite(sample) {
        return Err(DecodeLimitError::NonFinite {
            field: "grab_correct.pose",
        });
    }
    Ok(())
}

fn grab_correct_pose_finite(sample: &GrabCorrect) -> bool {
    let finite = [
        sample.x, sample.y, sample.z, sample.qx, sample.qy, sample.qz, sample.qw, sample.sx,
        sample.sy, sample.sz,
    ]
    .iter()
    .all(|v| v.is_finite())
        && sample.r.is_finite()
        && sample.g.is_finite()
        && sample.b.is_finite()
        && sample.a.is_finite();
    let n2 = sample.qx * sample.qx
        + sample.qy * sample.qy
        + sample.qz * sample.qz
        + sample.qw * sample.qw;
    finite && n2.is_finite() && n2 > 1e-24
}

/// Payload byte gate → decode → post-decode count check (wiring / regression / fuzz).
pub fn decode_frame_checked(payload: &[u8]) -> Result<RenderFrame, CheckedDecodeError> {
    check_payload_bytes(WireClass::Frame, payload.len()).map_err(CheckedDecodeError::Limit)?;
    let frame = RenderFrame::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_frame(&frame).map_err(CheckedDecodeError::Limit)?;
    Ok(frame)
}

/// Decode + post-check Input after payload byte gate.
pub fn decode_input_checked(payload: &[u8]) -> Result<InputEvent, CheckedDecodeError> {
    check_payload_bytes(WireClass::Input, payload.len()).map_err(CheckedDecodeError::Limit)?;
    let event = InputEvent::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_input(&event).map_err(CheckedDecodeError::Limit)?;
    Ok(event)
}

/// Decode + post-check Manifest after payload byte gate (x004c).
pub fn decode_manifest_checked(payload: &[u8]) -> Result<SceneManifest, CheckedDecodeError> {
    check_payload_bytes(WireClass::Manifest, payload.len()).map_err(CheckedDecodeError::Limit)?;
    let manifest = SceneManifest::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_manifest(&manifest).map_err(CheckedDecodeError::Limit)?;
    Ok(manifest)
}

/// Decode + post-check Presence after payload byte gate (x004c).
pub fn decode_presence_checked(payload: &[u8]) -> Result<PresenceState, CheckedDecodeError> {
    check_payload_bytes(WireClass::Presence, payload.len()).map_err(CheckedDecodeError::Limit)?;
    let state = PresenceState::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_presence(&state).map_err(CheckedDecodeError::Limit)?;
    Ok(state)
}

/// Decode + post-check SimState after payload byte gate (x00b0).
pub fn decode_sim_state_checked(payload: &[u8]) -> Result<SimState, CheckedDecodeError> {
    check_payload_bytes(WireClass::SimState, payload.len()).map_err(CheckedDecodeError::Limit)?;
    let state = SimState::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_sim_state(&state).map_err(CheckedDecodeError::Limit)?;
    Ok(state)
}

/// Decode + post-check visual-override state after payload byte gate (s-1205).
pub fn decode_visual_overrides_checked(
    payload: &[u8],
) -> Result<VisualOverridesState, CheckedDecodeError> {
    check_payload_bytes(WireClass::Frame, payload.len()).map_err(CheckedDecodeError::Limit)?;
    let state = VisualOverridesState::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_visual_overrides_state(&state).map_err(CheckedDecodeError::Limit)?;
    Ok(state)
}

/// Decode + post-check grab-correction sample after payload byte gate (s-1205).
pub fn decode_grab_correct_checked(payload: &[u8]) -> Result<GrabCorrect, CheckedDecodeError> {
    check_payload_bytes(WireClass::Input, payload.len()).map_err(CheckedDecodeError::Limit)?;
    let sample = GrabCorrect::decode(payload).map_err(CheckedDecodeError::Decode)?;
    check_grab_correct(&sample).map_err(CheckedDecodeError::Limit)?;
    Ok(sample)
}
