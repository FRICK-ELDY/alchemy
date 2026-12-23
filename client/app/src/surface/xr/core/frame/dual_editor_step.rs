//! OpenXR Grip / Trigger spatial Formula node editing step (s-914).
//!
//! Guarantees:
//! - Tracks Left / Right hand ownership independently for Grip node-move and Trigger wire-drag
//!   so the opposite hand cannot steal or corrupt an active gesture.
//! - Suppresses world physical Grab when Grip starts on an Unpacked `FormulaNode` card or
//!   any port (disconnecting input ports), while leaving open-space Grab unhindered.
//! - Routes `s-905` `HeldRefGrab` Primary Trigger applies onto Unpacked `FormulaNode` ports
//!   and reports Trigger consumption so World UI clicks cannot bleed through.
//! - Emits only discrete `SpatialLensCommand::DualEditor` commands on release/confirm.
//!
//! Non-guarantees: 60Hz network replication of drag/wire preview.

use glam::{Mat4, Quat, Vec3};

use super::super::super::input::pose_to_ray;
use super::super::grab_scale::hand_index;
use super::super::laser::ray_to_world;
use super::super::XrFrameCore;
use super::super::PRIMARY_TRIGGER_THRESHOLD;
use crate::context_radial::HandSide;
use crate::dual_editor::{
    arbitrate_xr_grip_with_wire, arbitrate_xr_trigger_with_flux, DualEditorHitKind, PoseSource,
    XrGripTarget, XrTriggerTarget,
};
use crate::scene::SharedState;
use crate::spatial_lens::SpatialLensCommand;

impl XrFrameCore {
    #[inline]
    fn dual_editor_read_only(&self, shared: &SharedState) -> bool {
        self.lens.state.read_only
            || !crate::spatial_lens::shared_slot::can_edit_scene_in_room(shared)
    }

    /// Update OpenXR Grip-driven Unpacked `FormulaNode` move and port disconnect (s-914).
    ///
    /// Returns `true` when DualEditor consumed Grip on this frame and world Grab must be suppressed.
    pub(super) fn step_xr_dual_editor_grip(
        &mut self,
        next_grip: [bool; 2],
        smooth_left: Option<(Vec3, Quat)>,
        smooth_right: Option<(Vec3, Quat)>,
        floor_model: Mat4,
        resuming_from_yield: bool,
        shared: &SharedState,
    ) -> bool {
        let interrupted = self.ui.state.open
            || self.context_radial.open
            || resuming_from_yield
            || self.ref_grab_hand.is_some();

        if let Some(drag) = self.dual_editor.drag_node {
            let hand = drag.hand.unwrap_or(HandSide::Right);
            if interrupted {
                self.dual_editor.cancel();
                return false;
            }
            if !next_grip[hand_index(hand)] {
                let scene = shared.scene_store.load();
                if let Some(cmd) = self.dual_editor.end_node_move(&scene) {
                    if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                        q.push(SpatialLensCommand::DualEditor(cmd));
                    }
                }
                return true;
            }
            let pose_opt = match hand {
                HandSide::Left => smooth_left,
                HandSide::Right => smooth_right,
            };
            if let Some((pos, orient)) = pose_opt {
                let world_ray = ray_to_world(pose_to_ray(pos, orient), floor_model);
                self.dual_editor.update_node_move(world_ray);
            }
            return true;
        }

        let blocked = interrupted
            || self.held_grab.is_some()
            || self.lens.gizmo.captures_pointer()
            || crate::spatial_lens::shared_slot::inspector_suppresses_grab(&self.lens.state)
            || crate::world_ui::grab_suppressed_by_world_ui(self.world_ui_volatile.is_dragging());
        let left_rising = next_grip[0] && !self.grip_held[0];
        let right_rising = next_grip[1] && !self.grip_held[1];
        if blocked || (!left_rising && !right_rising) {
            return false;
        }

        let display_snap = shared.epoch.display_frame_snapshot();
        let scene = shared.scene_store.load();
        let pose_source = PoseSource::Shared {
            shared,
            display: display_snap.as_deref(),
        };
        let read_only = self.dual_editor_read_only(shared);

        let left_ray = smooth_left.map(|(p, o)| ray_to_world(pose_to_ray(p, o), floor_model));
        let right_ray = smooth_right.map(|(p, o)| ray_to_world(pose_to_ray(p, o), floor_model));
        let left_hit = left_ray.and_then(|r| self.dual_editor.pick(&scene, pose_source, r));
        let right_hit = right_ray.and_then(|r| self.dual_editor.pick(&scene, pose_source, r));

        let right_hits_body =
            matches!(right_hit.map(|h| h.kind), Some(DualEditorHitKind::NodeBody));
        let right_hits_port = matches!(right_hit.map(|h| h.kind), Some(DualEditorHitKind::Port(_)));
        let left_hits_body = matches!(left_hit.map(|h| h.kind), Some(DualEditorHitKind::NodeBody));
        let left_hits_port = matches!(left_hit.map(|h| h.kind), Some(DualEditorHitKind::Port(_)));

        let right_flux_equipped = self
            .tools
            .hand(HandSide::Right)
            .is_equipped_kind(crate::tools::CommonToolKind::FluxTool);
        let left_flux_equipped = self
            .tools
            .hand(HandSide::Left)
            .is_equipped_kind(crate::tools::CommonToolKind::FluxTool);
        let right_hits_wire = right_flux_equipped
            && right_hit.is_none()
            && right_ray
                .and_then(|r| self.dual_editor.pick_wire(&scene, pose_source, r))
                .is_some();
        let left_hits_wire = left_flux_equipped
            && left_hit.is_none()
            && left_ray
                .and_then(|r| self.dual_editor.pick_wire(&scene, pose_source, r))
                .is_some();
        match arbitrate_xr_grip_with_wire(
            blocked,
            self.dual_editor.active_hand(),
            right_flux_equipped,
            right_rising,
            right_hits_body,
            right_hits_port,
            right_hits_wire,
            left_flux_equipped,
            left_rising,
            left_hits_body,
            left_hits_port,
            left_hits_wire,
        ) {
            XrGripTarget::DualEditorNodeMove(hand) => {
                let ray_opt = match hand {
                    HandSide::Left => left_ray,
                    HandSide::Right => right_ray,
                };
                if let Some(ray) = ray_opt {
                    let started = self.dual_editor.begin_node_move(
                        &scene,
                        pose_source,
                        ray,
                        Some(hand),
                        read_only,
                    );
                    if started {
                        self.world_ui_volatile.cancel_drags();
                    }
                    return true;
                }
                false
            }
            XrGripTarget::DualEditorSuppressGrab(hand) => {
                let (ray_opt, hit_opt) = match hand {
                    HandSide::Left => (left_ray, left_hit),
                    HandSide::Right => (right_ray, right_hit),
                };
                if matches!(
                    hit_opt.map(|h| h.kind),
                    Some(DualEditorHitKind::Port(p)) if p.as_input().is_some()
                ) {
                    if let Some(ray) = ray_opt {
                        if let Some(cmd) = self.dual_editor.try_disconnect_port_at_ray(
                            &scene,
                            pose_source,
                            ray,
                            read_only,
                        ) {
                            if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                                q.push(SpatialLensCommand::DualEditor(cmd));
                            }
                        }
                    }
                }
                true
            }
            XrGripTarget::DualEditorCutWire(hand) => {
                let ray_opt = match hand {
                    HandSide::Left => left_ray,
                    HandSide::Right => right_ray,
                };
                if let Some(ray) = ray_opt {
                    if let Some(cmd) =
                        self.dual_editor
                            .try_cut_wire_at_ray(&scene, pose_source, ray, read_only)
                    {
                        if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                            q.push(SpatialLensCommand::DualEditor(cmd));
                        }
                    }
                }
                true
            }
            XrGripTarget::WorldGrab | XrGripTarget::Blocked => false,
        }
    }

    /// Update OpenXR Trigger-driven wire drag and `s-905` `HeldRefGrab` apply on `FormulaNode` (s-914).
    ///
    /// Tracks Left and Right triggers independently so the opposite hand cannot steal or
    /// prematurely release an active wire drag. Returns `true` when DualEditor consumed Trigger
    /// on this frame (suppressing World UI click bleed-through).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_xr_dual_editor_trigger(
        &mut self,
        smooth_left: Option<(Vec3, Quat)>,
        smooth_right: Option<(Vec3, Quat)>,
        laser_hand: Option<HandSide>,
        trigger: [f32; 2],
        select_bool: bool,
        floor_model: Mat4,
        shared: &SharedState,
    ) -> bool {
        let interrupted =
            self.ui.state.open || self.context_radial.open || self.held_grab.is_some();
        let mut next_down = [false; 2];
        for i in 0..2 {
            let hand_matches_fallback = select_bool
                && laser_hand.is_some_and(|h| hand_index(h) == i)
                && trigger[0] < PRIMARY_TRIGGER_THRESHOLD
                && trigger[1] < PRIMARY_TRIGGER_THRESHOLD;
            next_down[i] = trigger[i] >= PRIMARY_TRIGGER_THRESHOLD || hand_matches_fallback;
        }
        let rising = [
            next_down[0] && !self.dual_editor_trigger_was_down[0],
            next_down[1] && !self.dual_editor_trigger_was_down[1],
        ];
        self.dual_editor_trigger_was_down = next_down;

        if let Some(drag) = self.dual_editor.drag_wire {
            if interrupted {
                self.dual_editor.cancel();
                return false;
            }
            let display_snap = shared.epoch.display_frame_snapshot();
            let scene = shared.scene_store.load();
            let pose_source = PoseSource::Shared {
                shared,
                display: display_snap.as_deref(),
            };
            let hand = drag.hand.or(laser_hand).unwrap_or(HandSide::Right);
            let h_idx = hand_index(hand);
            let pose_opt = match hand {
                HandSide::Left => smooth_left,
                HandSide::Right => smooth_right,
            };
            let world_ray = pose_opt.map(|(p, o)| ray_to_world(pose_to_ray(p, o), floor_model));
            if !next_down[h_idx] {
                if let Some(ray) = world_ray {
                    let read_only = self.dual_editor_read_only(shared);
                    let hand_flux = self
                        .tools
                        .hand(hand)
                        .is_equipped_kind(crate::tools::CommonToolKind::FluxTool);
                    if let Some(cmd) = self.dual_editor.end_wire_drag_with_pull(
                        &scene,
                        pose_source,
                        ray,
                        read_only,
                        hand_flux,
                    ) {
                        if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                            q.push(SpatialLensCommand::DualEditor(cmd));
                        }
                    }
                } else {
                    self.dual_editor.cancel();
                }
            } else if let Some(ray) = world_ray {
                self.dual_editor.update_wire_drag(&scene, pose_source, ray);
            }
            return true;
        }

        if interrupted {
            return false;
        }
        let Some(hand) = laser_hand else {
            return false;
        };
        if !rising[hand_index(hand)] {
            return false;
        }
        let pose_opt = match hand {
            HandSide::Left => smooth_left,
            HandSide::Right => smooth_right,
        };
        let Some((pos, orient)) = pose_opt else {
            return false;
        };
        let display_snap = shared.epoch.display_frame_snapshot();
        let scene = shared.scene_store.load();
        let pose_source = PoseSource::Shared {
            shared,
            display: display_snap.as_deref(),
        };
        let read_only = self.dual_editor_read_only(shared);
        let world_ray = ray_to_world(pose_to_ray(pos, orient), floor_model);
        let dual_hit = self.dual_editor.pick(&scene, pose_source, world_ray);
        let hit_is_output_port = matches!(
            dual_hit.map(|h| h.kind),
            Some(DualEditorHitKind::Port(p)) if p.as_output().is_some()
        );
        let hit_is_data_input_port = matches!(
            dual_hit.map(|h| h.kind),
            Some(DualEditorHitKind::Port(p))
                if matches!(p.as_input(), Some(alchemy_shared_sim::dual_ast::FormulaInputPort::DataIn(_)))
        );
        let hand_flux_equipped = self
            .tools
            .hand(hand)
            .is_equipped_kind(crate::tools::CommonToolKind::FluxTool);
        match arbitrate_xr_trigger_with_flux(
            Some(hand),
            hand_flux_equipped,
            self.lens.hit_t().is_some(),
            self.lens.gizmo.captures_pointer(),
            self.lens.is_holding_ref(),
            dual_hit.is_some(),
            hit_is_output_port,
            hit_is_data_input_port,
        ) {
            XrTriggerTarget::DualEditorApplyHeldRef(_) => {
                if let Some(held) = self.lens.held_ref() {
                    if let Some(cmd) = self.dual_editor.try_apply_held_ref_at_ray(
                        &scene,
                        pose_source,
                        world_ray,
                        held,
                        read_only,
                    ) {
                        if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                            q.push(SpatialLensCommand::DualEditor(cmd));
                        }
                    }
                }
                true
            }
            XrTriggerTarget::DualEditorWireDrag(h) => {
                let started = self.dual_editor.begin_wire_drag_or_pull(
                    &scene,
                    pose_source,
                    world_ray,
                    Some(h),
                    read_only,
                    hand_flux_equipped,
                );
                if started {
                    self.world_ui_volatile.cancel_drags();
                }
                true
            }
            XrTriggerTarget::FluxToolSelectNode(h) => {
                let _ = self
                    .tools
                    .hand_mut(h)
                    .select_flux_node(dual_hit.map(|hit| hit.owner_entity_id));
                true
            }
            XrTriggerTarget::PassThrough => false,
        }
    }
}
