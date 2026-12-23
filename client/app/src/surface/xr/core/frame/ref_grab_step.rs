//! XR Grip-driven Resonite-style reference grab & Hierarchy drop-Reparent step
//! (`HeldRefGrab` · s-905 / s-906).
//!
//! Guarantees:
//! - Starts a local `HeldRefGrab` on Left or Right Grip rising edge when that hand's stage ray
//!   hits a Hierarchy entity row or Component card header on any visible Spatial Lens panel,
//!   suppressing world/panel Grab without blocking Trigger Primary interact.
//! - On owning hand Grip release, drops a held `Entity` onto a valid Hierarchy row / `* Root`
//!   to queue `SpatialLensCommand::Action(InspectorAction::ReparentNode { .. })` (never applying
//!   a reference bind); Dash / Context Radial / VR yield interrupts cancel without reparenting.
//!
//! Non-guarantees: world physical Grab or bimanual scale (see [`super::grab_step`]).

use glam::{Mat4, Quat, Vec3};

use super::super::super::input::pose_to_ray;
use super::super::grab_scale::hand_index;
use super::super::laser::ray_to_world;
use super::super::XrFrameCore;
use crate::context_radial::HandSide;
use crate::scene::SharedState;
use crate::spatial_lens::controller::HeldRefReleaseOutcome;
use crate::spatial_lens::{FrameViewPair, SpatialLensCommand};
use crate::tools::CommonToolKind;

impl XrFrameCore {
    /// Update XR Grip-driven local reference grab, drop-Reparent, and `FluxTool` empty-space
    /// Source / Drive / Set node spawn (`HeldRefGrab` · s-905 / s-906 / s-1060).
    pub(super) fn step_xr_ref_grab(
        &mut self,
        next_grip: [bool; 2],
        smooth_left: Option<(Vec3, Quat)>,
        smooth_right: Option<(Vec3, Quat)>,
        floor_model: Mat4,
        resuming_from_yield: bool,
        shared: &SharedState,
    ) {
        let interrupted = self.ui.state.open
            || self.context_radial.open
            || resuming_from_yield
            || !self.lens.is_visible();
        if let Some(hand) = self.ref_grab_hand {
            if interrupted || !self.lens.is_holding_ref() {
                self.lens.release_held_ref();
                self.ref_grab_hand = None;
            } else if !next_grip[hand_index(hand)] {
                let pose_opt = match hand {
                    HandSide::Left => smooth_left,
                    HandSide::Right => smooth_right,
                };
                let stage_ray = pose_opt.map(|(pos, orient)| pose_to_ray(pos, orient));
                let scene = shared.scene_store.load();
                let frame =
                    FrameViewPair::new(shared.epoch.display_frame_snapshot(), scene.clone());
                match self
                    .lens
                    .release_held_ref_for_ray_with_outcome(stage_ray, &frame)
                {
                    Some(HeldRefReleaseOutcome::Reparent(cmd)) => {
                        if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                            q.push(cmd);
                        }
                    }
                    Some(HeldRefReleaseOutcome::DroppedInSpace(held)) => {
                        let flux_hand = if self
                            .tools
                            .hand(hand)
                            .is_equipped_kind(CommonToolKind::FluxTool)
                        {
                            Some(hand)
                        } else {
                            let other = match hand {
                                HandSide::Left => HandSide::Right,
                                HandSide::Right => HandSide::Left,
                            };
                            self.tools
                                .hand(other)
                                .is_equipped_kind(CommonToolKind::FluxTool)
                                .then_some(other)
                        };
                        if let (Some(fh), Some(s_ray)) = (flux_hand, stage_ray) {
                            let world_ray = ray_to_world(s_ray, floor_model);
                            let read_only = self.lens.state.read_only
                                || !crate::spatial_lens::shared_slot::can_edit_scene_in_room(
                                    shared,
                                );
                            let tool = self.tools.hand(fh);
                            if let Some(cmd) = self.dual_editor.try_spawn_ref_node_at_ray(
                                &scene,
                                world_ray,
                                held,
                                None,
                                tool.flux_ref_spawn_mode(),
                                tool.flux_packing_root(),
                                read_only,
                            ) {
                                if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                                    q.push(SpatialLensCommand::DualEditor(cmd));
                                }
                            }
                        }
                    }
                    _ => {}
                }
                self.ref_grab_hand = None;
            } else {
                // While holding a reference in XR with FluxTool equipped, pressing the other hand's
                // Grip cycles the empty-space Ref Spawn mode (Source -> Drive -> Write -> Source).
                let other = match hand {
                    HandSide::Left => HandSide::Right,
                    HandSide::Right => HandSide::Left,
                };
                let other_idx = hand_index(other);
                if next_grip[other_idx] && !self.grip_held[other_idx] {
                    let flux_hand = if self
                        .tools
                        .hand(hand)
                        .is_equipped_kind(CommonToolKind::FluxTool)
                    {
                        Some(hand)
                    } else if self
                        .tools
                        .hand(other)
                        .is_equipped_kind(CommonToolKind::FluxTool)
                    {
                        Some(other)
                    } else {
                        None
                    };
                    if let Some(fh) = flux_hand {
                        if let Some(next_mode) = self.tools.hand_mut(fh).cycle_flux_ref_spawn_mode()
                        {
                            log::info!("xr flux_tool ref_spawn_mode -> {next_mode:?}");
                        }
                    }
                }
            }
            return;
        }
        if interrupted
            || self.held_grab.is_some()
            || self.lens.gizmo.captures_pointer()
            || crate::spatial_lens::shared_slot::inspector_suppresses_grab(&self.lens.state)
            || crate::world_ui::grab_suppressed_by_world_ui(self.world_ui_volatile.is_dragging())
        {
            return;
        }
        let any_rising =
            (next_grip[0] && !self.grip_held[0]) || (next_grip[1] && !self.grip_held[1]);
        if !any_rising {
            return;
        }
        let frame = FrameViewPair::new(
            shared.epoch.display_frame_snapshot(),
            shared.scene_store.load(),
        );
        // Check Right then Left (matching XR primary-hand priority) on Grip rising edge.
        for (hand, pose_opt) in [
            (HandSide::Right, smooth_right),
            (HandSide::Left, smooth_left),
        ] {
            let idx = hand_index(hand);
            let rising = next_grip[idx] && !self.grip_held[idx];
            if !rising {
                continue;
            }
            let Some((pos, orient)) = pose_opt else {
                continue;
            };
            let stage_ray = pose_to_ray(pos, orient);
            if self
                .lens
                .try_begin_ref_grab_for_ray(stage_ray, &frame)
                .is_some()
            {
                self.ref_grab_hand = Some(hand);
                self.world_ui_volatile.cancel_drags();
                break;
            }
        }
    }
}
