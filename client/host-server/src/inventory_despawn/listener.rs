//! Zenoh subscriber, AEAD open, session Dual auth, rate gate, and despawn dispatch (x0081).

use alchemy_protocol::control_plane;
use alchemy_protocol::inventory_despawn_key;
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::wire_crypto::PUBLIC_KEY_LENGTH;
use anyhow::{anyhow, Context, Result};
use base64::Engine;
use serde::Deserialize;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use zenoh::Wait;

use super::apply::ReadyDespawn;
use super::prepare::prepare_despawn;
use crate::control_rate::SharedControlRate;
use crate::live_edit::SharedLiveEdit;
use host_server::room_token::{RoomScene, SharedHostHttpAuth};
use host_server::session::SessionTable;

#[derive(Debug, Deserialize)]
pub(super) struct DespawnPayloadJson {
    session_pub: String,
    control_seq: u64,
    control_sig: String,
    entity_id: u32,
}

pub(super) fn parse_payload(bytes: &[u8]) -> Result<DespawnPayloadJson> {
    let parsed: DespawnPayloadJson = serde_json::from_slice(bytes).context("despawn JSON")?;
    if parsed.session_pub.trim().is_empty() || parsed.control_sig.trim().is_empty() {
        return Err(anyhow!("missing session_pub/control_sig"));
    }
    Ok(parsed)
}

fn decode_b64(field: &str, value: &str) -> Result<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(value.trim())
        .with_context(|| format!("{field} base64url"))
}

/// Subscribe → AEAD open → session verify → overlay DELETE or canonical Ready → enqueue.
#[allow(clippy::too_many_arguments)] // wire + shared_scene wiring stays flat at the listener edge
pub fn despawn_listener(
    session: zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    room_aead: host_server::room_aead::SharedRoomAead,
    world_url: String,
    sessions: Arc<Mutex<SessionTable>>,
    http_auth: SharedHostHttpAuth,
    shared_scene: Arc<RwLock<RoomScene>>,
    live_edit: SharedLiveEdit,
    tx: Sender<ReadyDespawn>,
    control_rate: Arc<Mutex<SharedControlRate>>,
) -> Result<()> {
    let key = inventory_despawn_key(room_id, wire_cap);
    let room_id = room_id.to_string();
    let subscriber = session
        .declare_subscriber(key.clone())
        .wait()
        .map_err(|e| anyhow!("declare_subscriber inventory/despawn: {e}"))?;

    thread::Builder::new()
        .name("inventory-despawn".into())
        .spawn(move || {
            let _session = session;
            log::info!(
                "subscribed to {key} (x0081 inventory despawn, session sig; shared rate x00b2; overlay/canonical split)"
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
                        let _ = tx.send(ready);
                    }
                    Err(err) => log::warn!("inventory despawn rejected: {err:#}"),
                }
            }
        })
        .context("spawn inventory-despawn thread")?;

    Ok(())
}

#[allow(clippy::too_many_arguments)] // HTTP CAS path needs auth + ledger beside rate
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
) -> Result<ReadyDespawn> {
    wire_aead::check_aead_envelope_bytes(AeadKind::InventoryDespawn, envelope.len())
        .map_err(|e| anyhow!("aead envelope: {e}"))?;
    let plain = host_server::room_aead::open_shared(
        room_aead,
        room_id,
        AeadKind::InventoryDespawn,
        envelope,
    )
    .map_err(|e| anyhow!("aead open: {e}"))?;
    let parsed = parse_payload(&plain)?;
    let session_pub = decode_b64("session_pub", &parsed.session_pub)?;
    if session_pub.len() != PUBLIC_KEY_LENGTH {
        return Err(anyhow!("session_pub length {}", session_pub.len()));
    }
    let control_sig = decode_b64("control_sig", &parsed.control_sig)?;
    control_plane::verify_despawn(
        &session_pub,
        room_id,
        parsed.control_seq,
        parsed.entity_id,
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

    prepare_despawn(
        parsed.entity_id,
        room_id,
        world_url,
        &auth.token,
        &auth.pop_key,
        shared_scene,
        live_edit,
    )
    .map_err(|e| anyhow!("{e}"))
}
