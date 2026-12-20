//! Best-effort overlay DELETE compensation worker and stale-spawn follow-up (x00b5 / #305).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, RwLock};
use std::thread;

use crate::live_edit::SharedLiveEdit;
use host_server::room_token::{
    delete_room_scene_entry, install_shared_scene_if_newer, RoomScene, SharedHostHttpAuth,
};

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
