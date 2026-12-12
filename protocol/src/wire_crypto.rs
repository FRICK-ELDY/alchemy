//! Ed25519 session / host signatures for Intent, RenderFrame, Presence (x0023 / x0025).
//! Manifest seal body hashing for world ManifestSeal JWT (x0026).
//!
//! # Guarantees
//! - Sign / verify over prost encode with the signature field cleared.
//! - Reject wrong key lengths and invalid signatures.
//! - Manifest seal blake3 is over protobuf with `world_seal` cleared.
//!
//! # Non-guarantees
//! - Key distribution beyond world HostAttestation → Manifest `host_pub` / Intent `session_pub`.
//! - Forward secrecy, rotation ceremonies, hardware-backed keys.
//! - SceneManifest-driven content (P4).

use ed25519_dalek::{Signature, Signer, Verifier};
use prost::Message;
use rand::rngs::OsRng;

use crate::{
    EditCommit, EditProposal, InputEvent, InspectorPosScrub, PresenceState, RenderFrame,
    SceneManifest, SimEntity, SimState,
};

// `VerifyingKey` is re-exported so clients can cache a parsed `session_pub`
// (`audio_wire::parse_session_pub`) without depending on `ed25519_dalek` (x0151).
pub use ed25519_dalek::{SigningKey, VerifyingKey, SIGNATURE_LENGTH};

pub const PUBLIC_KEY_LENGTH: usize = 32;

/// Generate a fresh Ed25519 signing key (OsRng).
pub fn generate_signing_key() -> SigningKey {
    SigningKey::generate(&mut OsRng)
}

/// 32-byte public key bytes for wire fields.
pub fn public_key_bytes(key: &SigningKey) -> Vec<u8> {
    key.verifying_key().to_bytes().to_vec()
}

pub(crate) fn verifying_key_from(bytes: &[u8]) -> Result<VerifyingKey, WireCryptoError> {
    if bytes.len() != PUBLIC_KEY_LENGTH {
        return Err(WireCryptoError::BadPublicKeyLen(bytes.len()));
    }
    let arr: [u8; PUBLIC_KEY_LENGTH] = bytes
        .try_into()
        .map_err(|_| WireCryptoError::BadPublicKeyLen(bytes.len()))?;
    VerifyingKey::from_bytes(&arr).map_err(|_| WireCryptoError::BadPublicKey)
}

pub(crate) fn signature_from(bytes: &[u8]) -> Result<Signature, WireCryptoError> {
    if bytes.len() != SIGNATURE_LENGTH {
        return Err(WireCryptoError::BadSignatureLen(bytes.len()));
    }
    let arr: [u8; SIGNATURE_LENGTH] = bytes
        .try_into()
        .map_err(|_| WireCryptoError::BadSignatureLen(bytes.len()))?;
    Ok(Signature::from_bytes(&arr))
}

/// Encode `InputEvent` for signing (`intent_sig` cleared).
pub fn input_signing_bytes(event: &InputEvent) -> Vec<u8> {
    let mut e = event.clone();
    e.intent_sig.clear();
    e.encode_to_vec()
}

/// Sign Intent in place (`intent_sig` filled).
pub fn sign_input(key: &SigningKey, event: &mut InputEvent) {
    event.intent_sig.clear();
    let msg = event.encode_to_vec();
    event.intent_sig = key.sign(&msg).to_bytes().to_vec();
}

/// Verify Intent signature with `session_pub`.
pub fn verify_input(event: &InputEvent) -> Result<(), WireCryptoError> {
    let vk = verifying_key_from(&event.session_pub)?;
    let sig = signature_from(&event.intent_sig)?;
    let msg = input_signing_bytes(event);
    vk.verify(&msg, &sig)
        .map_err(|_| WireCryptoError::VerifyFailed)
}

/// Encode `RenderFrame` for signing (`host_sig` cleared).
pub fn frame_signing_bytes(frame: &RenderFrame) -> Vec<u8> {
    let mut f = frame.clone();
    f.host_sig.clear();
    f.encode_to_vec()
}

/// Sign Frame in place (`host_sig` filled).
pub fn sign_frame(key: &SigningKey, frame: &mut RenderFrame) {
    frame.host_sig.clear();
    let msg = frame.encode_to_vec();
    frame.host_sig = key.sign(&msg).to_bytes().to_vec();
}

/// Verify Frame with Manifest `host_pub`.
pub fn verify_frame(host_pub: &[u8], frame: &RenderFrame) -> Result<(), WireCryptoError> {
    let vk = verifying_key_from(host_pub)?;
    let sig = signature_from(&frame.host_sig)?;
    let msg = frame_signing_bytes(frame);
    vk.verify(&msg, &sig)
        .map_err(|_| WireCryptoError::VerifyFailed)
}

/// Encode `PresenceState` for signing (`host_sig` cleared).
pub fn presence_signing_bytes(state: &PresenceState) -> Vec<u8> {
    let mut s = state.clone();
    s.host_sig.clear();
    s.encode_to_vec()
}

/// Sign Presence in place (`host_sig` filled).
pub fn sign_presence(key: &SigningKey, state: &mut PresenceState) {
    state.host_sig.clear();
    let msg = state.encode_to_vec();
    state.host_sig = key.sign(&msg).to_bytes().to_vec();
}

/// Verify Presence with attested Manifest `host_pub` (x0025).
pub fn verify_presence(host_pub: &[u8], state: &PresenceState) -> Result<(), WireCryptoError> {
    let vk = verifying_key_from(host_pub)?;
    let sig = signature_from(&state.host_sig)?;
    let msg = presence_signing_bytes(state);
    vk.verify(&msg, &sig)
        .map_err(|_| WireCryptoError::VerifyFailed)
}

/// Encode `SceneManifest` for world seal hashing (`world_seal` cleared).
pub fn manifest_seal_bytes(manifest: &SceneManifest) -> Vec<u8> {
    let mut m = manifest.clone();
    m.world_seal.clear();
    m.encode_to_vec()
}

/// Lowercase hex BLAKE3 of [`manifest_seal_bytes`] (x0026).
pub fn manifest_seal_blake3_hex(manifest: &SceneManifest) -> String {
    blake3::hash(&manifest_seal_bytes(manifest))
        .to_hex()
        .to_string()
}

/// True when all Entity numeric fields are finite and orientation is usable (x0029).
///
/// Rejects proto3 zero quat (invalid). Near-unit after normalize is not required here —
/// clients normalize; hosts should publish unit quats. Scale may be all-zero (unset → 1,1,1).
pub fn entity_is_finite(e: &crate::Entity) -> bool {
    e.x.is_finite()
        && e.y.is_finite()
        && e.z.is_finite()
        && e.r.is_finite()
        && e.g.is_finite()
        && e.b.is_finite()
        && e.a.is_finite()
        && e.qx.is_finite()
        && e.qy.is_finite()
        && e.qz.is_finite()
        && e.qw.is_finite()
        && e.sx.is_finite()
        && e.sy.is_finite()
        && e.sz.is_finite()
        && entity_quat_nonzero(e)
}

fn entity_quat_nonzero(e: &crate::Entity) -> bool {
    let n2 = e.qx * e.qx + e.qy * e.qy + e.qz * e.qz + e.qw * e.qw;
    n2.is_finite() && n2 > 1e-24
}

/// True when every upsert in the frame is finite.
pub fn frame_entities_finite(frame: &RenderFrame) -> bool {
    frame.upserts.iter().all(entity_is_finite)
}

/// Encode `SimState` for signing (`host_sig` cleared) (x00b0).
pub fn sim_state_signing_bytes(state: &SimState) -> Vec<u8> {
    let mut s = state.clone();
    s.host_sig.clear();
    s.encode_to_vec()
}

/// Sign SimState in place (`host_sig` filled).
pub fn sign_sim_state(key: &SigningKey, state: &mut SimState) {
    state.host_sig.clear();
    let msg = state.encode_to_vec();
    state.host_sig = key.sign(&msg).to_bytes().to_vec();
}

/// Verify SimState with the expected host public key (caller supplies attested pub).
pub fn verify_sim_state(host_pub: &[u8], state: &SimState) -> Result<(), WireCryptoError> {
    let vk = verifying_key_from(host_pub)?;
    let sig = signature_from(&state.host_sig)?;
    let msg = sim_state_signing_bytes(state);
    vk.verify(&msg, &sig)
        .map_err(|_| WireCryptoError::VerifyFailed)
}

/// True when a SimEntity has finite pose / delta / drot / scale and a usable quat (x00b0 / S12).
pub fn sim_entity_is_finite(e: &SimEntity) -> bool {
    e.x.is_finite()
        && e.y.is_finite()
        && e.z.is_finite()
        && e.qx.is_finite()
        && e.qy.is_finite()
        && e.qz.is_finite()
        && e.qw.is_finite()
        && e.dx.is_finite()
        && e.dy.is_finite()
        && e.dz.is_finite()
        && e.drot_x.is_finite()
        && e.drot_y.is_finite()
        && e.drot_z.is_finite()
        && e.sx.is_finite()
        && e.sy.is_finite()
        && e.sz.is_finite()
        && e.sx >= 0.0
        && e.sy >= 0.0
        && e.sz >= 0.0
        && {
            let n2 = f64::from(e.qx * e.qx + e.qy * e.qy + e.qz * e.qz + e.qw * e.qw);
            n2.is_finite() && n2 > 1e-24
        }
}

/// True when every entity in the SimState is finite.
pub fn sim_state_entities_finite(state: &SimState) -> bool {
    state.entities.iter().all(sim_entity_is_finite)
}

/// Encode `EditProposal` for signing (`sig` cleared) (x00b2).
pub fn edit_proposal_signing_bytes(proposal: &EditProposal) -> Vec<u8> {
    let mut p = proposal.clone();
    p.sig.clear();
    p.encode_to_vec()
}

/// Sign EditProposal in place (`sig` filled).
pub fn sign_edit_proposal(key: &SigningKey, proposal: &mut EditProposal) {
    proposal.sig.clear();
    let msg = proposal.encode_to_vec();
    proposal.sig = key.sign(&msg).to_bytes().to_vec();
}

/// Verify EditProposal with `session_pub`.
pub fn verify_edit_proposal(proposal: &EditProposal) -> Result<(), WireCryptoError> {
    let vk = verifying_key_from(&proposal.session_pub)?;
    let sig = signature_from(&proposal.sig)?;
    let msg = edit_proposal_signing_bytes(proposal);
    vk.verify(&msg, &sig)
        .map_err(|_| WireCryptoError::VerifyFailed)
}

/// Encode `InspectorPosScrub` for signing (`sig` cleared) (x012a).
pub fn inspector_pos_scrub_signing_bytes(scrub: &InspectorPosScrub) -> Vec<u8> {
    let mut s = scrub.clone();
    s.sig.clear();
    s.encode_to_vec()
}

/// Sign InspectorPosScrub in place (`sig` filled).
pub fn sign_inspector_pos_scrub(key: &SigningKey, scrub: &mut InspectorPosScrub) {
    scrub.sig.clear();
    let msg = scrub.encode_to_vec();
    scrub.sig = key.sign(&msg).to_bytes().to_vec();
}

/// Verify InspectorPosScrub with `session_pub`.
pub fn verify_inspector_pos_scrub(scrub: &InspectorPosScrub) -> Result<(), WireCryptoError> {
    let vk = verifying_key_from(&scrub.session_pub)?;
    let sig = signature_from(&scrub.sig)?;
    let msg = inspector_pos_scrub_signing_bytes(scrub);
    vk.verify(&msg, &sig)
        .map_err(|_| WireCryptoError::VerifyFailed)
}

/// Encode `EditCommit` for signing (`host_sig` cleared) (x00b2).
pub fn edit_commit_signing_bytes(commit: &EditCommit) -> Vec<u8> {
    let mut c = commit.clone();
    c.host_sig.clear();
    c.encode_to_vec()
}

/// Sign EditCommit in place (`host_sig` filled).
pub fn sign_edit_commit(key: &SigningKey, commit: &mut EditCommit) {
    commit.host_sig.clear();
    let msg = commit.encode_to_vec();
    commit.host_sig = key.sign(&msg).to_bytes().to_vec();
}

/// Verify EditCommit with the expected host public key.
pub fn verify_edit_commit(host_pub: &[u8], commit: &EditCommit) -> Result<(), WireCryptoError> {
    let vk = verifying_key_from(host_pub)?;
    let sig = signature_from(&commit.host_sig)?;
    let msg = edit_commit_signing_bytes(commit);
    vk.verify(&msg, &sig)
        .map_err(|_| WireCryptoError::VerifyFailed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireCryptoError {
    BadPublicKeyLen(usize),
    BadPublicKey,
    BadSignatureLen(usize),
    VerifyFailed,
}

impl std::fmt::Display for WireCryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadPublicKeyLen(n) => {
                write!(f, "public key length {n}, expected {PUBLIC_KEY_LENGTH}")
            }
            Self::BadPublicKey => write!(f, "invalid Ed25519 public key"),
            Self::BadSignatureLen(n) => {
                write!(f, "signature length {n}, expected {SIGNATURE_LENGTH}")
            }
            Self::VerifyFailed => write!(f, "Ed25519 verify failed"),
        }
    }
}

impl std::error::Error for WireCryptoError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_roundtrip_sign_verify() {
        let key = generate_signing_key();
        let mut event = InputEvent {
            room_token: "jwt".into(),
            client_time_ms: 1,
            move_x: 0.1,
            move_y: 0.0,
            move_z: -0.2,
            buttons: 0,
            grab_entity_id: 0,
            aim_x: 0.0,
            aim_y: 1.0,
            aim_z: 0.0,
            leave: false,
            session_pub: public_key_bytes(&key),
            intent_seq: 1,
            intent_sig: vec![],
            ..Default::default()
        };
        sign_input(&key, &mut event);
        assert!(verify_input(&event).is_ok());

        event.move_x = 0.9;
        assert!(verify_input(&event).is_err());
    }

    #[test]
    fn frame_roundtrip_sign_verify() {
        let key = generate_signing_key();
        let mut frame = RenderFrame {
            tick: 7,
            host_time_ms: 100,
            upserts: vec![crate::entity_at(1, 1.0, 2.0, 3.0, 1.0, 1.0, 1.0, 1.0)],
            removes: vec![],
            host_sig: vec![],
            ..Default::default()
        };
        sign_frame(&key, &mut frame);
        assert!(verify_frame(&public_key_bytes(&key), &frame).is_ok());
        assert!(verify_frame(&[0u8; 32], &frame).is_err());
    }

    #[test]
    fn frame_visual_overrides_are_covered_by_host_sig() {
        let key = generate_signing_key();
        let mut frame = RenderFrame {
            tick: 7,
            host_time_ms: 100,
            upserts: vec![crate::entity_at(1, 1.0, 2.0, 3.0, 1.0, 1.0, 1.0, 1.0)],
            removes: vec![],
            host_sig: vec![],
            visual_overrides: vec![crate::VolatileVisualOverride {
                component_id: 9,
                kind: 1,
                v0: 1.25,
                v1: 0.0,
                v2: 0.0,
            }],
            ..Default::default()
        };
        sign_frame(&key, &mut frame);
        let host_pub = public_key_bytes(&key);
        assert!(verify_frame(&host_pub, &frame).is_ok());

        frame.visual_overrides[0].v0 = 9.0;
        assert!(verify_frame(&host_pub, &frame).is_err());
    }

    #[test]
    fn rejects_non_finite_entity() {
        let mut e = crate::entity_at(1, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0);
        assert!(entity_is_finite(&e));
        e.x = f64::NAN;
        assert!(!entity_is_finite(&e));
        e = crate::entity_at(1, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0);
        e.qw = f64::INFINITY;
        assert!(!entity_is_finite(&e));
        e = crate::entity_at(1, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0);
        e.sx = f64::NAN;
        assert!(!entity_is_finite(&e));
        e = crate::entity_at(1, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0);
        e.qx = 0.0;
        e.qy = 0.0;
        e.qz = 0.0;
        e.qw = 0.0;
        assert!(!entity_is_finite(&e));
    }

    #[test]
    fn presence_roundtrip_sign_verify() {
        let key = generate_signing_key();
        let mut state = PresenceState {
            revision: 3,
            assignments: vec![],
            protocol_pin: crate::PROTOCOL_PIN.into(),
            host_sig: vec![],
            host_generation: 1,
        };
        sign_presence(&key, &mut state);
        assert!(verify_presence(&public_key_bytes(&key), &state).is_ok());
        assert!(verify_presence(&[0u8; 32], &state).is_err());
    }

    #[test]
    fn edit_proposal_commit_roundtrip_sign_verify() {
        use crate::edit_op::Op;
        use crate::{EditDespawn, EditOp, EditSpawn};

        let session = generate_signing_key();
        let host = generate_signing_key();
        let mut proposal = EditProposal {
            session_pub: public_key_bytes(&session),
            control_seq: 3,
            base_scene_rev: 7,
            op_id: 42,
            ops: vec![EditOp {
                op: Some(Op::Spawn(EditSpawn {
                    blake3: "a".repeat(64),
                    x: 1.0,
                    y: 1.5,
                    z: 2.0,
                    qx: 0.0,
                    qy: 0.0,
                    qz: 0.0,
                    qw: 1.0,
                    sx: 1.0,
                    sy: 1.0,
                    sz: 1.0,
                    spawn_ticket: "test.spawn.ticket".into(),
                })),
            }],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&session, &mut proposal);
        assert!(verify_edit_proposal(&proposal).is_ok());
        proposal.room_id = "other".into();
        assert!(verify_edit_proposal(&proposal).is_err());
        proposal.room_id = "local".into();
        proposal.control_seq += 1;
        assert!(verify_edit_proposal(&proposal).is_err());

        let mut commit = EditCommit {
            scene_rev: 8,
            op_id: 42,
            author_session_pub: public_key_bytes(&session),
            accepted: true,
            reject_reason: 0,
            ops: vec![EditOp {
                op: Some(Op::Despawn(EditDespawn { entity_id: 9 })),
            }],
            host_sig: vec![],
            lease_holder_actor_id: 0,
            op_chain_hash: vec![],
            host_epoch: 0,
        };
        sign_edit_commit(&host, &mut commit);
        assert!(verify_edit_commit(&public_key_bytes(&host), &commit).is_ok());
        assert!(verify_edit_commit(&[0u8; 32], &commit).is_err());
    }

    #[test]
    fn sim_state_roundtrip_sign_verify() {
        let key = generate_signing_key();
        let mut state = SimState {
            protocol_pin: crate::PROTOCOL_PIN.into(),
            room_id: "local".into(),
            host_generation: 1,
            scene_rev: 2,
            sim_tick: 10,
            net_tick: 5,
            entities: vec![SimEntity {
                id: 1,
                x: 1.0,
                y: 2.0,
                z: 3.0,
                qx: 0.0,
                qy: 0.0,
                qz: 0.0,
                qw: 1.0,
                dx: 0.1,
                dy: 0.0,
                dz: 0.0,
                drot_x: 0.0,
                drot_y: 0.0,
                drot_z: 0.0,
                holder: 0,
                flags: 0,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
            }],
            host_sig: vec![],
            scene_snapshot: None,
            dual_ast_states: vec![],
        };
        assert!(sim_state_entities_finite(&state));
        sign_sim_state(&key, &mut state);
        assert!(verify_sim_state(&public_key_bytes(&key), &state).is_ok());
        assert!(verify_sim_state(&[0u8; 32], &state).is_err());
        state.entities[0].x = 9.0;
        assert!(verify_sim_state(&public_key_bytes(&key), &state).is_err());
    }

    #[test]
    fn input_event_grab_rot_tamper_rejected() {
        let key = generate_signing_key();
        let mut ev = InputEvent {
            session_pub: public_key_bytes(&key).to_vec(),
            intent_seq: 1,
            buttons: crate::input_buttons::GRAB,
            grab_entity_id: 10,
            grab_rot_x: 0.0,
            grab_rot_y: std::f32::consts::FRAC_1_SQRT_2,
            grab_rot_z: 0.0,
            grab_rot_w: std::f32::consts::FRAC_1_SQRT_2,
            ..Default::default()
        };
        sign_input(&key, &mut ev);
        assert!(verify_input(&ev).is_ok());

        ev.grab_rot_y = -std::f32::consts::FRAC_1_SQRT_2;
        assert!(verify_input(&ev).is_err());
    }

    #[test]
    fn sim_entity_rejects_non_finite() {
        let mut e = SimEntity {
            id: 1,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            dx: 0.0,
            dy: 0.0,
            dz: 0.0,
            drot_x: 0.0,
            drot_y: 0.0,
            drot_z: 0.0,
            holder: 0,
            flags: 0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
        };
        assert!(sim_entity_is_finite(&e));
        e.dx = f32::NAN;
        assert!(!sim_entity_is_finite(&e));
        e.dx = 0.0;
        e.sx = -1.0;
        assert!(!sim_entity_is_finite(&e));
        e.sx = f32::INFINITY;
        assert!(!sim_entity_is_finite(&e));
    }
}
