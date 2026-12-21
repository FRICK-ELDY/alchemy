//! Live Guest wire session: Manifest trust, pose verification and Intent encoding.

use std::fmt;

use alchemy_protocol::decode_limits::{
    check_input, decode_frame_checked, decode_manifest_checked, MAX_JWT_STRING_BYTES,
};
use alchemy_protocol::frame_delta::{verify_and_decode_frame_delta_with_key, FrameDeltaError};
use alchemy_protocol::wire_aead::{self, AeadKind, ROOM_KEY_LEN};
use alchemy_protocol::wire_crypto::{
    frame_entities_finite, input_signing_bytes, verify_frame, verify_input, VerifyingKey,
    PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH,
};
use alchemy_protocol::{
    decide_frame_tick, validate_room_id, FrameTickDecision, InputEvent, RenderFrame,
    SnapshotQueryRequest, FRAME_TICK_GAP_RESYNC,
};
use prost::Message as _;

use crate::canvas_pose_json;
use crate::manifest_gate::{AcceptedHost, ManifestCandidate, VerifiedJwt};

/// A Guest wire operation failed. Display strings are stable codes, never credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuestWireError(pub(super) &'static str);

impl fmt::Display for GuestWireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for GuestWireError {}

/// Socket-free Guest session; a verified Manifest is the only source of the Host key.
///
/// Trusts the caller to verify both Manifest JWT signatures via World JWKS, and to
/// supply the current time. No Ed25519 signing key is stored here.
pub struct GuestWireSession {
    room_id: String,
    room_key: [u8; ROOM_KEY_LEN],
    room_key_epoch: u64,
    session_pub: [u8; PUBLIC_KEY_LENGTH],
    pending_manifest: Option<ManifestCandidate>,
    host: Option<AcceptedHost>,
    last_frame_tick: Option<u64>,
    plaintext: Vec<u8>,
}

impl fmt::Debug for GuestWireSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuestWireSession")
            .field("room_id", &self.room_id)
            .field("room_key_epoch", &self.room_key_epoch)
            .field("last_frame_tick", &self.last_frame_tick)
            .finish_non_exhaustive()
    }
}

impl GuestWireSession {
    /// Create a RAM-only context from `/tokens` and the raw public half of the session key.
    ///
    /// # Errors
    /// Rejects invalid room IDs, noncanonical room keys and invalid Ed25519 public keys.
    pub fn new(
        room_id: &str,
        room_key_b64: &str,
        room_key_epoch: u64,
        session_pub: &[u8],
    ) -> Result<Self, GuestWireError> {
        validate_room_id(room_id).map_err(|_| GuestWireError("room_id"))?;
        if room_key_b64.len() != (ROOM_KEY_LEN * 8).div_ceil(6) {
            return Err(GuestWireError("room_key"));
        }
        let room_key =
            wire_aead::decode_room_key_b64(room_key_b64).map_err(|_| GuestWireError("room_key"))?;
        let session_pub = session_pub
            .try_into()
            .map_err(|_| GuestWireError("session_pub"))?;
        if VerifyingKey::from_bytes(&session_pub).is_err() {
            return Err(GuestWireError("session_pub"));
        }
        Ok(Self {
            room_id: room_id.to_owned(),
            room_key,
            room_key_epoch,
            session_pub,
            pending_manifest: None,
            host: None,
            last_frame_tick: None,
            plaintext: Vec::new(),
        })
    }

    /// Return the canonical bytes to sign using the browser's Ed25519 private key.
    ///
    /// Supply the World Room Token when binding or refreshing. An empty string is
    /// the protocol's steady-state form after Host bind. Sequence starts at one.
    ///
    /// # Errors
    /// Rejects zero sequences, out-of-range X/Z values and oversized tokens.
    pub fn intent_signing_bytes(
        &self,
        room_token: &str,
        intent_seq: u64,
        client_time_ms: u64,
        move_x: f32,
        move_z: f32,
    ) -> Result<Vec<u8>, GuestWireError> {
        let event = self.move_intent(room_token, intent_seq, client_time_ms, move_x, move_z)?;
        Ok(input_signing_bytes(&event))
    }

    /// Verify the detached signature over the same arguments and seal the Intent.
    ///
    /// The returned bytes are the Input payload, without the SpaceTransport header.
    ///
    /// # Errors
    /// Rejects an invalid Intent or a signature not produced by this session key.
    pub fn seal_intent(
        &self,
        room_token: &str,
        intent_seq: u64,
        client_time_ms: u64,
        move_x: f32,
        move_z: f32,
        signature: &[u8],
    ) -> Result<Vec<u8>, GuestWireError> {
        if signature.len() != SIGNATURE_LENGTH {
            return Err(GuestWireError("intent_signature"));
        }
        let mut event = self.move_intent(room_token, intent_seq, client_time_ms, move_x, move_z)?;
        event.intent_sig.extend_from_slice(signature);
        verify_input(&event).map_err(|_| GuestWireError("intent_signature"))?;
        self.seal(AeadKind::Input, &event.encode_to_vec())
    }

    /// Return the sealed Snapshot query payload for Host's per-session request budget.
    ///
    /// # Errors
    /// Returns an error if the Snapshot query cannot be sealed.
    pub fn snapshot_query(&self) -> Result<Vec<u8>, GuestWireError> {
        let query = SnapshotQueryRequest {
            session_pub: self.session_pub.to_vec(),
        };
        self.seal(AeadKind::Snapshot, &query.encode_to_vec())
    }

    /// Open and check a Manifest, staging it and exposing only its two JWTs for WebCrypto.
    ///
    /// Returns JSON `{world_seal, host_attestation}`. The previously accepted Host
    /// stays unchanged. A successful call supersedes any previous pending candidate.
    ///
    /// # Errors
    /// Rejects invalid AEAD, protobuf limits, room identity, protocol pin or Host key.
    pub fn manifest_jwts(&mut self, envelope: &[u8]) -> Result<String, GuestWireError> {
        self.open(AeadKind::Manifest, envelope)?;
        let manifest = decode_manifest_checked(&self.plaintext)
            .map_err(|_| GuestWireError("manifest_decode"))?;
        let candidate = ManifestCandidate::new(manifest, &self.room_id)?;
        let jwts = candidate.jwts_json()?;
        self.pending_manifest = Some(candidate);
        Ok(jwts)
    }

    /// Install the Host key only after JS verifies both exact JWTs against World JWKS.
    ///
    /// Each claims string is the original UTF-8 payload of that verified JWT, not a
    /// re-serialized JS object. `now_unix_secs` is the current Unix time in seconds.
    /// Returns JSON `{host_generation, revision, generation_changed}`; the counters
    /// are decimal strings. First acceptance is not a generation change.
    ///
    /// # Errors
    /// Rejects missing or superseded candidates, wrong JWTs/claims, expired JWTs,
    /// replayed generations/revisions and same-generation Host key swaps.
    pub fn accept_manifest(
        &mut self,
        world_seal_jwt: &str,
        host_attestation_jwt: &str,
        world_seal_claims_json: &str,
        host_attestation_claims_json: &str,
        now_unix_secs: u64,
    ) -> Result<String, GuestWireError> {
        let candidate = self
            .pending_manifest
            .as_ref()
            .ok_or(GuestWireError("manifest_not_pending"))?;
        let (host, generation_changed) = candidate.verify_claims(
            &self.room_id,
            VerifiedJwt {
                compact: world_seal_jwt,
                claims_json: world_seal_claims_json,
            },
            VerifiedJwt {
                compact: host_attestation_jwt,
                claims_json: host_attestation_claims_json,
            },
            now_unix_secs,
            self.host,
        )?;
        let result = canvas_pose_json::manifest_json(host.gen_rev, generation_changed)?;
        if generation_changed {
            self.last_frame_tick = None;
        }
        self.host = Some(host);
        self.pending_manifest = None;
        Ok(result)
    }

    /// Validate a Room delta and read its tick without advancing the watermark.
    ///
    /// Intended for ordering the bounded backlog after a Snapshot, not for the hot path.
    ///
    /// # Errors
    /// Rejects the same invalid envelope, signature or pose as [`Self::open_frame_json`].
    pub fn verified_frame_tick(&mut self, envelope: &[u8]) -> Result<u64, GuestWireError> {
        let host = self.host.ok_or(GuestWireError("manifest_required"))?;
        self.open(AeadKind::Frame, envelope)?;
        let delta = verify_and_decode_frame_delta_with_key(&host.verifying_key, &self.plaintext)
            .map_err(map_frame_delta_error)?;
        Ok(delta.tick())
    }

    /// Open a signed Room delta and return checked, Canvas-ready pose JSON.
    ///
    /// The caller applies upserts, then removes. `tick` and per-slot
    /// `acked_intent_seq` use decimal strings to preserve all 64 bits.
    ///
    /// # Errors
    /// Rejects invalid samples or stale/duplicate ticks (`frame_stale`).
    /// `snapshot_required` signals a missing baseline or a verified tick gap.
    pub fn open_frame_json(&mut self, envelope: &[u8]) -> Result<String, GuestWireError> {
        let host = self.host.ok_or(GuestWireError("manifest_required"))?;
        self.open(AeadKind::Frame, envelope)?;
        let delta = verify_and_decode_frame_delta_with_key(&host.verifying_key, &self.plaintext)
            .map_err(map_frame_delta_error)?;
        let tick = delta.tick();
        let last = self
            .last_frame_tick
            .ok_or(GuestWireError("snapshot_required"))?;
        match decide_frame_tick(Some(last), tick, FRAME_TICK_GAP_RESYNC) {
            FrameTickDecision::Apply => {
                let json = canvas_pose_json::frame_delta_json(
                    tick,
                    delta.acked_intent_seq().into_iter().flatten(),
                    delta
                        .upserts()
                        .into_iter()
                        .flatten()
                        .map(canvas_pose_json::CanvasPoseUpsert::from),
                    delta.removes().into_iter().flatten(),
                )?;
                self.last_frame_tick = Some(tick);
                Ok(json)
            }
            FrameTickDecision::DropStale => Err(GuestWireError("frame_stale")),
            FrameTickDecision::ResyncSnapshot => Err(GuestWireError("snapshot_required")),
        }
    }

    /// Open a signed Snapshot; the caller replaces the Canvas world with these poses.
    ///
    /// Like the native client, a full replacement may reset the delta tick watermark.
    ///
    /// # Errors
    /// Rejects invalid samples and empty, not-yet-ready Snapshot poses.
    pub fn open_snapshot_json(&mut self, envelope: &[u8]) -> Result<String, GuestWireError> {
        let frame = self.open_verified_snapshot(envelope)?;
        if frame.upserts.is_empty() {
            return Err(GuestWireError("snapshot_empty"));
        }
        self.commit_snapshot(&frame)
    }

    fn move_intent(
        &self,
        room_token: &str,
        intent_seq: u64,
        client_time_ms: u64,
        move_x: f32,
        move_z: f32,
    ) -> Result<InputEvent, GuestWireError> {
        if room_token.len() > MAX_JWT_STRING_BYTES
            || intent_seq == 0
            || !(-1.0..=1.0).contains(&move_x)
            || !(-1.0..=1.0).contains(&move_z)
        {
            return Err(GuestWireError("intent_fields"));
        }
        let event = InputEvent {
            room_token: room_token.to_owned(),
            session_pub: self.session_pub.to_vec(),
            intent_seq,
            client_time_ms,
            move_x,
            move_z,
            ..Default::default()
        };
        check_input(&event).map_err(|_| GuestWireError("intent_fields"))?;
        Ok(event)
    }

    /// Snapshot (`AeadKind::Snapshot`) verification path — stays on Protobuf `RenderFrame`.
    fn open_verified_snapshot(&mut self, envelope: &[u8]) -> Result<RenderFrame, GuestWireError> {
        let host = self.host.ok_or(GuestWireError("manifest_required"))?;
        self.open(AeadKind::Snapshot, envelope)?;
        let frame =
            decode_frame_checked(&self.plaintext).map_err(|_| GuestWireError("frame_decode"))?;
        verify_frame(&host.pubkey, &frame).map_err(|_| GuestWireError("frame_signature"))?;
        if !frame_entities_finite(&frame) {
            return Err(GuestWireError("frame_pose"));
        }
        Ok(frame)
    }

    fn commit_snapshot(&mut self, frame: &RenderFrame) -> Result<String, GuestWireError> {
        let json = canvas_pose_json::snapshot_json(frame)?;
        self.last_frame_tick = Some(frame.tick);
        Ok(json)
    }

    fn open(&mut self, kind: AeadKind, envelope: &[u8]) -> Result<(), GuestWireError> {
        wire_aead::open_into(
            &self.room_key,
            &self.room_id,
            self.room_key_epoch,
            kind,
            envelope,
            &mut self.plaintext,
        )
        .map_err(|_| GuestWireError("room_aead_open"))
    }

    fn seal(&self, kind: AeadKind, plaintext: &[u8]) -> Result<Vec<u8>, GuestWireError> {
        let mut out = Vec::new();
        wire_aead::seal_into(
            &self.room_key,
            &self.room_id,
            self.room_key_epoch,
            kind,
            plaintext,
            &mut out,
        )
        .map_err(|_| GuestWireError("room_aead_seal"))?;
        Ok(out)
    }
}

fn map_frame_delta_error(err: FrameDeltaError) -> GuestWireError {
    match err {
        FrameDeltaError::Crypto(_) => GuestWireError("frame_signature"),
        FrameDeltaError::NonFiniteEntity { .. }
        | FrameDeltaError::ZeroQuaternion { .. }
        | FrameDeltaError::NonFiniteVisualOverride { .. } => GuestWireError("frame_pose"),
        FrameDeltaError::EnvelopeTooShort { .. }
        | FrameDeltaError::PayloadTooLarge { .. }
        | FrameDeltaError::InvalidDomainHeader(_)
        | FrameDeltaError::MissingFileIdentifier
        | FrameDeltaError::InvalidFlatBuffer(_)
        | FrameDeltaError::Limit(_) => GuestWireError("frame_decode"),
    }
}
