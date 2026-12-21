//! Physics-thread `DespawnInbox`, `ReadyDespawn`, and `apply_ready_despawn` (x007b / x0098).

use alchemy_protocol::EditProposal;
use anyhow::{anyhow, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};

use host_server::room_token::{install_shared_scene_if_newer, RoomScene};

/// How live despawn was prepared before physics.
#[derive(Debug, Clone)]
pub enum DespawnPrepare {
    /// Overlay DELETE succeeded; install this composed scene + reseal.
    Overlay { scene: RoomScene },
    /// Canonical row: hide in XPBD / ledger only (no shared_scene / reseal).
    CanonicalHide,
    /// Re-fetched world scene after an overlay DELETE lost the install race (P2-6).
    /// Produced by the resync worker; consumed by HostLoop via [`super::apply_overlay_resync`].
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
    /// Last-writer identity propagated to parent `FormulaRoot` only if despawn commits (s-940).
    pub despawn_author: Option<crate::live_edit::LogicAuthor>,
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
