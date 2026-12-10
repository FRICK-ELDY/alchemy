//! Inventory take-out spawn control plane (x006d / x0081 / x0098 / x00b5 / #305).
//!
//! Guarantees: Zenoh `…/inventory/spawn` is **Room AEAD** (`AeadKind::InventorySpawn`);
//! after open, session Ed25519 + SessionTable Dual auth (**`role=host` ∧ `sub` == host Token
//! sub** **or** **`sub` == `owner_sub`** from shared scene); world HTTP append uses **host**
//! Token, PoP, SpawnTicket, and **packed scene revision CAS** against **`…/overlay/entries`**
//! (session_overlay — dormant で破棄; canonical は明示 Save). Physics installs the composed
//! scene + reseal (ManifestSeal と一致). Tip/Commit for `…/edit` deferred until physics-ok.
//! Order: evaluate → rate → commit seq → overlay CAS → Ready (unbound / non-owner guest
//! cannot burn shared rate).
//!
//! Non-guarantees: Invite / arbitrary-guest ACL; put-back; Intent path;
//! distributed TX / **HTTP failure after `control_seq` commit** (seq stays advanced);
//! evaluate→rate→commit のあいだに host→guest 降格が挟まると **rate だけ消費して commit 失敗**
//! しうる；`owner_sub` 未取得時の owner 経路; XPBD / inbox 失敗後の overlay 補償 DELETE の完了保証
//! （best-effort；DELETE 後も shared に entity が残れば `is_overlay` を保持し後続 despawn で
//! 再 DELETE 可能だが、再 GET／強制同期の自動回復はしない；補償キュー満杯時はジョブ破棄）.

use alchemy_protocol::control_plane::{self, ControlPose};
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::wire_crypto::PUBLIC_KEY_LENGTH;
use alchemy_protocol::{inventory_spawn_key, EditProposal, SceneEntry};
use anyhow::{anyhow, Context, Result};
use base64::Engine;
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use zenoh::Wait;

use crate::control_rate::SharedControlRate;
use crate::live_edit::SharedLiveEdit;
use host_server::room_token::{
    append_room_scene_entry, delete_room_scene_entry, install_shared_scene_if_newer, RoomScene,
    SharedHostHttpAuth,
};
use host_server::session::SessionTable;

/// Ready for physics: world already appended; apply XPBD + install composed scene + reseal.
/// `edit_proposal`: `Some` when from `…/edit` — tip/Commit deferred until physics-ok.
#[derive(Debug, Clone)]
pub struct ReadySpawn {
    pub entry: SceneEntry,
    pub scene: RoomScene,
    pub edit_proposal: Option<EditProposal>,
}

#[derive(Debug, Deserialize)]
struct SpawnPayloadJson {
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

/// Physics drains at most one ready spawn per tick (no HTTP on the sim thread).
pub struct SpawnInbox {
    rx: Mutex<Receiver<ReadySpawn>>,
}

impl SpawnInbox {
    /// Shared channel for inventory spawn + `…/edit` (x00b2 dual-subscribe).
    pub fn pair() -> (Sender<ReadySpawn>, Self) {
        let (tx, rx) = mpsc::channel();
        (tx, Self { rx: Mutex::new(rx) })
    }

    pub fn try_recv(&self) -> Option<ReadySpawn> {
        self.rx.lock().ok()?.try_recv().ok()
    }

    /// Closed inbox for HostLoop unit tests (x0099); `try_recv` always returns `None`.
    #[cfg(test)]
    pub fn empty_for_test() -> Self {
        let (_tx, rx) = mpsc::channel();
        Self { rx: Mutex::new(rx) }
    }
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

fn parse_payload(bytes: &[u8]) -> Result<SpawnPayloadJson> {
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

/// After compensate DELETE: clear overlay membership only once shared no longer lists the id
/// (avoids present=true ∧ is_overlay=false → CanonicalHide race).
pub fn should_clear_overlay_after_compensate(still_in_shared: bool) -> bool {
    !still_in_shared
}

/// HostLoop stale-Ready follow-up (newer install may already include the entity).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleSpawnFollowup {
    PhysicsOnly,
    CompensateDelete,
}

pub fn stale_spawn_followup(present_in_shared: bool) -> StaleSpawnFollowup {
    if present_in_shared {
        StaleSpawnFollowup::PhysicsOnly
    } else {
        StaleSpawnFollowup::CompensateDelete
    }
}

fn shared_has_entity(shared_scene: &Arc<RwLock<RoomScene>>, entity_id: u32) -> bool {
    shared_scene
        .read()
        .map(|s| s.entries.iter().any(|e| e.entity_id == entity_id))
        .unwrap_or(true)
}

/// Best-effort overlay DELETE after CAS success when physics / inbox cannot take the Ready.
/// Keeps `overlay_entity_ids` until shared no longer lists the entity.
pub fn compensate_overlay_spawn_delete(
    world_url: &str,
    room_id: &str,
    http_auth: &SharedHostHttpAuth,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    force_reseal: Option<&AtomicBool>,
    entity_id: u32,
) {
    let Ok(auth) = http_auth.snapshot() else {
        log::warn!(
            "overlay spawn compensate DELETE skipped entity_id={entity_id} (http_auth snapshot failed)"
        );
        return;
    };
    match delete_room_scene_entry(
        world_url,
        room_id,
        &auth.token,
        &auth.pop_key,
        shared_scene,
        entity_id,
    ) {
        Ok(scene) => {
            match install_shared_scene_if_newer(shared_scene, scene) {
                Ok(true) => {
                    if let Some(flag) = force_reseal {
                        flag.store(true, Ordering::SeqCst);
                    }
                }
                Ok(false) => log::warn!(
                    "overlay spawn compensate DELETE entity_id={entity_id}: install not newer"
                ),
                Err(err) => log::warn!(
                    "overlay spawn compensate DELETE entity_id={entity_id}: install failed: {err:#}"
                ),
            }
            // Clear only after shared is consistent (install may have been stale but already absent).
            if should_clear_overlay_after_compensate(shared_has_entity(shared_scene, entity_id)) {
                if let Ok(mut led) = live_edit.lock() {
                    led.clear_overlay_entity(entity_id);
                }
            } else {
                log::warn!(
                    "overlay spawn compensate DELETE entity_id={entity_id}: kept is_overlay (still in shared)"
                );
            }
        }
        Err(err) => {
            log::warn!("overlay spawn compensate DELETE failed entity_id={entity_id}: {err:#}")
        }
    }
}

struct CompensateJob {
    world_url: String,
    room_id: String,
    http_auth: SharedHostHttpAuth,
    shared_scene: Arc<RwLock<RoomScene>>,
    live_edit: SharedLiveEdit,
    force_reseal: Option<Arc<AtomicBool>>,
    entity_id: u32,
}

/// Cap burst memory when many XPBD/inbox failures enqueue compensate jobs.
const COMPENSATE_QUEUE_CAP: usize = 64;

fn compensate_tx() -> &'static mpsc::SyncSender<CompensateJob> {
    use std::sync::OnceLock;
    static TX: OnceLock<mpsc::SyncSender<CompensateJob>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<CompensateJob>(COMPENSATE_QUEUE_CAP);
        thread::Builder::new()
            .name("overlay-spawn-compensate".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    compensate_overlay_spawn_delete(
                        &job.world_url,
                        &job.room_id,
                        &job.http_auth,
                        &job.shared_scene,
                        &job.live_edit,
                        job.force_reseal.as_deref(),
                        job.entity_id,
                    );
                }
            })
            .expect("spawn overlay-spawn-compensate worker");
        tx
    })
}

/// Queue compensate DELETE on a single bounded worker (no per-failure thread storm).
pub fn enqueue_compensate_overlay_spawn_delete(
    world_url: String,
    room_id: String,
    http_auth: SharedHostHttpAuth,
    shared_scene: Arc<RwLock<RoomScene>>,
    live_edit: SharedLiveEdit,
    force_reseal: Option<Arc<AtomicBool>>,
    entity_id: u32,
) {
    let job = CompensateJob {
        world_url,
        room_id,
        http_auth,
        shared_scene,
        live_edit,
        force_reseal,
        entity_id,
    };
    match compensate_tx().try_send(job) {
        Ok(()) => {}
        Err(mpsc::TrySendError::Full(_)) => log::error!(
            "overlay spawn compensate queue full (cap={COMPENSATE_QUEUE_CAP}); entity_id={entity_id} may orphan in overlay"
        ),
        Err(mpsc::TrySendError::Disconnected(_)) => log::error!(
            "overlay spawn compensate queue closed; entity_id={entity_id} may orphan in overlay"
        ),
    }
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

/// Outcome of applying a ready spawn on the physics thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplyOutcome {
    pub entity_id: u32,
    /// False when `ready.scene.revision` was not strictly newer than shared (stale race).
    pub scene_applied: bool,
    /// False when Manifest/PlaceRead path succeeded but XPBD/sim refused the collider.
    pub physics_ok: bool,
}

/// Apply a ready spawn on the physics thread (no HTTP on the happy path).
pub fn apply_ready_spawn(
    ready: ReadySpawn,
    shared_scene: &Arc<RwLock<RoomScene>>,
    force_reseal: &AtomicBool,
    spawn_mesh: impl FnOnce(&SceneEntry) -> bool,
) -> Result<ApplyOutcome> {
    let entity_id = ready.entry.entity_id;
    let entry = ready.entry.clone();
    let scene_applied = install_shared_scene_if_newer(shared_scene, ready.scene)?;
    if !scene_applied {
        return Ok(ApplyOutcome {
            entity_id,
            scene_applied: false,
            physics_ok: false,
        });
    }
    force_reseal.store(true, Ordering::SeqCst);
    let physics_ok = spawn_mesh(&entry);
    Ok(ApplyOutcome {
        entity_id,
        scene_applied: true,
        physics_ok,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_scene(revision: u64) -> RoomScene {
        RoomScene {
            revision,
            entries: vec![],
            locomotion: None,
            owner_sub: None,
            components: vec![],
        }
    }

    #[test]
    fn parse_rejects_legacy_room_token_payload() {
        let legacy = br#"{"room_token":"t","blake3":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;
        assert!(parse_payload(legacy).is_err());
    }

    #[test]
    fn parse_rejects_bad_blake3_and_non_positive_scale() {
        let good_b3 = "a".repeat(64);
        let short_b3 = br#"{"session_pub":"x","control_seq":1,"control_sig":"y","blake3":"abcd"}"#;
        assert!(parse_payload(short_b3).is_err());
        let bad_scale = format!(
            r#"{{"session_pub":"x","control_seq":1,"control_sig":"y","blake3":"{good_b3}","sx":0.0}}"#
        );
        assert!(parse_payload(bad_scale.as_bytes()).is_err());
        let ok = format!(
            r#"{{"session_pub":"x","control_seq":1,"control_sig":"y","blake3":"{good_b3}","spawn_ticket":"t.jwt"}}"#
        );
        assert!(parse_payload(ok.as_bytes()).is_ok());
        let missing_ticket = format!(
            r#"{{"session_pub":"x","control_seq":1,"control_sig":"y","blake3":"{good_b3}"}}"#
        );
        // Deserializes; apply path rejects empty spawn_ticket before Dual-auth / rate / seq.
        assert!(parse_payload(missing_ticket.as_bytes()).is_ok());
    }

    #[test]
    fn apply_ready_spawn_monotonic() {
        let shared = Arc::new(RwLock::new(empty_scene(5)));
        let force = AtomicBool::new(false);
        let ready = ReadySpawn {
            entry: SceneEntry {
                entity_id: 9,
                blake3: "aa".repeat(32),
                x: 0.0,
                y: 0.0,
                z: 0.0,
                half_extent: 0.5,
                flags: 0,
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
                qx: 0.0,
                qy: 0.0,
                qz: 0.0,
                qw: 1.0,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
                parent_entity_id: 0,
            },
            scene: empty_scene(4),
            edit_proposal: None,
        };
        let out = apply_ready_spawn(ready, &shared, &force, |_| true).unwrap();
        assert!(!out.scene_applied);
        assert!(!force.load(Ordering::SeqCst));
    }

    #[test]
    fn apply_ready_spawn_installs_newer_revision() {
        let shared = Arc::new(RwLock::new(empty_scene(5)));
        let force = AtomicBool::new(false);
        let mut newer = empty_scene(6);
        newer.entries.push(SceneEntry {
            entity_id: 9,
            blake3: "aa".repeat(32),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            half_extent: 0.5,
            flags: 0,
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            parent_entity_id: 0,
        });
        let entry = newer.entries[0].clone();
        let ready = ReadySpawn {
            entry,
            scene: newer,
            edit_proposal: None,
        };
        let out = apply_ready_spawn(ready, &shared, &force, |_| true).unwrap();
        assert!(out.scene_applied);
        assert!(out.physics_ok);
        assert!(force.load(Ordering::SeqCst));
        assert_eq!(shared.read().unwrap().revision, 6);
        assert_eq!(shared.read().unwrap().entries.len(), 1);
    }

    #[test]
    fn stale_spawn_followup_and_clear_overlay_gate() {
        assert_eq!(stale_spawn_followup(true), StaleSpawnFollowup::PhysicsOnly);
        assert_eq!(
            stale_spawn_followup(false),
            StaleSpawnFollowup::CompensateDelete
        );
        assert!(should_clear_overlay_after_compensate(false));
        assert!(!should_clear_overlay_after_compensate(true));
    }
}
