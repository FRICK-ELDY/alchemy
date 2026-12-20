//! Zenoh subscriber, AEAD open, session Dual auth, rate gate, and overlay CAS append (x0081 / x00b5).

use alchemy_protocol::control_plane::{self, ControlPose};
use alchemy_protocol::inventory_spawn_key;
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::wire_crypto::PUBLIC_KEY_LENGTH;
use anyhow::{anyhow, Context, Result};
use base64::Engine;
use serde::Deserialize;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use zenoh::Wait;

use super::apply::ReadySpawn;
use super::compensate::compensate_overlay_spawn_delete;
use crate::control_rate::SharedControlRate;
use crate::live_edit::SharedLiveEdit;
use host_server::room_token::{append_room_scene_entry, RoomScene, SharedHostHttpAuth};
use host_server::session::SessionTable;

#[derive(Debug, Deserialize)]
pub(super) struct SpawnPayloadJson {
    session_pub: String,
    control_seq: u64,
    control_sig: String,
    blake3: String,
    #[serde(default)]
    x: f64,
    #[serde(default = "default_y")]
    y: f64,
    #[serde(default = "default_z")]
    z: f64,
    #[serde(default)]
    qx: f64,
    #[serde(default)]
    qy: f64,
    #[serde(default)]
    qz: f64,
    #[serde(default = "default_qw")]
    qw: f64,
    #[serde(default = "default_one")]
    sx: f64,
    #[serde(default = "default_one")]
    sy: f64,
    #[serde(default = "default_one")]
    sz: f64,
    /// x00b5: assets SpawnTicket JWT (required for world overlay append).
    #[serde(default)]
    spawn_ticket: String,
}

fn default_y() -> f64 {
    1.5
}
fn default_z() -> f64 {
    2.0
}
fn default_qw() -> f64 {
    1.0
}
fn default_one() -> f64 {
    1.0
}

fn is_blake3_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn finite_pose(p: &SpawnPayloadJson) -> bool {
    [p.x, p.y, p.z, p.qx, p.qy, p.qz, p.qw, p.sx, p.sy, p.sz]
        .iter()
        .all(|v| v.is_finite())
        && p.sx > 0.0
        && p.sy > 0.0
        && p.sz > 0.0
}

pub(super) fn parse_payload(bytes: &[u8]) -> Result<SpawnPayloadJson> {
    let parsed: SpawnPayloadJson = serde_json::from_slice(bytes).context("spawn JSON")?;
    if parsed.session_pub.trim().is_empty() || parsed.control_sig.trim().is_empty() {
        return Err(anyhow!("missing session_pub/control_sig"));
    }
    if !is_blake3_hex(&parsed.blake3) {
        return Err(anyhow!("invalid blake3"));
    }
    if !finite_pose(&parsed) {
        return Err(anyhow!("non-finite or non-positive pose/scale"));
    }
    Ok(parsed)
}

fn decode_b64(field: &str, value: &str) -> Result<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(value.trim())
        .with_context(|| format!("{field} base64url"))
}

/// Subscribe → AEAD open → session verify → overlay CAS → enqueue for physics.
#[allow(clippy::too_many_arguments)] // wire + shared_scene wiring stays flat at the listener edge
pub fn spawn_listener(
    session: zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    room_aead: host_server::room_aead::SharedRoomAead,
    world_url: String,
    sessions: Arc<Mutex<SessionTable>>,
    http_auth: SharedHostHttpAuth,
    shared_scene: Arc<RwLock<RoomScene>>,
    live_edit: SharedLiveEdit,
    tx: Sender<ReadySpawn>,
    control_rate: Arc<Mutex<SharedControlRate>>,
) -> Result<()> {
    let key = inventory_spawn_key(room_id, wire_cap);
    let room_id = room_id.to_string();
    let subscriber = session
        .declare_subscriber(key.clone())
        .wait()
        .map_err(|e| anyhow!("declare_subscriber inventory/spawn: {e}"))?;

    thread::Builder::new()
        .name("inventory-spawn".into())
        .spawn(move || {
            let _session = session;
            log::info!(
                "subscribed to {key} (x0081 inventory spawn, session sig; shared rate x00b2; overlay CAS)"
            );
            while let Ok(sample) = subscriber.recv() {
                let bytes = sample.payload().to_bytes();
                match process_sample(
                    bytes.as_ref(),
                    &room_aead,
                    &room_id,
                    &world_url,
                    &sessions,
                    &http_auth,
                    &shared_scene,
                    &live_edit,
                    &control_rate,
                ) {
                    Ok(ready) => {
                        let entity_id = ready.entry.entity_id;
                        if tx.send(ready).is_err() {
                            compensate_overlay_spawn_delete(
                                &world_url,
                                &room_id,
                                &http_auth,
                                &shared_scene,
                                &live_edit,
                                None,
                                entity_id,
                            );
                            log::warn!(
                                "inventory spawn inbox closed; overlay compensate DELETE entity_id={entity_id}"
                            );
                        }
                    }
                    Err(err) => log::warn!("inventory spawn rejected: {err:#}"),
                }
            }
        })
        .context("spawn inventory-spawn thread")?;

    Ok(())
}

#[allow(clippy::too_many_arguments)] // HTTP CAS path needs auth + shared_scene beside rate
fn process_sample(
    envelope: &[u8],
    room_aead: &host_server::room_aead::SharedRoomAead,
    room_id: &str,
    world_url: &str,
    sessions: &Arc<Mutex<SessionTable>>,
    http_auth: &SharedHostHttpAuth,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    control_rate: &Arc<Mutex<SharedControlRate>>,
) -> Result<ReadySpawn> {
    wire_aead::check_aead_envelope_bytes(AeadKind::InventorySpawn, envelope.len())
        .map_err(|e| anyhow!("aead envelope: {e}"))?;
    let plain =
        host_server::room_aead::open_shared(room_aead, room_id, AeadKind::InventorySpawn, envelope)
            .map_err(|e| anyhow!("aead open: {e}"))?;
    let parsed = parse_payload(&plain)?;
    let session_pub = decode_b64("session_pub", &parsed.session_pub)?;
    if session_pub.len() != PUBLIC_KEY_LENGTH {
        return Err(anyhow!("session_pub length {}", session_pub.len()));
    }
    let control_sig = decode_b64("control_sig", &parsed.control_sig)?;
    let pose: ControlPose = [
        parsed.x, parsed.y, parsed.z, parsed.qx, parsed.qy, parsed.qz, parsed.qw, parsed.sx,
        parsed.sy, parsed.sz,
    ];
    let blake3 = parsed.blake3.to_ascii_lowercase();
    // x00b5: reject empty/oversized ticket before Dual-auth / rate / seq commit
    // (mirrors edit.rs `spawn_payload_ok`; avoids burning control_seq on bad tickets).
    if parsed.spawn_ticket.is_empty()
        || parsed.spawn_ticket.len() > alchemy_protocol::decode_limits::MAX_JWT_STRING_BYTES
    {
        return Err(anyhow!("spawn_ticket required or too large"));
    }
    control_plane::verify_spawn(
        &session_pub,
        room_id,
        parsed.control_seq,
        &blake3,
        pose,
        &control_sig,
    )
    .map_err(|e| anyhow!("control sig: {e}"))?;

    let auth = http_auth.snapshot()?;
    let owner_sub = shared_scene
        .read()
        .map_err(|_| anyhow!("shared scene RwLock poisoned"))?
        .owner_sub
        .clone();
    {
        let table = sessions
            .lock()
            .map_err(|_| anyhow!("SessionTable poisoned"))?;
        // Dual auth + seq first — unbound / non-owner guest must not reach shared rate.
        table.evaluate_control(
            &session_pub,
            parsed.control_seq,
            &auth.sub,
            owner_sub.as_deref(),
        )?;
    }
    {
        let mut rate = control_rate
            .lock()
            .map_err(|_| anyhow!("SharedControlRate poisoned"))?;
        if !rate.allow() {
            return Err(anyhow!("rate limited"));
        }
    }
    {
        let mut table = sessions
            .lock()
            .map_err(|_| anyhow!("SessionTable poisoned"))?;
        if let Err(err) = table.commit_control(
            &session_pub,
            parsed.control_seq,
            &auth.sub,
            owner_sub.as_deref(),
        ) {
            if let Ok(mut rate) = control_rate.lock() {
                rate.refund();
            }
            return Err(err);
        }
    }

    let (scene, entry) = append_room_scene_entry(
        world_url,
        room_id,
        &auth.token,
        &auth.pop_key,
        shared_scene,
        &blake3,
        &parsed.spawn_ticket,
        parsed.x,
        parsed.y,
        parsed.z,
        parsed.qx,
        parsed.qy,
        parsed.qz,
        parsed.qw,
        parsed.sx,
        parsed.sy,
        parsed.sz,
    )
    .context("world overlay append")?;

    // Register before physics so concurrent despawn uses overlay DELETE, not CanonicalHide.
    {
        let mut led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        led.note_overlay_spawn(entry.entity_id);
    }

    Ok(ReadySpawn {
        entry,
        scene,
        edit_proposal: None,
    })
}
