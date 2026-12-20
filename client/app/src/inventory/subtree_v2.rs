//! `schema_version: 2` subtree Prefab JSON serialization and fail-closed deserialization (S13).

use anyhow::{anyhow, Context, Result};
use serde_json::json;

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
