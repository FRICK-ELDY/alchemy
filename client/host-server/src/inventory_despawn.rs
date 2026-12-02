//! Inventory scene despawn control plane (x007b / x0081 / x0098 / #305).
//!
//! Guarantees: Zenoh `…/inventory/despawn` is **Room AEAD**; session Ed25519 + SessionTable
//! Dual auth (**`role=host` ∧ `sub` == host Token sub** **or** **`sub` == `owner_sub`**);
//! **overlay-sourced** ids use host Token + PoP + packed CAS `DELETE …/overlay/entries/:id`
//! then physics install + reseal; **canonical-sourced** ids are physics-hidden only until
//! explicit Save (`pending_despawns`) — shared composed / ManifestSeal are not mutated live.
//! Order: evaluate → rate → commit seq → live-despawn preflight → (overlay DELETE |
//! canonical Ready). Preflight (x0110) rejects before overlay HTTP / XPBD when
//! [`crate::live_edit::LiveEditLedger::note_live_despawn`] would return `Failed`.
//!
//! Non-guarantees: Invite / arbitrary-guest ACL; put-back coupling; Intent path;
//! **HTTP failure after `control_seq` commit** (seq stays advanced); evaluate→rate→commit
//! のあいだの host→guest 降格で rate のみ消費；`owner_sub` 未取得時の owner 経路;
//! overlay DELETE 成功後に shared install が stale で entity が共有面に残る場合、HostLoop は
//! `clear_overlay_entity`＋reject し **world と ManifestSeal(shared) のずれは次の成功 install
//! まで残りうる**.

use alchemy_protocol::control_plane;
use alchemy_protocol::inventory_despawn_key;
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::wire_crypto::PUBLIC_KEY_LENGTH;
use alchemy_protocol::EditProposal;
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
    delete_room_scene_entry, install_shared_scene_if_newer, RoomScene, SharedHostHttpAuth,
};
use host_server::session::SessionTable;

/// How live despawn was prepared before physics.
#[derive(Debug, Clone)]
pub enum DespawnPrepare {
    /// Overlay DELETE succeeded; install this composed scene + reseal.
    Overlay { scene: RoomScene },
    /// Canonical row: hide in XPBD / ledger only (no shared_scene / reseal).
    CanonicalHide,
}

/// Ready for physics: overlay install path or canonical hide.
/// `edit_proposal`: `Some` when from `…/edit` — tip/Commit deferred until apply-ok.
/// `compensate_entry`: snapshot **before** overlay DELETE / hide (x0110). Used when
/// [`crate::live_edit::NoteLiveDespawn::Failed`] must restore XPBD after shared no
/// longer lists the id.
#[derive(Debug, Clone)]
pub struct ReadyDespawn {
    pub entity_id: u32,
    pub prepare: DespawnPrepare,
    pub edit_proposal: Option<EditProposal>,
    pub compensate_entry: Option<alchemy_protocol::SceneEntry>,
}

#[derive(Debug, Deserialize)]
struct DespawnPayloadJson {
    session_pub: String,
    control_seq: u64,
    control_sig: String,
    entity_id: u32,
}

/// Physics drains at most one ready despawn per tick (no HTTP on the sim thread).
pub struct DespawnInbox {
    rx: Mutex<Receiver<ReadyDespawn>>,
}

impl DespawnInbox {
    /// Shared channel for inventory despawn + `…/edit` (x00b2 dual-subscribe).
    pub fn pair() -> (Sender<ReadyDespawn>, Self) {
        let (tx, rx) = mpsc::channel();
        (tx, Self { rx: Mutex::new(rx) })
    }

    pub fn try_recv(&self) -> Option<ReadyDespawn> {
        self.rx.lock().ok()?.try_recv().ok()
    }

    /// Closed inbox for HostLoop unit tests (x0099); `try_recv` always returns `None`.
    #[cfg(test)]
    pub fn empty_for_test() -> Self {
        let (_tx, rx) = mpsc::channel();
        Self { rx: Mutex::new(rx) }
    }
}

fn parse_payload(bytes: &[u8]) -> Result<DespawnPayloadJson> {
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

/// Why [`prepare_despawn`] failed (edit lane maps to PAYLOAD vs WORLD).
#[derive(Debug)]
pub enum DespawnPrepareError {
    /// entity_id missing from host shared composed scene.
    NotPresent,
    Other(anyhow::Error),
}

impl std::fmt::Display for DespawnPrepareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotPresent => write!(f, "entity_id not in live scene"),
            Self::Other(err) => write!(f, "{err:#}"),
        }
    }
}

impl std::error::Error for DespawnPrepareError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Other(err) => Some(err.as_ref()),
            Self::NotPresent => None,
        }
    }
}

/// Branch before HTTP: overlay CAS ids may despawn before shared install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DespawnIntent {
    OverlayDelete,
    CanonicalHide,
}

/// `is_overlay` wins over shared presence (CAS→physics gap).
pub fn despawn_intent(
    present_in_shared: bool,
    is_overlay: bool,
) -> std::result::Result<DespawnIntent, DespawnPrepareError> {
    if is_overlay {
        Ok(DespawnIntent::OverlayDelete)
    } else if present_in_shared {
        Ok(DespawnIntent::CanonicalHide)
    } else {
        Err(DespawnPrepareError::NotPresent)
    }
}

/// Shared by inventory listener and `…/edit` despawn (overlay vs canonical).
pub fn prepare_despawn(
    entity_id: u32,
    room_id: &str,
    world_url: &str,
    token: &str,
    pop_key: &alchemy_protocol::wire_crypto::SigningKey,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
) -> std::result::Result<ReadyDespawn, DespawnPrepareError> {
    let present = shared_scene
        .read()
        .map_err(|_| DespawnPrepareError::Other(anyhow!("shared scene RwLock poisoned")))?
        .entries
        .iter()
        .any(|e| e.entity_id == entity_id);
    let is_overlay = {
        let led = live_edit
            .lock()
            .map_err(|_| DespawnPrepareError::Other(anyhow!("LiveEditLedger poisoned")))?;
        // x0110: refuse overlay HTTP / canonical Ready when sparse trash would fail
        // after XPBD remove (SceneStore ↔ EpochSheet skew).
        if !led.preflight_live_despawn(entity_id) {
            return Err(DespawnPrepareError::NotPresent);
        }
        led.is_overlay_entity(entity_id)
    };

    let compensate_entry = shared_scene
        .read()
        .map_err(|_| DespawnPrepareError::Other(anyhow!("shared scene RwLock poisoned")))?
        .entries
        .iter()
        .find(|e| e.entity_id == entity_id)
        .cloned();

    match despawn_intent(present, is_overlay)? {
        DespawnIntent::OverlayDelete => {
            // Presence not required — CAS success may precede install.
            // Snapshot first — after DELETE shared / install no longer carry the row
            // for Failed-path XPBD restore (x0110).
            let scene = delete_room_scene_entry(
                world_url,
                room_id,
                token,
                pop_key,
                shared_scene,
                entity_id,
            )
            .map_err(|e| DespawnPrepareError::Other(e.context("world overlay delete")))?;
            Ok(ReadyDespawn {
                entity_id,
                prepare: DespawnPrepare::Overlay { scene },
                edit_proposal: None,
                compensate_entry,
            })
        }
        DespawnIntent::CanonicalHide => Ok(ReadyDespawn {
            entity_id,
            prepare: DespawnPrepare::CanonicalHide,
            edit_proposal: None,
            compensate_entry,
        }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplyOutcome {
    pub entity_id: u32,
    /// Overlay: install succeeded. Canonical: always true when prepare reached physics.
    pub scene_applied: bool,
    /// False when scene path ok but XPBD/sim could not remove the mesh row.
    pub physics_ok: bool,
    /// True when this despawn removed an overlay row (Save `despawns` not needed).
    pub overlay_removed: bool,
}

/// Apply a ready despawn on the physics thread (no HTTP).
pub fn apply_ready_despawn(
    ready: ReadyDespawn,
    shared_scene: &Arc<RwLock<RoomScene>>,
    force_reseal: &AtomicBool,
    remove_mesh: impl FnOnce(u32) -> bool,
) -> Result<ApplyOutcome> {
    let entity_id = ready.entity_id;
    match ready.prepare {
        DespawnPrepare::Overlay { scene } => {
            let scene_applied = install_shared_scene_if_newer(shared_scene, scene)?;
            if !scene_applied {
                // World DELETE already committed at prepare. If shared is already newer
                // without this id, HostLoop should still XPBD-remove + SessionRecycle.
                // Non-guarantee: if shared still lists the id after a lost race, reject.
                return Ok(ApplyOutcome {
                    entity_id,
                    scene_applied: false,
                    physics_ok: false,
                    overlay_removed: true,
                });
            }
            force_reseal.store(true, Ordering::SeqCst);
            let physics_ok = remove_mesh(entity_id);
            Ok(ApplyOutcome {
                entity_id,
                scene_applied: true,
                physics_ok,
                overlay_removed: true,
            })
        }
        DespawnPrepare::CanonicalHide => {
            // HostLoop applies sparse-first then calls remove_mesh itself (x0110).
            // This arm remains for unit tests / direct callers — prefer HostLoop order.
            let physics_ok = remove_mesh(entity_id);
            Ok(ApplyOutcome {
                entity_id,
                scene_applied: true,
                physics_ok,
                overlay_removed: false,
            })
        }
    }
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
        }
    }

    #[test]
    fn parse_rejects_legacy_room_token_payload() {
        let legacy = br#"{"room_token":"tok","entity_id":100}"#;
        assert!(parse_payload(legacy).is_err());
        assert!(parse_payload(br#"{"entity_id":1}"#).is_err());
    }

    #[test]
    fn apply_overlay_despawn_installs_and_reseals() {
        let shared = Arc::new(RwLock::new(empty_scene(5)));
        let force = AtomicBool::new(false);
        let ready = ReadyDespawn {
            entity_id: 100,
            prepare: DespawnPrepare::Overlay {
                scene: empty_scene(6),
            },
            edit_proposal: None,
            compensate_entry: None,
        };
        let mut physics_called = false;
        let out = apply_ready_despawn(ready, &shared, &force, |_id| {
            physics_called = true;
            false
        })
        .unwrap();
        assert!(out.scene_applied);
        assert!(!out.physics_ok);
        assert!(out.overlay_removed);
        assert!(physics_called);
        assert!(force.load(Ordering::SeqCst));
        assert_eq!(shared.read().unwrap().revision, 6);
    }

    #[test]
    fn apply_canonical_hide_skips_reseal_and_scene() {
        let mut scene = empty_scene(5);
        scene.entries.push(alchemy_protocol::SceneEntry {
            entity_id: 100,
            blake3: "aa".repeat(32),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            half_extent: 0.0,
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
        let shared = Arc::new(RwLock::new(scene));
        let force = AtomicBool::new(false);
        let ready = ReadyDespawn {
            entity_id: 100,
            prepare: DespawnPrepare::CanonicalHide,
            edit_proposal: None,
            compensate_entry: None,
        };
        let out = apply_ready_despawn(ready, &shared, &force, |_| true).unwrap();
        assert!(out.scene_applied);
        assert!(out.physics_ok);
        assert!(!out.overlay_removed);
        assert!(!force.load(Ordering::SeqCst));
        assert_eq!(shared.read().unwrap().entries.len(), 1);
        assert_eq!(shared.read().unwrap().revision, 5);
    }

    #[test]
    fn apply_overlay_despawn_skips_stale_revision() {
        let shared = Arc::new(RwLock::new(empty_scene(5)));
        let force = AtomicBool::new(false);
        let ready = ReadyDespawn {
            entity_id: 100,
            prepare: DespawnPrepare::Overlay {
                scene: empty_scene(4),
            },
            edit_proposal: None,
            compensate_entry: None,
        };
        let mut physics_called = false;
        let out = apply_ready_despawn(ready, &shared, &force, |_id| {
            physics_called = true;
            true
        })
        .unwrap();
        assert!(!out.scene_applied);
        assert!(!out.physics_ok);
        assert!(!physics_called);
        assert!(!force.load(Ordering::SeqCst));
    }

    #[test]
    fn despawn_intent_overlay_without_shared_presence() {
        assert_eq!(
            despawn_intent(false, true).unwrap(),
            DespawnIntent::OverlayDelete
        );
        assert_eq!(
            despawn_intent(true, true).unwrap(),
            DespawnIntent::OverlayDelete
        );
        assert_eq!(
            despawn_intent(true, false).unwrap(),
            DespawnIntent::CanonicalHide
        );
        assert!(matches!(
            despawn_intent(false, false),
            Err(DespawnPrepareError::NotPresent)
        ));
    }

    #[test]
    fn prepare_despawn_preflight_rejects_absent_sparse_before_side_effects() {
        use crate::live_edit::new_shared_live_edit;
        use std::sync::RwLock;

        let shared = Arc::new(RwLock::new(RoomScene {
            revision: 1,
            entries: vec![alchemy_protocol::SceneEntry {
                entity_id: 42,
                blake3: "aa".repeat(32),
                x: 0.0,
                y: 0.0,
                z: 0.0,
                half_extent: 0.0,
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
            }],
            locomotion: None,
            owner_sub: None,
        }));
        let live = new_shared_live_edit();
        // Present in shared but not seeded into SceneStore → preflight fails (x0110).
        let err = prepare_despawn(
            42,
            "room",
            "http://127.0.0.1:9",
            "tok",
            &alchemy_protocol::wire_crypto::generate_signing_key(),
            &shared,
            &live,
        )
        .expect_err("must reject before overlay HTTP / Ready");
        assert!(matches!(err, DespawnPrepareError::NotPresent));
        assert_eq!(shared.read().unwrap().entries.len(), 1);
    }
}
