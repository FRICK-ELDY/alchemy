//! HTTP health/login/token calls and Zenoh session setup for `e2e-probe`.

use std::time::Duration;

use alchemy_protocol::wire_aead;
use anyhow::{bail, Context, Result};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct AuthSession {
    access_token: String,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    token: String,
    #[serde(default)]
    wire_cap: String,
    #[serde(default)]
    room_key: String,
}

pub(crate) struct RoomTokenBundle {
    pub(crate) token: String,
    pub(crate) wire_cap: String,
    pub(crate) room_key: [u8; wire_aead::ROOM_KEY_LEN],
}

pub(crate) fn health_get(url: &str) -> Result<()> {
    let base = url.trim_end_matches('/');
    ureq::get(&format!("{base}/health"))
        .timeout(Duration::from_secs(5))
        .call()
        .with_context(|| format!("GET {base}/health"))?;
    Ok(())
}

pub(crate) fn login(auth_url: &str, user: &str, password: &str) -> Result<String> {
    let base = auth_url.trim_end_matches('/');
    let resp: AuthSession = ureq::post(&format!("{base}/api/v1/auth/login"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(15))
        .send_json(serde_json::json!({
            "identifier": user,
            "password": password,
            "remember_me": false
        }))
        .context("auth login")?
        .into_json()
        .context("parse auth session")?;
    if resp.access_token.is_empty() {
        bail!("login returned empty access_token");
    }
    Ok(resp.access_token)
}

/// base64url (no pad) for **exactly** 32-byte Ed25519 pub.
/// Must match world `Base.url_encode64(..., padding: false)` / client `URL_SAFE_NO_PAD`.
/// Hand-rolled to avoid a new Hex/Cargo dep in e2e-probe; do not reuse for other lengths.
fn session_pub_b64(pub_bytes: &[u8]) -> Result<String> {
    if pub_bytes.len() != 32 {
        bail!("session_pub must be 32 bytes");
    }
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(43);
    let mut i = 0;
    while i + 3 <= pub_bytes.len() {
        let n = (u32::from(pub_bytes[i]) << 16)
            | (u32::from(pub_bytes[i + 1]) << 8)
            | u32::from(pub_bytes[i + 2]);
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(T[((n >> 6) & 63) as usize] as char);
        out.push(T[(n & 63) as usize] as char);
        i += 3;
    }
    // 32 ≡ 2 (mod 3): one leftover pair → 3 chars, no pad.
    let n = (u32::from(pub_bytes[30]) << 16) | (u32::from(pub_bytes[31]) << 8);
    out.push(T[((n >> 18) & 63) as usize] as char);
    out.push(T[((n >> 12) & 63) as usize] as char);
    out.push(T[((n >> 6) & 63) as usize] as char);
    Ok(out)
}

pub(crate) fn fetch_room_token(
    world_url: &str,
    room_id: &str,
    access: &str,
    role: &str,
    session_pub: &[u8],
) -> Result<RoomTokenBundle> {
    let base = world_url.trim_end_matches('/');
    let authz = format!("Bearer {access}");
    let session_pub_b64 = session_pub_b64(session_pub)?;
    // x0021: do not create rooms here — host-server owns create/owner_sub.
    // x003e: session_pub required for cnf.spk.
    // x004e: wire_cap required for Zenoh keys.
    let resp: TokenResponse = ureq::post(&format!("{base}/api/v1/rooms/{room_id}/tokens"))
        .set("content-type", "application/json")
        .set("authorization", &authz)
        .timeout(Duration::from_secs(15))
        .send_json(serde_json::json!({
            "role": role,
            "session_pub": session_pub_b64,
        }))
        .context("issue Room Token (is host-server up and room created?)")?
        .into_json()
        .context("parse Room Token")?;
    if resp.token.is_empty() {
        bail!("Room Token response empty");
    }
    let wire_cap =
        zenoh_connect::require_wire_cap(Some(resp.wire_cap.as_str())).context("e2e wire_cap")?;
    let room_key = wire_aead::decode_room_key_b64(&resp.room_key).context("e2e room_key")?;
    Ok(RoomTokenBundle {
        token: resp.token,
        wire_cap,
        room_key,
    })
}

pub(crate) fn open_zenoh(endpoint: &str) -> Result<zenoh::Session> {
    zenoh_connect::open_client(endpoint)
}
