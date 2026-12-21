//! Desktop Dev Tool equip, tip selection, Open Inspector, and root Empty create dispatch
//! via Common Tools [`crate::tools::ToolEquipState`] (s-701 / s-720 / s-933).
//!
//! Guarantees:
//! - Equips / unequips `ToolEquipState` (`CommonToolKind::DevTool`), gating Live
//!   `EditSpawnPrefab` behind both `room_save_live()` + Zenoh availability and
//!   `can_edit_scene_in_room`.
//! - Reuses caller-computed world hit entity IDs for tip selection (no redundant OBB raycast).
//! - Routes Open Inspector through `SpatialLensController::open_for_target`.
//! - Gates root Empty `CreateNode` behind Dev Tool equip + `room_save_live()` + Zenoh
//!   availability + `can_edit_scene_in_room`.
//!
//! Non-guarantees:
//! - Prefab construction or state-machine transitions (see `crate::tools`).

use std::time::Instant;

use alchemy_shared_sim::SceneStore;

use crate::spatial_lens::{FrameViewPair, InspectorAction};
use crate::surface::desktop::hud_toast::{
    HudToastState, DEV_TOOL_CREATE_ENTITY_REQUESTED_MSG, DEV_TOOL_CREATE_ENTITY_UNAVAILABLE_MSG,
    DEV_TOOL_EQUIPPED_MSG, DEV_TOOL_ROOT_SELECTED_MSG, DEV_TOOL_SELECTED_MSG,
    DEV_TOOL_TOAST_DURATION, DEV_TOOL_UNEQUIPPED_MSG,
};
use crate::tools::{
    compute_dev_tool_spawn_pose, publish_spawn_dev_tool, CommonToolKind, DevToolTipSelectResult,
    ToolEquipOutcome, ToolEquipState,
};
use crate::world_hit::desktop_look_ray;

use crate::surface::desktop::App;

/// Apply explicit Common Tool unequip and show feedback toast only when a tool was equipped (s-934).
pub(in crate::surface::desktop) fn apply_unequip_common_tool(
    tools: &mut ToolEquipState,
    hud_toast: &mut HudToastState,
    now: Instant,
) -> Option<CommonToolKind> {
    let prev = tools.unequip()?;
    hud_toast.show_hint(DEV_TOOL_UNEQUIPPED_MSG, DEV_TOOL_TOAST_DURATION, now);
    log::info!("common_tool unequipped tool={}", prev.display_name());
    Some(prev)
}

fn record_equip_outcome_feedback(
    hud_toast: &mut HudToastState,
    outcome: ToolEquipOutcome,
    now: Instant,
) {
    match outcome {
        ToolEquipOutcome::AlreadyEquipped(kind) => {
            log::debug!("common_tool already equipped tool={}", kind.display_name());
        }
        ToolEquipOutcome::EquippedExisting { kind, entity_id } => {
            hud_toast.show_hint(DEV_TOOL_EQUIPPED_MSG, DEV_TOOL_TOAST_DURATION, now);
            log::info!(
                "common_tool equipped existing tool={} entity={entity_id}",
                kind.display_name()
            );
        }
        ToolEquipOutcome::EquippedNeedsSpawn(kind) => {
            hud_toast.show_hint(DEV_TOOL_EQUIPPED_MSG, DEV_TOOL_TOAST_DURATION, now);
            log::info!(
                "common_tool equipped (spawn requested) tool={}",
                kind.display_name()
            );
        }
        ToolEquipOutcome::EquippedLocal(kind) => {
            hud_toast.show_hint(DEV_TOOL_EQUIPPED_MSG, DEV_TOOL_TOAST_DURATION, now);
            log::info!("common_tool equipped (local) tool={}", kind.display_name());
        }
    }
}

/// Apply explicit Common Tool equip and show feedback toast only on actual transition (s-934).
///
/// Re-equipping an already-equipped tool returns [`ToolEquipOutcome::AlreadyEquipped`] without
/// unequipping, spawning, or emitting redundant toasts.
pub(in crate::surface::desktop) fn apply_equip_common_tool(
    tools: &mut ToolEquipState,
    hud_toast: &mut HudToastState,
    kind: CommonToolKind,
    scene: &SceneStore,
    can_spawn_live: bool,
    now: Instant,
) -> ToolEquipOutcome {
    let outcome = tools.equip(kind, scene, can_spawn_live);
    record_equip_outcome_feedback(hud_toast, outcome, now);
    outcome
}

/// Apply Common Tool equip bound to a specifically grabbed live tool entity (s-936).
pub(in crate::surface::desktop) fn apply_equip_grabbed_common_tool(
    tools: &mut ToolEquipState,
    hud_toast: &mut HudToastState,
    kind: CommonToolKind,
    entity_id: u32,
    scene: &SceneStore,
    can_spawn_live: bool,
    now: Instant,
) -> ToolEquipOutcome {
    let outcome = tools.equip_grabbed(kind, entity_id, scene, can_spawn_live);
    record_equip_outcome_feedback(hud_toast, outcome, now);
    outcome
}

impl App {
    /// Create a root Empty entity from the equipped Dev Tool (s-720 · Live + edit permission only).
    pub(in crate::surface::desktop) fn create_entity_from_dev_tool(&mut self) {
        if !self.tools.is_equipped_kind(CommonToolKind::DevTool) {
            return;
        }
        let now = Instant::now();
        let can_create = self.ui.state.room_save_live()
            && self.zenoh.is_some()
            && crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
        if !can_create {
            self.hud_toast.show_hint(
                DEV_TOOL_CREATE_ENTITY_UNAVAILABLE_MSG,
                DEV_TOOL_TOAST_DURATION,
                now,
            );
            return;
        }
        self.dispatch_inspector_action(InspectorAction::CreateNode {
            parent_entity_id: 0,
            name: "Empty".to_string(),
            primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
            attach_light: false,
            attach_procedural_box: false,
            reparent_child_after_create: None,
        });
        self.hud_toast.show_hint(
            DEV_TOOL_CREATE_ENTITY_REQUESTED_MSG,
            DEV_TOOL_TOAST_DURATION,
            now,
        );
    }

    /// Open (or retarget) Spatial Lens for the current Dev Tool selection (`None` = Root · s-701).
    pub(in crate::surface::desktop) fn open_inspector_for_dev_tool(&mut self) {
        let (eye, look) = self.eye_and_look();
        let ray = desktop_look_ray(eye, look);
        let frame = FrameViewPair::new(
            self.shared.epoch.display_frame_snapshot(),
            self.shared.scene_store.load(),
        );
        self.tools.sync_from_scene(&frame.scene);
        let target = self.tools.inspector_target();
        let (visible, cmds) = self.lens.open_for_target(
            target,
            ray.origin,
            ray.dir,
            Some(ray),
            1.4,
            glam::Mat4::IDENTITY,
            &self.shared,
            &frame,
        );
        for cmd in cmds {
            self.dispatch_spatial_lens_command(cmd);
        }
        log::info!("dev_tool open_inspector target={target:?} visible={visible}");
    }

    /// Equip a grabbed live Common Tool entity, binding directly to `entity_id` (s-936).
    pub(in crate::surface::desktop) fn equip_grabbed_common_tool(
        &mut self,
        kind: CommonToolKind,
        entity_id: u32,
    ) {
        let now = Instant::now();
        let scene = self.shared.scene_store.load();
        let can_spawn_live = self.ui.state.room_save_live()
            && self.zenoh.is_some()
            && crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
        let outcome = apply_equip_grabbed_common_tool(
            &mut self.tools,
            &mut self.hud_toast,
            kind,
            entity_id,
            &scene,
            can_spawn_live,
            now,
        );
        self.spawn_common_tool_if_needed(outcome);
        if self.context_radial.open {
            self.sync_context_radial_items();
        }
    }

    /// Explicitly equip a [`CommonToolKind`]; in a Live room with edit permission spawns its
    /// prefab if absent. Re-equipping an already-equipped tool is an idempotent no-op (s-933 / s-934).
    pub(in crate::surface::desktop) fn equip_common_tool(&mut self, kind: CommonToolKind) {
        let now = Instant::now();
        let scene = self.shared.scene_store.load();
        let can_spawn_live = self.ui.state.room_save_live()
            && self.zenoh.is_some()
            && crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
        let outcome = apply_equip_common_tool(
            &mut self.tools,
            &mut self.hud_toast,
            kind,
            &scene,
            can_spawn_live,
            now,
        );
        self.spawn_common_tool_if_needed(outcome);
        if self.context_radial.open {
            self.sync_context_radial_items();
        }
    }

    fn spawn_common_tool_if_needed(&mut self, outcome: ToolEquipOutcome) {
        if let ToolEquipOutcome::EquippedNeedsSpawn(CommonToolKind::DevTool) = outcome {
            let (eye, look) = self.eye_and_look();
            let ray = desktop_look_ray(eye, look);
            let (pos, rot) = compute_dev_tool_spawn_pose(ray.origin, ray.dir);
            if let Some(zenoh) = self.zenoh.as_ref() {
                if let Err(err) = publish_spawn_dev_tool(&self.shared, zenoh, pos, rot) {
                    log::warn!("dev_tool spawn failed: {err:#}");
                    self.tools.clear_spawn_pending();
                }
            } else {
                self.tools.clear_spawn_pending();
            }
        }
    }

    /// Explicitly unequip the active Common Tool (silent no-op if already unequipped · s-934).
    pub(in crate::surface::desktop) fn unequip_common_tool(&mut self) {
        let _ = apply_unequip_common_tool(&mut self.tools, &mut self.hud_toast, Instant::now());
        if self.context_radial.open {
            self.sync_context_radial_items();
        }
    }

    /// Select the aimed world entity with the equipped Dev Tool tip (empty space → Root · s-701).
    pub(in crate::surface::desktop) fn select_dev_tool_tip(&mut self, hit_eid: Option<u32>) {
        if !self.tools.is_equipped_kind(CommonToolKind::DevTool) {
            return;
        }
        let now = Instant::now();
        match self.tools.select_tip_hit(hit_eid) {
            DevToolTipSelectResult::Selected(eid) => {
                self.hud_toast
                    .show_hint(DEV_TOOL_SELECTED_MSG, DEV_TOOL_TOAST_DURATION, now);
                log::info!("dev_tool tip selected entity={eid}");
            }
            DevToolTipSelectResult::ClearedToRoot => {
                self.hud_toast
                    .show_hint(DEV_TOOL_ROOT_SELECTED_MSG, DEV_TOOL_TOAST_DURATION, now);
                log::info!("dev_tool tip cleared to Root");
            }
            DevToolTipSelectResult::IgnoredSelf | DevToolTipSelectResult::NotEquipped => {}
        }
    }
}
