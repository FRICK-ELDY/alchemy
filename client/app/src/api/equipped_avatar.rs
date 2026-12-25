//! Authenticated `assets-server` `/api/v1/profile/equipped_avatar` HTTP client and
//! avatar blob download/decode helper (s-1155).
//!
//! # Guarantees
//! - Every Bearer request checks [`AssetsOperatorGate::check_bearer_send`] first and fails
//!   closed with zero HTTP traffic when blocked.
//! - Profile API calls (`GET / PUT / DELETE /api/v1/profile/equipped_avatar`) reject all `3xx`
//!   redirects (`redirects(0)`) with bounded connect/read timeouts.
//! - Avatar blob downloads enforce `AssetDecodeBudget` input size limits, verify the exact
//!   64-hex BLAKE3 digest before decoding, and classify via `s-1149` (`CpuSkinnedMesh`).
//!
//! # Non-guarantees
//! - Automatic retry loops or caching (managed by `avatar_wear::persistence` with generation
//!   and `(operator_scope, account_sub)` fencing).

#![forbid(unsafe_code)]

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use alchemy_shared_sim::SubtreePrefabDocument;
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use serde_json::json;

use crate::api::operator::AssetsOperatorGate;
use crate::asset_decode_budget::AssetDecodeBudget;
use crate::inventory::subtree_prefab_from_v2_json;
use crate::mesh::{load_skinned_mesh_from_glb_with_budget, verify_blake3, CpuSkinnedMesh};

const PROFILE_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const PROFILE_READ_TIMEOUT: Duration = Duration::from_secs(10);
const BLOB_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Resolved equipped avatar returned by `GET /api/v1/profile/equipped_avatar` (s-1155).
#[derive(Debug, Clone)]
pub struct EquippedAvatarRecord {
    pub drive_node_id: String,
    pub updated_at: String,
    pub blake3s: Vec<String>,
    pub subtree: Option<SubtreePrefabDocument>,
    pub spawn_ticket: Option<String>,
    pub expires_in: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct EquippedAvatarEnvelope {
    equipped_avatar: Option<EquippedAvatarWire>,
}

#[derive(Debug, Deserialize)]
struct EquippedAvatarWire {
    drive_node_id: String,
    updated_at: String,
    #[serde(default)]
    blake3s: Vec<String>,
    #[serde(default)]
    subtree: Option<serde_json::Value>,
    #[serde(default)]
    spawn_ticket: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
}

fn no_redirect_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(PROFILE_CONNECT_TIMEOUT)
        .timeout_read(PROFILE_READ_TIMEOUT)
        .redirects(0)
        .build()
}

fn blob_download_agent() -> ureq::Agent {
    // Allow presigned S3/R2 302 redirects (ureq strips Authorization cross-host).
    ureq::AgentBuilder::new()
        .timeout_connect(PROFILE_CONNECT_TIMEOUT)
        .timeout_read(BLOB_READ_TIMEOUT)
        .redirects(5)
        .build()
}

fn parse_equipped_wire(wire: EquippedAvatarWire) -> Result<EquippedAvatarRecord> {
    if wire.drive_node_id.trim().is_empty() {
        return Err(anyhow!("equipped_avatar missing drive_node_id"));
    }
    let mut blake3s = Vec::with_capacity(wire.blake3s.len());
    for raw in wire.blake3s {
        let lower = raw.to_ascii_lowercase();
        if lower.len() != 64 || !lower.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(anyhow!("equipped_avatar contains invalid blake3"));
        }
        blake3s.push(lower);
    }
    let subtree = match wire.subtree.as_ref() {
        Some(raw) => Some(subtree_prefab_from_v2_json(raw)?),
        None => None,
    };
    Ok(EquippedAvatarRecord {
        drive_node_id: wire.drive_node_id,
        updated_at: wire.updated_at,
        blake3s,
        subtree,
        spawn_ticket: wire.spawn_ticket.filter(|t| !t.trim().is_empty()),
        expires_in: wire.expires_in,
    })
}

fn handle_profile_response(resp: ureq::Response, op: &str) -> Result<Option<EquippedAvatarRecord>> {
    let status = resp.status();
    if (300..400).contains(&status) {
        return Err(anyhow!("{op} rejected HTTP redirect status={status}"));
    }
    let parsed: EquippedAvatarEnvelope = resp
        .into_json()
        .with_context(|| format!("parse {op} response"))?;
    match parsed.equipped_avatar {
        None => Ok(None),
        Some(wire) => Ok(Some(parse_equipped_wire(wire)?)),
    }
}

/// Fetch the authenticated user's equipped avatar from `assets-server` (`GET /api/v1/profile/equipped_avatar`).
///
/// Fails closed with zero HTTP traffic when [`AssetsOperatorGate`] blocks Bearer sends.
pub fn get_equipped_avatar_checked(
    gate: &AssetsOperatorGate,
    assets_url: &str,
    access_token: &str,
    room_id: Option<&str>,
) -> Result<Option<EquippedAvatarRecord>> {
    gate.check_bearer_send(assets_url)
        .map_err(|blocked| anyhow!("equipped_avatar GET blocked: {blocked}"))?;
    if access_token.trim().is_empty() {
        return Err(anyhow!("equipped_avatar GET requires access_token"));
    }
    let base = assets_url.trim_end_matches('/');
    let url = match room_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(rid) => {
            if !rid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return Err(anyhow!("equipped_avatar GET invalid room_id"));
            }
            format!("{base}/api/v1/profile/equipped_avatar?room_id={rid}")
        }
        None => format!("{base}/api/v1/profile/equipped_avatar"),
    };
    let authz = format!("Bearer {access_token}");
    match no_redirect_agent()
        .get(&url)
        .set("authorization", &authz)
        .call()
    {
        Ok(resp) => handle_profile_response(resp, "equipped_avatar GET"),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(anyhow!("equipped_avatar GET status={code} body={body}"))
        }
        Err(err) => Err(anyhow!("equipped_avatar GET failed: {err:#}")),
    }
}

/// Upsert the authenticated user's equipped avatar (`PUT /api/v1/profile/equipped_avatar`).
///
/// Fails closed with zero HTTP traffic when [`AssetsOperatorGate`] blocks Bearer sends.
pub fn put_equipped_avatar_checked(
    gate: &AssetsOperatorGate,
    assets_url: &str,
    access_token: &str,
    drive_node_id: &str,
) -> Result<EquippedAvatarRecord> {
    gate.check_bearer_send(assets_url)
        .map_err(|blocked| anyhow!("equipped_avatar PUT blocked: {blocked}"))?;
    if access_token.trim().is_empty() {
        return Err(anyhow!("equipped_avatar PUT requires access_token"));
    }
    let trimmed = drive_node_id.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("equipped_avatar PUT requires drive_node_id"));
    }
    let base = assets_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/profile/equipped_avatar");
    let authz = format!("Bearer {access_token}");
    let body = json!({ "drive_node_id": trimmed });
    match no_redirect_agent()
        .put(&url)
        .set("authorization", &authz)
        .set("content-type", "application/json")
        .send_json(&body)
    {
        Ok(resp) => handle_profile_response(resp, "equipped_avatar PUT")?
            .ok_or_else(|| anyhow!("equipped_avatar PUT returned null")),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(anyhow!("equipped_avatar PUT status={code} body={body}"))
        }
        Err(err) => Err(anyhow!("equipped_avatar PUT failed: {err:#}")),
    }
}

/// Clear the authenticated user's equipped avatar (`DELETE /api/v1/profile/equipped_avatar`, idempotent).
///
/// Fails closed with zero HTTP traffic when [`AssetsOperatorGate`] blocks Bearer sends.
// 公開API (s-1155): アカウント着用アバター解除用の公開 HTTP クライアント API（統合テスト検証済み）
#[allow(dead_code)]
pub fn delete_equipped_avatar_checked(
    gate: &AssetsOperatorGate,
    assets_url: &str,
    access_token: &str,
) -> Result<()> {
    gate.check_bearer_send(assets_url)
        .map_err(|blocked| anyhow!("equipped_avatar DELETE blocked: {blocked}"))?;
    if access_token.trim().is_empty() {
        return Err(anyhow!("equipped_avatar DELETE requires access_token"));
    }
    let base = assets_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/profile/equipped_avatar");
    let authz = format!("Bearer {access_token}");
    match no_redirect_agent()
        .delete(&url)
        .set("authorization", &authz)
        .call()
    {
        Ok(resp) => {
            let status = resp.status();
            if (300..400).contains(&status) {
                return Err(anyhow!(
                    "equipped_avatar DELETE rejected HTTP redirect status={status}"
                ));
            }
            Ok(())
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(anyhow!("equipped_avatar DELETE status={code} body={body}"))
        }
        Err(err) => Err(anyhow!("equipped_avatar DELETE failed: {err:#}")),
    }
}

/// Download an authenticated avatar GLB blob from `assets-server`, verify its BLAKE3 digest,
/// and decode it into a [`CpuSkinnedMesh`] under [`AssetDecodeBudget`] (s-1155).
pub fn fetch_avatar_blob_and_decode_checked(
    gate: &AssetsOperatorGate,
    assets_url: &str,
    access_token: &str,
    blake3_hex: &str,
) -> Result<Arc<CpuSkinnedMesh>> {
    gate.check_bearer_send(assets_url)
        .map_err(|blocked| anyhow!("avatar blob GET blocked: {blocked}"))?;
    let lower = blake3_hex.to_ascii_lowercase();
    if lower.len() != 64 || !lower.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(anyhow!("avatar blob GET invalid blake3"));
    }
    if access_token.trim().is_empty() {
        return Err(anyhow!("avatar blob GET requires access_token"));
    }
    let base = assets_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/blobs/{lower}");
    let authz = format!("Bearer {access_token}");
    let resp = blob_download_agent()
        .get(&url)
        .set("authorization", &authz)
        .call()
        .map_err(|err| anyhow!("avatar blob GET failed: {err:#}"))?;
    // Same operator-tunable budget as the D&D import path (`ALCHEMY_ASSET_MAX_INPUT_BYTES`).
    let mut budget = AssetDecodeBudget::from_env();
    let mut limited = resp
        .into_reader()
        .take((budget.max_input_bytes as u64).saturating_add(1));
    let mut bytes = Vec::new();
    limited
        .read_to_end(&mut bytes)
        .context("read avatar blob body")?;
    budget
        .check_input_bytes(bytes.len())
        .context("avatar blob exceeds decode input budget")?;
    verify_blake3(&bytes, &lower).context("avatar blob blake3 mismatch")?;
    let mesh = load_skinned_mesh_from_glb_with_budget(&bytes, &mut budget)
        .context("decode avatar skinned mesh GLB")?;
    Ok(Arc::new(mesh))
}
