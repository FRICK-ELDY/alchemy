//! Startup session wiring: LiveEditLedger seeding, edit/inventory listeners, and initial
//! Presence / Manifest publish + credential worker spawn.
//!
//! Guarantees: seeds `LiveEditLedger` from `shared_scene`, wires spawn/despawn/edit listeners,
//! publishes initial signed/AEAD Presence + sealed SceneManifest, and starts the background
//! credential worker.
//! Non-guarantees: physics boot resume, queryables, or main tick loop.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::{sign_presence, SigningKey};
use alchemy_protocol::{
    LocomotionConfig, LocomotionMode, Message, PresenceState, RenderFrame, DEFAULT_MOVE_SPEED,
    PROTOCOL_PIN,
};
use anyhow::{Context, Result};
use host_server::{room_aead, room_token, session};
use room_token::{
    earliest_hard_expire, earliest_hard_expire_wall, ensure_sealed_manifest,
    spawn_credential_worker, AuthBrokerInbox, CredentialWorkerConfig, HostCredentialChain,
    HostPublishSnapshot, ManifestSealCache, RoomScene, RoomTokenVerifier, SharedHostHttpAuth,
};
use session::SessionTable;
use zenoh::Wait;

use crate::control_rate;
use crate::edit;
use crate::inventory_despawn;
use crate::inventory_spawn;
use crate::kick_evict;
use crate::live_edit;
use crate::sim::LocoMode;

pub(crate) fn seed_live_edit_ledger(
    live_edit: &live_edit::SharedLiveEdit,
    shared_scene: &Arc<RwLock<RoomScene>>,
    host_generation: u64,
    host_signing_key: &SigningKey,
) -> Result<()> {
    if let Ok(mut led) = live_edit.lock() {
        led.configure_host_chain(host_generation, host_signing_key.clone());
    }
    let scene = shared_scene
        .read()
        .map_err(|_| anyhow::anyhow!("shared scene RwLock poisoned"))?;
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow::anyhow!("LiveEditLedger poisoned"))?;
    // Skipped ids stay out of the ledger → later live Reparent/SetField gets NOT_FOUND.
    for e in &scene.entries {
        if !led.note_spawn_entry(e) {
            log::warn!(
                "LiveEditLedger seed skipped entity_id={} parent={} (live edit will NOT_FOUND)",
                e.entity_id,
                e.parent_entity_id
            );
        } else if let Some(meta) = scene.entry_meta.get(&e.entity_id) {
            led.seed_entry_meta(e.entity_id, meta);
        }
    }
    led.seed_components(&scene.components);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_scene_edit_listeners(
    session: &zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    room_aead: &room_aead::SharedRoomAead,
    world_url: &str,
    sessions: &Arc<Mutex<SessionTable>>,
    presence: &Arc<Mutex<crate::presence::PresenceIntents>>,
    http_auth: &SharedHostHttpAuth,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &live_edit::SharedLiveEdit,
    spawn_tx: std::sync::mpsc::Sender<inventory_spawn::ReadySpawn>,
    despawn_tx: std::sync::mpsc::Sender<inventory_despawn::ReadyDespawn>,
    live_tx: std::sync::mpsc::Sender<live_edit::ReadyLiveEdit>,
    host_signing_key: &SigningKey,
    force_reseal: &Arc<AtomicBool>,
    snapshot_cache: &Arc<Mutex<RenderFrame>>,
) -> Result<()> {
    let control_rate = control_rate::SharedControlRate::new_shared();
    inventory_spawn::spawn_listener(
        session.clone(),
        room_id,
        wire_cap,
        Arc::clone(room_aead),
        world_url.to_string(),
        Arc::clone(sessions),
        http_auth.clone(),
        Arc::clone(shared_scene),
        Arc::clone(live_edit),
        spawn_tx.clone(),
        Arc::clone(&control_rate),
    )
    .context("inventory spawn listener")?;
    inventory_despawn::despawn_listener(
        session.clone(),
        room_id,
        wire_cap,
        Arc::clone(room_aead),
        world_url.to_string(),
        Arc::clone(sessions),
        http_auth.clone(),
        Arc::clone(shared_scene),
        Arc::clone(live_edit),
        despawn_tx.clone(),
        Arc::clone(&control_rate),
    )
    .context("inventory despawn listener")?;
    edit::edit_listener(
        session.clone(),
        room_id,
        wire_cap,
        Arc::clone(room_aead),
        world_url.to_string(),
        Arc::clone(sessions),
        Arc::clone(presence),
        http_auth.clone(),
        Arc::clone(shared_scene),
        Arc::clone(live_edit),
        spawn_tx,
        despawn_tx,
        live_tx,
        host_signing_key.clone(),
        control_rate,
        Arc::clone(force_reseal),
        Arc::clone(snapshot_cache),
    )
    .context("edit lane listener")?;
    Ok(())
}

pub(crate) struct InitialPublishResult {
    pub publish_snapshot: Arc<RwLock<HostPublishSnapshot>>,
    pub manifest_bytes: Vec<u8>,
    pub manifest_revision: u64,
    pub manifest_epoch: u64,
    pub last_manifest: Instant,
    pub last_presence: Instant,
    pub last_presence_rev: u64,
    pub loco_mode: LocoMode,
    pub move_speed: f32,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn publish_initial_state_and_spawn_creds(
    manifest_pub: &zenoh::pubsub::Publisher<'_>,
    presence_pub: &zenoh::pubsub::Publisher<'_>,
    room_id: &str,
    auth_url: &str,
    world_url: &str,
    host_pub: &[u8],
    host_signing_key: &SigningKey,
    room_scene: &RoomScene,
    shared_scene: Arc<RwLock<RoomScene>>,
    force_reseal: Arc<AtomicBool>,
    room_aead: room_aead::SharedRoomAead,
    creds: HostCredentialChain,
    verifier: Arc<RoomTokenVerifier>,
    auth_broker: AuthBrokerInbox,
    kick_handles: kick_evict::KickEvictHandles,
) -> Result<InitialPublishResult> {
    let mut empty_presence = PresenceState {
        revision: 0,
        assignments: vec![],
        protocol_pin: PROTOCOL_PIN.to_string(),
        host_sig: vec![],
        host_generation: creds.host_generation,
    };
    sign_presence(host_signing_key, &mut empty_presence);
    let empty_presence_env = room_aead::seal_shared(
        &room_aead,
        room_id,
        AeadKind::Presence,
        &empty_presence.encode_to_vec(),
    )
    .context("AEAD seal initial presence")?;
    presence_pub
        .put(empty_presence_env)
        .wait()
        .map_err(|e| anyhow::anyhow!("presence publish failed: {e}"))?;
    log::info!(
        "published PresenceState revision=0 assignments=0 generation={} (signed)",
        creds.host_generation
    );
    let last_presence_rev = 0u64;
    let last_presence = Instant::now();

    let mut seal_cache = ManifestSealCache::empty();
    let manifest = ensure_sealed_manifest(
        room_id,
        room_scene,
        host_pub,
        &creds,
        world_url,
        &mut seal_cache,
    )
    .context("initial ManifestSeal")?;
    let loco = manifest.locomotion.unwrap_or(LocomotionConfig {
        mode: LocomotionMode::Noclip.into(),
        move_speed: DEFAULT_MOVE_SPEED,
    });
    let loco_mode = LocoMode::from_proto(loco.mode);
    let move_speed = if loco.move_speed > 0.0 {
        loco.move_speed
    } else {
        DEFAULT_MOVE_SPEED
    };

    let hard_expire =
        earliest_hard_expire(&[creds.hard_expire_at(), Some(seal_cache.hard_expire_at)]);
    let hard_expire_wall = earliest_hard_expire_wall(&[
        creds.hard_expire_wall_at(),
        Some(seal_cache.hard_expire_wall_at),
    ]);
    let publish_snapshot = Arc::new(RwLock::new(HostPublishSnapshot::from_sealed(
        &manifest,
        hard_expire,
        hard_expire_wall,
        0,
    )));
    spawn_credential_worker(
        Arc::clone(&publish_snapshot),
        creds,
        seal_cache,
        verifier,
        CredentialWorkerConfig {
            auth_url: auth_url.to_string(),
            world_url: world_url.to_string(),
            room_id: room_id.to_string(),
            host_pub: host_pub.to_vec(),
            scene: shared_scene,
            force_reseal,
            room_aead: Arc::clone(&room_aead),
            auth_broker,
            force_key_sync: Arc::clone(&kick_handles.force_key_sync),
            on_epoch_probe: {
                let kick = kick_handles;
                Some(Arc::new(move |_epoch, denied| {
                    // Evict newly denied; Token refresh (when epoch advanced) is already
                    // planned in this same worker iteration — do not force_key_sync here.
                    let _ = kick.apply_denied_subs(&denied);
                }))
            },
        },
    );
    log::info!("credential worker spawned (HTTP refresh off physics thread)");

    let manifest_bytes = manifest.encode_to_vec();
    let manifest_revision = manifest.revision;
    let manifest_epoch = 0u64;
    let initial_manifest_env =
        room_aead::seal_shared(&room_aead, room_id, AeadKind::Manifest, &manifest_bytes)
            .context("AEAD seal initial manifest")?;
    manifest_pub
        .put(initial_manifest_env)
        .wait()
        .map_err(|e| anyhow::anyhow!("manifest publish failed: {e}"))?;
    log::info!(
        "published SceneManifest revision={} entries={} loco={:?} speed={move_speed} (attested+sealed)",
        manifest_revision,
        manifest.entries.len(),
        loco_mode
    );
    let last_manifest = Instant::now();

    Ok(InitialPublishResult {
        publish_snapshot,
        manifest_bytes,
        manifest_revision,
        manifest_epoch,
        last_manifest,
        last_presence,
        last_presence_rev,
        loco_mode,
        move_speed,
    })
}
