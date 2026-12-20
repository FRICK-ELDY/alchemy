//! XR Spatial Lens, Virtual Keyboard text editing, two-hand manipulation, and 3D Gizmo
//! drag step (S10 / S14 / S15).
//!
//! Guarantees: keyboard ray hits consume the pointer before Lens/Gizmo; sweeping a held
//! trigger onto the keyboard never fires a spurious rising-edge press.
//! Non-guarantees: panel GPU packing (see [`super::ui_pack`]) or laser drawing.

use std::sync::Arc;

use glam::{Mat4, Quat, Vec3};

use super::super::super::input::{pose_to_ray, ray_hit_keyboard_board, LASER_TIP_GAP};
use super::super::laser::ray_to_world;
use super::super::{XrFrameCore, PRIMARY_TRIGGER_THRESHOLD};
use crate::context_radial::HandSide;
use crate::scene::SharedState;
use crate::spatial_lens::{
    FrameViewPair, InteractionLaserConfig, LaserCursorKind, SpatialLensCommand,
    SpatialLensPointerInput,
};
use crate::virtual_keyboard::{KeyboardEvent, PressResult};

pub(super) struct LensStepOutput {
    pub(super) lens_active: bool,
    pub(super) kb_tip_stage: Option<(Vec3, LaserCursorKind)>,
    pub(super) gizmo_mesh: Option<Arc<alchemy_client_core::gizmo::GizmoMeshData>>,
    pub(super) ref_bind_consumed: bool,
}

impl XrFrameCore {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_spatial_lens(
        &mut self,
        head_pos: Vec3,
        head_orient: Quat,
        aim_left_pose: Option<(Vec3, Quat)>,
        aim_right_pose: Option<(Vec3, Quat)>,
        smooth_aim_pose: Option<(Vec3, Quat)>,
        laser_hand: Option<HandSide>,
        trigger: [f32; 2],
        select_bool: bool,
        select_down_for_ui: bool,
        context_closed_this_frame: bool,
        grab_released_this_frame: bool,
        world_hit_id: Option<u32>,
        floor_model: Mat4,
        spatial_laser_cfg: &InteractionLaserConfig,
        shared: &SharedState,
    ) -> LensStepOutput {
        // Sync room-shared SceneInspector Slot once before gating `lens_active` so peer-spawned
        // inspector panels appear immediately in XR too without duplicate per-frame sync (s-886).
        let frame = FrameViewPair::new(
            shared.epoch.display_frame_snapshot(),
            shared.scene_store.load(),
        );
        if let Some(sync_cmd) = self
            .lens
            .sync_shared_slot_from_scene(shared, &frame, floor_model)
        {
            if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                q.push(sync_cmd);
            }
        }

        // S10: Device-agnostic Spatial Lens driven by active XR hand laser + trigger + Virtual Keyboard.
        let lens_active = self.lens.is_visible()
            && !self.ui.state.open
            && !self.context_radial.open
            && !context_closed_this_frame;
        let lens_trigger = match laser_hand {
            Some(HandSide::Left) => trigger[0],
            Some(HandSide::Right) => trigger[1],
            None => 0.0,
        }
        .max(if select_bool { 1.0 } else { 0.0 });
        let lens_primary_down = select_down_for_ui || lens_trigger >= PRIMARY_TRIGGER_THRESHOLD;
        let mut lens_kb_tip_stage: Option<(Vec3, LaserCursorKind)> = None;
        let mut gizmo_mesh: Option<Arc<alchemy_client_core::gizmo::GizmoMeshData>> = None;
        let mut ref_bind_consumed = false;

        if lens_active {
            let stage_ray_opt = smooth_aim_pose.map(|(p, o)| pose_to_ray(p, o));

            let editing_text = self.lens.is_editing_text();
            self.lens_keyboard.set_visible(editing_text);
            let mut kb_consumed_ray = false;
            if editing_text {
                if let Some(stage_ray) = stage_ray_opt {
                    if let Some(kb_hit) = ray_hit_keyboard_board(head_pos, head_orient, stage_ray) {
                        kb_consumed_ray = true;
                        self.lens_keyboard.set_pointer(kb_hit.px, kb_hit.py);
                        let kb_rising = lens_primary_down && !self.lens_kb_primary_was_down;
                        if kb_rising {
                            if let PressResult::Consumed(Some(ev)) =
                                self.lens_keyboard.press(kb_hit.px, kb_hit.py)
                            {
                                if let Some(act) = self.apply_lens_keyboard_event(ev) {
                                    if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                                        q.push(SpatialLensCommand::Action(act));
                                    }
                                }
                            }
                        }
                        let len = (kb_hit.t - LASER_TIP_GAP).max(0.01);
                        lens_kb_tip_stage = Some((
                            stage_ray.origin + stage_ray.dir * len,
                            LaserCursorKind::Text,
                        ));
                    } else {
                        self.lens_keyboard.clear_pointer();
                    }
                } else {
                    self.lens_keyboard.clear_pointer();
                }
            }
            // Track raw trigger state regardless of keyboard hit so sweeping an already-held
            // trigger onto the keyboard never fires a spurious rising-edge press.
            let lens_trigger_rising = lens_primary_down && !self.lens_kb_primary_was_down;
            self.lens_kb_primary_was_down = lens_primary_down;
            self.lens_kb_hit_active = kb_consumed_ray;

            let mut cmds = self.lens.tick_without_slot_sync(
                SpatialLensPointerInput {
                    eye_pos: head_pos,
                    ray: if kb_consumed_ray { None } else { stage_ray_opt },
                    ray_already_smoothed: true,
                    primary_down: !kb_consumed_ray && lens_primary_down && self.held_grab.is_none(),
                    trigger_analog: if kb_consumed_ray || self.held_grab.is_some() {
                        0.0
                    } else {
                        lens_trigger
                    },
                    active_grab_entity: self.held_grab.map(|g| g.entity_id),
                },
                shared,
                &frame,
                spatial_laser_cfg,
            );
            // S15: XR laser reference bind — trigger rising edge on a world entity while
            // off-panel completes pending EntityRef / ComponentRef binding.
            if !kb_consumed_ray
                && lens_trigger_rising
                && self.lens.hit_t().is_none()
                && !self.lens.gizmo.captures_pointer()
                && self.lens.state.is_ref_bind_pending()
            {
                if let Some(eid) = world_hit_id {
                    if let Some(act) = self.lens.state.try_complete_world_ref_bind(eid, &frame) {
                        cmds.push(SpatialLensCommand::Action(act));
                        ref_bind_consumed = true;
                    }
                }
            }
            if !cmds.is_empty() {
                if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                    q.extend(cmds);
                }
            }
            // S14: OpenXR two-hand scale/rotate & 3D Gizmo laser drag in world space.
            // Collect selected targets once and share across both paths.
            let gizmo_targets = self.lens.collect_selected_gizmo_targets(shared, &frame);
            let inv_floor = floor_model.inverse();
            let left_world = aim_left_pose.map(|(p, _)| inv_floor.transform_point3(p));
            let right_world = aim_right_pose.map(|(p, _)| inv_floor.transform_point3(p));
            let two_hand_blocked = self.ui.state.open
                || self.context_radial.open
                || self.held_grab.is_some()
                || grab_released_this_frame;
            // On the handoff frame where a 1-frame-early single-hand Grab is releasing,
            // withhold `both_grab_down` so `two_hand_was_down` stays `false` and the next
            // frame sees a clean rising edge into `TwoHandManipState::begin`.
            let both_grips_for_two_hand =
                self.grip_held[0] && self.grip_held[1] && !grab_released_this_frame;
            let two_hand_cmds = self.lens.tick_two_hand_with_targets(
                &gizmo_targets,
                left_world,
                right_world,
                both_grips_for_two_hand,
                two_hand_blocked,
            );
            let world_ray = if kb_consumed_ray {
                None
            } else {
                stage_ray_opt.map(|r| ray_to_world(r, floor_model))
            };
            let cam_world = inv_floor.transform_point3(head_pos);
            let (gizmo_cmds, mesh) = self.lens.tick_gizmo_with_targets(
                &gizmo_targets,
                cam_world,
                world_ray,
                !kb_consumed_ray && lens_primary_down,
                two_hand_blocked,
            );
            gizmo_mesh = mesh
                .is_some()
                .then(|| self.lens.gizmo.cached_mesh_arc())
                .flatten();
            if !two_hand_cmds.is_empty() || !gizmo_cmds.is_empty() {
                if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                    q.extend(two_hand_cmds);
                    q.extend(gizmo_cmds);
                }
            }
            self.lens_keyboard.set_visible(self.lens.is_editing_text());
        } else {
            if self.lens.is_visible() && !context_closed_this_frame {
                self.lens.suspend_interaction(shared);
            }
            self.lens.gizmo.cancel();
            self.lens_keyboard.set_visible(false);
            self.lens_kb_hit_active = false;
            self.lens_kb_primary_was_down = lens_primary_down;
        }

        LensStepOutput {
            lens_active,
            kb_tip_stage: lens_kb_tip_stage,
            gizmo_mesh,
            ref_bind_consumed,
        }
    }

    /// Route an XR Virtual Keyboard event into Name or Hierarchy-filter editing (S10 / S13 / P2-2).
    pub(in crate::surface::xr::core) fn apply_lens_keyboard_event(
        &mut self,
        ev: KeyboardEvent,
    ) -> Option<crate::spatial_lens::InspectorAction> {
        match ev {
            KeyboardEvent::Text(text) => {
                self.lens.on_text_input(&text);
                None
            }
            KeyboardEvent::Backspace => {
                self.lens.on_backspace();
                None
            }
            KeyboardEvent::Enter | KeyboardEvent::Hide => {
                if self.lens.is_editing_hierarchy_filter() {
                    self.lens.finish_hierarchy_filter_edit();
                    None
                } else {
                    self.lens.finish_name_edit()
                }
            }
            KeyboardEvent::ImeToggle | KeyboardEvent::ImeCycleProfile => None,
        }
    }
}
