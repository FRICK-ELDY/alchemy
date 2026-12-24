//! World-authored room scene GET fetch, monotonic shared-scene install, and CAS helpers.

use super::super::http::credential_agent;
use super::super::http_pop_client::{request_path, with_pop};
use alchemy_protocol::wire_crypto::SigningKey;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, RwLock};

/// One persisted component property in canonical scene JSON (S8).
///
/// `value_hex` is lowercase hex of `FieldSpec::wire_encode` bytes so all `PropValue`
/// variants round-trip losslessly and validate fail-closed on reload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneComponentPropRecord {
    pub prop_key: u32,
    pub value_hex: String,
}

/// One persisted first-class component in canonical scene JSON (S8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneComponentRecord {
    pub component_id: u64,
    pub owner_entity_id: u32,
    pub kind: u16,
    pub enabled: bool,
    #[serde(default)]
    pub props: Vec<SceneComponentPropRecord>,
}

/// Optional sparse node attributes persisted alongside a canonical `SceneEntry` (s-1104).
///
/// Kept outside `alchemy_protocol::SceneEntry` so the wire `ManifestSeal` hash stays
/// backward-compatible while ColdStart restores `NODE_NAME`, `NODE_ACTIVE`, and
/// `EDIT_SCOPE_OWNER_SUB`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneEntryMeta {
    pub name: String,
    pub active: bool,
    pub edit_scope_owner_sub: String,
}

impl Default for SceneEntryMeta {
    fn default() -> Self {
        Self {
            name: String::new(),
            active: true,
            edit_scope_owner_sub: String::new(),
        }
    }
}

impl SceneEntryMeta {
    pub fn is_default(&self) -> bool {
        self.name.is_empty() && self.active && self.edit_scope_owner_sub.is_empty()
    }
}

/// World-authored scene definition for a room (x0027 / x0098).
/// Built from JSON DTOs — prost types are not serde-deserializable.
#[derive(Debug, Clone, Default)]
pub struct RoomScene {
    pub revision: u64,
    pub entries: Vec<alchemy_protocol::SceneEntry>,
    pub locomotion: Option<alchemy_protocol::LocomotionConfig>,
    /// Room ledger owner (`GET …/scene`); used by inventory control Dual auth (x0098).
    pub owner_sub: Option<String>,
    /// Persisted first-class components (S8 Save→Reload).
    pub components: Vec<SceneComponentRecord>,
    /// Persisted sparse node attributes (`name`, `active`, `edit_scope_owner_sub` · s-1104).
    pub entry_meta: std::collections::HashMap<u32, SceneEntryMeta>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct SceneEntryJson {
    entity_id: u32,
    #[serde(default)]
    blake3: String,
    #[serde(default)]
    x: f64,
    #[serde(default)]
    y: f64,
    #[serde(default)]
    z: f64,
    #[serde(default)]
    half_extent: f32,
    #[serde(default)]
    flags: u32,
    #[serde(default)]
    r: f32,
    #[serde(default)]
    g: f32,
    #[serde(default)]
    b: f32,
    #[serde(default)]
    a: f32,
    #[serde(default)]
    qx: f64,
    #[serde(default)]
    qy: f64,
    #[serde(default)]
    qz: f64,
    #[serde(default)]
    qw: f64,
    #[serde(default)]
    sx: f64,
    #[serde(default)]
    sy: f64,
    #[serde(default)]
    sz: f64,
    /// Creative hierarchy parent (x00b8). 0 / omitted = world root.
    #[serde(default)]
    parent_entity_id: u32,
    #[serde(default)]
    name: String,
    #[serde(default = "default_true")]
    active: bool,
    #[serde(default)]
    edit_scope_owner_sub: String,
}

#[derive(Debug, Deserialize)]
struct LocomotionJson {
    #[serde(default)]
    mode: String,
    #[serde(default)]
    move_speed: f32,
}

#[derive(Debug, Deserialize)]
pub(super) struct SceneResponseJson {
    revision: u64,
    entries: Vec<SceneEntryJson>,
    locomotion: Option<LocomotionJson>,
    /// Present on GET scene (x0098); append/delete responses may omit.
    #[serde(default)]
    owner_sub: Option<String>,
    /// Persisted first-class components (S8).
    #[serde(default)]
    components: Vec<SceneComponentRecord>,
}

fn loco_mode_from_str(mode: &str) -> alchemy_protocol::LocomotionMode {
    match mode.to_ascii_lowercase().as_str() {
        "fly" => alchemy_protocol::LocomotionMode::Fly,
        "walk" => alchemy_protocol::LocomotionMode::Walk,
        "noclip" | "" => alchemy_protocol::LocomotionMode::Noclip,
        other => {
            log::warn!("unknown locomotion mode {other:?}; falling back to Noclip");
            alchemy_protocol::LocomotionMode::Noclip
        }
    }
}

pub(super) fn scene_from_response(parsed: SceneResponseJson) -> RoomScene {
    let mut entry_meta = std::collections::HashMap::new();
    let entries = parsed
        .entries
        .into_iter()
        .map(|e| {
            let meta = SceneEntryMeta {
                name: e.name,
                active: e.active,
                edit_scope_owner_sub: e.edit_scope_owner_sub,
            };
            if !meta.is_default() {
                entry_meta.insert(e.entity_id, meta);
            }
            let mut entry = alchemy_protocol::SceneEntry {
                entity_id: e.entity_id,
                blake3: e.blake3,
                x: e.x,
                y: e.y,
                z: e.z,
                half_extent: e.half_extent,
                flags: e.flags,
                r: e.r,
                g: e.g,
                b: e.b,
                a: e.a,
                qx: e.qx,
                qy: e.qy,
                qz: e.qz,
                qw: e.qw,
                sx: e.sx,
                sy: e.sy,
                sz: e.sz,
                parent_entity_id: e.parent_entity_id,
            };
            alchemy_protocol::normalize_scene_entry_trs(&mut entry);
            entry
        })
        .collect();
    let locomotion = parsed
        .locomotion
        .map(|l| alchemy_protocol::LocomotionConfig {
            mode: loco_mode_from_str(&l.mode).into(),
            move_speed: l.move_speed,
        });
    let owner_sub = parsed
        .owner_sub
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    RoomScene {
        revision: parsed.revision,
        entries,
        locomotion,
        owner_sub,
        components: parsed.components,
        entry_meta,
    }
}

/// Replace `shared` only when `incoming.revision` is **strictly greater**.
///
/// Spawn / despawn workers complete HTTP out of order; physics must not let an older
/// revision overwrite a newer shared scene (x007b). Equal revision is a no-op — does **not**
/// replace entries at the same revision (no blake3 / local-pollution self-heal; credential
/// seal resync fail-closes when re-GET does not advance — issue #311).
/// x0098: **never trust** `incoming.owner_sub` when shared already has one (append/delete
/// or polluted scene JSON must not diverge from the ledger value seeded by GET).
/// Only adopt incoming when shared has no owner yet (blank ignored).
/// Non-goal here: mid-lifetime ownership transfer without host restart — a later GET would
/// also be ignored once set; that needs an explicit GET-only refresh path.
pub fn install_shared_scene_if_newer(
    shared: &Arc<RwLock<RoomScene>>,
    incoming: RoomScene,
) -> Result<bool> {
    let mut guard = shared
        .write()
        .map_err(|_| anyhow!("shared scene RwLock poisoned"))?;
    if incoming.revision > guard.revision {
        let owner_sub = guard.owner_sub.clone().or_else(|| {
            incoming
                .owner_sub
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        });
        *guard = RoomScene {
            owner_sub,
            ..incoming
        };
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Fetch world DemoScene for this room (host Room Token + PoP).
pub fn fetch_room_scene(
    world_url: &str,
    room_id: &str,
    host_room_token: &str,
    pop_key: &SigningKey,
) -> Result<RoomScene> {
    let base = world_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/rooms/{room_id}/scene");
    let path = request_path(&url);
    let authz = format!("Bearer {host_room_token}");
    let req = with_pop(
        credential_agent().get(&url).set("authorization", &authz),
        pop_key,
        "GET",
        path,
        b"",
    );
    match req.call() {
        Ok(resp) => {
            let parsed: SceneResponseJson = resp.into_json().context("parse scene response")?;
            Ok(scene_from_response(parsed))
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(anyhow!("scene fetch failed status={code} body={body}"))
        }
        Err(err) => Err(anyhow!("scene fetch request failed: {err:#}")),
    }
}

/// Max optimistic CAS attempts for scene append/delete/save (x0082).
pub(super) const MAX_SCENE_CAS_ATTEMPTS: u32 = 5;

#[derive(Debug, Deserialize)]
struct SceneErrorJson {
    error: String,
}

pub(super) fn scene_error_code(body: &str) -> Option<String> {
    serde_json::from_str::<SceneErrorJson>(body)
        .ok()
        .map(|e| e.error)
}

pub(super) fn is_scene_revision_conflict(body: &str) -> bool {
    scene_error_code(body).as_deref() == Some("scene_revision_conflict")
}

pub(super) fn is_scene_writer_forbidden(body: &str) -> bool {
    scene_error_code(body).as_deref() == Some("scene_writer_forbidden")
}

pub(super) fn is_spawn_ticket_forbidden(body: &str) -> bool {
    matches!(
        scene_error_code(body).as_deref(),
        Some("spawn_ticket_required" | "spawn_ticket_invalid")
    )
}

pub(super) fn is_duplicate_blake3(body: &str) -> bool {
    scene_error_code(body).as_deref() == Some("duplicate_blake3")
}

pub(super) fn shared_revision(shared: &Arc<RwLock<RoomScene>>) -> Result<u64> {
    Ok(shared
        .read()
        .map_err(|_| anyhow!("shared scene RwLock poisoned"))?
        .revision)
}

/// Re-read world revision for CAS retry. Does **not** install into `shared_scene` —
/// physics apply owns shared updates (strictly-newer + XPBD/sim / reseal).
pub(super) fn fetch_expected_revision(
    world_url: &str,
    room_id: &str,
    host_room_token: &str,
    pop_key: &SigningKey,
) -> Result<u64> {
    Ok(fetch_room_scene(world_url, room_id, host_room_token, pop_key)?.revision)
}

pub(super) fn cas_backoff(attempt: u32) {
    // Light delay before retry; Slice guarantees finite attempts only.
    let ms = u64::from(attempt).saturating_mul(5).min(25);
    if ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

/// Append/remove mesh rows on the host working-tree without world CAS (unit tests only).
///
/// Live Take out / EditSpawn use [`super::append_room_scene_entry`] / overlay CAS instead
/// (#305). Do **not** `force_reseal` after these helpers or ManifestSeal diverges from world.
#[cfg(test)]
pub fn append_local_scene_entry(
    shared: &Arc<RwLock<RoomScene>>,
    entry: alchemy_protocol::SceneEntry,
) -> Result<bool> {
    let mut scene = shared
        .write()
        .map_err(|_| anyhow!("shared scene RwLock poisoned"))?;
    if scene.entries.iter().any(|e| e.entity_id == entry.entity_id) {
        return Ok(false);
    }
    scene.entries.push(entry);
    Ok(true)
}

#[cfg(test)]
pub fn remove_local_scene_entry(shared: &Arc<RwLock<RoomScene>>, entity_id: u32) -> Result<bool> {
    let mut scene = shared
        .write()
        .map_err(|_| anyhow!("shared scene RwLock poisoned"))?;
    let before = scene.entries.len();
    scene.entries.retain(|e| e.entity_id != entity_id);
    Ok(scene.entries.len() != before)
}
