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
//! reject（edit 経路）した上で world 正本を非同期に再取得して収束させる（P2-6）:
//! `DespawnPrepare::Resync` を受けた物理スレッドが、共有ビュー（世代ガード付き）・
//! Scene Store（`LiveEditLedger`）・XPBD を正本に揃えて reseal する。再取得できないとき
//! （HTTP 失敗・キュー満杯）は、共有ビューが既に行を持たなければ共有ビューを正本として同経路で
//! 収束し、行を持つなら overlay 印を保ったまま諦める（印を外すと次の despawn が CanonicalHide
//! に誤誘導され Save が壊れる）。打ち切りは HostLoop と共有する
//! [`host_server::metrics::OverlayResyncTracker`] に未収束 id として残り、後続の成功
//! install（共有ビュー更新）で物理スレッドが突き合わせて収束／解消する（P2-4）。
//! **打ち切り〜後続 install までのあいだ** world と ManifestSeal(shared) のずれは残りうる。
//! 収束の保証は「再取得できた正本の世代」または「後続 install が共有ビューを進めた世代」に
//! 対してのみ。再取得〜適用のあいだに別 install が進んだ場合は再取得を繰り返し（最大
//! `MAX_RESYNC_ROUNDS` 回）、尽きたら上記の諦め＋追跡。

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
use host_server::metrics::OverlayResyncTracker;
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
    /// Re-fetched world scene after an overlay DELETE lost the install race (P2-6).
    /// Produced by the resync worker; consumed by HostLoop via [`apply_overlay_resync`].
    Resync { world: RoomScene, round: u32 },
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
    let (is_overlay, is_session_dup, is_session_created, defer_overlay_delete) = {
        let led = live_edit
            .lock()
            .map_err(|_| DespawnPrepareError::Other(anyhow!("LiveEditLedger poisoned")))?;
        // x0110: refuse overlay HTTP / canonical Ready when sparse trash would fail
        // after XPBD remove (SceneStore ↔ EpochSheet skew).
        if !led.preflight_live_despawn(entity_id) {
            return Err(DespawnPrepareError::NotPresent);
        }
        let is_ov = led.is_overlay_entity(entity_id);
        let is_dup = led.is_session_duplicate(entity_id);
        let is_created = led.is_session_created(entity_id);
        // S12: if an overlay source still has unsaved live duplicates referencing it,
        // keep it in world-server's overlay until Save (`CanonicalHide` → `despawns`) so
        // `apply_save_duplicates` can verify provenance against pre-despawn `merged_entries`.
        let defer_ov = is_ov && led.has_live_duplicate_from_source(entity_id);
        (is_ov && !defer_ov, is_dup, is_created, defer_ov)
    };

    let compensate_entry = shared_scene
        .read()
        .map_err(|_| DespawnPrepareError::Other(anyhow!("shared scene RwLock poisoned")))?
        .entries
        .iter()
        .find(|e| e.entity_id == entity_id)
        .cloned();

    let effective_present = present || is_session_dup || is_session_created || defer_overlay_delete;
    match despawn_intent(effective_present, is_overlay)? {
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
        DespawnPrepare::Resync { .. } => Err(anyhow!(
            "Resync is not an apply path; use apply_overlay_resync"
        )),
    }
}

/// Max re-fetch rounds per lost overlay despawn (a round = one world GET + one apply).
pub const MAX_RESYNC_ROUNDS: u32 = 3;
/// HTTP attempts for a single round's world GET before the round counts as failed.
const MAX_RESYNC_FETCH_ATTEMPTS: u32 = 3;

/// Verdict of comparing a re-fetched world scene with the shared view (pure).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResyncPlan {
    /// World (or a newer shared generation) no longer lists the id: converge to absent.
    /// `strip_shared_row`: shared is at the *same* generation yet still lists it.
    Absent { strip_shared_row: bool },
    /// World still lists the id: nothing to remove.
    Present,
    /// Shared moved past the fetched generation and still lists the id — the fetch
    /// cannot judge it. Caller re-fetches.
    Superseded,
}

/// Decide after `world` was offered to `install_shared_scene_if_newer`.
///
/// Generation rule: a fetched scene is only authoritative for shared views at **its own
/// revision or older**. A newer shared that still lists the id is not overridden.
pub fn plan_overlay_resync(
    world_revision: u64,
    world_lists: bool,
    shared_revision: u64,
    shared_lists: bool,
) -> ResyncPlan {
    use std::cmp::Ordering as Ord;
    match shared_revision.cmp(&world_revision) {
        Ord::Greater if shared_lists => ResyncPlan::Superseded,
        Ord::Greater => ResyncPlan::Absent {
            strip_shared_row: false,
        },
        Ord::Equal if world_lists => ResyncPlan::Present,
        Ord::Equal => ResyncPlan::Absent {
            strip_shared_row: shared_lists,
        },
        // install_shared_scene_if_newer guarantees shared >= world; treat as retryable.
        Ord::Less => ResyncPlan::Superseded,
    }
}

/// Result of [`apply_overlay_resync`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResyncOutcome {
    /// Shared view / Scene Store / physics now agree the id is gone.
    Removed { physics_removed: bool },
    /// World still lists the id; shared adopted the fetched generation when newer.
    StillListed,
    /// Fetched generation too old to judge; caller should re-fetch.
    Superseded,
}

/// Judge and (when same-generation) strip under **one** write lock, so a concurrent install
/// cannot slip between the generation check and the row removal.
fn settle_shared_view(
    shared_scene: &Arc<RwLock<RoomScene>>,
    world_revision: u64,
    world_lists: bool,
    entity_id: u32,
) -> Result<(ResyncPlan, bool)> {
    let mut guard = shared_scene
        .write()
        .map_err(|_| anyhow!("shared scene RwLock poisoned"))?;
    let shared_lists = guard.entries.iter().any(|e| e.entity_id == entity_id);
    let plan = plan_overlay_resync(world_revision, world_lists, guard.revision, shared_lists);
    let mut stripped = false;
    if matches!(
        plan,
        ResyncPlan::Absent {
            strip_shared_row: true
        }
    ) {
        guard.entries.retain(|e| e.entity_id != entity_id);
        stripped = true;
    }
    Ok((plan, stripped))
}

/// Converge shared view → Scene Store → physics onto a re-fetched world scene (no HTTP).
///
/// Runs on the physics thread after a lost overlay-despawn install race. Order:
/// install (strictly newer) → atomic judge+strip of the shared row → ledger forget →
/// XPBD remove → reseal. The ledger never records a Save `pending_despawns` projection
/// (the world already lacks the id), even when the overlay mark was lost meanwhile.
///
/// Non-guarantee: after the shared lock is released a later install may re-list the id
/// (e.g. id reuse); that is a new generation and is handled by its own path.
pub fn apply_overlay_resync(
    world: RoomScene,
    entity_id: u32,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    force_reseal: &AtomicBool,
    remove_mesh: impl FnOnce(u32) -> bool,
) -> Result<ResyncOutcome> {
    let world_revision = world.revision;
    let world_lists = world.entries.iter().any(|e| e.entity_id == entity_id);
    let installed = install_shared_scene_if_newer(shared_scene, world)?;
    let (plan, stripped) =
        settle_shared_view(shared_scene, world_revision, world_lists, entity_id)?;
    // Any change to the shared view must reach the seal, whatever the verdict.
    if installed || stripped {
        force_reseal.store(true, Ordering::SeqCst);
    }
    match plan {
        ResyncPlan::Superseded => Ok(ResyncOutcome::Superseded),
        ResyncPlan::Present => Ok(ResyncOutcome::StillListed),
        ResyncPlan::Absent { .. } => {
            live_edit
                .lock()
                .map_err(|_| anyhow!("LiveEditLedger poisoned"))?
                .forget_world_absent_entity(entity_id);
            Ok(ResyncOutcome::Removed {
                physics_removed: remove_mesh(entity_id),
            })
        }
    }
}

/// What to do after a [`ResyncOutcome::Superseded`] at `round`: re-fetch at the returned
/// round, or `None` to abandon (bounded by [`MAX_RESYNC_ROUNDS`]).
#[must_use]
pub fn next_resync_round(round: u32) -> Option<u32> {
    let next = round.saturating_add(1);
    (next < MAX_RESYNC_ROUNDS).then_some(next)
}

/// Last resort when the world scene cannot be re-fetched / judged and the shared view still
/// lists the id. The overlay mark is kept on purpose — clearing it while shared lists the id
/// would route the next despawn to `CanonicalHide` and poison Save with a non-canonical
/// `pending_despawns` entry (same rule as
/// [`crate::inventory_spawn::should_clear_overlay_after_compensate`]). The abandon is recorded
/// on `tracker` (with the shared revision at abandon) so a **later** install that advances the
/// shared view can reconcile (P2-4); skew may remain until that reconcile or an explicit
/// resync converge.
pub fn abandon_overlay_resync(
    entity_id: u32,
    reason: &str,
    shared_revision: u64,
    tracker: &OverlayResyncTracker,
) {
    tracker.note_abandon(entity_id, shared_revision);
    log::warn!(
        "overlay despawn resync abandoned entity_id={entity_id} shared_rev={shared_revision} ({reason}); overlay mark kept; outstanding={} until later install reconcile",
        tracker.outstanding_len()
    );
}

/// After a later shared-view install (physics tick with outstanding abandons): settle each
/// abandoned id only when shared `revision` moved past the abandon snapshot.
///
/// - Newer shared lacks the id → same converge as [`apply_overlay_resync`] Absent + clear.
/// - Newer shared still lists the id → clear outstanding only (row reaffirmed; mark stays).
/// - Same or older revision → leave outstanding (avoid clearing on the abandon tick itself).
///
/// Returns how many outstanding ids were cleared this call.
pub fn reconcile_abandoned_overlay_resync(
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    force_reseal: &AtomicBool,
    tracker: &OverlayResyncTracker,
    mut remove_mesh: impl FnMut(u32) -> bool,
) -> usize {
    let entries = tracker.outstanding_entries();
    if entries.is_empty() {
        return 0;
    }
    let mut cleared = 0usize;
    for (entity_id, abandoned_at) in entries {
        // Judge under a **write** lock (same reason as `settle_shared_view`): a concurrent
        // install must not slip between the generation/listed check and the decision.
        let decision = match shared_scene.write() {
            Ok(guard) => {
                let shared_revision = guard.revision;
                if shared_revision <= abandoned_at {
                    None
                } else if guard.entries.iter().any(|e| e.entity_id == entity_id) {
                    Some((shared_revision, true))
                } else {
                    Some((shared_revision, false))
                }
            }
            Err(_) => {
                log::error!(
                    "overlay resync reconcile aborted: shared scene RwLock poisoned entity_id={entity_id}"
                );
                continue;
            }
        };
        let Some((shared_revision, listed)) = decision else {
            continue;
        };
        if listed {
            if tracker.note_reconcile(entity_id) {
                cleared += 1;
                log::info!(
                    "overlay despawn resync reconciled entity_id={entity_id} (shared rev {shared_revision} > {abandoned_at} still lists; abandon cleared)"
                );
            }
            continue;
        }
        // Lock released: same non-guarantee as `apply_overlay_resync` (a later install may
        // re-list the id before forget/XPBD; that is a new generation on its own path).
        match live_edit.lock() {
            Ok(mut led) => led.forget_world_absent_entity(entity_id),
            Err(_) => {
                log::error!(
                    "overlay resync reconcile aborted: LiveEditLedger poisoned entity_id={entity_id}"
                );
                continue;
            }
        }
        let physics_removed = remove_mesh(entity_id);
        force_reseal.store(true, Ordering::SeqCst);
        if tracker.note_reconcile(entity_id) {
            cleared += 1;
            log::info!(
                "overlay despawn resync reconciled entity_id={entity_id} (shared rev {shared_revision} > {abandoned_at} absent; physics_removed={physics_removed})"
            );
        }
    }
    cleared
}

/// Snapshot of the shared view when it **already lacks** the id (unit tests only; production
/// uses the single-lock path in [`fallback_to_shared_view`]).
#[cfg(test)]
fn shared_view_if_absent(
    shared_scene: &Arc<RwLock<RoomScene>>,
    entity_id: u32,
) -> Option<RoomScene> {
    let guard = shared_scene.read().ok()?;
    (!guard.entries.iter().any(|e| e.entity_id == entity_id)).then(|| guard.clone())
}

/// World re-fetch impossible: converge Scene Store / XPBD on the shared view if it already
/// lacks the id (physics thread, same [`DespawnPrepare::Resync`] path), else abandon.
fn fallback_to_shared_view(
    shared_scene: &Arc<RwLock<RoomScene>>,
    tx: &Sender<ReadyDespawn>,
    entity_id: u32,
    round: u32,
    reason: &str,
    tracker: &Arc<OverlayResyncTracker>,
) {
    // One read: listed vs absent and the revision must come from the same snapshot, or a
    // concurrent install that drops the id between checks can pin `abandoned_at` to the new
    // revision and stall reconcile forever (P2-4).
    let snapshot = match shared_scene.read() {
        Ok(g) => {
            let revision = g.revision;
            let listed = g.entries.iter().any(|e| e.entity_id == entity_id);
            if listed {
                Err(revision)
            } else {
                Ok((g.clone(), revision))
            }
        }
        Err(_) => {
            abandon_overlay_resync(entity_id, "shared scene poisoned", 0, tracker);
            return;
        }
    };
    match snapshot {
        Ok((world, revision)) => {
            let ready = ReadyDespawn {
                entity_id,
                // Keep the caller's round: if shared re-lists the id before the physics thread
                // applies this, Superseded still has the remaining re-fetch rounds.
                prepare: DespawnPrepare::Resync { world, round },
                edit_proposal: None,
                compensate_entry: None,
            };
            if tx.send(ready).is_err() {
                // Absent at observation: use revision-1 so the next physics tick can settle
                // without waiting for another install bump.
                abandon_overlay_resync(
                    entity_id,
                    "despawn inbox closed",
                    revision.saturating_sub(1),
                    tracker,
                );
            } else {
                log::warn!(
                    "overlay despawn resync entity_id={entity_id} ({reason}); converging on shared view that already lacks the id"
                );
            }
        }
        Err(revision) => abandon_overlay_resync(entity_id, reason, revision, tracker),
    }
}

struct ResyncJob {
    world_url: String,
    room_id: String,
    http_auth: SharedHostHttpAuth,
    shared_scene: Arc<RwLock<RoomScene>>,
    tx: Sender<ReadyDespawn>,
    entity_id: u32,
    round: u32,
    overlay_resync: Arc<OverlayResyncTracker>,
}

/// Cap burst memory if many lost-race despawns queue at once.
const RESYNC_QUEUE_CAP: usize = 32;

fn resync_tx() -> &'static mpsc::SyncSender<ResyncJob> {
    use std::sync::OnceLock;
    static TX: OnceLock<mpsc::SyncSender<ResyncJob>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<ResyncJob>(RESYNC_QUEUE_CAP);
        thread::Builder::new()
            .name("overlay-despawn-resync".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    run_resync_job(job);
                }
            })
            .expect("spawn overlay-despawn-resync worker");
        tx
    })
}

fn fetch_world_scene(job: &ResyncJob) -> Result<RoomScene> {
    let mut last_err = anyhow!("no fetch attempt");
    for attempt in 1..=MAX_RESYNC_FETCH_ATTEMPTS {
        let auth = match job.http_auth.snapshot() {
            Ok(a) => a,
            Err(e) => {
                last_err = e.context("http_auth snapshot");
                break;
            }
        };
        match host_server::room_token::fetch_room_scene(
            &job.world_url,
            &job.room_id,
            &auth.token,
            &auth.pop_key,
        ) {
            Ok(scene) => return Ok(scene),
            Err(e) => {
                last_err = e;
                if attempt < MAX_RESYNC_FETCH_ATTEMPTS {
                    thread::sleep(std::time::Duration::from_millis(u64::from(attempt) * 50));
                }
            }
        }
    }
    Err(last_err)
}

fn run_resync_job(job: ResyncJob) {
    let entity_id = job.entity_id;
    match fetch_world_scene(&job) {
        Ok(world) => {
            let ready = ReadyDespawn {
                entity_id,
                prepare: DespawnPrepare::Resync {
                    world,
                    round: job.round,
                },
                edit_proposal: None,
                compensate_entry: None,
            };
            if job.tx.send(ready).is_err() {
                let rev = job
                    .shared_scene
                    .read()
                    .map(|g| g.revision)
                    .unwrap_or(0)
                    .saturating_sub(1);
                abandon_overlay_resync(entity_id, "despawn inbox closed", rev, &job.overlay_resync);
            }
        }
        Err(err) => fallback_to_shared_view(
            &job.shared_scene,
            &job.tx,
            entity_id,
            job.round,
            &format!("world scene fetch failed: {err:#}"),
            &job.overlay_resync,
        ),
    }
}

/// Queue a world re-fetch for a lost overlay-despawn race (off the physics thread).
///
/// `round` is 0 for the first request; callers pass [`next_resync_round`] after
/// [`ResyncOutcome::Superseded`] and stop when it returns `None`.
#[allow(clippy::too_many_arguments)] // job fields + tracker Arc; keep call sites flat
pub fn enqueue_overlay_despawn_resync(
    world_url: String,
    room_id: String,
    http_auth: SharedHostHttpAuth,
    shared_scene: Arc<RwLock<RoomScene>>,
    tx: Sender<ReadyDespawn>,
    entity_id: u32,
    round: u32,
    overlay_resync: Arc<OverlayResyncTracker>,
) {
    let job = ResyncJob {
        world_url,
        room_id,
        http_auth,
        shared_scene: Arc::clone(&shared_scene),
        tx: tx.clone(),
        entity_id,
        round,
        overlay_resync: Arc::clone(&overlay_resync),
    };
    match resync_tx().try_send(job) {
        Ok(()) => {}
        Err(mpsc::TrySendError::Full(_)) => fallback_to_shared_view(
            &shared_scene,
            &tx,
            entity_id,
            round,
            "resync queue full",
            &overlay_resync,
        ),
        Err(mpsc::TrySendError::Disconnected(_)) => fallback_to_shared_view(
            &shared_scene,
            &tx,
            entity_id,
            round,
            "resync queue closed",
            &overlay_resync,
        ),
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
            components: vec![],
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

    fn mesh_entry(entity_id: u32) -> alchemy_protocol::SceneEntry {
        alchemy_protocol::SceneEntry {
            entity_id,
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
        }
    }

    fn scene_with(revision: u64, ids: &[u32]) -> RoomScene {
        RoomScene {
            revision,
            entries: ids.iter().map(|&id| mesh_entry(id)).collect(),
            locomotion: None,
            owner_sub: None,
            components: vec![],
        }
    }

    /// Ledger with `id` as a live overlay entity (Scene Store row + overlay mark).
    fn ledger_with_overlay(id: u32) -> crate::live_edit::SharedLiveEdit {
        let live = crate::live_edit::new_shared_live_edit();
        {
            let mut led = live.lock().unwrap();
            assert!(led.note_spawn_with_parent(id, 0, 0, [1.0; 4], String::new()));
            led.note_overlay_spawn(id);
        }
        live
    }

    #[test]
    fn plan_overlay_resync_generation_table() {
        use ResyncPlan::*;
        // world newer/equal and lacks id
        assert_eq!(
            plan_overlay_resync(7, false, 7, true),
            Absent {
                strip_shared_row: true
            }
        );
        assert_eq!(
            plan_overlay_resync(7, false, 7, false),
            Absent {
                strip_shared_row: false
            }
        );
        // world lists id at same generation
        assert_eq!(plan_overlay_resync(7, true, 7, true), Present);
        // shared moved on: lacks → absent (never strip a newer view); lists → cannot judge
        assert_eq!(
            plan_overlay_resync(7, true, 9, false),
            Absent {
                strip_shared_row: false
            }
        );
        assert_eq!(plan_overlay_resync(7, false, 9, true), Superseded);
        // impossible after install, but must not converge on it
        assert_eq!(plan_overlay_resync(9, false, 7, true), Superseded);
    }

    #[test]
    fn resync_after_lost_install_race_converges_scene_store_physics_and_shared() {
        // Race (P2-6): world DELETE committed at rev 6 (no id 100), but shared already sits
        // at rev 6 *with* 100 (another install won the same generation).
        let shared = Arc::new(RwLock::new(scene_with(6, &[100, 200])));
        let live = ledger_with_overlay(100);
        let force = AtomicBool::new(false);

        let ready = ReadyDespawn {
            entity_id: 100,
            prepare: DespawnPrepare::Overlay {
                scene: scene_with(6, &[200]),
            },
            edit_proposal: None,
            compensate_entry: None,
        };
        let mut removed_during_apply = false;
        let out = apply_ready_despawn(ready, &shared, &force, |_| {
            removed_during_apply = true;
            true
        })
        .unwrap();
        // Reject: nothing was converged by the apply path itself.
        assert!(!out.scene_applied && out.overlay_removed);
        assert!(!removed_during_apply);
        assert!(shared
            .read()
            .unwrap()
            .entries
            .iter()
            .any(|e| e.entity_id == 100));
        assert!(live.lock().unwrap().is_overlay_entity(100));

        // Resync with the re-fetched canonical scene.
        let mut physics_removed_ids = Vec::new();
        let outcome =
            apply_overlay_resync(scene_with(6, &[200]), 100, &shared, &live, &force, |id| {
                physics_removed_ids.push(id);
                true
            })
            .unwrap();
        assert_eq!(
            outcome,
            ResyncOutcome::Removed {
                physics_removed: true
            }
        );
        // shared view
        let ids: Vec<u32> = shared
            .read()
            .unwrap()
            .entries
            .iter()
            .map(|e| e.entity_id)
            .collect();
        assert_eq!(ids, vec![200]);
        assert_eq!(shared.read().unwrap().revision, 6);
        // Scene Store: hard-removed (SessionRecycled), no Save despawn projection
        {
            let led = live.lock().unwrap();
            assert!(!led.contains_entity(100));
            assert!(!led.is_overlay_entity(100));
            assert!(!led.pending_despawns.contains(&100));
        }
        // physics
        assert_eq!(physics_removed_ids, vec![100]);
        assert!(force.load(Ordering::SeqCst), "seal must be refreshed");
    }

    #[test]
    fn resync_installs_newer_world_and_removes() {
        let shared = Arc::new(RwLock::new(scene_with(5, &[100])));
        let live = ledger_with_overlay(100);
        let force = AtomicBool::new(false);
        let outcome =
            apply_overlay_resync(scene_with(8, &[]), 100, &shared, &live, &force, |_| true)
                .unwrap();
        assert!(matches!(outcome, ResyncOutcome::Removed { .. }));
        assert_eq!(shared.read().unwrap().revision, 8);
        assert!(shared.read().unwrap().entries.is_empty());
        assert!(!live.lock().unwrap().contains_entity(100));
        assert!(force.load(Ordering::SeqCst));
    }

    #[test]
    fn resync_does_not_override_newer_shared_that_still_lists_id() {
        let shared = Arc::new(RwLock::new(scene_with(9, &[100])));
        let live = ledger_with_overlay(100);
        let force = AtomicBool::new(false);
        let mut called = false;
        let outcome = apply_overlay_resync(scene_with(6, &[]), 100, &shared, &live, &force, |_| {
            called = true;
            true
        })
        .unwrap();
        assert_eq!(outcome, ResyncOutcome::Superseded);
        assert!(!called);
        assert_eq!(shared.read().unwrap().entries.len(), 1);
        assert_eq!(shared.read().unwrap().revision, 9);
        let led = live.lock().unwrap();
        assert!(led.contains_entity(100) && led.is_overlay_entity(100));
        assert!(!force.load(Ordering::SeqCst));
    }

    #[test]
    fn resync_newer_shared_without_id_still_converges_ledger_and_physics() {
        let shared = Arc::new(RwLock::new(scene_with(9, &[200])));
        let live = ledger_with_overlay(100);
        let force = AtomicBool::new(false);
        let mut called = false;
        let outcome =
            apply_overlay_resync(scene_with(6, &[100]), 100, &shared, &live, &force, |_| {
                called = true;
                true
            })
            .unwrap();
        assert!(matches!(outcome, ResyncOutcome::Removed { .. }));
        assert!(called);
        assert_eq!(shared.read().unwrap().revision, 9, "newer shared untouched");
        assert!(!live.lock().unwrap().contains_entity(100));
    }

    #[test]
    fn resync_keeps_state_when_world_still_lists_id() {
        let shared = Arc::new(RwLock::new(scene_with(6, &[100])));
        let live = ledger_with_overlay(100);
        let force = AtomicBool::new(false);
        let mut called = false;
        let outcome =
            apply_overlay_resync(scene_with(6, &[100]), 100, &shared, &live, &force, |_| {
                called = true;
                true
            })
            .unwrap();
        assert_eq!(outcome, ResyncOutcome::StillListed);
        assert!(!called);
        assert_eq!(shared.read().unwrap().entries.len(), 1);
        let led = live.lock().unwrap();
        assert!(led.contains_entity(100) && led.is_overlay_entity(100));
        assert!(!force.load(Ordering::SeqCst));
    }

    #[test]
    fn settle_shared_view_strips_only_same_generation_rows() {
        // same generation, row still listed → stripped atomically with the verdict
        let shared = Arc::new(RwLock::new(scene_with(7, &[100, 200])));
        let (plan, stripped) = settle_shared_view(&shared, 7, false, 100).unwrap();
        assert_eq!(
            plan,
            ResyncPlan::Absent {
                strip_shared_row: true
            }
        );
        assert!(stripped);
        assert_eq!(shared.read().unwrap().entries.len(), 1);

        // newer shared still listing the id is never stripped
        let shared = Arc::new(RwLock::new(scene_with(9, &[100])));
        let (plan, stripped) = settle_shared_view(&shared, 7, false, 100).unwrap();
        assert_eq!(plan, ResyncPlan::Superseded);
        assert!(!stripped);
        assert_eq!(shared.read().unwrap().entries.len(), 1);
    }

    #[test]
    fn resync_present_after_install_requests_reseal() {
        // install advances shared (rev 8) and the world still lists the id: nothing is removed,
        // but the install itself changed the shared view, so the seal must be refreshed.
        let shared = Arc::new(RwLock::new(scene_with(5, &[100])));
        let live = ledger_with_overlay(100);
        let force = AtomicBool::new(false);
        let outcome =
            apply_overlay_resync(scene_with(8, &[100]), 100, &shared, &live, &force, |_| true)
                .unwrap();
        assert_eq!(outcome, ResyncOutcome::StillListed);
        assert_eq!(shared.read().unwrap().revision, 8);
        assert!(force.load(Ordering::SeqCst));
    }

    #[test]
    fn resync_never_projects_save_despawn_even_if_overlay_mark_was_lost() {
        let shared = Arc::new(RwLock::new(scene_with(6, &[100])));
        let live = ledger_with_overlay(100);
        // Concurrent Save / compensate dropped the mark; the row is still in the store.
        live.lock().unwrap().clear_overlay_entity(100);
        let force = AtomicBool::new(false);
        let outcome =
            apply_overlay_resync(scene_with(6, &[]), 100, &shared, &live, &force, |_| true)
                .unwrap();
        assert!(matches!(outcome, ResyncOutcome::Removed { .. }));
        let led = live.lock().unwrap();
        assert!(!led.contains_entity(100));
        assert!(
            !led.pending_despawns.contains(&100),
            "world lacks the id: Save must not be asked to delete it"
        );
        assert!(shared.read().unwrap().entries.is_empty());
    }

    #[test]
    fn next_resync_round_is_bounded() {
        assert_eq!(next_resync_round(0), Some(1));
        assert_eq!(
            next_resync_round(MAX_RESYNC_ROUNDS - 2),
            Some(MAX_RESYNC_ROUNDS - 1)
        );
        assert_eq!(next_resync_round(MAX_RESYNC_ROUNDS - 1), None);
        assert_eq!(next_resync_round(u32::MAX), None);
    }
    #[test]
    fn apply_ready_despawn_rejects_resync_prepare() {
        let shared = Arc::new(RwLock::new(empty_scene(1)));
        let force = AtomicBool::new(false);
        let ready = ReadyDespawn {
            entity_id: 1,
            prepare: DespawnPrepare::Resync {
                world: empty_scene(2),
                round: 0,
            },
            edit_proposal: None,
            compensate_entry: None,
        };
        assert!(apply_ready_despawn(ready, &shared, &force, |_| true).is_err());
    }

    #[test]
    fn shared_view_fallback_only_when_shared_lacks_id() {
        let listed = Arc::new(RwLock::new(scene_with(6, &[100])));
        assert!(shared_view_if_absent(&listed, 100).is_none());

        let absent = Arc::new(RwLock::new(scene_with(8, &[200])));
        let snap = shared_view_if_absent(&absent, 100).expect("absent in shared");
        assert_eq!(snap.revision, 8);

        // The fallback Ready converges ledger + physics via the normal Resync apply.
        let live = ledger_with_overlay(100);
        let force = AtomicBool::new(false);
        let mut removed = false;
        let out = apply_overlay_resync(snap, 100, &absent, &live, &force, |_| {
            removed = true;
            true
        })
        .unwrap();
        assert!(matches!(out, ResyncOutcome::Removed { .. }));
        assert!(removed);
        let led = live.lock().unwrap();
        assert!(!led.contains_entity(100) && !led.pending_despawns.contains(&100));
    }

    #[test]
    fn fallback_sends_resync_only_when_shared_lacks_id() {
        let (tx, rx) = mpsc::channel();
        let tracker = OverlayResyncTracker::new_shared();
        let listed = Arc::new(RwLock::new(scene_with(6, &[100])));
        fallback_to_shared_view(&listed, &tx, 100, 1, "test", &tracker);
        assert!(
            rx.try_recv().is_err(),
            "shared still lists: keep mark, no converge"
        );
        assert!(tracker.outstanding_ids().contains(&100));

        let absent = Arc::new(RwLock::new(scene_with(8, &[200])));
        let tracker2 = OverlayResyncTracker::new_shared();
        fallback_to_shared_view(&absent, &tx, 100, 1, "test", &tracker2);
        let ready = rx.try_recv().expect("resync queued");
        assert!(matches!(
            ready.prepare,
            DespawnPrepare::Resync { round: 1, .. }
        ));
        assert!(tracker2.outstanding_ids().is_empty());
    }
    #[test]
    fn resync_job_fetch_failure_falls_back_to_shared_view_with_round() {
        // Loopback server that drops every connection: fast deterministic failure on all
        // bounded retries, no external network and no reliance on a closed port.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        // Detached on purpose: never block the test if fewer attempts are made.
        thread::spawn(move || {
            for _ in 0..MAX_RESYNC_FETCH_ATTEMPTS {
                let _ = listener.accept();
            }
        });
        let shared = Arc::new(RwLock::new(scene_with(8, &[200])));
        let (tx, rx) = mpsc::channel();
        run_resync_job(ResyncJob {
            world_url: format!("http://{addr}"),
            room_id: "room".into(),
            http_auth: SharedHostHttpAuth::new(
                "tok".into(),
                alchemy_protocol::wire_crypto::generate_signing_key(),
                "sub".into(),
            ),
            shared_scene: Arc::clone(&shared),
            tx,
            entity_id: 100,
            round: 2,
            overlay_resync: OverlayResyncTracker::new_shared(),
        });
        let ready = rx.try_recv().expect("fallback Resync from shared view");
        assert!(matches!(
            ready.prepare,
            DespawnPrepare::Resync { round: 2, ref world } if world.revision == 8
        ));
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
            components: vec![],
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
