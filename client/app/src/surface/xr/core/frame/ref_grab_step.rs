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

use glam::{Quat, Vec3};

use super::super::super::input::pose_to_ray;
use super::super::grab_scale::hand_index;
use super::super::XrFrameCore;
use crate::context_radial::HandSide;
use crate::scene::SharedState;
use crate::spatial_lens::FrameViewPair;

impl XrFrameCore {
    /// Update XR Grip-driven local reference grab and drop-Reparent (`HeldRefGrab` · s-905 / s-906).
    pub(super) fn step_xr_ref_grab(
        &mut self,
        next_grip: [bool; 2],
        smooth_left: Option<(Vec3, Quat)>,
        smooth_right: Option<(Vec3, Quat)>,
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
                let frame = FrameViewPair::new(
                    shared.epoch.display_frame_snapshot(),
                    shared.scene_store.load(),
                );
                if let Some(cmd) = self.lens.release_held_ref_for_ray(stage_ray, &frame) {
                    if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                        q.push(cmd);
                    }
                }
                self.ref_grab_hand = None;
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
