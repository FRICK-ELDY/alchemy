//! Device-agnostic Dev Tool equip & tip-selection state machine (s-701).
//!
//! Guarantees:
//! - Deterministic state transitions for equip/unequip, live `DevTool` entity binding, tip-hit
//!   selection (ignoring the Dev Tool entity itself), and Open Inspector target resolution
//!   (`Some(entity_id)` when selected, `None` for Root fallback when unselected).
//! - Clears stale selection, tool entity binding, or expired/abandoned `spawn_pending` latch
//!   when the corresponding entity leaves `SceneStore`, when the room resets, or after
//!   [`DEV_TOOL_SPAWN_PENDING_TIMEOUT`].
//!
//! Non-guarantees:
//! - Raycasting or GPU rendering (callers supply world hit entity IDs and dispatch Zenoh spawns).

use std::time::{Duration, Instant};

use alchemy_shared_sim::SceneStore;

use super::prefab::find_live_dev_tool_entity;

/// Fail-safe expiry for an in-flight `EditSpawnPrefab` (`DevTool`) RTT so a host reject,
/// packet drop, or room change cannot soft-lock future equip spawns (s-701).
pub const DEV_TOOL_SPAWN_PENDING_TIMEOUT: Duration = Duration::from_secs(10);

/// Result of toggling Dev Tool equip state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevToolToggleOutcome {
    /// Unequipped the Dev Tool (selection cleared).
    Unequipped,
    /// Equipped and bound to an existing live `DevTool` entity in `SceneStore`.
    EquippedExisting(u32),
    /// Equipped in a Live room where no `DevTool` entity exists yet; caller should spawn one.
    EquippedNeedsSpawn,
    /// Equipped locally (offline / view-only / spawn already in flight).
    EquippedLocal,
}

/// Outcome of a tip-hit primary selection attempt while Dev Tool is equipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevToolTipSelectResult {
    /// Ignored because the Dev Tool is not equipped.
    NotEquipped,
    /// Ignored because the ray hit the Dev Tool's own collider.
    IgnoredSelf,
    /// Selected a world entity.
    Selected(u32),
    /// Cleared selection (empty space hit → Open Inspector targets Root).
    ClearedToRoot,
}

/// Pure state machine for Dev Tool equip, live entity binding, and tip selection (s-701).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DevToolState {
    equipped: bool,
    tool_entity_id: Option<u32>,
    spawn_pending_since: Option<Instant>,
    selected_entity_id: Option<u32>,
}

impl DevToolState {
    /// Create a new unequipped Dev Tool state machine.
    pub fn new() -> Self {
        Self::default()
    }

    /// True while the Dev Tool is equipped.
    #[inline]
    pub fn is_equipped(&self) -> bool {
        self.equipped
    }

    /// Bound live `DevTool` entity ID in `SceneStore`, if any.
    #[cfg(test)]
    #[inline]
    pub fn tool_entity_id(&self) -> Option<u32> {
        self.tool_entity_id
    }

    /// Resolve the target entity for Open Inspector (`Some(eid)` when selected, `None` for Root).
    #[inline]
    pub fn inspector_target(&self) -> Option<u32> {
        if self.equipped {
            self.selected_entity_id
        } else {
            None
        }
    }

    /// Toggle Dev Tool equip state using `Instant::now()`.
    pub fn toggle_equip(
        &mut self,
        scene: &SceneStore,
        can_spawn_live: bool,
    ) -> DevToolToggleOutcome {
        self.toggle_equip_at(scene, can_spawn_live, Instant::now())
    }

    /// Toggle Dev Tool equip state at explicit `now` (deterministic timeout testing).
    ///
    /// When equipping in a Live room with edit permission (`can_spawn_live == true`):
    /// - Reuses an existing live `DevTool` entity if one is present in `scene`.
    /// - Otherwise latches `spawn_pending_since` (expiring after [`DEV_TOOL_SPAWN_PENDING_TIMEOUT`])
    ///   and returns [`DevToolToggleOutcome::EquippedNeedsSpawn`].
    pub fn toggle_equip_at(
        &mut self,
        scene: &SceneStore,
        can_spawn_live: bool,
        now: Instant,
    ) -> DevToolToggleOutcome {
        if self.equipped {
            self.unequip();
            return DevToolToggleOutcome::Unequipped;
        }
        self.equipped = true;
        self.selected_entity_id = None;
        if let Some(eid) = find_live_dev_tool_entity(scene) {
            self.tool_entity_id = Some(eid);
            self.spawn_pending_since = None;
            return DevToolToggleOutcome::EquippedExisting(eid);
        }
        self.tool_entity_id = None;
        if let Some(started_at) = self.spawn_pending_since {
            if now.saturating_duration_since(started_at) >= DEV_TOOL_SPAWN_PENDING_TIMEOUT {
                self.spawn_pending_since = None;
            }
        }
        if can_spawn_live && self.spawn_pending_since.is_none() {
            self.spawn_pending_since = Some(now);
            DevToolToggleOutcome::EquippedNeedsSpawn
        } else {
            DevToolToggleOutcome::EquippedLocal
        }
    }

    /// Unequip the Dev Tool and clear tip selection.
    pub fn unequip(&mut self) {
        self.equipped = false;
        self.selected_entity_id = None;
    }

    /// Clear `spawn_pending_since` if publishing the `EditSpawnPrefab` failed locally so a later
    /// equip toggle can retry immediately.
    pub fn clear_spawn_pending(&mut self) {
        self.spawn_pending_since = None;
    }

    /// Synchronize bound `DevTool` entity ID, pending spawn latch, and tip selection against
    /// the latest `SceneStore` at `Instant::now()`.
    pub fn sync_from_scene(&mut self, scene: &SceneStore) {
        self.sync_from_scene_at(scene, Instant::now());
    }

    /// Synchronize against `scene` at explicit `now` (deterministic timeout testing).
    pub fn sync_from_scene_at(&mut self, scene: &SceneStore, now: Instant) {
        if scene.is_empty() {
            self.tool_entity_id = None;
            self.spawn_pending_since = None;
        } else if let Some(started_at) = self.spawn_pending_since {
            if now.saturating_duration_since(started_at) >= DEV_TOOL_SPAWN_PENDING_TIMEOUT {
                self.spawn_pending_since = None;
            }
        }
        if let Some(tool_eid) = self.tool_entity_id {
            if !scene.is_live(tool_eid) {
                self.tool_entity_id = None;
            }
        }
        if self.equipped && self.tool_entity_id.is_none() {
            if let Some(found) = find_live_dev_tool_entity(scene) {
                self.tool_entity_id = Some(found);
                self.spawn_pending_since = None;
            }
        }
        if let Some(sel) = self.selected_entity_id {
            // Only prune selection against non-empty SceneStore (offline/empty rooms keep local IDs).
            if !scene.is_empty() && !scene.is_live(sel) {
                self.selected_entity_id = None;
            }
        }
    }

    /// Apply a tip-hit raycast result when the user triggers selection while equipped.
    pub fn select_tip_hit(&mut self, hit_entity: Option<u32>) -> DevToolTipSelectResult {
        if !self.equipped {
            return DevToolTipSelectResult::NotEquipped;
        }
        match hit_entity {
            Some(eid) if Some(eid) == self.tool_entity_id => DevToolTipSelectResult::IgnoredSelf,
            Some(eid) => {
                self.selected_entity_id = Some(eid);
                DevToolTipSelectResult::Selected(eid)
            }
            None => {
                self.selected_entity_id = None;
                DevToolTipSelectResult::ClearedToRoot
            }
        }
    }
}
