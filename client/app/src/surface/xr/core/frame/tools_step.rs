//! XR per-hand Common Tools Context Radial dispatch and primary-trigger tip selection (s-936).
//!
//! Guarantees:
//! - Resolves `equipped_tool` and `grabbed_tool` strictly for the Context Radial owner hand so
//!   Left and Right hands never interfere with each other.
//! - Dispatches `ToolEquip` (binding to the grabbed live tool entity and releasing Grab),
//!   `ToolUnequip`, `GizmoMode` cycle, `CreateEntity` (gated by Live + `can_edit_scene_in_room`),
//!   and Dev Tool `Open Inspector` (via `SpatialLensController::open_for_target`).
//! - Evaluates Left and Right primary-trigger rising edges independently for Dev Tool tip
//!   selection against already-computed `world_hit_pairs` (zero redundant raycasts), yielding to
//!   Dash / Context Radial / Grab / RefGrab / DualEditor / World UI / Spatial Lens / Gizmo.
//!
//! Non-guarantees:
//! - Tool prefab construction or Zenoh transport (Desktop owns Zenoh via `spatial_lens_commands`).

use alchemy_shared_sim::SceneStore;
use glam::{Mat4, Quat, Vec3};

use super::super::super::input::pose_to_ray;
use super::super::grab_scale::{hand_index, write_grab_intent, HeldGrabState};
use super::super::{XrFrameCore, PRIMARY_TRIGGER_THRESHOLD};
use crate::context_radial::{
    cycle_gizmo_mode, gizmo_mode_radial_label, ContextRadialItemsInput, HandSide,
};
use crate::scene::SharedState;
use crate::spatial_lens::{FrameViewPair, InspectorAction, SpatialLensCommand};
use crate::tools::{
    resolve_flux_pack_target, resolve_flux_root_for_entity, resolve_grabbed_common_tool,
    CommonToolKind, DevToolTipSelectResult, FluxToolSelectResult,
};
use crate::world_hit::BoxHit;

impl XrFrameCore {
    #[inline]
    pub(super) fn context_owner_hand(&self) -> HandSide {
        self.context_radial.owner.unwrap_or(HandSide::Right)
    }

    #[inline]
    pub(super) fn xr_can_create_entity(&self, shared: &SharedState) -> bool {
        self.ui.state.room_save_live()
            && crate::spatial_lens::shared_slot::can_edit_scene_in_room(shared)
    }

    /// Build [`ContextRadialItemsInput`] scoped to the Context Radial owner hand (s-936).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_xr_context_items_input(
        &self,
        scene: &SceneStore,
        shared: &SharedState,
        grab_save_enabled: Option<bool>,
        grab_duplicate_enabled: Option<bool>,
        can_undo: bool,
        can_redo: bool,
        scale_mode: bool,
    ) -> ContextRadialItemsInput {
        let owner = self.context_owner_hand();
        let owner_held_eid = self
            .held_grab
            .filter(|g| g.hand == owner)
            .map(|g| g.entity_id);
        let owner_tools = self.tools.hand(owner);
        let can_edit = self.xr_can_create_entity(shared);
        let flux_can_edit = can_edit && !self.lens.state.read_only;
        let flux_can_set_packing_root = owner_tools
            .flux_selected_node()
            .is_some_and(|eid| scene.is_live(eid));
        let flux_has_selected_node = owner_tools
            .flux_selected_node()
            .is_some_and(|eid| crate::tools::is_live_deletable_flux_node(scene, eid));
        let flux_has_pack_target = resolve_flux_pack_target(scene, owner_tools).is_some();
        ContextRadialItemsInput {
            grab_save_enabled,
            grab_duplicate_enabled,
            can_undo,
            can_redo,
            scale_mode,
            create_entity_enabled: can_edit,
            equipped_tool: owner_tools.equipped_kind(),
            grabbed_tool: resolve_grabbed_common_tool(scene, owner_held_eid),
            gizmo_mode: self.lens.state.gizmo_mode,
            flux_can_edit,
            flux_has_pack_target,
            flux_can_set_packing_root,
            flux_has_selected_node,
        }
    }

    /// Equip the Common Tool currently grabbed by the Context Radial owner hand (s-936).
    pub(super) fn handle_xr_tool_equip(&mut self, scene: &SceneStore, shared: &SharedState) {
        let owner = self.context_owner_hand();
        let Some(held) = self.held_grab.filter(|g| g.hand == owner) else {
            return;
        };
        let Some(kind) = resolve_grabbed_common_tool(scene, Some(held.entity_id)) else {
            return;
        };
        let _ = self
            .tools
            .hand_mut(owner)
            .equip_grabbed(kind, held.entity_id, scene, false);
        self.held_grab = None;
        self.last_grab_scale_scrub = None;
        shared.clear_held_grab_prediction();
        if let Ok(mut slot) = shared.intent.lock() {
            write_grab_intent(&mut slot, None);
        }
        self.context_radial
            .set_status(format!("Equipped {}", kind.display_name()));
        log::info!(
            "XR common_tool equipped hand={owner:?} tool={} entity={}",
            kind.display_name(),
            held.entity_id
        );
    }

    /// Unequip the active Common Tool on the Context Radial owner hand (s-936).
    pub(super) fn handle_xr_tool_unequip(&mut self) {
        let owner = self.context_owner_hand();
        if let Some(prev) = self.tools.hand_mut(owner).unequip() {
            self.context_radial
                .set_status(format!("Unequipped {}", prev.display_name()));
            log::info!(
                "XR common_tool unequipped hand={owner:?} tool={}",
                prev.display_name()
            );
        }
    }

    /// Cycle 3D Gizmo manipulation mode when the owner hand has Dev Tool equipped (s-936).
    pub(super) fn handle_xr_gizmo_mode(&mut self) {
        let owner = self.context_owner_hand();
        if !self
            .tools
            .hand(owner)
            .is_equipped_kind(CommonToolKind::DevTool)
        {
            return;
        }
        let next = cycle_gizmo_mode(self.lens.state.gizmo_mode);
        self.lens.state.gizmo_mode = next;
        self.context_radial
            .set_status(gizmo_mode_radial_label(next));
    }

    /// Queue a root Empty `CreateNode` action from the owner hand's equipped Dev Tool (s-936).
    pub(super) fn handle_xr_create_entity(&mut self, shared: &SharedState) {
        let owner = self.context_owner_hand();
        if !self
            .tools
            .hand(owner)
            .is_equipped_kind(CommonToolKind::DevTool)
        {
            return;
        }
        if !self.xr_can_create_entity(shared) {
            self.context_radial
                .set_status("New Entity needs Live edit permission");
            return;
        }
        if let Ok(mut q) = shared.spatial_lens_commands.lock() {
            q.push(SpatialLensCommand::Action(InspectorAction::CreateNode {
                parent_entity_id: 0,
                name: "Empty".to_string(),
                primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
                attach_light: false,
                attach_procedural_box: false,
                reparent_child_after_create: None,
            }));
            self.context_radial.set_status("New Entity queued");
        } else {
            self.context_radial
                .set_status("New Entity queue unavailable");
            log::warn!("spatial_lens_commands lock poisoned — XR CreateEntity dropped");
        }
    }

    /// Flux Tool Context Radial: queue a `Pack / Unpack` toggle command for the owner hand (s-1058).
    pub(super) fn handle_xr_flux_pack_unpack(&mut self, scene: &SceneStore, shared: &SharedState) {
        let owner = self.context_owner_hand();
        if !self
            .tools
            .hand(owner)
            .is_equipped_kind(CommonToolKind::FluxTool)
        {
            return;
        }
        let read_only = !self.xr_can_create_entity(shared) || self.lens.state.read_only;
        let Some(root_eid) = resolve_flux_pack_target(scene, self.tools.hand(owner)) else {
            self.context_radial
                .set_status("Pack / Unpack needs a FormulaRoot target");
            return;
        };
        let Some(cmd) =
            crate::dual_editor::build_toggle_pack_unpack_command(scene, root_eid, read_only)
        else {
            self.context_radial
                .set_status("Pack / Unpack needs Live edit permission");
            return;
        };
        if let Ok(mut q) = shared.spatial_lens_commands.lock() {
            q.push(SpatialLensCommand::DualEditor(cmd));
            self.context_radial.set_status("Pack / Unpack queued");
        } else {
            self.context_radial
                .set_status("Pack / Unpack queue unavailable");
            log::warn!("spatial_lens_commands lock poisoned — XR PackUnpack dropped");
        }
    }

    /// Flux Tool Context Radial: bind `packing_root_entity_id` for the owner hand (s-1058).
    pub(super) fn handle_xr_flux_set_packing_root(&mut self, scene: &SceneStore) {
        let owner = self.context_owner_hand();
        if !self
            .tools
            .hand(owner)
            .is_equipped_kind(CommonToolKind::FluxTool)
        {
            return;
        }
        let Some(sel) = self.tools.hand(owner).flux_selected_node() else {
            self.context_radial
                .set_status("Select a node or FormulaRoot first");
            return;
        };
        if !scene.is_live(sel) {
            self.context_radial
                .set_status("Selected entity is no longer live");
            return;
        }
        let target = resolve_flux_root_for_entity(scene, sel).unwrap_or(sel);
        if self
            .tools
            .hand_mut(owner)
            .set_flux_packing_root(Some(target))
        {
            self.context_radial
                .set_status(format!("Packing Root set (#{target})"));
            log::info!("XR flux_tool packing_root set hand={owner:?} entity={target}");
        }
    }

    /// Flux Tool Context Radial: queue `DeleteNode` for the owner hand's selected node (s-1058).
    pub(super) fn handle_xr_flux_delete_node(&mut self, scene: &SceneStore, shared: &SharedState) {
        let owner = self.context_owner_hand();
        if !self
            .tools
            .hand(owner)
            .is_equipped_kind(CommonToolKind::FluxTool)
        {
            return;
        }
        if !self.xr_can_create_entity(shared) || self.lens.state.read_only {
            self.context_radial
                .set_status("Delete Node needs Live edit permission");
            return;
        }
        let Some(entity_id) = self.tools.hand(owner).flux_selected_node() else {
            self.context_radial
                .set_status("Delete Node needs a selected node");
            return;
        };
        if !crate::tools::is_live_deletable_flux_node(scene, entity_id) {
            self.context_radial
                .set_status("Selected node cannot be deleted (locked or not a FormulaNode)");
            return;
        }
        if let Ok(mut q) = shared.spatial_lens_commands.lock() {
            q.push(SpatialLensCommand::Action(InspectorAction::DeleteNode {
                entity_id,
            }));
            let _ = self.tools.hand_mut(owner).select_flux_node(None);
            self.context_radial.set_status("Delete Node queued");
        } else {
            self.context_radial
                .set_status("Delete Node queue unavailable");
            log::warn!("spatial_lens_commands lock poisoned — XR DeleteNode dropped");
        }
    }

    /// Open (or toggle) Spatial Lens from Context Radial: uses the owner hand's Dev Tool target
    /// when Dev Tool is equipped, or falls back to `toggle_shared` when unequipped (s-936).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_xr_context_inspector(
        &mut self,
        head_pos: Vec3,
        head_orient: Quat,
        smooth_owner_aim: Option<(Vec3, Quat)>,
        floor_model: Mat4,
        shared: &SharedState,
    ) -> bool {
        let owner = self.context_owner_hand();
        let frame = FrameViewPair::new(
            shared.epoch.display_frame_snapshot(),
            shared.scene_store.load(),
        );
        let head_forward = head_orient * Vec3::NEG_Z;
        let pick_ray = smooth_owner_aim.map(|(p, o)| pose_to_ray(p, o));
        if self
            .tools
            .hand(owner)
            .is_equipped_kind(CommonToolKind::DevTool)
        {
            let target = self.tools.hand(owner).inspector_target();
            let (visible, cmds) = self.lens.open_for_target(
                target,
                head_pos,
                head_forward,
                pick_ray,
                1.35,
                floor_model,
                shared,
                &frame,
            );
            if !cmds.is_empty() {
                if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                    q.extend(cmds);
                }
            }
            log::info!(
                "XR dev_tool open_inspector hand={owner:?} target={target:?} visible={visible}"
            );
            visible
        } else {
            let (visible, shared_cmd) = self.lens.toggle_shared(
                head_pos,
                head_forward,
                pick_ray,
                1.35,
                floor_model,
                shared,
                &frame,
            );
            if let Some(cmd) = shared_cmd {
                if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                    q.push(cmd);
                }
            }
            log::info!("XR spatial_lens visible={visible}");
            visible
        }
    }

    /// Evaluate per-hand primary-trigger rising edges for XR Dev Tool tip selection (s-936).
    ///
    /// Reuses already-computed `world_hit_pairs` (no redundant OBB raycast) and yields to Dash,
    /// Context Radial, Grab, RefGrab, DualEditor, World UI, Virtual Keyboard, Spatial Lens, and
    /// 3D Gizmo interactions.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_xr_tool_tip_select(
        &mut self,
        trigger: [f32; 2],
        select_bool: bool,
        laser_hand: Option<HandSide>,
        head_orient: Quat,
        smooth_left: Option<(Vec3, Quat)>,
        smooth_right: Option<(Vec3, Quat)>,
        world_hit_pairs: &[Option<(BoxHit, HeldGrabState)>; 2],
        context_closed_this_frame: bool,
        grab_released_this_frame: bool,
        resuming_from_yield: bool,
        dual_editor_trigger_consumed: bool,
        xr_world_ui_hit: Option<crate::world_ui::WorldUiHit>,
        lens_active: bool,
        floor_model: Mat4,
        shared: &SharedState,
    ) {
        let mut next_down = [false; 2];
        for i in 0..2 {
            let hand_matches_fallback = select_bool
                && laser_hand.is_some_and(|h| hand_index(h) == i)
                && trigger[0] < PRIMARY_TRIGGER_THRESHOLD
                && trigger[1] < PRIMARY_TRIGGER_THRESHOLD;
            next_down[i] = trigger[i] >= PRIMARY_TRIGGER_THRESHOLD || hand_matches_fallback;
        }
        let rising = [
            next_down[0] && !self.tool_trigger_was_down[0],
            next_down[1] && !self.tool_trigger_was_down[1],
        ];
        self.tool_trigger_was_down = next_down;

        let blocked = self.ui.state.open
            || self.context_radial.open
            || context_closed_this_frame
            || self.held_grab.is_some()
            || grab_released_this_frame
            || self.ref_grab_hand.is_some()
            || resuming_from_yield
            || dual_editor_trigger_consumed
            || xr_world_ui_hit.is_some()
            || self.world_ui_volatile.is_dragging()
            || self.lens_kb_hit_active
            || (lens_active && (self.lens.hit_t().is_some() || self.lens.gizmo.captures_pointer()));
        if blocked {
            return;
        }

        let hand_aims = [smooth_left, smooth_right];
        for hand in [HandSide::Left, HandSide::Right] {
            let idx = hand_index(hand);
            if !rising[idx] {
                continue;
            }
            if self.try_handle_xr_node_browser_click(hand_aims[idx], shared) {
                continue;
            }
            let hit_eid = world_hit_pairs[idx].map(|(_, state)| state.entity_id);
            match self.tools.hand(hand).equipped_kind() {
                Some(CommonToolKind::DevTool) => {
                    match self.tools.hand_mut(hand).select_tip_hit(hit_eid) {
                        DevToolTipSelectResult::Selected(eid) => {
                            log::info!("XR dev_tool tip selected hand={hand:?} entity={eid}");
                        }
                        DevToolTipSelectResult::ClearedToRoot => {
                            log::info!("XR dev_tool tip cleared to Root hand={hand:?}");
                        }
                        DevToolTipSelectResult::IgnoredSelf
                        | DevToolTipSelectResult::NotEquipped => {}
                    }
                }
                Some(CommonToolKind::FluxTool) => {
                    let hit_t = world_hit_pairs[idx].map(|(hit, _)| hit.t);
                    if self.try_spawn_xr_flux_node_at_hand(
                        hand,
                        hand_aims[idx],
                        hit_t,
                        floor_model,
                        shared,
                    ) {
                        continue;
                    }
                    match self.tools.hand_mut(hand).select_flux_node(hit_eid) {
                        FluxToolSelectResult::Selected(eid) => {
                            log::info!("XR flux_tool selected hand={hand:?} entity={eid}");
                        }
                        FluxToolSelectResult::Cleared => {
                            log::info!("XR flux_tool selection cleared hand={hand:?}");
                        }
                        FluxToolSelectResult::IgnoredSelf | FluxToolSelectResult::NotEquipped => {}
                    }
                }
                None => {
                    let scene = shared.scene_store.load();
                    if let Some(avatar_eid) = hit_eid
                        .and_then(|eid| crate::avatar_wear::resolve_avatar_root_entity(&scene, eid))
                    {
                        self.open_xr_avatar_wear_radial(
                            hand,
                            avatar_eid,
                            head_orient,
                            hand_aims[idx],
                            &scene,
                            shared,
                        );
                        break;
                    }
                }
            }
        }
    }

    #[cfg(test)]
    pub fn hand_tools(&self, side: HandSide) -> &crate::tools::ToolEquipState {
        self.tools.hand(side)
    }

    #[cfg(test)]
    pub fn hand_tools_mut(&mut self, side: HandSide) -> &mut crate::tools::ToolEquipState {
        self.tools.hand_mut(side)
    }
}
