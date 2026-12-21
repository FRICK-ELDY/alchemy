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
use crate::tools::{resolve_grabbed_common_tool, CommonToolKind, DevToolTipSelectResult};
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
        ContextRadialItemsInput {
            grab_save_enabled,
            grab_duplicate_enabled,
            can_undo,
            can_redo,
            scale_mode,
            create_entity_enabled: self.xr_can_create_entity(shared),
            equipped_tool: self.tools.hand(owner).equipped_kind(),
            grabbed_tool: resolve_grabbed_common_tool(scene, owner_held_eid),
            gizmo_mode: self.lens.state.gizmo_mode,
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
        world_hit_pairs: &[Option<(BoxHit, HeldGrabState)>; 2],
        context_closed_this_frame: bool,
        grab_released_this_frame: bool,
        resuming_from_yield: bool,
        dual_editor_trigger_consumed: bool,
        xr_world_ui_hit: Option<crate::world_ui::WorldUiHit>,
        lens_active: bool,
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

        for hand in [HandSide::Left, HandSide::Right] {
            let idx = hand_index(hand);
            if !rising[idx] {
                continue;
            }
            if !self
                .tools
                .hand(hand)
                .is_equipped_kind(CommonToolKind::DevTool)
            {
                continue;
            }
            let hit_eid = world_hit_pairs[idx].map(|(_, state)| state.entity_id);
            match self.tools.hand_mut(hand).select_tip_hit(hit_eid) {
                DevToolTipSelectResult::Selected(eid) => {
                    log::info!("XR dev_tool tip selected hand={hand:?} entity={eid}");
                }
                DevToolTipSelectResult::ClearedToRoot => {
                    log::info!("XR dev_tool tip cleared to Root hand={hand:?}");
                }
                DevToolTipSelectResult::IgnoredSelf | DevToolTipSelectResult::NotEquipped => {}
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
