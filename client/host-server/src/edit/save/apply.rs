//! Packed-CAS Save execution (`apply_save`) and EditCommit error mapping.
//!
//! Guarantees: refuses Save while an `EditDuplicate` is in-flight, installs strictly-newer
//! canonical scene, triggers `force_reseal`, and clears only Save-folded pending IDs.
//! Non-guarantees: HTTP writer authorization (enforced by world-server).

use super::extract::save_patches_from_ledger;
use crate::edit::*;

#[allow(clippy::too_many_arguments)]
pub(in crate::edit) fn apply_save(
    proposal: &EditProposal,
    room_id: &str,
    world_url: &str,
    token: &str,
    pop_key: &SigningKey,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    force_reseal: &AtomicBool,
    snapshot_cache: &Arc<Mutex<alchemy_protocol::RenderFrame>>,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let live_poses: std::collections::HashMap<u32, alchemy_protocol::Entity> = snapshot_cache
        .lock()
        .map_err(|_| anyhow!("snapshot_cache Mutex poisoned"))?
        .upserts
        .iter()
        .map(|e| (e.id, *e))
        .collect();
    let (tip, patches, saved_overlays) = {
        let led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        if led.has_in_flight_duplicates() {
            return Ok((
                Some(reject_commit(proposal, edit_reject::SAVE_CONFLICT, led.tip)),
                None,
            ));
        }
        let scene = shared_scene
            .read()
            .map_err(|_| anyhow!("shared scene RwLock poisoned"))?;
        let overlays: Vec<u32> = led.overlay_entity_ids.iter().copied().collect();
        (
            led.tip,
            save_patches_from_ledger(&led, &scene, &live_poses),
            overlays,
        )
    };
    match save_overlay_to_canonical(world_url, room_id, token, pop_key, shared_scene, &patches) {
        Ok(scene) => {
            if install_shared_scene_if_newer(shared_scene, scene)? {
                force_reseal.store(true, Ordering::SeqCst);
            }
            if let Ok(mut led) = live_edit.lock() {
                led.clear_save_pending_matching(&patches, &saved_overlays);
            }
            Ok((Some(accept_commit(proposal, tip)), None))
        }
        Err(SceneSaveError::Forbidden) => Ok((
            Some(reject_commit(proposal, edit_reject::SAVE_FORBIDDEN, tip)),
            None,
        )),
        Err(SceneSaveError::Conflict) => Ok((
            Some(reject_commit(proposal, edit_reject::SAVE_CONFLICT, tip)),
            None,
        )),
        Err(SceneSaveError::ParentCycle) => {
            Ok((Some(reject_commit(proposal, edit_reject::CYCLE, tip)), None))
        }
        Err(SceneSaveError::InvalidEntry) | Err(SceneSaveError::DuplicateBlake3) => Ok((
            Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
            None,
        )),
        Err(SceneSaveError::Other(_)) => {
            Ok((Some(reject_commit(proposal, edit_reject::WORLD, tip)), None))
        }
    }
}
