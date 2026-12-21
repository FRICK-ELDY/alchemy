//! Live despawn preparation: preflight check and overlay DELETE vs canonical hide split (x0110 / S12).

use anyhow::anyhow;
use std::sync::{Arc, RwLock};

use super::apply::{DespawnPrepare, ReadyDespawn};
use crate::live_edit::SharedLiveEdit;
use host_server::room_token::{delete_room_scene_entry, RoomScene};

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
                despawn_author: None,
            })
        }
        DespawnIntent::CanonicalHide => Ok(ReadyDespawn {
            entity_id,
            prepare: DespawnPrepare::CanonicalHide,
            edit_proposal: None,
            compensate_entry,
            despawn_author: None,
        }),
    }
}
