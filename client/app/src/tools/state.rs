//! Device-agnostic Common Tools equip state machine (s-933).
//!
//! Guarantees:
//! - Explicit [`ToolEquipState::equip`] / [`ToolEquipState::unequip`] transitions:
//!   - Re-equipping the already-equipped [`CommonToolKind`] is an idempotent no-op
//!     ([`ToolEquipOutcome::AlreadyEquipped`]) that preserves tool-specific state.
//!   - Unequipping while unequipped is a no-op (`None`).
//!   - Switching tools or unequipping always clears tool-specific state (such as Dev Tool's
//!     `selected_entity_id`) and live tool entity binding.
//! - Deterministic live tool entity binding, tip-hit self-exclusion (`IgnoredSelf`), and Open
//!   Inspector target resolution (`Some(entity_id)` when selected, `None` for Root fallback).
//! - Clears stale selection, non-live or mutated tool entity binding, and expired/abandoned
//!   `spawn_pending` latches when the entity leaves `SceneStore`, when the room resets, or after
//!   [`TOOL_SPAWN_PENDING_TIMEOUT`].
//!
//! Non-guarantees:
//! - Raycasting, GPU rendering, or surface-specific keybindings / Context Radial dispatch.

use std::time::{Duration, Instant};

use alchemy_shared_sim::dual_ast::FormulaRefSpawnMode;
use alchemy_shared_sim::SceneStore;

use super::spec::{find_live_common_tool_entity, identify_common_tool_entity, CommonToolKind};

/// Fail-safe expiry for an in-flight `EditSpawnPrefab` tool RTT so a host reject,
/// packet drop, or room change cannot soft-lock future equip spawns (s-701 / s-933).
pub const TOOL_SPAWN_PENDING_TIMEOUT: Duration = Duration::from_secs(10);

/// Result of an explicit [`ToolEquipState::equip`] call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolEquipOutcome {
    /// Already equipped with the requested tool (idempotent no-op; tool state preserved).
    AlreadyEquipped(CommonToolKind),
    /// Equipped and bound to an existing live tool entity in `SceneStore`.
    EquippedExisting {
        /// Equipped tool kind.
        kind: CommonToolKind,
        /// Bound live `SceneStore` entity ID.
        entity_id: u32,
    },
    /// Equipped in a Live room where no matching tool entity exists yet; caller should spawn one.
    EquippedNeedsSpawn(CommonToolKind),
    /// Equipped locally (offline / view-only / spawn already in flight).
    EquippedLocal(CommonToolKind),
}

/// Outcome of a Dev Tool tip-hit primary selection attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevToolTipSelectResult {
    /// Ignored because the Dev Tool is not equipped.
    NotEquipped,
    /// Ignored because the ray hit the equipped Dev Tool's own collider.
    IgnoredSelf,
    /// Selected a world entity.
    Selected(u32),
    /// Cleared selection (empty space hit → Open Inspector targets Root).
    ClearedToRoot,
}

/// Outcome of a Flux Tool primary node/target selection attempt (s-1058).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FluxToolSelectResult {
    /// Ignored because the Flux Tool is not equipped.
    NotEquipped,
    /// Ignored because the ray hit the equipped Flux Tool's own collider.
    IgnoredSelf,
    /// Selected a spatial node or FormulaRoot entity.
    Selected(u32),
    /// Cleared selection (empty space hit).
    Cleared,
}

/// Per-tool session state coupled to the currently equipped [`CommonToolKind`].
///
/// Encoding tool-specific fields inside the active enum makes stale cross-tool or unequipped
/// state unrepresentable.
#[derive(Clone, Debug, PartialEq, Eq)]
enum EquippedTool {
    DevTool {
        selected_entity_id: Option<u32>,
    },
    FluxTool {
        selected_node_id: Option<u32>,
        packing_root_entity_id: Option<u32>,
        ref_spawn_mode: FormulaRefSpawnMode,
    },
}

impl EquippedTool {
    fn new(kind: CommonToolKind) -> Self {
        match kind {
            CommonToolKind::DevTool => Self::DevTool {
                selected_entity_id: None,
            },
            CommonToolKind::FluxTool => Self::FluxTool {
                selected_node_id: None,
                packing_root_entity_id: None,
                ref_spawn_mode: FormulaRefSpawnMode::Source,
            },
        }
    }

    const fn kind(&self) -> CommonToolKind {
        match self {
            Self::DevTool { .. } => CommonToolKind::DevTool,
            Self::FluxTool { .. } => CommonToolKind::FluxTool,
        }
    }
}

/// Device-agnostic equip state machine for Common Tools (s-933).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolEquipState {
    equipped: Option<EquippedTool>,
    tool_entity_id: Option<u32>,
    spawn_pending: Option<(CommonToolKind, Instant)>,
}

impl ToolEquipState {
    /// Create a new unequipped Common Tools state machine.
    pub fn new() -> Self {
        Self::default()
    }

    /// Currently equipped [`CommonToolKind`], if any.
    #[inline]
    pub fn equipped_kind(&self) -> Option<CommonToolKind> {
        self.equipped.as_ref().map(EquippedTool::kind)
    }

    /// True while the specified `kind` is equipped.
    #[inline]
    pub fn is_equipped_kind(&self, kind: CommonToolKind) -> bool {
        self.equipped_kind() == Some(kind)
    }

    /// Bound live tool entity ID in `SceneStore`, if any.
    #[cfg(test)]
    #[inline]
    pub fn tool_entity_id(&self) -> Option<u32> {
        self.tool_entity_id
    }

    /// Resolve the target entity for Dev Tool Open Inspector (`Some(eid)` when selected,
    /// `None` for Root fallback or when Dev Tool is not equipped).
    #[inline]
    pub fn inspector_target(&self) -> Option<u32> {
        match self.equipped {
            Some(EquippedTool::DevTool { selected_entity_id }) => selected_entity_id,
            Some(EquippedTool::FluxTool { .. }) | None => None,
        }
    }

    /// Currently selected spatial node entity ID while [`CommonToolKind::FluxTool`] is equipped (s-1058).
    #[inline]
    pub fn flux_selected_node(&self) -> Option<u32> {
        match self.equipped {
            Some(EquippedTool::FluxTool {
                selected_node_id, ..
            }) => selected_node_id,
            _ => None,
        }
    }

    /// Currently bound Packing Root entity ID while [`CommonToolKind::FluxTool`] is equipped (s-1058).
    #[inline]
    pub fn flux_packing_root(&self) -> Option<u32> {
        match self.equipped {
            Some(EquippedTool::FluxTool {
                packing_root_entity_id,
                ..
            }) => packing_root_entity_id,
            _ => None,
        }
    }

    /// Set (or clear with `None`) the active Flux Tool Packing Root entity ID (s-1058).
    ///
    /// Returns `false` fail-closed if [`CommonToolKind::FluxTool`] is not currently equipped.
    pub fn set_flux_packing_root(&mut self, entity_id: Option<u32>) -> bool {
        let Some(EquippedTool::FluxTool {
            packing_root_entity_id,
            ..
        }) = self.equipped.as_mut()
        else {
            return false;
        };
        *packing_root_entity_id = entity_id.filter(|&eid| eid != 0);
        true
    }

    /// Active `HeldRefGrab` spatial drop spawn mode while `FluxTool` is equipped (s-1060).
    #[inline]
    pub fn flux_ref_spawn_mode(&self) -> FormulaRefSpawnMode {
        match self.equipped {
            Some(EquippedTool::FluxTool { ref_spawn_mode, .. }) => ref_spawn_mode,
            _ => FormulaRefSpawnMode::Source,
        }
    }

    /// Set the active `HeldRefGrab` spatial drop spawn mode while `FluxTool` is equipped (s-1060).
    #[cfg(test)]
    pub fn set_flux_ref_spawn_mode(&mut self, mode: FormulaRefSpawnMode) -> bool {
        let Some(EquippedTool::FluxTool { ref_spawn_mode, .. }) = self.equipped.as_mut() else {
            return false;
        };
        *ref_spawn_mode = mode;
        true
    }

    /// Cycle the active `HeldRefGrab` spatial drop spawn mode (`Source -> Drive -> Write -> Source`)
    /// while `FluxTool` is equipped (s-1060).
    pub fn cycle_flux_ref_spawn_mode(&mut self) -> Option<FormulaRefSpawnMode> {
        let Some(EquippedTool::FluxTool { ref_spawn_mode, .. }) = self.equipped.as_mut() else {
            return None;
        };
        let next = match *ref_spawn_mode {
            FormulaRefSpawnMode::Source => FormulaRefSpawnMode::Drive,
            FormulaRefSpawnMode::Drive => FormulaRefSpawnMode::Write,
            FormulaRefSpawnMode::Write => FormulaRefSpawnMode::Source,
        };
        *ref_spawn_mode = next;
        Some(next)
    }

    /// Explicitly equip `kind` using `Instant::now()`.
    pub fn equip(
        &mut self,
        kind: CommonToolKind,
        scene: &SceneStore,
        can_spawn_live: bool,
    ) -> ToolEquipOutcome {
        self.equip_at(kind, scene, can_spawn_live, Instant::now())
    }

    /// Explicitly equip `kind` at explicit `now` (deterministic timeout testing).
    ///
    /// - Re-equipping the already-equipped `kind` returns [`ToolEquipOutcome::AlreadyEquipped`]
    ///   without unequipping or clearing tool-specific state.
    /// - Switching from another tool replaces `equipped` and clears previous tool-specific state.
    /// - When equipping in a Live room with edit permission (`can_spawn_live == true`):
    ///   - Reuses an existing live tool entity if one is present in `scene`.
    ///   - Otherwise latches `spawn_pending` (expiring after [`TOOL_SPAWN_PENDING_TIMEOUT`])
    ///     and returns [`ToolEquipOutcome::EquippedNeedsSpawn`].
    pub fn equip_at(
        &mut self,
        kind: CommonToolKind,
        scene: &SceneStore,
        can_spawn_live: bool,
        now: Instant,
    ) -> ToolEquipOutcome {
        if self.is_equipped_kind(kind) {
            return ToolEquipOutcome::AlreadyEquipped(kind);
        }

        self.equipped = Some(EquippedTool::new(kind));

        if let Some(eid) = find_live_common_tool_entity(scene, kind) {
            self.tool_entity_id = Some(eid);
            if matches!(self.spawn_pending, Some((pending_kind, _)) if pending_kind == kind) {
                self.spawn_pending = None;
            }
            return ToolEquipOutcome::EquippedExisting {
                kind,
                entity_id: eid,
            };
        }

        self.tool_entity_id = None;
        if let Some((_, started_at)) = self.spawn_pending {
            if now.saturating_duration_since(started_at) >= TOOL_SPAWN_PENDING_TIMEOUT {
                self.spawn_pending = None;
            }
        }
        let same_kind_pending =
            matches!(self.spawn_pending, Some((pending_kind, _)) if pending_kind == kind);
        if can_spawn_live && !same_kind_pending {
            self.spawn_pending = Some((kind, now));
            ToolEquipOutcome::EquippedNeedsSpawn(kind)
        } else {
            ToolEquipOutcome::EquippedLocal(kind)
        }
    }

    /// Explicitly equip a specific grabbed tool entity (`entity_id`) if it still identifies as
    /// `kind` in `scene`; otherwise falls back to [`Self::equip`] (s-936).
    ///
    /// Guarantees that equipping a grabbed tool binds to that exact live entity (so self-hit
    /// exclusion matches the grabbed instance even when multiple tool entities exist in the room).
    pub fn equip_grabbed(
        &mut self,
        kind: CommonToolKind,
        entity_id: u32,
        scene: &SceneStore,
        can_spawn_live: bool,
    ) -> ToolEquipOutcome {
        if self.is_equipped_kind(kind) {
            return ToolEquipOutcome::AlreadyEquipped(kind);
        }
        if identify_common_tool_entity(scene, entity_id) == Some(kind) {
            self.equipped = Some(EquippedTool::new(kind));
            self.tool_entity_id = Some(entity_id);
            if matches!(self.spawn_pending, Some((pending_kind, _)) if pending_kind == kind) {
                self.spawn_pending = None;
            }
            return ToolEquipOutcome::EquippedExisting { kind, entity_id };
        }
        self.equip(kind, scene, can_spawn_live)
    }

    /// Explicitly unequip the active tool (no-op returning `None` if already unequipped).
    ///
    /// Clears tool-specific state and live entity binding; retains an in-flight `spawn_pending`
    /// latch until timeout or scene sync so rapid unequip/re-equip cannot spam duplicate spawns.
    pub fn unequip(&mut self) -> Option<CommonToolKind> {
        let prev = self.equipped.take().map(|tool| tool.kind());
        self.tool_entity_id = None;
        prev
    }

    /// Fully reset equip state, bound entity, and pending spawn latch (e.g. on room leave/switch · s-936).
    pub fn reset(&mut self) {
        self.equipped = None;
        self.tool_entity_id = None;
        self.spawn_pending = None;
    }

    /// Clear `spawn_pending` if publishing `EditSpawnPrefab` failed locally so a later
    /// equip attempt can retry immediately.
    pub fn clear_spawn_pending(&mut self) {
        self.spawn_pending = None;
    }

    /// Synchronize bound tool entity ID, pending spawn latch, and tool-specific selection against
    /// the latest `SceneStore` at `Instant::now()`.
    pub fn sync_from_scene(&mut self, scene: &SceneStore) {
        self.sync_from_scene_at(scene, Instant::now());
    }

    /// Synchronize against `scene` at explicit `now` (deterministic timeout testing).
    pub fn sync_from_scene_at(&mut self, scene: &SceneStore, now: Instant) {
        if scene.is_empty() {
            self.tool_entity_id = None;
            self.spawn_pending = None;
        } else if let Some((_, started_at)) = self.spawn_pending {
            if now.saturating_duration_since(started_at) >= TOOL_SPAWN_PENDING_TIMEOUT {
                self.spawn_pending = None;
            }
        }

        if let (Some(kind), Some(tool_eid)) = (self.equipped_kind(), self.tool_entity_id) {
            if identify_common_tool_entity(scene, tool_eid) != Some(kind) {
                self.tool_entity_id = None;
            }
        } else if self.equipped.is_none() {
            self.tool_entity_id = None;
        }

        if let Some(kind) = self.equipped_kind() {
            if self.tool_entity_id.is_none() {
                if let Some(found) = find_live_common_tool_entity(scene, kind) {
                    self.tool_entity_id = Some(found);
                    if matches!(self.spawn_pending, Some((pending_kind, _)) if pending_kind == kind)
                    {
                        self.spawn_pending = None;
                    }
                }
            }
        }

        match self.equipped.as_mut() {
            Some(EquippedTool::DevTool { selected_entity_id }) => {
                if let Some(sel) = *selected_entity_id {
                    // Only prune selection against non-empty SceneStore (offline/empty rooms keep local IDs).
                    if !scene.is_empty() && !scene.is_live(sel) {
                        *selected_entity_id = None;
                    }
                }
            }
            Some(EquippedTool::FluxTool {
                selected_node_id,
                packing_root_entity_id,
                ..
            }) if !scene.is_empty() => {
                if let Some(sel) = *selected_node_id {
                    if !scene.is_live(sel) {
                        *selected_node_id = None;
                    }
                }
                if let Some(root) = *packing_root_entity_id {
                    if !scene.is_live(root) {
                        *packing_root_entity_id = None;
                    }
                }
            }
            _ => {}
        }
    }

    /// Apply a Dev Tool tip-hit raycast result when the user triggers primary selection.
    pub fn select_tip_hit(&mut self, hit_entity: Option<u32>) -> DevToolTipSelectResult {
        let Some(EquippedTool::DevTool { selected_entity_id }) = self.equipped.as_mut() else {
            return DevToolTipSelectResult::NotEquipped;
        };
        match hit_entity {
            Some(eid) if Some(eid) == self.tool_entity_id => DevToolTipSelectResult::IgnoredSelf,
            Some(eid) => {
                *selected_entity_id = Some(eid);
                DevToolTipSelectResult::Selected(eid)
            }
            None => {
                *selected_entity_id = None;
                DevToolTipSelectResult::ClearedToRoot
            }
        }
    }

    /// Apply a Flux Tool primary selection result (self-hit excluded fail-closed · s-1058).
    pub fn select_flux_node(&mut self, hit_entity: Option<u32>) -> FluxToolSelectResult {
        let Some(EquippedTool::FluxTool {
            selected_node_id, ..
        }) = self.equipped.as_mut()
        else {
            return FluxToolSelectResult::NotEquipped;
        };
        match hit_entity {
            Some(eid) if Some(eid) == self.tool_entity_id => FluxToolSelectResult::IgnoredSelf,
            Some(eid) if eid != 0 => {
                *selected_node_id = Some(eid);
                FluxToolSelectResult::Selected(eid)
            }
            _ => {
                *selected_node_id = None;
                FluxToolSelectResult::Cleared
            }
        }
    }
}
