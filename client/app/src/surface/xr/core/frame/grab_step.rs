//! Per-frame world Grab execution, stick manipulation, locomotion floor update,
//! bimanual item scale (s-697), and empty-hand user self-scale (s-698).
//!
//! Guarantees: Grab release commits and begin prediction stay aligned with `owned_prediction`;
//! locomotion runs after Grab state resolution so stick masking has zero 1-frame lag (#562).
//! Non-guarantees: Spatial Lens two-hand manipulation or Gizmo drag (see [`super::lens_step`]).

use std::time::{Duration, Instant};

use glam::{Mat4, Quat, Vec3};

use super::super::super::input::pose_to_ray;
use super::super::super::sample::XrInputSample;
use super::super::grab_scale::{
    apply_stick_grab_manipulate, build_held_grab_state, hand_index, opposite_hand,
    resolve_held_grab_world_aim, update_grip_hysteresis, write_grab_intent,
    xr_bimanual_grab_scale_active, xr_bimanual_latch_update,
    xr_bimanual_uniform_scale_from_hand_dist, xr_floor_model_from_user_root,
    xr_grab_release_scale_command, xr_user_scale_gate, xr_user_scale_uniform_from_hand_dist,
    GrabGate, HeldGrabState, XR_BIMANUAL_MIN_HAND_DIST,
};
use super::super::laser::ray_to_world;
use super::super::XrFrameCore;
use crate::context_radial::HandSide;
use crate::scene::{BoxDefs, EntityPose, SharedState};
use crate::spatial_lens::SpatialLensCommand;
use crate::world_hit::{ray_hit_grabbable_boxes_with_obbs, BoxHit};

pub(super) struct GrabStepOutput {
    pub(super) floor_model: Mat4,
    pub(super) grab_released_this_frame: bool,
}

pub(super) fn pick_hand_world_hit(
    hand: HandSide,
    pose: Option<(Vec3, Quat)>,
    floor_model: Mat4,
    grabbable_boxes: &[(u32, EntityPose)],
    box_defs: &BoxDefs,
    shared: &SharedState,
) -> Option<(BoxHit, HeldGrabState)> {
    let (aim_pos, aim_orient) = pose?;
    let stage_ray = pose_to_ray(aim_pos, aim_orient);
    let world_ray = ray_to_world(stage_ray, floor_model);
    ray_hit_grabbable_boxes_with_obbs(world_ray, grabbable_boxes, |id| {
        let obb = box_defs.grab_hit_obb(id);
        (
            Vec3::from_array(obb.half_extents),
            Vec3::from_array(obb.offset),
        )
    })
    .and_then(|hit| {
        // Prefer ObjectRoot Frame pose; seed from hit when Frame lacks the move target.
        let move_pose = shared.grab_begin_display_pose(hit.entity_id, grabbable_boxes)?;
        Some((
            hit,
            build_held_grab_state(hit, hand, world_ray, Some(move_pose)),
        ))
    })
}

impl XrFrameCore {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_world_grab_and_scales(
        &mut self,
        input: &XrInputSample,
        dt: f32,
        shared: &SharedState,
        user_root_xyz: Vec3,
        smooth_left: Option<(Vec3, Quat)>,
        smooth_right: Option<(Vec3, Quat)>,
        grabbable_boxes: &[(u32, EntityPose)],
        box_defs: &BoxDefs,
        lens_blocks_world: bool,
        garden_blocks_world: bool,
        resuming_from_yield: bool,
        world_hit_pairs: &mut [Option<(BoxHit, HeldGrabState)>; 2],
    ) -> GrabStepOutput {
        let make_floor_model = |view_yaw: f32| {
            xr_floor_model_from_user_root(user_root_xyz, view_yaw, shared.user_scale_uniform())
        };

        // S14: when Spatial Lens has a selection and both grips are held (using the same
        // hysteresis state machine as world Grab) or a 3D Gizmo drag/hover owns the pointer,
        // defer world physical Grab so two-hand scale/rotate & Gizmo never conflict.
        let next_grip_left = update_grip_hysteresis(self.grip_held[0], input.grab[0]);
        let next_grip_right = update_grip_hysteresis(self.grip_held[1], input.grab[1]);
        let pre_floor_model = make_floor_model(self.view_yaw);
        self.step_xr_ref_grab(
            [next_grip_left, next_grip_right],
            smooth_left,
            smooth_right,
            pre_floor_model,
            resuming_from_yield,
            shared,
        );
        let dual_editor_grip_consumed = self.step_xr_dual_editor_grip(
            [next_grip_left, next_grip_right],
            smooth_left,
            smooth_right,
            pre_floor_model,
            resuming_from_yield,
            shared,
        );
        let both_grips_for_manip = self.lens.is_visible()
            && self.lens.state.selected_entity_id.is_some()
            && self.ref_grab_hand.is_none()
            && !dual_editor_grip_consumed
            && next_grip_left
            && next_grip_right;
        let suppress_world_grab = garden_blocks_world
            || (self.lens.is_visible()
                && (self.lens.gizmo.captures_pointer() || both_grips_for_manip))
            || self.ref_grab_hand.is_some()
            || dual_editor_grip_consumed
            || self.dual_editor.is_active()
            || crate::spatial_lens::shared_slot::inspector_suppresses_grab(&self.lens.state)
            || crate::world_ui::grab_suppressed_by_world_ui(self.world_ui_volatile.is_dragging());
        let grab_candidates = if suppress_world_grab {
            [None, None]
        } else {
            [
                world_hit_pairs[0].map(|(_, state)| state),
                world_hit_pairs[1].map(|(_, state)| state),
            ]
        };
        let prev_held_id = self.held_grab.map(|h| h.entity_id);
        let grab_release =
            if (both_grips_for_manip || garden_blocks_world) && self.held_grab.is_some() {
                // Cleanly release a 1-frame-early single-hand Grab through the normal commit/Undo path
                // before starting two-hand manipulation on the next frame.
                self.apply_grab_hold(input.grab, [None, None], GrabGate::Blocked)
            } else {
                self.apply_grab_from_sample(input, grab_candidates, resuming_from_yield)
            };
        let grab_released_this_frame = grab_release.is_some();
        let mut grab_scale_cmds: Vec<SpatialLensCommand> = Vec::new();
        if let Some(released) = grab_release {
            self.last_grab_scale_scrub = None;
            if !resuming_from_yield {
                let scale_cmd = xr_grab_release_scale_command(&released);
                let host_confirmed = shared.take_held_grab_host_confirmed(released.entity_id);
                if host_confirmed {
                    if scale_cmd.is_some() {
                        if let Ok(mut owned) = shared.owned_prediction.lock() {
                            owned.stash_released_scale(released.entity_id, released.current_scale);
                        }
                    }
                    if let Some(end_xyz) = crate::spatial_lens::extract::world_pos_xyz_for_entity(
                        &shared.epoch,
                        released.entity_id,
                    ) {
                        shared.queue_grab_release_commit(
                            released.entity_id,
                            released.start_xyz,
                            end_xyz,
                        );
                    }
                    if let Some(cmd) = scale_cmd {
                        grab_scale_cmds.push(cmd);
                    }
                }
            } else {
                shared.clear_held_grab_prediction();
            }
        } else if prev_held_id.is_none() {
            if let Some(started) = self.held_grab.as_mut() {
                if let Some(epoch_xyz) = crate::spatial_lens::extract::world_pos_xyz_for_entity(
                    &shared.epoch,
                    started.entity_id,
                ) {
                    started.start_xyz = epoch_xyz;
                }
                if let Some(trs) = crate::spatial_lens::extract::world_trs_for_entities(
                    &shared.epoch,
                    &[started.entity_id],
                )
                .into_iter()
                .next()
                {
                    if trs.scale.iter().all(|v| v.is_finite() && *v > 0.0) {
                        started.start_scale = [
                            f64::from(trs.scale[0]),
                            f64::from(trs.scale[1]),
                            f64::from(trs.scale[2]),
                        ];
                        started.current_scale = trs.scale;
                        started.bimanual_base_scale = trs.scale;
                    }
                }
                let aim = started.last_world_aim;
                let rot = started.world_rot;
                let pred = crate::sync::owned_prediction::PredictionPose::xyz_quat(
                    aim.x, aim.y, aim.z, rot.x, rot.y, rot.z, rot.w,
                );
                let entity_id = started.entity_id;
                if !shared.begin_held_grab(entity_id, pred) {
                    // Keep physical grip_held: no rising edge until the user releases.
                    // Swallow reject latch so Intent does not resurrect GRAB.
                    let _ = shared
                        .owned_prediction
                        .lock()
                        .ok()
                        .map(|mut o| o.take_grab_rejected());
                    self.held_grab = None;
                } else {
                    self.world_ui_volatile.cancel_drags();
                }
                self.last_grab_scale_scrub = None;
            }
        }
        if !self.ui.state.open && !self.context_radial.open && !resuming_from_yield {
            if let Some(held) = self.held_grab.as_mut() {
                apply_stick_grab_manipulate(held, input.stick[hand_index(held.hand)], dt);
            }
        }
        // Run locomotion after this frame's Dash / Context / Grab state is resolved so stick
        // masking matches the current frame with zero 1-frame lag or dual-action conflict (#562).
        let pre_loco_yaw = self.view_yaw;
        self.apply_locomotion(input, dt, shared);
        let mut floor_model = make_floor_model(self.view_yaw);
        if self.view_yaw.to_bits() != pre_loco_yaw.to_bits()
            && !self.ui.state.open
            && !self.context_radial.open
            && !lens_blocks_world
            && !garden_blocks_world
            && self.held_grab.is_none()
            && !resuming_from_yield
        {
            // Refresh open-air laser hit against the post-turn floor_model so rendered world,
            // highlight, and laser tip stay aligned on turn frames with zero 1-frame lag.
            let pre_floor_model = make_floor_model(pre_loco_yaw);
            let stage_to_header_space = pre_floor_model * floor_model.inverse();
            let user_scale = shared.user_scale_uniform();
            *world_hit_pairs = [
                self.filter_world_hit_against_lens(
                    smooth_left,
                    stage_to_header_space,
                    user_scale,
                    pick_hand_world_hit(
                        HandSide::Left,
                        smooth_left,
                        floor_model,
                        grabbable_boxes,
                        box_defs,
                        shared,
                    ),
                ),
                self.filter_world_hit_against_lens(
                    smooth_right,
                    stage_to_header_space,
                    user_scale,
                    pick_hand_world_hit(
                        HandSide::Right,
                        smooth_right,
                        floor_model,
                        grabbable_boxes,
                        box_defs,
                        shared,
                    ),
                ),
            ];
        }
        let held_before_aim = self.held_grab.map(|h| h.entity_id);
        let held_intent = resolve_held_grab_world_aim(
            &mut self.held_grab,
            self.context_radial.open,
            smooth_left,
            smooth_right,
            floor_model,
        );
        // Tracking loss clears `held_grab` inside resolve without the grip-release path.
        if held_before_aim.is_some() && self.held_grab.is_none() && grab_release.is_none() {
            shared.clear_held_grab_prediction();
        }

        self.step_bimanual_grab_scale(
            smooth_left,
            smooth_right,
            floor_model,
            grabbable_boxes,
            box_defs,
            resuming_from_yield,
            suppress_world_grab,
            lens_blocks_world,
            shared,
            &mut grab_scale_cmds,
        );
        self.step_user_scale(
            smooth_left,
            smooth_right,
            resuming_from_yield,
            suppress_world_grab,
            lens_blocks_world,
            user_root_xyz,
            shared,
            &mut floor_model,
        );

        if let Some((entity_id, tip, rot)) = held_intent {
            let pred = crate::sync::owned_prediction::PredictionPose::xyz_quat(
                tip.x, tip.y, tip.z, rot.x, rot.y, rot.z, rot.w,
            );
            shared.predict_held_grab(Some(entity_id), Some(pred));
        }
        if let Ok(mut slot) = shared.intent.lock() {
            write_grab_intent(&mut slot, held_intent);
        }
        if !grab_scale_cmds.is_empty() {
            if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                q.extend(grab_scale_cmds);
            }
        }

        GrabStepOutput {
            floor_model,
            grab_released_this_frame,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn step_bimanual_grab_scale(
        &mut self,
        smooth_left: Option<(Vec3, Quat)>,
        smooth_right: Option<(Vec3, Quat)>,
        floor_model: Mat4,
        grabbable_boxes: &[(u32, EntityPose)],
        box_defs: &BoxDefs,
        resuming_from_yield: bool,
        suppress_world_grab: bool,
        lens_blocks_world: bool,
        shared: &SharedState,
        grab_scale_cmds: &mut Vec<SpatialLensCommand>,
    ) {
        // s-697: world Grab bimanual Scale (same entity + both grips → hand-distance ratio).
        // Independent of Lens Gizmo `tick_two_hand` (blocked while `held_grab` is Some).
        if self.ui.state.open
            || self.context_radial.open
            || resuming_from_yield
            || suppress_world_grab
            || lens_blocks_world
        {
            return;
        }
        let Some(held) = self.held_grab.as_mut() else {
            return;
        };
        let both = self.grip_held[0] && self.grip_held[1];
        let opp = opposite_hand(held.hand);
        let opp_smooth = match opp {
            HandSide::Left => smooth_left,
            HandSide::Right => smooth_right,
        };
        let opp_hit = if both {
            pick_hand_world_hit(
                opp,
                opp_smooth,
                floor_model,
                grabbable_boxes,
                box_defs,
                shared,
            )
            .map(|(hit, _)| hit.entity_id)
        } else {
            None
        };
        // Latch on rising same-entity hit; keep while both grips held (tolerate brief ray misses).
        let (next_latched, clear_start) =
            xr_bimanual_latch_update(held.bimanual_latched, both, held.entity_id, opp_hit);
        held.bimanual_latched = next_latched;
        if clear_start {
            held.bimanual_start_dist = None;
        }
        let active = xr_bimanual_grab_scale_active(
            held.entity_id,
            both,
            if held.bimanual_latched {
                Some(held.entity_id)
            } else {
                opp_hit
            },
        );
        if !active {
            return;
        }
        let inv_floor = floor_model.inverse();
        // Smoothed aim origins: same space as opposite-hand hit gate.
        let left_w = smooth_left.map(|(p, _)| inv_floor.transform_point3(p));
        let right_w = smooth_right.map(|(p, _)| inv_floor.transform_point3(p));
        let (Some(lp), Some(rp)) = (left_w, right_w) else {
            return;
        };
        let dist = (lp - rp).length();
        if held.bimanual_start_dist.is_none()
            && dist.is_finite()
            && dist >= XR_BIMANUAL_MIN_HAND_DIST
        {
            held.bimanual_start_dist = Some(dist);
            held.bimanual_base_scale = held.current_scale;
        }
        let Some(start_dist) = held.bimanual_start_dist else {
            return;
        };
        let next =
            xr_bimanual_uniform_scale_from_hand_dist(held.bimanual_base_scale, start_dist, dist);
        if next == held.current_scale {
            return;
        }
        let preview_ok = shared
            .owned_prediction
            .lock()
            .ok()
            .is_some_and(|mut owned| owned.set_held_scale(held.entity_id, next));
        if !preview_ok {
            return;
        }
        held.current_scale = next;
        let min = Duration::from_millis(alchemy_client_core::gizmo::GIZMO_SCRUB_PUT_MIN_MS);
        let due = self
            .last_grab_scale_scrub
            .is_none_or(|t| t.elapsed() >= min);
        if due {
            let aim = held.last_world_aim;
            let rot = held.world_rot;
            grab_scale_cmds.push(SpatialLensCommand::VolatileTransformScrub {
                entity_id: held.entity_id,
                pos: [f64::from(aim.x), f64::from(aim.y), f64::from(aim.z)],
                rot: [
                    f64::from(rot.x),
                    f64::from(rot.y),
                    f64::from(rot.z),
                    f64::from(rot.w),
                ],
                scale: [f64::from(next[0]), f64::from(next[1]), f64::from(next[2])],
                dirty_mask: alchemy_protocol::scrub_dirty::SCALE_X
                    | alchemy_protocol::scrub_dirty::SCALE_Y
                    | alchemy_protocol::scrub_dirty::SCALE_Z,
            });
            self.last_grab_scale_scrub = Some(Instant::now());
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn step_user_scale(
        &mut self,
        smooth_left: Option<(Vec3, Quat)>,
        smooth_right: Option<(Vec3, Quat)>,
        resuming_from_yield: bool,
        suppress_world_grab: bool,
        lens_blocks_world: bool,
        user_root_xyz: Vec3,
        shared: &SharedState,
        floor_model: &mut Mat4,
    ) {
        // s-698: Context Scale ON + empty hands + both grips → UserRoot self scale.
        // Yields to s-697 whenever `held_grab` is active (object bimanual wins).
        // Hand distance is measured in stage space so the ratio is independent of floor scale.
        let both_grips = self.grip_held[0] && self.grip_held[1];
        let user_scale_ok =
            xr_user_scale_gate(shared.scale_mode(), self.held_grab.is_some(), both_grips);
        if user_scale_ok
            && !self.ui.state.open
            && !self.context_radial.open
            && !resuming_from_yield
            && !suppress_world_grab
            && !lens_blocks_world
        {
            if let (Some((lp, _)), Some((rp, _))) = (smooth_left, smooth_right) {
                let dist = (lp - rp).length();
                if self.user_scale_start_dist.is_none()
                    && dist.is_finite()
                    && dist >= XR_BIMANUAL_MIN_HAND_DIST
                {
                    self.user_scale_start_dist = Some(dist);
                    self.user_scale_base = shared.user_scale_uniform();
                }
                if let Some(start_dist) = self.user_scale_start_dist {
                    let next = xr_user_scale_uniform_from_hand_dist(
                        self.user_scale_base,
                        start_dist,
                        dist,
                    );
                    if (next - shared.user_scale_uniform()).abs() > f32::EPSILON {
                        shared.set_user_scale_uniform(next);
                        // Same-frame draw uses refreshed floor; early-frame pick converges next tick.
                        *floor_model =
                            xr_floor_model_from_user_root(user_root_xyz, self.view_yaw, next);
                    }
                }
            }
        } else {
            self.user_scale_start_dist = None;
        }
    }
}
