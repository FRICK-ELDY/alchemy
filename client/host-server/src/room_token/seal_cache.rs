//! World ManifestSeal fetch + cache for unchanged-body republish (x0026 / x0039).
//!
//! Guarantees: seal request carries canonical blake3 + `host_attestation` (world rejects mismatch);
//! empty seal / zero TTL responses are errors; HTTP failures are classified so the credential
//! worker can resync scene on `revision_mismatch` / `blake3_mismatch` (issue #311).
//! Non-guarantees: Manifest construction (see `credential_worker`).

use super::http::{credential_agent, is_blake3_hex};
use super::timing::{
    hard_expire_or_hint, hard_expire_wall_or_hint, refresh_deadline, refresh_deadline_wall_or_hint,
    BYPASS_ROOM_TOKEN_TTL_HINT,
};
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::fmt;
use std::time::{Duration, Instant, SystemTime};

/// Classified ManifestSeal HTTP failure (issue #311 path a).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestSealFailure {
    RevisionMismatch,
    Blake3Mismatch,
    HostLeaseConflict,
    Other,
}

impl ManifestSealFailure {
    /// Scene revision / body drifted from world composed scene — resync then reseal.
    pub fn is_scene_stale(self) -> bool {
        matches!(self, Self::RevisionMismatch | Self::Blake3Mismatch)
    }
}

/// Typed ManifestSeal request error (kept in anyhow chain for downcast).
#[derive(Debug)]
pub struct ManifestSealRequestError {
    pub kind: ManifestSealFailure,
    pub status: u16,
    pub body: String,
}

impl fmt::Display for ManifestSealRequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            ManifestSealFailure::HostLeaseConflict => write!(
                f,
                "host_lease_conflict ({}): stop hosting / wait for takeover; body={}",
                self.status, self.body
            ),
            ManifestSealFailure::RevisionMismatch
            | ManifestSealFailure::Blake3Mismatch
            | ManifestSealFailure::Other => {
                write!(
                    f,
                    "manifest_seal failed status={} body={}",
                    self.status, self.body
                )
            }
        }
    }
}

impl std::error::Error for ManifestSealRequestError {}

#[derive(Debug, Deserialize)]
struct SealErrorJson {
    error: String,
}

/// Classify seal HTTP status + body (pure; unit-tested).
pub fn classify_manifest_seal_failure(status: u16, body: &str) -> ManifestSealFailure {
    if status == 409 {
        return ManifestSealFailure::HostLeaseConflict;
    }
    let err = serde_json::from_str::<SealErrorJson>(body)
        .ok()
        .map(|e| e.error);
    match (status, err.as_deref()) {
        (422, Some("revision_mismatch")) => ManifestSealFailure::RevisionMismatch,
        (422, Some("manifest_blake3_mismatch")) | (422, Some("blake3_mismatch")) => {
            ManifestSealFailure::Blake3Mismatch
        }
        _ => ManifestSealFailure::Other,
    }
}

/// Walk anyhow chain for [`ManifestSealRequestError`] only (typed; no message substring).
///
/// Aligns with [`super::credential_chain::is_invalid_auth_token_error`]: string-only errors
/// classify as [`ManifestSealFailure::Other`] so path-a resync cannot spuriously fire.
pub fn seal_failure_kind(err: &anyhow::Error) -> ManifestSealFailure {
    for cause in err.chain() {
        if let Some(e) = cause.downcast_ref::<ManifestSealRequestError>() {
            return e.kind;
        }
    }
    ManifestSealFailure::Other
}

/// Ask world to seal a Manifest body hash; returns ManifestSeal JWT + TTL (x0026 / x0039).
///
/// World recomputes the canonical blake3 from DB scene + `host_attestation` and
/// rejects mismatch (`manifest_blake3_mismatch`) — signing oracle abolished.
pub fn fetch_manifest_seal(
    world_url: &str,
    room_id: &str,
    host_room_token: &str,
    pop_key: &alchemy_protocol::wire_crypto::SigningKey,
    revision: u64,
    manifest_blake3_hex: &str,
    host_attestation: &str,
) -> Result<(String, u64)> {
    use super::http_pop_client::{request_path, with_pop};

    if !is_blake3_hex(manifest_blake3_hex) {
        return Err(anyhow!(
            "manifest_blake3 must be 64 lowercase/uppercase hex chars (got len={})",
            manifest_blake3_hex.len()
        ));
    }
    if host_attestation.is_empty() {
        return Err(anyhow!(
            "host_attestation required for ManifestSeal (x0039)"
        ));
    }
    let base = world_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/rooms/{room_id}/manifest_seal");
    let path = request_path(&url);
    let authz = format!("Bearer {host_room_token}");
    let raw = serde_json::to_vec(&serde_json::json!({
        "revision": revision,
        "manifest_blake3": manifest_blake3_hex,
        "host_attestation": host_attestation,
    }))
    .context("encode manifest_seal body")?;
    #[derive(Debug, Deserialize)]
    struct SealResponse {
        seal: String,
        expires_in: u64,
    }
    let req = with_pop(
        credential_agent()
            .post(&url)
            .set("content-type", "application/json")
            .set("authorization", &authz),
        pop_key,
        "POST",
        path,
        &raw,
    );
    match req.send(raw.as_slice()) {
        Ok(resp) => {
            let parsed: SealResponse = resp.into_json().context("parse manifest_seal response")?;
            if parsed.seal.is_empty() || parsed.expires_in == 0 {
                return Err(anyhow!("manifest_seal response missing seal/expires_in"));
            }
            Ok((parsed.seal, parsed.expires_in))
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            let kind = classify_manifest_seal_failure(code, &body);
            Err(ManifestSealRequestError {
                kind,
                status: code,
                body,
            }
            .into())
        }
        Err(err) => Err(anyhow!("manifest_seal request failed: {err:#}")),
    }
}

/// Cached world ManifestSeal for unchanged body republish (x0026).
pub struct ManifestSealCache {
    pub seal: String,
    pub body_blake3: String,
    pub revision: u64,
    pub refresh_at: Instant,
    pub refresh_wall_at: SystemTime,
    pub hard_expire_at: Instant,
    pub hard_expire_wall_at: SystemTime,
}

impl ManifestSealCache {
    /// Ensure seal matches `(revision, body_blake3)`; refresh when due or body changed.
    /// Returns `true` when `seal` string changed.
    #[allow(clippy::too_many_arguments)] // world URL + Token/PoP + revision/blake3/attest
    pub fn ensure(
        &mut self,
        world_url: &str,
        room_id: &str,
        host_room_token: &str,
        pop_key: &alchemy_protocol::wire_crypto::SigningKey,
        revision: u64,
        body_blake3: &str,
        host_attestation: &str,
    ) -> Result<bool> {
        let body_changed =
            self.body_blake3 != body_blake3 || self.revision != revision || self.seal.is_empty();
        let now_mono = Instant::now();
        let now_wall = SystemTime::now();
        let due = now_mono >= self.refresh_at || now_wall >= self.refresh_wall_at;
        if !body_changed && !due {
            return Ok(false);
        }
        let (seal, ttl) = fetch_manifest_seal(
            world_url,
            room_id,
            host_room_token,
            pop_key,
            revision,
            body_blake3,
            host_attestation,
        )
        .context("fetch ManifestSeal")?;
        let changed = seal != self.seal;
        self.seal = seal;
        self.body_blake3 = body_blake3.to_string();
        self.revision = revision;
        self.refresh_at = refresh_deadline(ttl)
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(BYPASS_ROOM_TOKEN_TTL_HINT));
        self.refresh_wall_at = refresh_deadline_wall_or_hint(ttl, BYPASS_ROOM_TOKEN_TTL_HINT);
        self.hard_expire_at = hard_expire_or_hint(ttl, BYPASS_ROOM_TOKEN_TTL_HINT);
        self.hard_expire_wall_at = hard_expire_wall_or_hint(ttl, BYPASS_ROOM_TOKEN_TTL_HINT);
        log::info!("refreshed ManifestSeal (ttl={ttl}s revision={revision})");
        Ok(changed)
    }

    pub fn empty() -> Self {
        let now_wall = SystemTime::now();
        Self {
            seal: String::new(),
            body_blake3: String::new(),
            revision: 0,
            refresh_at: Instant::now(),
            refresh_wall_at: now_wall,
            hard_expire_at: Instant::now(),
            hard_expire_wall_at: now_wall,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_revision_mismatch_422() {
        assert_eq!(
            classify_manifest_seal_failure(422, r#"{"error":"revision_mismatch"}"#),
            ManifestSealFailure::RevisionMismatch
        );
    }

    #[test]
    fn classify_blake3_mismatch_422() {
        assert_eq!(
            classify_manifest_seal_failure(422, r#"{"error":"manifest_blake3_mismatch"}"#),
            ManifestSealFailure::Blake3Mismatch
        );
        assert!(ManifestSealFailure::Blake3Mismatch.is_scene_stale());
        assert!(ManifestSealFailure::RevisionMismatch.is_scene_stale());
        assert!(!ManifestSealFailure::HostLeaseConflict.is_scene_stale());
    }

    #[test]
    fn classify_409_host_lease_conflict() {
        assert_eq!(
            classify_manifest_seal_failure(409, r#"{"error":"host_lease_conflict"}"#),
            ManifestSealFailure::HostLeaseConflict
        );
    }

    #[test]
    fn seal_failure_kind_from_typed_error() {
        let err: anyhow::Error = ManifestSealRequestError {
            kind: ManifestSealFailure::RevisionMismatch,
            status: 422,
            body: r#"{"error":"revision_mismatch"}"#.into(),
        }
        .into();
        let wrapped = err.context("ensure ManifestSeal");
        assert_eq!(
            seal_failure_kind(&wrapped),
            ManifestSealFailure::RevisionMismatch
        );
    }

    #[test]
    fn seal_failure_kind_ignores_string_only_messages() {
        // Typed-only: message substrings must not classify (parity with AuthRejectedError).
        let rev =
            anyhow!("manifest_seal failed status=422 body={{\"error\":\"revision_mismatch\"}}");
        assert_eq!(seal_failure_kind(&rev), ManifestSealFailure::Other);
        let blake = anyhow!("ensure ManifestSeal: body={{\"error\":\"manifest_blake3_mismatch\"}}");
        assert_eq!(seal_failure_kind(&blake), ManifestSealFailure::Other);
    }
}
