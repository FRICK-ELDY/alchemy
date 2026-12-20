//! HostAttestation registration (`POST …/host_keys`, x0025 / x003a / x0081).

use super::super::http::credential_agent;
use super::super::http_pop_client::{request_path, with_pop};
use anyhow::{anyhow, Context, Result};
use base64::Engine;
use serde::Deserialize;

/// Register host Ed25519 pub with world; returns HostAttestation JWT + generation + TTL (x0025 / x003a).
///
/// `pop_key` must be the secret bound as the host Room Token `cnf.spk` (x0081).
pub fn fetch_host_attestation(
    world_url: &str,
    room_id: &str,
    host_room_token: &str,
    pop_key: &alchemy_protocol::wire_crypto::SigningKey,
    host_pub: &[u8],
) -> Result<(String, u64, u64)> {
    if host_pub.len() != 32 {
        return Err(anyhow!("host_pub length {} (want 32)", host_pub.len()));
    }
    let host_pub_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(host_pub);
    let base = world_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/rooms/{room_id}/host_keys");
    let path = request_path(&url);
    let authz = format!("Bearer {host_room_token}");
    let raw = serde_json::to_vec(&serde_json::json!({ "host_pub": host_pub_b64 }))
        .context("encode host_keys body")?;
    #[derive(Debug, Deserialize)]
    struct AttestResponse {
        attestation: String,
        expires_in: u64,
        host_generation: u64,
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
            let parsed: AttestResponse = resp.into_json().context("parse host_keys response")?;
            if parsed.attestation.is_empty() || parsed.expires_in == 0 {
                return Err(anyhow!("host_keys response missing attestation/expires_in"));
            }
            if parsed.host_generation == 0 {
                return Err(anyhow!("host_keys response missing host_generation (>0)"));
            }
            Ok((
                parsed.attestation,
                parsed.host_generation,
                parsed.expires_in,
            ))
        }
        Err(ureq::Error::Status(409, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            // x0080: Token may still verify — lost compute-host race. Stop host; do not re-login.
            Err(anyhow!(
                "host_lease_conflict (409): stop hosting / wait for takeover; body={body}"
            ))
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(anyhow!("host_keys failed status={code} body={body}"))
        }
        Err(err) => Err(anyhow!("host_keys request failed: {err:#}")),
    }
}
