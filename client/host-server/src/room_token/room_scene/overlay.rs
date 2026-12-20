//! Session overlay CAS append (`POST …/overlay/entries`) and delete (`DELETE …/overlay/entries/:id`).

use super::super::http::{credential_agent, is_blake3_hex};
use super::super::http_pop_client::{request_path, with_pop};
use super::fetch::{
    cas_backoff, fetch_expected_revision, is_scene_revision_conflict, is_scene_writer_forbidden,
    scene_from_response, shared_revision, RoomScene, SceneResponseJson, MAX_SCENE_CAS_ATTEMPTS,
};
use alchemy_protocol::wire_crypto::SigningKey;
use anyhow::{anyhow, Context, Result};
use std::sync::{Arc, RwLock};

enum CasAttempt {
    Conflict,
    /// World 403 `scene_writer_forbidden` / host forbidden (x00b7 Save).
    Forbidden,
    Other(anyhow::Error),
}

/// Append one mesh entry to session overlay (x006d / x009e / #305). Returns composed scene + entry.
///
/// Live Take out / EditSpawn share this CAS path so ManifestSeal matches world composed.
/// Sends `expected_revision` from `shared_scene` and retries on `scene_revision_conflict` only.
#[allow(clippy::too_many_arguments)] // world HTTP body fields (TRS) stay flat at the wire edge
pub fn append_room_scene_entry(
    world_url: &str,
    room_id: &str,
    host_room_token: &str,
    pop_key: &SigningKey,
    shared_scene: &Arc<RwLock<RoomScene>>,
    blake3: &str,
    spawn_ticket: &str,
    x: f64,
    y: f64,
    z: f64,
    qx: f64,
    qy: f64,
    qz: f64,
    qw: f64,
    sx: f64,
    sy: f64,
    sz: f64,
) -> Result<(RoomScene, alchemy_protocol::SceneEntry)> {
    if !is_blake3_hex(blake3) {
        return Err(anyhow!("invalid blake3 for scene append"));
    }
    if spawn_ticket.is_empty() {
        return Err(anyhow!("spawn_ticket required for scene append"));
    }
    let mut expected = shared_revision(shared_scene)?;
    for attempt in 1..=MAX_SCENE_CAS_ATTEMPTS {
        match append_room_scene_entry_once(
            world_url,
            room_id,
            host_room_token,
            pop_key,
            expected,
            blake3,
            spawn_ticket,
            x,
            y,
            z,
            qx,
            qy,
            qz,
            qw,
            sx,
            sy,
            sz,
        ) {
            Ok((scene, entry)) => return Ok((scene, entry)),
            Err(CasAttempt::Conflict) if attempt < MAX_SCENE_CAS_ATTEMPTS => {
                cas_backoff(attempt);
                expected = fetch_expected_revision(world_url, room_id, host_room_token, pop_key)
                    .with_context(|| {
                        format!("scene append CAS refetch after conflict (attempt {attempt})")
                    })?;
            }
            Err(CasAttempt::Conflict) => {
                return Err(anyhow!(
                    "scene append CAS exhausted after {MAX_SCENE_CAS_ATTEMPTS} attempts"
                ));
            }
            Err(CasAttempt::Forbidden) => {
                return Err(anyhow!("scene_writer_forbidden"));
            }
            Err(CasAttempt::Other(err)) => return Err(err),
        }
    }
    Err(anyhow!(
        "scene append CAS exhausted after {MAX_SCENE_CAS_ATTEMPTS} attempts"
    ))
}

#[allow(clippy::too_many_arguments)]
fn append_room_scene_entry_once(
    world_url: &str,
    room_id: &str,
    host_room_token: &str,
    pop_key: &SigningKey,
    expected_revision: u64,
    blake3: &str,
    spawn_ticket: &str,
    x: f64,
    y: f64,
    z: f64,
    qx: f64,
    qy: f64,
    qz: f64,
    qw: f64,
    sx: f64,
    sy: f64,
    sz: f64,
) -> std::result::Result<(RoomScene, alchemy_protocol::SceneEntry), CasAttempt> {
    let base = world_url.trim_end_matches('/');
    // x009e: inventory take-out writes session_overlay (not canonical scene).
    let url = format!("{base}/api/v1/rooms/{room_id}/overlay/entries");
    let path = request_path(&url);
    let authz = format!("Bearer {host_room_token}");
    let raw = serde_json::to_vec(&serde_json::json!({
        "blake3": blake3,
        "spawn_ticket": spawn_ticket,
        "expected_revision": expected_revision,
        "x": x,
        "y": y,
        "z": z,
        "qx": qx,
        "qy": qy,
        "qz": qz,
        "qw": qw,
        "sx": sx,
        "sy": sy,
        "sz": sz,
    }))
    .map_err(|e| CasAttempt::Other(anyhow!("encode overlay append body: {e:#}")))?;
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
                .map_err(|e| CasAttempt::Other(anyhow!("parse overlay append: {e:#}")))?;
            // x0098: only GET scene is the owner_sub source; ignore mutation body fields.
            let mut scene = scene_from_response(parsed);
            scene.owner_sub = None;
            let entry = scene
                .entries
                .iter()
                .rev()
                .find(|e| e.blake3.eq_ignore_ascii_case(blake3))
                .cloned()
                .ok_or_else(|| {
                    CasAttempt::Other(anyhow!("appended blake3 missing from overlay response"))
                })?;
            Ok((scene, entry))
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            if code == 409 && is_scene_revision_conflict(&body) {
                Err(CasAttempt::Conflict)
            } else if code == 403 && is_scene_writer_forbidden(&body) {
                Err(CasAttempt::Forbidden)
            } else {
                Err(CasAttempt::Other(anyhow!(
                    "overlay append failed status={code} body={body}"
                )))
            }
        }
        Err(err) => Err(CasAttempt::Other(anyhow!(
            "overlay append request failed: {err:#}"
        ))),
    }
}

/// Delete one mesh entry from world scene by entity_id (x007b / x0082). Returns updated scene.
///
/// Sends JSON `expected_revision` (PoP-bound) and retries on `scene_revision_conflict` only.
pub fn delete_room_scene_entry(
    world_url: &str,
    room_id: &str,
    host_room_token: &str,
    pop_key: &SigningKey,
    shared_scene: &Arc<RwLock<RoomScene>>,
    entity_id: u32,
) -> Result<RoomScene> {
    let mut expected = shared_revision(shared_scene)?;
    for attempt in 1..=MAX_SCENE_CAS_ATTEMPTS {
        match delete_room_scene_entry_once(
            world_url,
            room_id,
            host_room_token,
            pop_key,
            expected,
            entity_id,
        ) {
            Ok(scene) => return Ok(scene),
            Err(CasAttempt::Conflict) if attempt < MAX_SCENE_CAS_ATTEMPTS => {
                cas_backoff(attempt);
                expected = fetch_expected_revision(world_url, room_id, host_room_token, pop_key)
                    .with_context(|| {
                        format!("scene delete CAS refetch after conflict (attempt {attempt})")
                    })?;
            }
            Err(CasAttempt::Conflict) => {
                return Err(anyhow!(
                    "scene delete CAS exhausted after {MAX_SCENE_CAS_ATTEMPTS} attempts"
                ));
            }
            Err(CasAttempt::Forbidden) => {
                return Err(anyhow!("scene_writer_forbidden"));
            }
            Err(CasAttempt::Other(err)) => return Err(err),
        }
    }
    Err(anyhow!(
        "scene delete CAS exhausted after {MAX_SCENE_CAS_ATTEMPTS} attempts"
    ))
}

fn delete_room_scene_entry_once(
    world_url: &str,
    room_id: &str,
    host_room_token: &str,
    pop_key: &SigningKey,
    expected_revision: u64,
    entity_id: u32,
) -> std::result::Result<RoomScene, CasAttempt> {
    let base = world_url.trim_end_matches('/');
    // x009e: inventory despawn removes from session_overlay.
    let url = format!("{base}/api/v1/rooms/{room_id}/overlay/entries/{entity_id}");
    let path = request_path(&url);
    let authz = format!("Bearer {host_room_token}");
    let raw = serde_json::to_vec(&serde_json::json!({
        "expected_revision": expected_revision,
    }))
    .map_err(|e| CasAttempt::Other(anyhow!("encode overlay delete body: {e:#}")))?;
    let req = with_pop(
        credential_agent()
            .delete(&url)
            .set("authorization", &authz)
            .set("content-type", "application/json"),
        pop_key,
        "DELETE",
        path,
        &raw,
    );
    match req.send(raw.as_slice()) {
        Ok(resp) => {
            let parsed: SceneResponseJson = resp
                .into_json()
                .map_err(|e| CasAttempt::Other(anyhow!("parse scene delete: {e:#}")))?;
            // x0098: only GET scene is the owner_sub source; ignore mutation body fields.
            let mut scene = scene_from_response(parsed);
            scene.owner_sub = None;
            if scene.entries.iter().any(|e| e.entity_id == entity_id) {
                return Err(CasAttempt::Other(anyhow!(
                    "deleted entity_id still present in scene response"
                )));
            }
            Ok(scene)
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            if code == 409 && is_scene_revision_conflict(&body) {
                Err(CasAttempt::Conflict)
            } else if code == 403 && is_scene_writer_forbidden(&body) {
                Err(CasAttempt::Forbidden)
            } else {
                Err(CasAttempt::Other(anyhow!(
                    "scene delete failed status={code} body={body}"
                )))
            }
        }
        Err(err) => Err(CasAttempt::Other(anyhow!(
            "scene delete request failed: {err:#}"
        ))),
    }
}
