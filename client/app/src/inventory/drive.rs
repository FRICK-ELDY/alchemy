//! Drive HTTP operations (list / take_out / put_back) and AEAD-sealed `EditProposal` publishing.

use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::{edit_key, EditProposal, Message};
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use serde_json::json;
use zenoh::Wait;

use super::subtree_v2::{subtree_prefab_from_v2_json, subtree_prefab_to_v2_payload_json};

#[derive(Debug, Clone, Deserialize)]
pub struct DriveNodeDto {
    pub node_id: String,
    pub kind: String,
    pub name: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub blake3: Option<String>,
    /// Populated when promoted to a Spatial VCS repository (`kind == "vcs_repo"`, s-1105).
    #[serde(default)]
    pub vcs_repo_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct NodesResponse {
    nodes: Vec<DriveNodeDto>,
}

#[derive(Debug, Deserialize)]
struct TakeOutResponse {
    node: DriveNodeDto,
    blobs: Vec<TakeOutBlob>,
    /// Present when take_out body included `room_id` and `blobs` is non-empty (x00b5 / S13).
    #[serde(default)]
    spawn_ticket: Option<String>,
    /// Present when the Prefab was saved with `schema_version: 2` (full subtree Prefab; S13).
    #[serde(default)]
    subtree: Option<serde_json::Value>,
}

/// Full take-out result supporting both v1 blob/prefab and v2 subtree Prefab (S13).
#[derive(Debug, Clone)]
pub struct TakeOutResult {
    pub node: DriveNodeDto,
    pub blobs: Vec<TakeOutBlob>,
    pub spawn_ticket: Option<String>,
    pub subtree: Option<alchemy_shared_sim::SubtreePrefabDocument>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TakeOutBlob {
    pub blake3: String,
    #[serde(default)]
    #[allow(dead_code)] // reserved for UI labels / host batch later
    pub local_id: Option<String>,
    #[serde(default)]
    pub trs: Option<TakeOutTrs>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TakeOutTrs {
    pub translation: [f64; 3],
    pub rotation: [f64; 4],
    pub scale: [f64; 3],
}

/// List root Drive nodes for the authenticated user.
pub fn list_drive_nodes(assets_url: &str, access_token: &str) -> Result<Vec<DriveNodeDto>> {
    let base = assets_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/drive/nodes");
    let authz = format!("Bearer {access_token}");
    match ureq::agent().get(&url).set("authorization", &authz).call() {
        Ok(resp) => {
            let parsed: NodesResponse = resp.into_json().context("parse drive nodes")?;
            Ok(parsed.nodes)
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(anyhow!("drive list status={code} body={body}"))
        }
        Err(err) => Err(anyhow!("drive list failed: {err:#}")),
    }
}

/// Resolve take-out for a blob or prefab node (x006d / x007f / x00b5 / S13).
///
/// When `room_id` is `Some` and `blobs` is non-empty, assets returns a SpawnTicket covering all
/// blake3s. Schema v2 subtree Prefabs (including non-mesh Empty/Primitive/Light subtrees) return
/// `subtree: Some(SubtreePrefabDocument)`.
pub fn take_out_node(
    assets_url: &str,
    access_token: &str,
    node_id: &str,
    room_id: Option<&str>,
) -> Result<TakeOutResult> {
    let base = assets_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/drive/take_out");
    let authz = format!("Bearer {access_token}");
    let body = match room_id {
        Some(rid) if !rid.is_empty() => json!({ "node_id": node_id, "room_id": rid }),
        _ => json!({ "node_id": node_id }),
    };
    match ureq::agent()
        .post(&url)
        .set("authorization", &authz)
        .set("content-type", "application/json")
        .send_json(&body)
    {
        Ok(resp) => {
            let parsed: TakeOutResponse = resp.into_json().context("parse take_out")?;
            match parsed.node.kind.as_str() {
                "blob" | "prefab" => {}
                other => {
                    return Err(anyhow!(
                        "take_out supports blob/prefab only (got kind={other})"
                    ));
                }
            }
            let subtree = match parsed.subtree.as_ref() {
                Some(raw) => Some(subtree_prefab_from_v2_json(raw)?),
                None => None,
            };
            if parsed.blobs.is_empty() && subtree.is_none() {
                return Err(anyhow!("take_out returned no blobs or subtree"));
            }
            if room_id.is_some() && !parsed.blobs.is_empty() {
                match parsed.spawn_ticket.as_deref() {
                    Some(t) if !t.is_empty() => {}
                    _ => return Err(anyhow!("take_out missing spawn_ticket for room placement")),
                }
            }
            Ok(TakeOutResult {
                node: parsed.node,
                blobs: parsed.blobs,
                spawn_ticket: parsed.spawn_ticket,
                subtree,
            })
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(anyhow!("take_out status={code} body={body}"))
        }
        Err(err) => Err(anyhow!("take_out failed: {err:#}")),
    }
}

/// Legacy blob-only wrapper around [`take_out_node`].
#[allow(dead_code)]
pub fn take_out_blobs(
    assets_url: &str,
    access_token: &str,
    node_id: &str,
    room_id: Option<&str>,
) -> Result<(DriveNodeDto, Vec<TakeOutBlob>, Option<String>)> {
    let res = take_out_node(assets_url, access_token, node_id, room_id)?;
    if res.blobs.is_empty() {
        return Err(anyhow!("take_out returned no blobs"));
    }
    Ok((res.node, res.blobs, res.spawn_ticket))
}

/// Prefab put-back child: `(local_id, blake3, optional TRS)`.
pub type PrefabPutBackChild = (String, String, Option<([f64; 3], [f64; 4], [f64; 3])>);

/// Assemble put-back children from entity ids + Manifest meshes (x006e / x00ce).
///
/// `trs_of(entity_id)` supplies live world pose; missing pose still yields a child without TRS.
pub fn put_back_children_for_entities(
    scene_meshes: &[(u32, String)],
    entity_ids: &[u32],
    mut trs_of: impl FnMut(u32) -> Option<([f64; 3], [f64; 4], [f64; 3])>,
) -> Result<Vec<PrefabPutBackChild>, &'static str> {
    if entity_ids.is_empty() {
        return Err("no entities");
    }
    let mut children = Vec::with_capacity(entity_ids.len());
    for &eid in entity_ids {
        let Some((_, blake3)) = scene_meshes.iter().find(|(id, _)| *id == eid) else {
            return Err("entity has no mesh blake3");
        };
        if blake3.len() != 64 {
            return Err("invalid blake3");
        }
        let trs = trs_of(eid);
        children.push((format!("mesh_{eid}"), blake3.clone(), trs));
    }
    Ok(children)
}

/// Auto name matching Inventory Put back (`putback-n…-e…-blake8`).
pub fn put_back_auto_name(children: &[PrefabPutBackChild]) -> String {
    let first_eid = children
        .first()
        .and_then(|(lid, _, _)| lid.strip_prefix("mesh_"))
        .unwrap_or("0");
    let blake8 = children
        .first()
        .map(|(_, b, _)| &b[..8.min(b.len())])
        .unwrap_or("00000000");
    format!("putback-n{}-e{first_eid}-{blake8}", children.len())
}

/// Save a Prefab via assets put-back (x006e / x007f multi-child). Returns Drive node.
pub fn put_back_prefab_children(
    assets_url: &str,
    access_token: &str,
    name: &str,
    children: &[PrefabPutBackChild],
) -> Result<DriveNodeDto> {
    if children.is_empty() {
        return Err(anyhow!("put_back requires at least one child"));
    }
    let base = assets_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/drive/put_back");
    let authz = format!("Bearer {access_token}");
    let payload_children: Vec<_> = children
        .iter()
        .enumerate()
        .map(|(i, (local_id, blake3, trs))| {
            let mut child = json!({
                "local_id": if local_id.is_empty() {
                    format!("mesh_{i}")
                } else {
                    local_id.clone()
                },
                "blake3": blake3,
            });
            if let Some((translation, rotation, scale)) = trs {
                child["trs"] = json!({
                    "translation": translation,
                    "rotation": rotation,
                    "scale": scale,
                });
            }
            child
        })
        .collect();
    let body = json!({
        "name": name,
        "payload": {
            "schema_version": 1,
            "children": payload_children,
        },
    });
    match ureq::agent()
        .post(&url)
        .set("authorization", &authz)
        .set("content-type", "application/json")
        .send_json(&body)
    {
        Ok(resp) => {
            #[derive(Deserialize)]
            struct PutBackResponse {
                node: DriveNodeDto,
            }
            let parsed: PutBackResponse = resp.into_json().context("parse put_back")?;
            if parsed.node.kind != "prefab" {
                return Err(anyhow!(
                    "put_back expected prefab (got kind={})",
                    parsed.node.kind
                ));
            }
            Ok(parsed.node)
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(anyhow!("put_back status={code} body={body}"))
        }
        Err(err) => Err(anyhow!("put_back failed: {err:#}")),
    }
}

/// Convenience: single-child put-back (x006e).
#[allow(dead_code)]
pub fn put_back_prefab(
    assets_url: &str,
    access_token: &str,
    name: &str,
    blake3: &str,
    trs: Option<([f64; 3], [f64; 4], [f64; 3])>,
) -> Result<DriveNodeDto> {
    put_back_prefab_children(
        assets_url,
        access_token,
        name,
        &[(String::from("mesh_0"), blake3.to_string(), trs)],
    )
}

/// Save a full subtree Prefab (`schema_version: 2`) to `assets-server` Drive (S13) with
/// fail-closed `redirects(0)` and bounded HTTP timeouts (s-1155).
pub fn put_back_subtree_prefab(
    assets_url: &str,
    access_token: &str,
    name: &str,
    doc: &alchemy_shared_sim::SubtreePrefabDocument,
) -> Result<DriveNodeDto> {
    let payload = subtree_prefab_to_v2_payload_json(doc)?;
    let base = assets_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/drive/put_back");
    let authz = format!("Bearer {access_token}");
    let body = json!({
        "name": name,
        "payload": payload,
    });
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(15))
        .redirects(0)
        .build();
    match agent
        .post(&url)
        .set("authorization", &authz)
        .set("content-type", "application/json")
        .send_json(&body)
    {
        Ok(resp) => {
            if (300..400).contains(&resp.status()) {
                return Err(anyhow!(
                    "put_back rejected redirect status={}",
                    resp.status()
                ));
            }
            #[derive(Deserialize)]
            struct PutBackResponse {
                node: DriveNodeDto,
            }
            let parsed: PutBackResponse = resp.into_json().context("parse put_back")?;
            if parsed.node.kind != "prefab" {
                return Err(anyhow!(
                    "put_back expected prefab (got kind={})",
                    parsed.node.kind
                ));
            }
            Ok(parsed.node)
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(anyhow!("put_back status={code} body={body}"))
        }
        Err(err) => Err(anyhow!("put_back failed: {err:#}")),
    }
}

/// Gate-checked variant of [`put_back_subtree_prefab`] enforcing [`crate::api::operator::AssetsOperatorGate`]
/// before sending any Bearer token (s-1101 / s-1155).
pub fn put_back_subtree_prefab_checked(
    gate: &crate::api::operator::AssetsOperatorGate,
    assets_url: &str,
    access_token: &str,
    name: &str,
    doc: &alchemy_shared_sim::SubtreePrefabDocument,
) -> Result<DriveNodeDto> {
    gate.check_bearer_send(assets_url)
        .map_err(|e| anyhow!("assets bearer blocked before put_back: {e}"))?;
    put_back_subtree_prefab(assets_url, access_token, name, doc)
}

/// Best-effort role peek from an unverified JWT payload (UI gate only).
pub fn room_token_role_unverified(room_token: &str) -> Option<String> {
    let payload = room_token.split('.').nth(1)?;
    let bytes = base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, payload)
        .or_else(|_| base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE, payload))
        .ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    v.get("role")?.as_str().map(|s| s.to_string())
}

/// Put AEAD-sealed `EditProposal` on `…/edit` (x00b2).
pub fn publish_edit_proposal(
    session: &zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    room_key: &[u8; wire_aead::ROOM_KEY_LEN],
    room_key_epoch: u64,
    proposal: &EditProposal,
) -> Result<()> {
    let key = edit_key(room_id, wire_cap);
    let plain = proposal.encode_to_vec();
    let envelope = wire_aead::seal(
        room_key,
        room_id,
        room_key_epoch,
        AeadKind::EditProposal,
        &plain,
    )
    .map_err(|e| anyhow!("seal EditProposal: {e}"))?;
    session
        .put(&key, envelope)
        .wait()
        .map_err(|e| anyhow!("edit put: {e}"))?;
    Ok(())
}
