//! Lost-race overlay despawn resync: world re-fetch worker, generation-guarded convergence,
//! and later-install reconcile (P2-4 / P2-6).

use anyhow::{anyhow, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, RwLock};
use std::thread;

use super::apply::{DespawnPrepare, ReadyDespawn};
use crate::live_edit::SharedLiveEdit;
use host_server::metrics::OverlayResyncTracker;
use host_server::room_token::{install_shared_scene_if_newer, RoomScene, SharedHostHttpAuth};

/// Max re-fetch rounds per lost overlay despawn (a round = one world GET + one apply).
pub const MAX_RESYNC_ROUNDS: u32 = 3;
/// HTTP attempts for a single round's world GET before the round counts as failed.
pub(super) const MAX_RESYNC_FETCH_ATTEMPTS: u32 = 3;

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
pub(super) fn settle_shared_view(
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
pub(super) fn shared_view_if_absent(
    shared_scene: &Arc<RwLock<RoomScene>>,
    entity_id: u32,
) -> Option<RoomScene> {
    let guard = shared_scene.read().ok()?;
    (!guard.entries.iter().any(|e| e.entity_id == entity_id)).then(|| guard.clone())
}

/// World re-fetch impossible: converge Scene Store / XPBD on the shared view if it already
/// lacks the id (physics thread, same [`DespawnPrepare::Resync`] path), else abandon.
pub(super) fn fallback_to_shared_view(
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
                despawn_author: None,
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

pub(super) struct ResyncJob {
    pub(super) world_url: String,
    pub(super) room_id: String,
    pub(super) http_auth: SharedHostHttpAuth,
    pub(super) shared_scene: Arc<RwLock<RoomScene>>,
    pub(super) tx: Sender<ReadyDespawn>,
    pub(super) entity_id: u32,
    pub(super) round: u32,
    pub(super) overlay_resync: Arc<OverlayResyncTracker>,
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

pub(super) fn run_resync_job(job: ResyncJob) {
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
                despawn_author: None,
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
