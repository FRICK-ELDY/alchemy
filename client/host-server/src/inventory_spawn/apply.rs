//! Physics-thread `SpawnInbox`, `ReadySpawn`, and `apply_ready_spawn` (x006d / x0081 / x0098).

use alchemy_protocol::{EditProposal, SceneEntry};
use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};

use host_server::room_token::{install_shared_scene_if_newer, RoomScene};

/// Ready for physics: world already appended; apply XPBD + install composed scene + reseal.
/// `edit_proposal`: `Some` when from `…/edit` — tip/Commit deferred until physics-ok.
#[derive(Debug, Clone)]
pub struct ReadySpawn {
    pub entry: SceneEntry,
    pub scene: RoomScene,
    pub edit_proposal: Option<EditProposal>,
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
