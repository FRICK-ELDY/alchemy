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
    EditCommit, EditProposal, GrabCorrect, InputEvent, InspectorPosScrub, PresenceState,
    RenderFrame, SceneManifest, SimEntity, SimState, VisualOverridesState,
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

/// Encode `VisualOverridesState` for signing (`host_sig` cleared) (s-1205).
pub fn visual_overrides_signing_bytes(state: &VisualOverridesState) -> Vec<u8> {
    let mut s = state.clone();
    s.host_sig.clear();
    s.encode_to_vec()
}

/// Sign visual-override state in place (`host_sig` filled).
pub fn sign_visual_overrides(key: &SigningKey, state: &mut VisualOverridesState) {
    state.host_sig.clear();
    let msg = state.encode_to_vec();
    state.host_sig = key.sign(&msg).to_bytes().to_vec();
}

/// Verify visual-override state with Manifest `host_pub`.
pub fn verify_visual_overrides(
    host_pub: &[u8],
    state: &VisualOverridesState,
) -> Result<(), WireCryptoError> {
    let vk = verifying_key_from(host_pub)?;
    let sig = signature_from(&state.host_sig)?;
    let msg = visual_overrides_signing_bytes(state);
    vk.verify(&msg, &sig)
        .map_err(|_| WireCryptoError::VerifyFailed)
}

/// Encode `GrabCorrect` for signing (`host_sig` cleared) (s-1205).
pub fn grab_correct_signing_bytes(sample: &GrabCorrect) -> Vec<u8> {
    let mut s = sample.clone();
    s.host_sig.clear();
    s.encode_to_vec()
}

/// Sign grab-correction sample in place (`host_sig` filled).
pub fn sign_grab_correct(key: &SigningKey, sample: &mut GrabCorrect) {
    sample.host_sig.clear();
    let msg = sample.encode_to_vec();
    sample.host_sig = key.sign(&msg).to_bytes().to_vec();
}

/// Verify grab-correction sample with Manifest `host_pub`.
pub fn verify_grab_correct(host_pub: &[u8], sample: &GrabCorrect) -> Result<(), WireCryptoError> {
    let vk = verifying_key_from(host_pub)?;
    let sig = signature_from(&sample.host_sig)?;
    let msg = grab_correct_signing_bytes(sample);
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
mod tests;
