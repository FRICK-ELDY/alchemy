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
    DEV_TOOL_TOAST_DURATION, DEV_TOOL_UNEQUIPPED_MSG, FLUX_TOOL_CLEARED_MSG,
    FLUX_TOOL_EQUIPPED_MSG, FLUX_TOOL_SELECTED_MSG, FLUX_TOOL_UNEQUIPPED_MSG,
};
use crate::tools::{
    compute_dev_tool_spawn_pose, compute_flux_tool_spawn_pose, publish_spawn_dev_tool,
    publish_spawn_flux_tool, resolve_flux_pack_target, resolve_formula_root_for_entity,
    CommonToolKind, DevToolTipSelectResult, FluxToolSelectResult, ToolEquipOutcome, ToolEquipState,
};
use crate::world_hit::desktop_look_ray;

use crate::surface::desktop::App;

fn equip_toast_msg(kind: CommonToolKind) -> &'static str {
    match kind {
        CommonToolKind::DevTool => DEV_TOOL_EQUIPPED_MSG,
        CommonToolKind::FluxTool => FLUX_TOOL_EQUIPPED_MSG,
    }
}

fn unequip_toast_msg(kind: CommonToolKind) -> &'static str {
    match kind {
        CommonToolKind::DevTool => DEV_TOOL_UNEQUIPPED_MSG,
        CommonToolKind::FluxTool => FLUX_TOOL_UNEQUIPPED_MSG,
    }
}

/// Apply explicit Common Tool unequip and show feedback toast only when a tool was equipped (s-934).
pub(in crate::surface::desktop) fn apply_unequip_common_tool(
    tools: &mut ToolEquipState,
    hud_toast: &mut HudToastState,
    now: Instant,
) -> Option<CommonToolKind> {
    let prev = tools.unequip()?;
    hud_toast.show_hint(unequip_toast_msg(prev), DEV_TOOL_TOAST_DURATION, now);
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
            hud_toast.show_hint(equip_toast_msg(kind), DEV_TOOL_TOAST_DURATION, now);
            log::info!(
                "common_tool equipped existing tool={} entity={entity_id}",
                kind.display_name()
            );
        }
        ToolEquipOutcome::EquippedNeedsSpawn(kind) => {
            hud_toast.show_hint(equip_toast_msg(kind), DEV_TOOL_TOAST_DURATION, now);
            log::info!(
                "common_tool equipped (spawn requested) tool={}",
                kind.display_name()
            );
        }
        ToolEquipOutcome::EquippedLocal(kind) => {
            hud_toast.show_hint(equip_toast_msg(kind), DEV_TOOL_TOAST_DURATION, now);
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
        let ToolEquipOutcome::EquippedNeedsSpawn(kind) = outcome else {
            return;
        };
        let (eye, look) = self.eye_and_look();
        let ray = desktop_look_ray(eye, look);
        let Some(zenoh) = self.zenoh.as_ref() else {
            self.tools.clear_spawn_pending();
            return;
        };
        let res = match kind {
            CommonToolKind::DevTool => {
                let (pos, rot) = compute_dev_tool_spawn_pose(ray.origin, ray.dir);
                publish_spawn_dev_tool(&self.shared, zenoh, pos, rot)
            }
            CommonToolKind::FluxTool => {
                let (pos, rot) = compute_flux_tool_spawn_pose(ray.origin, ray.dir);
                publish_spawn_flux_tool(&self.shared, zenoh, pos, rot)
            }
        };
        if let Err(err) = res {
            log::warn!("common_tool spawn failed tool={kind:?}: {err:#}");
            self.tools.clear_spawn_pending();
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

    /// Select a spatial node or FormulaRoot target with the equipped Flux Tool (self-hit excluded · s-1058).
    pub(in crate::surface::desktop) fn select_flux_tool_target(&mut self, hit_eid: Option<u32>) {
        if !self.tools.is_equipped_kind(CommonToolKind::FluxTool) {
            return;
        }
        let now = Instant::now();
        match self.tools.select_flux_node(hit_eid) {
            FluxToolSelectResult::Selected(eid) => {
                self.hud_toast
                    .show_hint(FLUX_TOOL_SELECTED_MSG, DEV_TOOL_TOAST_DURATION, now);
                log::info!("flux_tool selected entity={eid}");
            }
            FluxToolSelectResult::Cleared => {
                self.hud_toast
                    .show_hint(FLUX_TOOL_CLEARED_MSG, DEV_TOOL_TOAST_DURATION, now);
                log::info!("flux_tool selection cleared");
            }
            FluxToolSelectResult::IgnoredSelf | FluxToolSelectResult::NotEquipped => {}
        }
    }

    /// Flux Tool Context Radial: `OpenNodeBrowser` hook (s-1059).
    pub(in crate::surface::desktop) fn handle_flux_open_node_browser(&mut self) {
        if !self.tools.is_equipped_kind(CommonToolKind::FluxTool) {
            return;
        }
        let can_spawn = self.ui.state.room_save_live()
            && !self.lens.state.read_only
            && crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared)
            && crate::spatial_lens::shared_slot::can_operate_shared_inspector(&self.shared);
        if !can_spawn {
            self.context_radial
                .set_status("Node Browser requires Live edit permission");
            return;
        }
        let Some(zenoh) = self.zenoh.as_ref() else {
            self.context_radial
                .set_status("Node Browser requires active room session");
            return;
        };
        let (eye, look) = self.eye_and_look();
        let ray = desktop_look_ray(eye, look);
        let (pos, rot) = crate::spatial_lens::shared_slot::compute_spawn_pose_in_front_of_ray(
            ray.origin, ray.dir, 1.2,
        );
        match crate::node_browser::spawn_shared_node_browser(
            &self.shared,
            zenoh,
            pos,
            rot,
            alchemy_shared_sim::NodeDomain::Formula,
            0,
        ) {
            Ok(_) => {
                self.context_radial.set_status("Node Browser spawned");
                log::info!("flux_tool open_node_browser spawned shared NodeBrowser");
            }
            Err(e) => {
                self.context_radial.set_status("Node Browser spawn failed");
                log::warn!("flux_tool open_node_browser failed: {e}");
            }
        }
    }

    /// Flux Tool Context Radial: toggle `FORMULA_ROOT_UNPACKED` on active Packing Root or selected node's root (s-1058).
    pub(in crate::surface::desktop) fn handle_flux_pack_unpack(&mut self) {
        if !self.tools.is_equipped_kind(CommonToolKind::FluxTool) {
            return;
        }
        let read_only = !self.ui.state.room_save_live()
            || self.zenoh.is_none()
            || self.lens.state.read_only
            || !crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
        let scene = self.shared.scene_store.load();
        self.tools.sync_from_scene(&scene);
        let Some(root_eid) = resolve_flux_pack_target(&scene, &self.tools) else {
            self.context_radial
                .set_status("Pack / Unpack needs a FormulaRoot target");
            return;
        };
        let Some(cmd) =
            crate::dual_editor::build_toggle_pack_unpack_command(&scene, root_eid, read_only)
        else {
            self.context_radial
                .set_status("Pack / Unpack needs Live edit permission");
            return;
        };
        self.dispatch_dual_editor_command(cmd);
        self.context_radial.set_status("Pack / Unpack sent");
        log::info!("flux_tool pack_unpack root_entity={root_eid}");
    }

    /// Flux Tool Context Radial: bind `packing_root_entity_id` to the selected node's FormulaRoot or entity (s-1058).
    pub(in crate::surface::desktop) fn handle_flux_set_packing_root(&mut self) {
        if !self.tools.is_equipped_kind(CommonToolKind::FluxTool) {
            return;
        }
        let scene = self.shared.scene_store.load();
        self.tools.sync_from_scene(&scene);
        let Some(sel) = self.tools.flux_selected_node() else {
            self.context_radial
                .set_status("Select a node or FormulaRoot first");
            return;
        };
        if !scene.is_live(sel) {
            self.context_radial
                .set_status("Selected entity is no longer live");
            return;
        }
        let target = resolve_formula_root_for_entity(&scene, sel).unwrap_or(sel);
        if self.tools.set_flux_packing_root(Some(target)) {
            self.context_radial
                .set_status(format!("Packing Root set (#{target})"));
            log::info!("flux_tool packing_root set entity={target}");
        }
    }

    /// Flux Tool Context Radial: delete the selected spatial node via `InspectorAction::DeleteNode` (s-1058).
    pub(in crate::surface::desktop) fn handle_flux_delete_node(&mut self) {
        if !self.tools.is_equipped_kind(CommonToolKind::FluxTool) {
            return;
        }
        let can_edit = self.ui.state.room_save_live()
            && self.zenoh.is_some()
            && !self.lens.state.read_only
            && crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
        if !can_edit {
            self.context_radial
                .set_status("Delete Node needs Live edit permission");
            return;
        }
        let scene = self.shared.scene_store.load();
        self.tools.sync_from_scene(&scene);
        let Some(entity_id) = self.tools.flux_selected_node() else {
            self.context_radial
                .set_status("Delete Node needs a selected node");
            return;
        };
        if !crate::tools::is_live_deletable_flux_node(&scene, entity_id) {
            self.context_radial
                .set_status("Selected node cannot be deleted (locked or not a FormulaNode)");
            return;
        }
        self.dispatch_inspector_action(InspectorAction::DeleteNode { entity_id });
        let _ = self.tools.select_flux_node(None);
        self.context_radial.set_status("Delete Node sent");
        log::info!("flux_tool delete_node entity={entity_id}");
    }
}
