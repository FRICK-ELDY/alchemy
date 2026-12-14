//! wasm-bindgen exports; JS owns WebCrypto, networking and Canvas.

use wasm_bindgen::prelude::{wasm_bindgen, JsError};

use crate::GuestWireSession;

/// Wire operations for one S0 browser Guest context.
#[derive(Debug)]
#[wasm_bindgen]
pub struct WebGuestSession(GuestWireSession);

#[wasm_bindgen]
impl WebGuestSession {
    /// Create a RAM-only context. Wire `u64` parameters use JavaScript `bigint`.
    #[wasm_bindgen(constructor)]
    pub fn new(
        room_id: &str,
        room_key_b64: &str,
        room_key_epoch: u64,
        session_pub: &[u8],
    ) -> Result<WebGuestSession, JsError> {
        Ok(Self(GuestWireSession::new(
            room_id,
            room_key_b64,
            room_key_epoch,
            session_pub,
        )?))
    }

    /// Return the Intent bytes to sign with the browser's non-extractable Ed25519 key.
    pub fn intent_signing_bytes(
        &self,
        room_token: &str,
        intent_seq: u64,
        client_time_ms: u64,
        move_x: f32,
        move_z: f32,
    ) -> Result<Vec<u8>, JsError> {
        Ok(self
            .0
            .intent_signing_bytes(room_token, intent_seq, client_time_ms, move_x, move_z)?)
    }

    /// Verify the detached signature and return the sealed Input payload.
    pub fn seal_intent(
        &self,
        room_token: &str,
        intent_seq: u64,
        client_time_ms: u64,
        move_x: f32,
        move_z: f32,
        signature: &[u8],
    ) -> Result<Vec<u8>, JsError> {
        Ok(self.0.seal_intent(
            room_token,
            intent_seq,
            client_time_ms,
            move_x,
            move_z,
            signature,
        )?)
    }

    /// Return a sealed per-session Snapshot query payload (not transport framing).
    pub fn snapshot_query(&self) -> Result<Vec<u8>, JsError> {
        Ok(self.0.snapshot_query()?)
    }

    /// Stage a checked Manifest and return JSON with its exact compact JWTs.
    pub fn manifest_jwts(&mut self, envelope: &[u8]) -> Result<String, JsError> {
        Ok(self.0.manifest_jwts(envelope)?)
    }

    /// Accept only after WebCrypto verifies both RS256 JWTs with same-origin World JWKS.
    ///
    /// Claims strings must be the exact original UTF-8 JWT payloads.
    pub fn accept_manifest(
        &mut self,
        world_seal_jwt: &str,
        host_attestation_jwt: &str,
        world_seal_claims_json: &str,
        host_attestation_claims_json: &str,
        now_unix_secs: u64,
    ) -> Result<String, JsError> {
        Ok(self.0.accept_manifest(
            world_seal_jwt,
            host_attestation_jwt,
            world_seal_claims_json,
            host_attestation_claims_json,
            now_unix_secs,
        )?)
    }

    /// Validate and read a deferred delta's tick without consuming it.
    pub fn verified_frame_tick(&mut self, envelope: &[u8]) -> Result<u64, JsError> {
        Ok(self.0.verified_frame_tick(envelope)?)
    }

    /// Return the verified Room delta as pose JSON, or throw `snapshot_required` on a gap.
    pub fn open_frame_json(&mut self, envelope: &[u8]) -> Result<String, JsError> {
        Ok(self.0.open_frame_json(envelope)?)
    }

    /// Return the verified full Snapshot as pose JSON for replacing Canvas state.
    pub fn open_snapshot_json(&mut self, envelope: &[u8]) -> Result<String, JsError> {
        Ok(self.0.open_snapshot_json(envelope)?)
    }
}
