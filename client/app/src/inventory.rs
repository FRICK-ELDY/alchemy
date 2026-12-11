//! Inventory take-out / put-back / despawn client helpers (x006d / x006e / x007b / x007f / x0081 / x0098 / x00b2 / x00b5).
//!
//! Guarantees: Drive list / take_out / put_back over assets HTTP; spawn/despawn put on
//! Zenoh `…/edit` as session-signed `EditProposal` (Room AEAD · x00b2); no Drive node_id
//! on the wire to host. Owner may use guest Room Token + Intent bind; host Dual-auth
//! accepts `owner_sub` or host-role (x0098). Put-back is Bearer→assets only (no Zenoh);
//! Despawn removes the room entity via host. Prefab take_out expands children (x007f);
//! client `session.put`s each blake3 sequentially with the take_out SpawnTicket (x00b5).
//! Desktop paces puts under host `SharedControlRate` (8/10s across edit + legacy inventory)
//! on an auth/inventory worker (not the UI loop); status reports `spawn put N/M`
//! (Zenoh success ≠ host accept).
//! Non-guarantees: atomic multi-spawn rollback; XR-direct HTTP/Zenoh; put-back+despawn TX.

use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::{edit_key, EditProposal, Message};
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use serde_json::json;
use zenoh::Wait;

#[derive(Debug, Clone, Deserialize)]
pub struct DriveNodeDto {
    pub node_id: String,
    pub kind: String,
    pub name: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub blake3: Option<String>,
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

/// Serialize a [`alchemy_shared_sim::SubtreePrefabDocument`] into canonical `assets-server`
/// `schema_version: 2` JSON payload (S13).
pub fn subtree_prefab_to_v2_payload_json(
    doc: &alchemy_shared_sim::SubtreePrefabDocument,
) -> Result<serde_json::Value> {
    use base64::Engine as _;

    if doc.prefab.nodes.is_empty()
        || doc.prefab.nodes.len() > alchemy_protocol::MAX_PREFAB_SPAWN_NODES
        || doc.prefab.components.len() > alchemy_protocol::MAX_PREFAB_SPAWN_COMPONENTS
    {
        return Err(anyhow!("subtree prefab exceeds size bounds"));
    }

    let encode_prop =
        |prop_key: u32, val: &alchemy_shared_sim::PropValue| -> Result<serde_json::Value> {
            use alchemy_shared_sim::PropValue;
            let (ty, jv) = match val {
                PropValue::Bool(b) => ("bool", json!(b)),
                PropValue::U32(u) => ("u32", json!(u)),
                PropValue::F32(f) => {
                    if !f.is_finite() {
                        return Err(anyhow!("non-finite f32 prop"));
                    }
                    ("f32", json!(f))
                }
                PropValue::F32x3(arr) => {
                    if !arr.iter().all(|v| v.is_finite()) {
                        return Err(anyhow!("non-finite f32x3 prop"));
                    }
                    ("f32x3", json!(arr))
                }
                PropValue::F32x4(arr) => {
                    if !arr.iter().all(|v| v.is_finite()) {
                        return Err(anyhow!("non-finite f32x4 prop"));
                    }
                    ("f32x4", json!(arr))
                }
                PropValue::Bytes(b) => (
                    "bytes",
                    json!(base64::engine::general_purpose::STANDARD.encode(b)),
                ),
                PropValue::Blake3(bytes) => {
                    let mut hex = String::with_capacity(64);
                    for byte in bytes {
                        use std::fmt::Write as _;
                        let _ = write!(hex, "{byte:02x}");
                    }
                    ("blake3", json!(hex))
                }
                PropValue::EntityRef(id) => ("entity_ref", json!(id)),
                PropValue::ComponentRef(id) => ("component_ref", json!(id)),
            };
            Ok(json!({
                "prop_key": prop_key,
                "type": ty,
                "value": jv,
            }))
        };

    let children: Vec<serde_json::Value> = doc
        .mesh_children()
        .into_iter()
        .map(|(local_id, blake3, trs)| {
            json!({
                "local_id": local_id.to_string(),
                "blake3": blake3,
                "trs": {
                    "translation": trs.translation,
                    "rotation": trs.rotation,
                    "scale": trs.scale,
                }
            })
        })
        .collect();

    let mut nodes_json = Vec::with_capacity(doc.prefab.nodes.len());
    for node in &doc.prefab.nodes {
        let trs = doc
            .poses
            .iter()
            .find(|(id, _)| *id == node.entity_id)
            .map(|(_, t)| *t)
            .unwrap_or_default();
        let mut props_json = Vec::with_capacity(node.props.len());
        let mut blake3_hex: Option<String> = None;
        for (k, v) in &node.props {
            if *k == alchemy_protocol::edit_field_id::BLAKE3 {
                if let alchemy_shared_sim::PropValue::Bytes(b) = v {
                    if let Ok(s) = std::str::from_utf8(b) {
                        if s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()) {
                            blake3_hex = Some(s.to_ascii_lowercase());
                        }
                    }
                }
            }
            props_json.push(encode_prop(*k, v)?);
        }
        let mut node_obj = json!({
            "entity_id": node.entity_id,
            "parent": node.parent,
            "trs": {
                "translation": trs.translation,
                "rotation": trs.rotation,
                "scale": trs.scale,
            },
            "props": props_json,
        });
        if let Some(b3) = blake3_hex {
            node_obj["blake3"] = json!(b3);
        }
        nodes_json.push(node_obj);
    }

    let mut comps_json = Vec::with_capacity(doc.prefab.components.len());
    for comp in &doc.prefab.components {
        let mut props_json = Vec::with_capacity(comp.props.len());
        for (k, v) in &comp.props {
            props_json.push(encode_prop(*k, v)?);
        }
        comps_json.push(json!({
            "component_id": comp.component_id,
            "owner": comp.owner,
            "kind": comp.kind.as_u16(),
            "enabled": comp.enabled,
            "props": props_json,
        }));
    }

    Ok(json!({
        "schema_version": 2,
        "children": children,
        "subtree": {
            "root_entity_id": doc.prefab.root_entity_id,
            "nodes": nodes_json,
            "components": comps_json,
        }
    }))
}

/// Deserialize a validated `assets-server` `schema_version: 2` `"subtree"` JSON object back into
/// [`alchemy_shared_sim::SubtreePrefabDocument`] (fail-closed; S13).
pub fn subtree_prefab_from_v2_json(
    subtree: &serde_json::Value,
) -> Result<alchemy_shared_sim::SubtreePrefabDocument> {
    use alchemy_shared_sim::{
        ComponentKind, PrefabComponent, PrefabNode, PrefabNodeTrs, PropValue, SubtreePrefab,
        SubtreePrefabDocument,
    };
    use base64::Engine as _;

    let parse_f64_arr3 = |v: &serde_json::Value| -> Result<[f64; 3]> {
        let arr = v.as_array().ok_or_else(|| anyhow!("expected 3-array"))?;
        if arr.len() != 3 {
            return Err(anyhow!("expected length 3"));
        }
        let mut out = [0.0; 3];
        for (i, item) in arr.iter().enumerate() {
            let f = item.as_f64().ok_or_else(|| anyhow!("expected float"))?;
            if !f.is_finite() {
                return Err(anyhow!("non-finite trs"));
            }
            out[i] = f;
        }
        Ok(out)
    };
    let parse_f64_arr4 = |v: &serde_json::Value| -> Result<[f64; 4]> {
        let arr = v.as_array().ok_or_else(|| anyhow!("expected 4-array"))?;
        if arr.len() != 4 {
            return Err(anyhow!("expected length 4"));
        }
        let mut out = [0.0; 4];
        for (i, item) in arr.iter().enumerate() {
            let f = item.as_f64().ok_or_else(|| anyhow!("expected float"))?;
            if !f.is_finite() {
                return Err(anyhow!("non-finite trs"));
            }
            out[i] = f;
        }
        Ok(out)
    };
    let parse_props = |raw_props: &serde_json::Value| -> Result<Vec<(u32, PropValue)>> {
        let arr = raw_props
            .as_array()
            .ok_or_else(|| anyhow!("props must be array"))?;
        if arr.len() > alchemy_protocol::MAX_PREFAB_SPAWN_PROPS_PER_ITEM {
            return Err(anyhow!("too many subtree props"));
        }
        let mut out = Vec::with_capacity(arr.len());
        for p in arr {
            let k = p
                .get("prop_key")
                .and_then(|v| v.as_u64())
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| anyhow!("invalid prop_key"))?;
            let ty = p
                .get("type")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("missing prop type"))?;
            let val = p
                .get("value")
                .ok_or_else(|| anyhow!("missing prop value"))?;
            let pv = match ty {
                "bool" => PropValue::Bool(val.as_bool().ok_or_else(|| anyhow!("invalid bool"))?),
                "u32" => PropValue::U32(
                    val.as_u64()
                        .and_then(|v| u32::try_from(v).ok())
                        .ok_or_else(|| anyhow!("invalid u32"))?,
                ),
                "f32" => {
                    let f = val.as_f64().ok_or_else(|| anyhow!("invalid f32"))? as f32;
                    if !f.is_finite() {
                        return Err(anyhow!("non-finite f32"));
                    }
                    PropValue::F32(f)
                }
                "f32x3" => {
                    let a = parse_f64_arr3(val)?;
                    PropValue::F32x3([a[0] as f32, a[1] as f32, a[2] as f32])
                }
                "f32x4" => {
                    let a = parse_f64_arr4(val)?;
                    PropValue::F32x4([a[0] as f32, a[1] as f32, a[2] as f32, a[3] as f32])
                }
                "bytes" => {
                    let s = val.as_str().ok_or_else(|| anyhow!("invalid bytes b64"))?;
                    let raw = base64::engine::general_purpose::STANDARD
                        .decode(s)
                        .context("decode prop bytes")?;
                    PropValue::Bytes(raw)
                }
                "blake3" => {
                    let s = val.as_str().ok_or_else(|| anyhow!("invalid blake3"))?;
                    if s.len() != 64 || !s.is_ascii() {
                        return Err(anyhow!("invalid blake3 hex len"));
                    }
                    let mut out = [0u8; 32];
                    for (i, slot) in out.iter_mut().enumerate() {
                        *slot = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)
                            .map_err(|_| anyhow!("invalid blake3 hex"))?;
                    }
                    PropValue::Blake3(out)
                }
                "entity_ref" => PropValue::EntityRef(
                    val.as_u64()
                        .and_then(|v| u32::try_from(v).ok())
                        .ok_or_else(|| anyhow!("invalid entity_ref"))?,
                ),
                "component_ref" => PropValue::ComponentRef(
                    val.as_u64().ok_or_else(|| anyhow!("invalid comp_ref"))?,
                ),
                other => return Err(anyhow!("unknown prop type: {other}")),
            };
            out.push((k, pv));
        }
        Ok(out)
    };

    let root_entity_id = subtree
        .get("root_entity_id")
        .and_then(|v| v.as_u64())
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&id| id != 0)
        .ok_or_else(|| anyhow!("invalid subtree root_entity_id"))?;

    let raw_nodes = subtree
        .get("nodes")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("missing subtree nodes"))?;
    if raw_nodes.is_empty() || raw_nodes.len() > alchemy_protocol::MAX_PREFAB_SPAWN_NODES {
        return Err(anyhow!("invalid subtree node count"));
    }

    let mut nodes = Vec::with_capacity(raw_nodes.len());
    let mut node_poses = Vec::with_capacity(raw_nodes.len());
    for rn in raw_nodes {
        let entity_id = rn
            .get("entity_id")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .filter(|&id| id != 0)
            .ok_or_else(|| anyhow!("invalid subtree node entity_id"))?;
        let parent = match rn.get("parent") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => Some(
                v.as_u64()
                    .and_then(|id| u32::try_from(id).ok())
                    .filter(|&id| id != 0)
                    .ok_or_else(|| anyhow!("invalid subtree node parent"))?,
            ),
        };
        let trs_obj = rn.get("trs").ok_or_else(|| anyhow!("missing node trs"))?;
        let translation = parse_f64_arr3(
            trs_obj
                .get("translation")
                .ok_or_else(|| anyhow!("missing translation"))?,
        )?;
        let rotation = parse_f64_arr4(
            trs_obj
                .get("rotation")
                .ok_or_else(|| anyhow!("missing rotation"))?,
        )?;
        let scale = parse_f64_arr3(
            trs_obj
                .get("scale")
                .ok_or_else(|| anyhow!("missing scale"))?,
        )?;
        if scale.iter().any(|&s| s <= 0.0) {
            return Err(anyhow!("non-positive subtree scale"));
        }
        let mut properties = parse_props(
            rn.get("props")
                .ok_or_else(|| anyhow!("missing node props"))?,
        )?;
        if let Some(b3) = rn.get("blake3").and_then(|v| v.as_str()) {
            let down = b3.to_ascii_lowercase();
            if !properties
                .iter()
                .any(|(k, _)| *k == alchemy_protocol::edit_field_id::BLAKE3)
            {
                properties.push((
                    alchemy_protocol::edit_field_id::BLAKE3,
                    PropValue::Bytes(down.into_bytes()),
                ));
            }
        }
        nodes.push(PrefabNode {
            entity_id,
            parent,
            props: properties,
        });
        node_poses.push((
            entity_id,
            PrefabNodeTrs {
                translation,
                rotation,
                scale,
            },
        ));
    }

    let raw_comps = subtree
        .get("components")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("missing subtree components"))?;
    if raw_comps.len() > alchemy_protocol::MAX_PREFAB_SPAWN_COMPONENTS {
        return Err(anyhow!("too many subtree components"));
    }
    let mut components = Vec::with_capacity(raw_comps.len());
    for rc in raw_comps {
        let component_id = rc
            .get("component_id")
            .and_then(|v| v.as_u64())
            .filter(|&id| id != 0)
            .ok_or_else(|| anyhow!("invalid subtree component_id"))?;
        let owner = rc
            .get("owner")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .filter(|&id| id != 0)
            .ok_or_else(|| anyhow!("invalid subtree component owner"))?;
        let kind_u16 = rc
            .get("kind")
            .and_then(|v| v.as_u64())
            .and_then(|v| u16::try_from(v).ok())
            .ok_or_else(|| anyhow!("invalid subtree component kind"))?;
        let kind = ComponentKind::from_u16(kind_u16)
            .ok_or_else(|| anyhow!("unknown component kind {kind_u16}"))?;
        let enabled = rc
            .get("enabled")
            .and_then(|v| v.as_bool())
            .ok_or_else(|| anyhow!("invalid subtree component enabled"))?;
        let properties = parse_props(
            rc.get("props")
                .ok_or_else(|| anyhow!("missing component props"))?,
        )?;
        components.push(PrefabComponent {
            component_id,
            owner,
            kind,
            enabled,
            props: properties,
        });
    }

    let doc = SubtreePrefabDocument {
        prefab: SubtreePrefab {
            root_entity_id,
            nodes,
            components,
        },
        poses: node_poses,
        // Re-populated below by `subtree_prefab_from_edit_spawn_prefab` after topology validation.
        stable_uuids: Vec::new(),
    };
    // Re-validate topology & bounds via the shared wire converter (fail-closed).
    let proto = doc.to_edit_spawn_prefab(0, [0.0, 0.0, 0.0], String::new());
    alchemy_shared_sim::subtree_prefab_from_edit_spawn_prefab(&proto)
        .ok_or_else(|| anyhow!("subtree prefab topology validation failed"))
}

/// Save a full subtree Prefab (`schema_version: 2`) to `assets-server` Drive (S13).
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

/// Best-effort role peek from an unverified JWT payload (UI gate only).
pub fn room_token_role_unverified(room_token: &str) -> Option<String> {
    let payload = room_token.split('.').nth(1)?;
    let bytes = base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, payload)
        .or_else(|_| base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE, payload))
        .ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    v.get("role")?.as_str().map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_back_children_for_known_entity() {
        let meshes = vec![(10u32, "a".repeat(64)), (20u32, "b".repeat(64))];
        let children = put_back_children_for_entities(&meshes, &[20], |_| {
            Some(([1.0, 2.0, 3.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]))
        })
        .expect("ok");
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].0, "mesh_20");
        assert_eq!(children[0].1.len(), 64);
        assert!(children[0].2.is_some());
        let name = put_back_auto_name(&children);
        assert!(name.starts_with("putback-n1-e20-"));
    }

    #[test]
    fn put_back_children_rejects_unknown() {
        let meshes = vec![(10u32, "a".repeat(64))];
        let err = put_back_children_for_entities(&meshes, &[99], |_| None).unwrap_err();
        assert_eq!(err, "entity has no mesh blake3");
    }

    #[test]
    fn s13_dod_empty_primitive_light_reparent_prefab_v2_roundtrip_and_take_out_in_other_room() {
        use alchemy_protocol::{edit_field_id, primitive_kind};
        use alchemy_shared_sim::{
            apply_duplicate_plan_sparse, export_subtree_prefab_document, remap_subtree_prefab,
            ComponentKind, CrdtOp, ExternalRefPolicy, OpTimestamp, PrefabNodeTrs, PropValue,
            SceneStore,
        };

        // Room A: Create Empty(10) -> Box child(11) -> attach Light(100) -> Reparent Sphere(12) under 10.
        let mut room_a = SceneStore::new();
        let mut clock = 1u64;
        let mut next_ts = || {
            let ts = OpTimestamp::new(clock, 1);
            clock += 1;
            ts
        };
        assert!(room_a
            .apply_sparse(CrdtOp::SpawnNode {
                node: 10,
                parent: None,
                ts: next_ts(),
            })
            .is_success());
        assert!(room_a
            .apply_sparse(CrdtOp::SetProperty {
                node: 10,
                prop_key: edit_field_id::NODE_NAME,
                value: PropValue::Bytes(b"RigRoot".to_vec()),
                ts: next_ts(),
            })
            .is_success());
        assert!(room_a
            .apply_sparse(CrdtOp::SpawnNode {
                node: 11,
                parent: Some(10),
                ts: next_ts(),
            })
            .is_success());
        assert!(room_a
            .apply_sparse(CrdtOp::SetProperty {
                node: 11,
                prop_key: edit_field_id::PRIMITIVE_KIND,
                value: PropValue::U32(primitive_kind::BOX),
                ts: next_ts(),
            })
            .is_success());
        assert!(room_a
            .apply_sparse(CrdtOp::AttachComponent {
                owner: 11,
                component_id: 100,
                kind: ComponentKind::Light,
                ts: next_ts(),
            })
            .is_success());
        assert!(room_a
            .apply_sparse(CrdtOp::SetComponentProperty {
                component_id: 100,
                prop_key: edit_field_id::LIGHT_RANGE,
                value: PropValue::F32(16.0),
                ts: next_ts(),
            })
            .is_success());
        assert!(room_a
            .apply_sparse(CrdtOp::SpawnNode {
                node: 12,
                parent: None,
                ts: next_ts(),
            })
            .is_success());
        assert!(room_a
            .apply_sparse(CrdtOp::SetProperty {
                node: 12,
                prop_key: edit_field_id::PRIMITIVE_KIND,
                value: PropValue::U32(primitive_kind::SPHERE),
                ts: next_ts(),
            })
            .is_success());
        // Reparent 12 under 10 and add an external ref to room_a-only entity 999.
        assert!(room_a
            .apply_sparse(CrdtOp::MoveNode {
                node: 12,
                new_parent: Some(10),
                ts: next_ts(),
            })
            .is_success());
        assert!(room_a
            .apply_sparse(CrdtOp::SetProperty {
                node: 12,
                prop_key: 9001,
                value: PropValue::EntityRef(999),
                ts: next_ts(),
            })
            .is_success());

        // Export subtree Prefab + serialize to canonical schema_version: 2 JSON for Drive save.
        let doc = export_subtree_prefab_document(&room_a, 10, |eid| {
            Some(PrefabNodeTrs {
                translation: [eid as f64, 1.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
            })
        })
        .expect("export subtree doc");
        let v2_payload = subtree_prefab_to_v2_payload_json(&doc).expect("v2 payload");
        assert_eq!(v2_payload["schema_version"], 2);
        assert_eq!(v2_payload["children"].as_array().unwrap().len(), 0);

        // Verify mesh-bearing v2 payload emits `children[].local_id` as a string (assets-server contract).
        let mut mesh_store = SceneStore::new();
        let _ = mesh_store.apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(1, 1),
            node: 42,
            parent: None,
        });
        let _ = mesh_store.apply(CrdtOp::SetProperty {
            ts: OpTimestamp::new(1, 1),
            node: 42,
            prop_key: alchemy_protocol::edit_field_id::BLAKE3,
            value: PropValue::Bytes("a".repeat(64).into_bytes()),
        });
        let mesh_doc =
            export_subtree_prefab_document(&mesh_store, 42, |_| Some(PrefabNodeTrs::default()))
                .expect("export mesh doc");
        let mesh_v2 = subtree_prefab_to_v2_payload_json(&mesh_doc).expect("mesh v2 payload");
        assert_eq!(mesh_v2["children"][0]["local_id"].as_str(), Some("42"));

        // Take Out in Room B: deserialize subtree -> remap with ExternalRefPolicy::Clear -> apply.
        let restored = subtree_prefab_from_v2_json(&v2_payload["subtree"]).expect("decode v2");
        assert_eq!(restored.prefab.nodes.len(), 3);
        assert_eq!(restored.prefab.components.len(), 1);

        let mut room_b = SceneStore::new();
        let mut next_eid = 500u32;
        let mut next_cid = 5000u64;
        let plan = remap_subtree_prefab(
            &restored.prefab,
            None,
            || {
                let id = next_eid;
                next_eid += 1;
                Some(id)
            },
            || {
                let id = next_cid;
                next_cid += 1;
                Some(id)
            },
            ExternalRefPolicy::Clear,
            OpTimestamp::new(1, 2),
        )
        .expect("remap for Room B");
        assert!(apply_duplicate_plan_sparse(&mut room_b, &plan));

        let new_root = plan.remap.root_entity_id;
        let new_box = plan
            .remap
            .entity_map
            .iter()
            .find(|&&(o, _)| o == 11)
            .unwrap()
            .1;
        let new_sphere = plan
            .remap
            .entity_map
            .iter()
            .find(|&&(o, _)| o == 12)
            .unwrap()
            .1;
        let new_light = plan.remap.component_map[0].1;

        assert_eq!(
            room_b.property(new_root, edit_field_id::NODE_NAME),
            Some(&PropValue::Bytes(b"RigRoot".to_vec()))
        );
        assert_eq!(room_b.parent(new_box), Some(new_root));
        assert_eq!(room_b.parent(new_sphere), Some(new_root));
        assert_eq!(
            room_b.component_property(new_light, edit_field_id::LIGHT_RANGE),
            Some(&PropValue::F32(16.0))
        );
        // ExternalRefPolicy::Clear zeroed the room_a-only external EntityRef(999).
        assert_eq!(
            room_b.property(new_sphere, 9001),
            Some(&PropValue::EntityRef(0))
        );
    }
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
