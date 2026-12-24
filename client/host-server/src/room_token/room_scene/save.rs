//! Packed-CAS Save (`POST …/scene/save`) and typed Save error / patch payloads (x00b7–x00b9 / S8 / S12).

use super::super::http::credential_agent;
use super::super::http_pop_client::{request_path, with_pop};
use super::fetch::{
    cas_backoff, fetch_expected_revision, is_duplicate_blake3, is_scene_revision_conflict,
    is_scene_writer_forbidden, is_spawn_ticket_forbidden, scene_error_code, scene_from_response,
    shared_revision, RoomScene, SceneComponentRecord, SceneEntryMeta, SceneResponseJson,
    MAX_SCENE_CAS_ATTEMPTS,
};
use alchemy_protocol::wire_crypto::SigningKey;
use anyhow::anyhow;
use std::sync::{Arc, RwLock};

/// Typed Save failure for EditCommit mapping (x00b7 / x00b8 / x00b9).
#[derive(Debug)]
pub enum SceneSaveError {
    Forbidden,
    /// Packed revision conflict after CAS retries exhausted (or single attempt).
    Conflict,
    ParentCycle,
    InvalidEntry,
    /// blake3 already present in merged scene (legacy world-server rolling compat).
    DuplicateBlake3,
    Other(anyhow::Error),
}

impl std::fmt::Display for SceneSaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Forbidden => write!(f, "scene_writer_forbidden"),
            Self::Conflict => write!(f, "scene_revision_conflict"),
            Self::ParentCycle => write!(f, "parent_cycle"),
            Self::InvalidEntry => write!(f, "invalid_entry"),
            Self::DuplicateBlake3 => write!(f, "duplicate_blake3"),
            Self::Other(err) => write!(f, "{err:#}"),
        }
    }
}

impl std::error::Error for SceneSaveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Other(err) => Some(err.as_ref()),
            _ => None,
        }
    }
}

/// Live deltas folded into Save (x00b8 / x00b9 / S8 / S12 / s-1102 / s-1104). Empty = overlay-only merge (or no-op).
#[derive(Debug, Clone, Default)]
pub struct SceneSavePatches {
    pub parents: Vec<SceneParentPatch>,
    pub fields: Vec<SceneFieldPatch>,
    pub spawns: Vec<SceneSpawnPatch>,
    /// Non-CAS session-created nodes (`EditCreateNode` / `EditSpawnPrefab`, excluding volatile UI · s-1104).
    pub created_nodes: Vec<SceneCreatedNodePatch>,
    /// In-room session duplicates verified by world-server against existing room entries (S12).
    pub duplicates: Vec<SceneDuplicatePatch>,
    pub despawns: Vec<u32>,
    /// Full component list when changed since canonical scene (`None` = unchanged / omit).
    pub components: Option<Vec<SceneComponentRecord>>,
    /// Standalone SpawnTickets authorizing independent non-mesh blobs (e.g. `Texture2D` PNGs · s-1102).
    pub asset_tickets: Vec<SceneAssetTicketPatch>,
}

/// Non-CAS session-created node folded into Save (`blake3 == ""` · s-1104).
#[derive(Debug, Clone)]
pub struct SceneCreatedNodePatch {
    pub entry: alchemy_protocol::SceneEntry,
    pub name: String,
    pub active: bool,
    pub edit_scope_owner_sub: String,
}

/// Standalone SpawnTicket pairing for a non-mesh blob (e.g. `Texture2D` · s-1102).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneAssetTicketPatch {
    pub blake3: String,
    pub spawn_ticket: String,
}

#[derive(Debug, Clone)]
pub struct SceneParentPatch {
    pub entity_id: u32,
    pub parent_entity_id: u32,
}

#[derive(Debug, Clone, Default)]
pub struct SceneFieldPatch {
    pub entity_id: u32,
    pub flags: Option<u32>,
    pub r: Option<f32>,
    pub g: Option<f32>,
    pub b: Option<f32>,
    pub a: Option<f32>,
    pub blake3: Option<String>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub z: Option<f64>,
    pub qx: Option<f64>,
    pub qy: Option<f64>,
    pub qz: Option<f64>,
    pub qw: Option<f64>,
    pub sx: Option<f64>,
    pub sy: Option<f64>,
    pub sz: Option<f64>,
    pub name: Option<String>,
    pub active: Option<bool>,
    pub edit_scope_owner_sub: Option<String>,
}

/// Host-local spawn folded into Save (x00b9 / s-1104); world verifies `spawn_ticket`.
#[derive(Debug, Clone)]
pub struct SceneSpawnPatch {
    pub entry: alchemy_protocol::SceneEntry,
    pub spawn_ticket: String,
    pub meta: SceneEntryMeta,
}

/// Host-local in-room duplicate folded into Save (S12 / s-1104); world verifies `source_entity_id`.
#[derive(Debug, Clone)]
pub struct SceneDuplicatePatch {
    pub entry: alchemy_protocol::SceneEntry,
    pub source_entity_id: u32,
    pub meta: SceneEntryMeta,
}

/// x00b7 / x00b8 / x00b9: merge session_overlay into canonical, apply optional
/// spawn/despawn/parent/field patches, clear overlay (one packed CAS).
///
/// Returns composed scene. Empty overlay **and** empty patches is idempotent.
/// Retries on `scene_revision_conflict` only.
pub fn save_overlay_to_canonical(
    world_url: &str,
    room_id: &str,
    host_room_token: &str,
    pop_key: &SigningKey,
    shared_scene: &Arc<RwLock<RoomScene>>,
    patches: &SceneSavePatches,
) -> std::result::Result<RoomScene, SceneSaveError> {
    let mut expected = shared_revision(shared_scene).map_err(SceneSaveError::Other)?;
    for attempt in 1..=MAX_SCENE_CAS_ATTEMPTS {
        match save_overlay_to_canonical_once(
            world_url,
            room_id,
            host_room_token,
            pop_key,
            expected,
            patches,
        ) {
            Ok(scene) => return Ok(scene),
            Err(SceneSaveError::Conflict) if attempt < MAX_SCENE_CAS_ATTEMPTS => {
                cas_backoff(attempt);
                expected = fetch_expected_revision(world_url, room_id, host_room_token, pop_key)
                    .map_err(|e| {
                        SceneSaveError::Other(e.context(format!(
                            "scene save CAS refetch after conflict (attempt {attempt})"
                        )))
                    })?;
            }
            Err(err) => return Err(err),
        }
    }
    Err(SceneSaveError::Conflict)
}

fn save_overlay_to_canonical_once(
    world_url: &str,
    room_id: &str,
    host_room_token: &str,
    pop_key: &SigningKey,
    expected_revision: u64,
    patches: &SceneSavePatches,
) -> std::result::Result<RoomScene, SceneSaveError> {
    let base = world_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/rooms/{room_id}/scene/save");
    let path = request_path(&url);
    let authz = format!("Bearer {host_room_token}");
    let parents: Vec<serde_json::Value> = patches
        .parents
        .iter()
        .map(|p| {
            serde_json::json!({
                "entity_id": p.entity_id,
                "parent_entity_id": p.parent_entity_id,
            })
        })
        .collect();
    let fields: Vec<serde_json::Value> = patches
        .fields
        .iter()
        .map(|f| {
            let mut m = serde_json::Map::new();
            m.insert("entity_id".into(), serde_json::json!(f.entity_id));
            if let Some(flags) = f.flags {
                m.insert("flags".into(), serde_json::json!(flags));
            }
            if let Some(r) = f.r {
                m.insert("r".into(), serde_json::json!(r));
            }
            if let Some(g) = f.g {
                m.insert("g".into(), serde_json::json!(g));
            }
            if let Some(b) = f.b {
                m.insert("b".into(), serde_json::json!(b));
            }
            if let Some(a) = f.a {
                m.insert("a".into(), serde_json::json!(a));
            }
            if let Some(ref blake3) = f.blake3 {
                m.insert("blake3".into(), serde_json::json!(blake3));
            }
            if let Some(x) = f.x {
                m.insert("x".into(), serde_json::json!(x));
            }
            if let Some(y) = f.y {
                m.insert("y".into(), serde_json::json!(y));
            }
            if let Some(z) = f.z {
                m.insert("z".into(), serde_json::json!(z));
            }
            if let (Some(qx), Some(qy), Some(qz), Some(qw)) = (f.qx, f.qy, f.qz, f.qw) {
                m.insert("qx".into(), serde_json::json!(qx));
                m.insert("qy".into(), serde_json::json!(qy));
                m.insert("qz".into(), serde_json::json!(qz));
                m.insert("qw".into(), serde_json::json!(qw));
            }
            if let Some(sx) = f.sx {
                m.insert("sx".into(), serde_json::json!(sx));
            }
            if let Some(sy) = f.sy {
                m.insert("sy".into(), serde_json::json!(sy));
            }
            if let Some(sz) = f.sz {
                m.insert("sz".into(), serde_json::json!(sz));
            }
            if let Some(ref name) = f.name {
                m.insert("name".into(), serde_json::json!(name));
            }
            if let Some(active) = f.active {
                m.insert("active".into(), serde_json::json!(active));
            }
            if let Some(ref owner_sub) = f.edit_scope_owner_sub {
                m.insert("edit_scope_owner_sub".into(), serde_json::json!(owner_sub));
            }
            serde_json::Value::Object(m)
        })
        .collect();
    let spawns: Vec<serde_json::Value> = patches
        .spawns
        .iter()
        .map(|s| {
            let e = &s.entry;
            serde_json::json!({
                "entity_id": e.entity_id,
                "blake3": e.blake3,
                "spawn_ticket": s.spawn_ticket,
                "x": e.x,
                "y": e.y,
                "z": e.z,
                "qx": e.qx,
                "qy": e.qy,
                "qz": e.qz,
                "qw": e.qw,
                "sx": e.sx,
                "sy": e.sy,
                "sz": e.sz,
                "r": e.r,
                "g": e.g,
                "b": e.b,
                "a": e.a,
                "flags": e.flags,
                "parent_entity_id": e.parent_entity_id,
                "name": s.meta.name,
                "active": s.meta.active,
                "edit_scope_owner_sub": s.meta.edit_scope_owner_sub,
            })
        })
        .collect();
    let despawns: Vec<serde_json::Value> = patches
        .despawns
        .iter()
        .map(|id| serde_json::json!(id))
        .collect();
    let mut body = serde_json::json!({
        "expected_revision": expected_revision,
        "parents": parents,
        "fields": fields,
        "spawns": spawns,
        "despawns": despawns,
    });
    if !patches.created_nodes.is_empty() {
        let created_nodes: Vec<serde_json::Value> = patches
            .created_nodes
            .iter()
            .map(|c| {
                let e = &c.entry;
                serde_json::json!({
                    "entity_id": e.entity_id,
                    "blake3": "",
                    "half_extent": e.half_extent,
                    "x": e.x,
                    "y": e.y,
                    "z": e.z,
                    "qx": e.qx,
                    "qy": e.qy,
                    "qz": e.qz,
                    "qw": e.qw,
                    "sx": e.sx,
                    "sy": e.sy,
                    "sz": e.sz,
                    "r": e.r,
                    "g": e.g,
                    "b": e.b,
                    "a": e.a,
                    "flags": e.flags,
                    "parent_entity_id": e.parent_entity_id,
                    "name": c.name,
                    "active": c.active,
                    "edit_scope_owner_sub": c.edit_scope_owner_sub,
                })
            })
            .collect();
        body["created_nodes"] = serde_json::json!(created_nodes);
    }
    if !patches.duplicates.is_empty() {
        let duplicates: Vec<serde_json::Value> = patches
            .duplicates
            .iter()
            .map(|d| {
                let e = &d.entry;
                serde_json::json!({
                    "entity_id": e.entity_id,
                    "source_entity_id": d.source_entity_id,
                    "blake3": e.blake3,
                    "half_extent": e.half_extent,
                    "x": e.x,
                    "y": e.y,
                    "z": e.z,
                    "qx": e.qx,
                    "qy": e.qy,
                    "qz": e.qz,
                    "qw": e.qw,
                    "sx": e.sx,
                    "sy": e.sy,
                    "sz": e.sz,
                    "r": e.r,
                    "g": e.g,
                    "b": e.b,
                    "a": e.a,
                    "flags": e.flags,
                    "parent_entity_id": e.parent_entity_id,
                    "name": d.meta.name,
                    "active": d.meta.active,
                    "edit_scope_owner_sub": d.meta.edit_scope_owner_sub,
                })
            })
            .collect();
        body["duplicates"] = serde_json::json!(duplicates);
    }
    if let Some(components) = &patches.components {
        body["components"] = serde_json::json!(components);
    }
    if !patches.asset_tickets.is_empty() {
        let asset_tickets: Vec<serde_json::Value> = patches
            .asset_tickets
            .iter()
            .map(|t| {
                serde_json::json!({
                    "blake3": t.blake3,
                    "spawn_ticket": t.spawn_ticket,
                })
            })
            .collect();
        body["asset_tickets"] = serde_json::json!(asset_tickets);
    }
    let raw = serde_json::to_vec(&body)
        .map_err(|e| SceneSaveError::Other(anyhow!("encode scene save body: {e:#}")))?;
    let req = with_pop(
        credential_agent()
            .post(&url)
            .set("authorization", &authz)
            .set("content-type", "application/json"),
        pop_key,
        "POST",
        path,
        &raw,
    );
    match req.send(raw.as_slice()) {
        Ok(resp) => {
            let parsed: SceneResponseJson = resp
                .into_json()
                .map_err(|e| SceneSaveError::Other(anyhow!("parse scene save: {e:#}")))?;
            let mut scene = scene_from_response(parsed);
            scene.owner_sub = None;
            Ok(scene)
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            if code == 409 && is_scene_revision_conflict(&body) {
                Err(SceneSaveError::Conflict)
            } else if code == 409 && is_duplicate_blake3(&body) {
                Err(SceneSaveError::DuplicateBlake3)
            } else if code == 403
                && (is_scene_writer_forbidden(&body) || is_spawn_ticket_forbidden(&body))
            {
                Err(SceneSaveError::Forbidden)
            } else if code == 422 {
                match scene_error_code(&body).as_deref() {
                    Some("parent_cycle") => Err(SceneSaveError::ParentCycle),
                    Some("invalid_entry") => Err(SceneSaveError::InvalidEntry),
                    _ => Err(SceneSaveError::Other(anyhow!(
                        "scene save failed status={code} body={body}"
                    ))),
                }
            } else {
                Err(SceneSaveError::Other(anyhow!(
                    "scene save failed status={code} body={body}"
                )))
            }
        }
        Err(err) => Err(SceneSaveError::Other(anyhow!(
            "scene save request failed: {err:#}"
        ))),
    }
}
