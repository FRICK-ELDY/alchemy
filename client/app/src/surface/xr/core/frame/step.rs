//! Main active-frame orchestration for [`XrFrameCore::step`].
//!
//! Guarantees: deterministic execution order from `XrInputSample` to `XrFrameDraw` across
//! laser smoothing, menu/context edges, world Grab/scales, locomotion, Context Radial,
//! Dash pointer, Spatial Lens, laser beam packing, UI panel packing, and click dispatch.
//! Non-guarantees: OpenXR I/O or GPU command submission.

use glam::Vec3;

use super::super::super::input::pose_to_ray;
use super::super::super::sample::XrInputSample;
use super::super::grab_scale::{
    hand_index, resolve_active_aim_pose, xr_floor_model_from_user_root, HeldGrabState,
};
use super::super::laser::select_laser_hand;
use super::super::{XrFrameCore, XrFrameDraw, PRIMARY_TRIGGER_THRESHOLD};
use super::grab_step::pick_hand_world_hit;
use crate::context_radial::HandSide;
use crate::scene::{BoxDefs, EntityPose, SharedState};
use crate::world_hit::BoxHit;

impl XrFrameCore {
    /// Filter a single hand's world-space grab candidate against the active Spatial Lens panel
    /// using that hand's own stage ray and converting stage distance to world distance
    /// (`t_world = t_stage * user_scale`) so Left/Right hands and `user_scale != 1.0` stay accurate (s-886).
    pub(super) fn filter_world_hit_against_lens(
        &self,
        aim_pose: Option<(Vec3, glam::Quat)>,
        stage_to_header_space: glam::Mat4,
        user_scale: f32,
        pair: Option<(BoxHit, HeldGrabState)>,
    ) -> Option<(BoxHit, HeldGrabState)> {
        let (hit, state) = pair?;
        if !self.lens.is_visible() {
            return Some((hit, state));
        }
        let lens_hit_t_world = aim_pose.and_then(|(pos, orient)| {
            let stage_ray = pose_to_ray(pos, orient);
            let header_ray = if stage_to_header_space == glam::Mat4::IDENTITY {
                stage_ray
            } else {
                let origin = stage_to_header_space.transform_point3(stage_ray.origin);
                let dir = stage_to_header_space
                    .transform_vector3(stage_ray.dir)
                    .normalize_or_zero();
                if !origin.is_finite() || dir.length_squared() <= 1e-8 {
                    return None;
                }
                crate::world_hit::Ray { origin, dir }
            };
            self.lens
                .headers
                .iter()
                .filter_map(|h| {
                    crate::spatial_lens::hit::ray_panel_uv(header_ray, h).map(|(t, _)| t)
                })
                .reduce(f32::min)
                .map(|t_stage| t_stage * user_scale)
        });
        let (inspector_slot_ids, inspector_slot_len) = self.lens.shared_slot_entity_ids();
        crate::spatial_lens::shared_slot::inspector_allows_grab_hit_multi(
            &inspector_slot_ids[..inspector_slot_len],
            lens_hit_t_world,
            state.entity_id,
            hit.t,
        )
        .then_some((hit, state))
    }

    fn log_box_count_if_changed(
        &mut self,
        shared: &SharedState,
        box_defs: &BoxDefs,
        grabbable_boxes: &[(u32, EntityPose)],
    ) {
        let draw_box_count = shared
            .world
            .lock()
            .ok()
            .map(|w| {
                w.entities
                    .keys()
                    .filter(|id| box_defs.half_extents.contains_key(id))
                    .count()
            })
            .unwrap_or(0);
        if self.logged_box_count != Some(draw_box_count) {
            if draw_box_count == 0 {
                log::warn!("XR: no Manifest boxes in entity map yet (waiting for host frame)");
            } else if let Some((_, p0)) = grabbable_boxes.first() {
                log::info!(
                    "XR boxes ready: draw={} grab={} first=({:.2},{:.2},{:.2})",
                    draw_box_count,
                    grabbable_boxes.len(),
                    p0.x,
                    p0.y,
                    p0.z
                );
            } else {
                log::info!(
                    "XR boxes ready: draw={} grab=0 (non-grabbable cuboids only)",
                    draw_box_count
                );
            }
            self.logged_box_count = Some(draw_box_count);
        }
    }

    /// Full active-frame logic. Caller must only invoke this when
    /// `vr_active && should_render` after wait/begin, with a freshly filled `input`.
    ///
    /// `_targets` is reserved for x0121 GPU-in-core; P0 leaves GPU draw to the session.
    pub fn step(
        &mut self,
        input: &XrInputSample,
        dt: f32,
        shared: &SharedState,
        _targets: Option<super::super::super::backend::EyeTargets<'_>>,
    ) -> XrFrameDraw {
        debug_assert!(
            input.vr_active && input.should_render,
            "step requires active present; use on_empty_compositor_frame otherwise"
        );
        self.laser.note_rendered_frame();
        let resuming_from_yield = self.pending_resume_snap;
        if self.pending_resume_snap {
            self.laser.clear_had();
            self.pending_resume_snap = false;
        }

        let box_defs = shared.box_defs_snapshot();
        shared.begin_display_frame();
        let scene_now = shared.scene_store.load();
        self.tools.sync_from_scene(&scene_now);
        self.dual_editor.sync_from_scene(&scene_now);
        let user_root = shared.user_root_pose();
        let user_root_xyz = Vec3::new(user_root.x, user_root.y, user_root.z);
        let pick_floor_model = xr_floor_model_from_user_root(
            user_root_xyz,
            self.view_yaw,
            shared.user_scale_uniform(),
        );
        let (grabbable_boxes, _) = shared.grabbable_display_poses();
        self.log_box_count_if_changed(shared, &box_defs, &grabbable_boxes);

        let (head_pos, head_orient) = input.head;
        let aim_left_pose = input.aim[0];
        let aim_right_pose = input.aim[1];
        let laser_cfg = self.ui.state.laser;
        let mut smooth_left = self
            .laser
            .smooth_hand(HandSide::Left, aim_left_pose, &laser_cfg, dt);
        let mut smooth_right =
            self.laser
                .smooth_hand(HandSide::Right, aim_right_pose, &laser_cfg, dt);

        self.apply_menu_edge(input.menu);
        self.step_context_buttons_and_voice(
            input,
            head_orient,
            aim_left_pose,
            aim_right_pose,
            &mut smooth_left,
            &mut smooth_right,
            shared,
        );

        let mut smooth_aim_pose = smooth_right.or(smooth_left);
        let mut smooth_owner_aim = match self.context_radial.owner {
            Some(HandSide::Left) => smooth_left,
            Some(HandSide::Right) => smooth_right,
            None => smooth_aim_pose,
        };
        let lens_blocks_world = self.lens.is_visible()
            && (self.lens_kb_hit_active
                || (self.lens.hit_t().is_some()
                    && self.lens.state.shared_slot_entity_id.is_none()));
        let mut world_hit_pairs: [Option<(BoxHit, HeldGrabState)>; 2] = if !self.ui.state.open
            && !self.context_radial.open
            && !lens_blocks_world
            && self.held_grab.is_none()
            && !resuming_from_yield
        {
            let user_scale = shared.user_scale_uniform();
            [
                self.filter_world_hit_against_lens(
                    smooth_left,
                    glam::Mat4::IDENTITY,
                    user_scale,
                    pick_hand_world_hit(
                        HandSide::Left,
                        smooth_left,
                        pick_floor_model,
                        &grabbable_boxes,
                        &box_defs,
                        shared,
                    ),
                ),
                self.filter_world_hit_against_lens(
                    smooth_right,
                    glam::Mat4::IDENTITY,
                    user_scale,
                    pick_hand_world_hit(
                        HandSide::Right,
                        smooth_right,
                        pick_floor_model,
                        &grabbable_boxes,
                        &box_defs,
                        shared,
                    ),
                ),
            ]
        } else {
            [None, None]
        };

        let select_bool = input.select;
        let trigger_down = input.trigger[0] >= PRIMARY_TRIGGER_THRESHOLD
            || input.trigger[1] >= PRIMARY_TRIGGER_THRESHOLD;
        let select_down_for_ui = select_bool || trigger_down;
        if shared.overlay_asset_home_status(&mut self.ui.state.connection.home_status) {
            self.ui.state.open = true;
            self.ui.state.tab = crate::system_ui::DashTab::Home;
            self.ui.mark_dash_logic_dirty();
            self.ui.rebuild();
        }
        if self.ui.state.open {
            self.context_radial.close();
            self.context_board = None;
            self.context_leave_miss = 0;
            self.context_pending_anchor = None;
        }

        // s-995: Step client-local onboarding garden before shared-world Grab so garden
        // crystal/pedestal interactions never invoke or conflict with shared-world Grab.
        let garden_select_hand = select_laser_hand(
            self.context_radial.open,
            self.context_radial.owner,
            None,
            smooth_left,
            smooth_right,
            input.trigger,
            laser_cfg.laser_show_primary_min,
        );
        let (garden_out, garden_frame, garden_visible) = self.step_xr_garden(
            input,
            head_pos,
            head_orient,
            smooth_left,
            smooth_right,
            garden_select_hand,
            resuming_from_yield,
            shared,
            std::time::Instant::now(),
        );
        let garden_blocks_world = garden_visible && !self.lens.is_visible();
        if garden_blocks_world
            || garden_out.consumed_any
            || self.xr_garden_input.dragging_hand().is_some()
        {
            world_hit_pairs = [None, None];
        }

        let grab_out = self.step_world_grab_and_scales(
            input,
            dt,
            shared,
            user_root_xyz,
            smooth_left,
            smooth_right,
            &grabbable_boxes,
            &box_defs,
            lens_blocks_world,
            garden_blocks_world,
            resuming_from_yield,
            &mut world_hit_pairs,
        );
        let floor_model = grab_out.floor_model;

        let spatial_laser_cfg = self.ui.state.laser;
        let ctx_out = self.step_context_radial(
            input,
            head_pos,
            head_orient,
            aim_left_pose,
            aim_right_pose,
            &mut smooth_left,
            &mut smooth_right,
            &mut smooth_owner_aim,
            select_bool,
            select_down_for_ui,
            &spatial_laser_cfg,
            dt,
            floor_model,
            shared,
        );
        let context_closed_this_frame = ctx_out.closed_this_frame;

        let laser_hand = if context_closed_this_frame {
            // Avoid a 1-frame mismatch where world_hit_pairs and grab hold ran while Context was
            // still open before leave_close cleared context_board.
            None
        } else {
            select_laser_hand(
                self.context_radial.open,
                self.context_radial.owner,
                self.held_grab
                    .map(|g| g.hand)
                    .or(self.ref_grab_hand)
                    .or_else(|| self.dual_editor.active_hand()),
                smooth_left,
                smooth_right,
                input.trigger,
                spatial_laser_cfg.laser_show_primary_min,
            )
        };
        let active_world_hit = laser_hand.and_then(|hand| world_hit_pairs[hand_index(hand)]);
        let world_hit_raw = active_world_hit.map(|(hit, _)| hit);
        let world_hit_id = active_world_hit.map(|(_, state)| state.entity_id);
        // Keep Dash UI hover / click ray and rendered laser hand unified (#560).
        smooth_aim_pose = resolve_active_aim_pose(laser_hand, smooth_left, smooth_right);
        // Gate Dash/UI click on the active laser hand's own trigger (never fire a Dash click
        // from the opposite hand's garden crystal trigger press).
        let active_hand_trigger = match laser_hand {
            Some(HandSide::Left) => input.trigger[0] >= PRIMARY_TRIGGER_THRESHOLD,
            Some(HandSide::Right) => input.trigger[1] >= PRIMARY_TRIGGER_THRESHOLD,
            None => false,
        };
        let laser_hand_used_by_garden =
            laser_hand.is_some_and(|h| garden_out.consumed_hands[hand_index(h)]);
        let select_down_for_dash = if laser_hand_used_by_garden {
            false
        } else if laser_hand.is_some() {
            select_bool || active_hand_trigger
        } else {
            false
        };

        if self.ui.state.open {
            self.ui.prepare_dash_frame();
        }

        let (dash_click_target, dash_tip_stage, dash_cursor_kind) = self.resolve_dash_pointer_step(
            head_pos,
            head_orient,
            smooth_aim_pose,
            laser_hand,
            input.trigger,
            select_bool,
            select_down_for_dash,
            &spatial_laser_cfg,
            dt,
        );

        let lens_out = self.step_spatial_lens(
            head_pos,
            head_orient,
            aim_left_pose,
            aim_right_pose,
            smooth_aim_pose,
            laser_hand,
            input.trigger,
            select_bool,
            select_down_for_ui,
            context_closed_this_frame,
            grab_out.grab_released_this_frame,
            floor_model,
            &spatial_laser_cfg,
            shared,
        );

        let dual_editor_trigger_consumed = self.step_xr_dual_editor_trigger(
            smooth_left,
            smooth_right,
            laser_hand,
            input.trigger,
            select_bool,
            floor_model,
            shared,
        );

        let ui_out = self.pack_ui_and_world_panels(
            head_pos,
            head_orient,
            smooth_aim_pose,
            laser_hand,
            input.trigger,
            select_bool,
            dash_click_target,
            world_hit_raw,
            world_hit_id,
            grab_out.grab_released_this_frame,
            select_down_for_ui,
            dual_editor_trigger_consumed,
            &spatial_laser_cfg,
            dt,
            floor_model,
            shared,
        );

        self.step_xr_tool_tip_select(
            input.trigger,
            select_bool,
            laser_hand,
            head_orient,
            smooth_left,
            smooth_right,
            &world_hit_pairs,
            context_closed_this_frame,
            grab_out.grab_released_this_frame,
            resuming_from_yield,
            dual_editor_trigger_consumed,
            ui_out.xr_world_ui_hit,
            lens_out.lens_active,
            floor_model,
            shared,
        );

        let laser_beams = self.build_laser_beams(
            aim_left_pose,
            aim_right_pose,
            smooth_left,
            smooth_right,
            input.trigger,
            &spatial_laser_cfg,
            context_closed_this_frame,
            lens_out.lens_active,
            laser_hand,
            &world_hit_pairs,
            world_hit_raw,
            world_hit_id,
            dash_tip_stage,
            dash_cursor_kind,
            ctx_out.sticky_tip,
            lens_out.kb_tip_stage,
            ui_out.xr_world_ui_tip_stage,
            &garden_out,
            floor_model,
            shared,
        );

        let highlight = self.held_grab.map(|g| g.entity_id).or(world_hit_id);

        self.handle_select_click(
            select_down_for_dash,
            dash_click_target,
            laser_hand,
            ui_out.xr_world_ui_hit,
            shared,
        );
        self.ui.push_dash_logic(shared);

        // s-1111: Publish XR-tracked world-space anchors for local avatar secondary-bone XPBD.
        let xr_anchors = crate::scene::avatar_rig::derive_local_xr_avatar_anchors(
            (head_pos, head_orient),
            aim_left_pose,
            aim_right_pose,
            floor_model,
            shared.user_scale_uniform(),
        );
        shared.set_local_xr_avatar_anchors(xr_anchors);

        XrFrameDraw {
            floor_model,
            highlight,
            laser_beams,
            gizmo_mesh: lens_out.gizmo_mesh,
            draw_ui_panels: ui_out.draw_ui_panels,
            garden_frame,
            garden_quality_prefs: self.garden_quality_prefs(),
            head: (head_pos, head_orient),
            smooth_aim: smooth_aim_pose,
        }
    }
}
