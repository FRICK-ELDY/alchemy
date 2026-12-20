//! Auth, Room Token, mTLS temp PEM lifecycle, and AEAD Manifest wire helpers for `trust-probe`.

use std::time::Duration;

use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::{Message, SceneManifest, PROTOCOL_PIN};
use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use zenoh::Wait;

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
    #[serde(default)]
    mtls: Option<MtlsResponse>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MtlsResponse {
    pub(crate) client_cert_pem: String,
}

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
    let n = (u32::from(pub_bytes[30]) << 16) | (u32::from(pub_bytes[31]) << 8);
    out.push(T[((n >> 18) & 63) as usize] as char);
    out.push(T[((n >> 12) & 63) as usize] as char);
    out.push(T[((n >> 6) & 63) as usize] as char);
    Ok(out)
}

pub(crate) fn create_room(world_url: &str, access: &str, room_id: &str) -> Result<()> {
    let base = world_url.trim_end_matches('/');
    match ureq::post(&format!("{base}/api/v1/rooms"))
        .set("authorization", &format!("Bearer {access}"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(15))
        .send_json(serde_json::json!({
            "room_id": room_id,
            "visibility": "public",
        })) {
        Ok(_) => Ok(()),
        Err(ureq::Error::Status(409, _)) => Ok(()),
        Err(err) => Err(err).context(format!("create room {room_id}")),
    }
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

pub(crate) struct RoomBundle {
    pub(crate) token: String,
    pub(crate) wire_cap: String,
    pub(crate) room_key: [u8; wire_aead::ROOM_KEY_LEN],
    pub(crate) mtls: Option<MtlsResponse>,
}

pub(crate) fn fetch_room_token(
    world_url: &str,
    room_id: &str,
    access: &str,
    role: &str,
    session_pub: &[u8],
    csr_pem: Option<&str>,
) -> Result<RoomBundle> {
    let base = world_url.trim_end_matches('/');
    let spk = session_pub_b64(session_pub)?;
    let mut body = serde_json::json!({
        "role": role,
        "session_pub": spk,
    });
    if let Some(csr) = csr_pem {
        body["csr_pem"] = serde_json::Value::String(csr.to_string());
    }
    let resp: TokenResponse = ureq::post(&format!("{base}/api/v1/rooms/{room_id}/tokens"))
        .set("authorization", &format!("Bearer {access}"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(15))
        .send_json(body)
        .context("room token")?
        .into_json()
        .context("parse room token")?;
    if resp.token.is_empty() || resp.wire_cap.is_empty() || resp.room_key.is_empty() {
        bail!("room token missing fields");
    }
    Ok(RoomBundle {
        token: resp.token,
        wire_cap: resp.wire_cap,
        room_key: wire_aead::decode_room_key_b64(&resp.room_key).context("room_key")?,
        mtls: resp.mtls,
    })
}

/// Post-identity adversarial Manifest: valid pin/room/host_pub len, forged `world_seal`.
/// Hits Seal Discard (not Identity) so the hermetic assert matches x0070「偽 seal」.
pub(crate) fn fake_seal_manifest(room_id: &str) -> SceneManifest {
    SceneManifest {
        room_id: room_id.into(),
        revision: 0,
        entries: vec![],
        locomotion: None,
        protocol_pin: PROTOCOL_PIN.into(),
        host_pub: vec![0u8; 32],
        host_attestation: String::new(),
        world_seal: "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.e30.e30".into(),
        host_generation: 1,
    }
}

/// Temp PEM paths for a second mTLS identity; always unlink on drop (incl. bail).
pub(crate) struct TempPemPair {
    pub(crate) cert: std::path::PathBuf,
    pub(crate) key: std::path::PathBuf,
}

impl TempPemPair {
    pub(crate) fn write(cert_pem: &str, key_pem: &str) -> Result<Self> {
        let cert = std::env::temp_dir().join(format!(
            "alchemy-trust-probe-host-{}.cert.pem",
            std::process::id()
        ));
        let key = std::env::temp_dir().join(format!(
            "alchemy-trust-probe-host-{}.key.pem",
            std::process::id()
        ));
        std::fs::write(&cert, cert_pem).context("write host cert pem")?;
        std::fs::write(&key, key_pem).context("write host key pem")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600));
        }
        Ok(Self { cert, key })
    }
}

impl Drop for TempPemPair {
    fn drop(&mut self) {
        if let Err(err) = std::fs::remove_file(&self.cert) {
            log::warn!("temp cert cleanup {}: {err}", self.cert.display());
        }
        if let Err(err) = std::fs::remove_file(&self.key) {
            log::warn!("temp key cleanup {}: {err}", self.key.display());
        }
    }
}

pub(crate) fn seal_aead_manifest(
    room_id: &str,
    room_key: &[u8],
    manifest: &SceneManifest,
) -> Result<Vec<u8>> {
    let plain = manifest.encode_to_vec();
    wire_aead::seal(room_key, room_id, 0, AeadKind::Manifest, &plain)
        .map_err(|e| anyhow!("seal fake manifest: {e}"))
}

pub(crate) fn put_aead_manifest(
    session: &zenoh::Session,
    key: &str,
    room_id: &str,
    room_key: &[u8],
    manifest: &SceneManifest,
) -> Result<()> {
    let env = seal_aead_manifest(room_id, room_key, manifest)?;
    session
        .put(key, env)
        .wait()
        .map_err(|e| anyhow!("put fake manifest: {e}"))?;
    Ok(())
}

pub(crate) fn put_aead_manifest_pub(
    publisher: &zenoh::pubsub::Publisher<'_>,
    room_id: &str,
    room_key: &[u8],
    manifest: &SceneManifest,
) -> Result<()> {
    let env = seal_aead_manifest(room_id, room_key, manifest)?;
    publisher
        .put(env)
        .wait()
        .map_err(|e| anyhow!("publisher put fake manifest: {e}"))?;
    Ok(())
}

pub(crate) fn open_zenoh(endpoint: &str) -> Result<zenoh::Session> {
    zenoh_connect::open_client(endpoint)
}
