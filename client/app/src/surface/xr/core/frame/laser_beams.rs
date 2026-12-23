//! Per-frame stage-space Bezier laser beam assembly and dense GPU slot packing (s-554 / #556).
//!
//! Guarantees: beams are densely packed into `[Option<LaserBeamDraw>; LASER_BEAM_SLOTS]`
//! with context-sensitive tip cursors matching Dash, Context Radial, Grab, Lens, and world hits.
//! Non-guarantees: laser smoothing or UI stickiness state (see [`super::super::laser`]).

use glam::{Mat4, Quat, Vec3};

use super::super::super::input::{
    laser_length_context_board, laser_length_from_world_hit, pose_to_ray, LASER_TIP_GAP,
    OPEN_AIR_LASER_LENGTH,
};
use super::super::super::wgpu_overlays::{LaserBeamDraw, LASER_BEAM_SLOTS};
use super::super::grab_scale::{grab_anchor_stage_pos, hand_index, HeldGrabState};
use super::super::laser::{xr_laser_draw_hands, XrLaserDrawHandsInput};
use super::super::{XrFrameCore, UI_CANVAS_H, UI_CANVAS_W};
use crate::context_radial::{self, HandSide};
use crate::gateway_scene::{XrGardenCursorKind, XrGardenStepOutput};
use crate::scene::SharedState;
use crate::spatial_lens::{
    canvas_uv_to_world_pos, GpuPanelHeader, InteractionLaserConfig, LaserCursorKind,
    QuadraticBezier3,
};
use crate::system_ui::dash_panel::context_board_world_matrix;
use crate::world_hit::BoxHit;

impl XrFrameCore {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_laser_beams(
        &self,
        aim_left_pose: Option<(Vec3, Quat)>,
        aim_right_pose: Option<(Vec3, Quat)>,
        smooth_left: Option<(Vec3, Quat)>,
        smooth_right: Option<(Vec3, Quat)>,
        trigger: [f32; 2],
        spatial_laser_cfg: &InteractionLaserConfig,
        context_closed_this_frame: bool,
        lens_active: bool,
        laser_hand: Option<HandSide>,
        world_hit_pairs: &[Option<(BoxHit, HeldGrabState)>; 2],
        world_hit_raw: Option<BoxHit>,
        world_hit_id: Option<u32>,
        dash_tip_stage: Option<Vec3>,
        dash_cursor_kind: LaserCursorKind,
        context_sticky_tip: Option<([f32; 2], bool)>,
        lens_kb_tip_stage: Option<(Vec3, LaserCursorKind)>,
        world_ui_tip_stage: Option<(Vec3, LaserCursorKind)>,
        garden_out: &XrGardenStepOutput,
        floor_model: Mat4,
        shared: &SharedState,
    ) -> [Option<LaserBeamDraw>; LASER_BEAM_SLOTS] {
        let garden_held_hand = self.xr_garden_input.dragging_hand().map(|idx| {
            if idx == 0 {
                HandSide::Left
            } else {
                HandSide::Right
            }
        });
        let draw_hands = if context_closed_this_frame {
            [None, None]
        } else {
            xr_laser_draw_hands(XrLaserDrawHandsInput {
                context_open: self.context_radial.open,
                context_owner: self.context_radial.owner,
                held_hand: self
                    .held_grab
                    .map(|g| g.hand)
                    .or(self.ref_grab_hand)
                    .or(garden_held_hand),
                lens_active,
                primary_hand: laser_hand,
                smooth_left: smooth_left.is_some(),
                smooth_right: smooth_right.is_some(),
                trigger,
                cfg: spatial_laser_cfg,
            })
        };
        // Dense pack into GPU prepare slots (index ≠ HandSide).
        let mut laser_beams: [Option<LaserBeamDraw>; LASER_BEAM_SLOTS] = [None; LASER_BEAM_SLOTS];
        let mut beam_i = 0usize;
        for hand in [HandSide::Left, HandSide::Right] {
            if draw_hands[hand_index(hand)].is_none() || beam_i >= LASER_BEAM_SLOTS {
                continue;
            }
            let Some((aim_pos, aim_orient)) = (match hand {
                HandSide::Left => smooth_left,
                HandSide::Right => smooth_right,
            }) else {
                continue;
            };
            let raw_orient = match hand {
                HandSide::Left => aim_left_pose.map(|(_, o)| o).unwrap_or(aim_orient),
                HandSide::Right => aim_right_pose.map(|(_, o)| o).unwrap_or(aim_orient),
            };
            let stage_ray = pose_to_ray(aim_pos, aim_orient);
            let raw_dir = pose_to_ray(aim_pos, raw_orient).dir;
            let is_primary = laser_hand == Some(hand);
            let hand_hit = world_hit_pairs[hand_index(hand)];
            let hand_hit_raw = hand_hit.map(|(hit, _)| hit);
            let hand_hit_id = hand_hit.map(|(_, state)| state.entity_id);
            let garden_fb = garden_out.hands[hand_index(hand)];
            let garden_tip_cursor = garden_fb.tip_stage.map(|tip| {
                let kind = match garden_fb.cursor {
                    XrGardenCursorKind::Grab => LaserCursorKind::Grab,
                    XrGardenCursorKind::Hover => LaserCursorKind::Interaction,
                    XrGardenCursorKind::None => LaserCursorKind::Default,
                };
                (tip, kind)
            });
            let (target_stage, cursor) = if self.ui.state.open {
                if is_primary {
                    if let Some(tip) = dash_tip_stage {
                        (tip, dash_cursor_kind)
                    } else if let Some(gt) = garden_tip_cursor {
                        gt
                    } else {
                        (
                            stage_ray.origin + stage_ray.dir * OPEN_AIR_LASER_LENGTH,
                            dash_cursor_kind,
                        )
                    }
                } else if let Some(gt) = garden_tip_cursor {
                    gt
                } else {
                    (
                        stage_ray.origin + stage_ray.dir * OPEN_AIR_LASER_LENGTH,
                        LaserCursorKind::Default,
                    )
                }
            } else if let (true, Some((c, o))) = (self.context_radial.open, self.context_board) {
                if let Some((vis_uv, hovered)) = context_sticky_tip {
                    let (bw, bh) =
                        context_radial::context_board_size(UI_CANVAS_W as f32, UI_CANVAS_H as f32);
                    let header = GpuPanelHeader {
                        world_matrix: context_board_world_matrix(c, o).to_cols_array_2d(),
                        dimensions: [UI_CANVAS_W as f32, UI_CANVAS_H as f32, bw, bh],
                        prim_start_index: 0,
                        prim_count: 0,
                        lod_level: 0,
                        _pad: 0,
                    };
                    let tip = canvas_uv_to_world_pos(&header, vis_uv[0], vis_uv[1], LASER_TIP_GAP);
                    let kind = if hovered {
                        LaserCursorKind::Interaction
                    } else {
                        LaserCursorKind::Default
                    };
                    (tip, kind)
                } else {
                    let len = laser_length_context_board(c, o, stage_ray);
                    (
                        stage_ray.origin + stage_ray.dir * len,
                        LaserCursorKind::Default,
                    )
                }
            } else if let Some(held) = self.held_grab.filter(|h| h.hand == hand) {
                (
                    grab_anchor_stage_pos(
                        held,
                        shared.grab_move_display_pose(held.entity_id),
                        floor_model,
                        stage_ray,
                    ),
                    LaserCursorKind::Grab,
                )
            } else if is_primary {
                if let Some((kb_tip, kb_kind)) = lens_kb_tip_stage {
                    (kb_tip, kb_kind)
                } else if let Some(lens_t) = lens_active.then(|| self.lens.hit_t()).flatten() {
                    let len = (lens_t - LASER_TIP_GAP).max(0.01);
                    (
                        stage_ray.origin + stage_ray.dir * len,
                        self.lens.cursor_kind(),
                    )
                } else if let Some((ui_tip, ui_kind)) = world_ui_tip_stage {
                    (ui_tip, ui_kind)
                } else if let Some(gt) = garden_tip_cursor {
                    gt
                } else {
                    let len = laser_length_from_world_hit(hand_hit_raw.or(world_hit_raw));
                    let eid = hand_hit_id.or(world_hit_id);
                    let kind = if self.ref_grab_hand == Some(hand) && self.lens.is_holding_ref() {
                        LaserCursorKind::RefGrab
                    } else if let Some(eid) = eid {
                        if shared.is_peer_soft_leased(eid) {
                            LaserCursorKind::PeerLocked
                        } else {
                            LaserCursorKind::Grab
                        }
                    } else {
                        LaserCursorKind::Default
                    };
                    (stage_ray.origin + stage_ray.dir * len, kind)
                }
            } else if let Some(gt) = garden_tip_cursor {
                gt
            } else {
                let len = laser_length_from_world_hit(hand_hit_raw);
                let kind = if self.ref_grab_hand == Some(hand) && self.lens.is_holding_ref() {
                    LaserCursorKind::RefGrab
                } else if let Some(eid) = hand_hit_id {
                    if shared.is_peer_soft_leased(eid) {
                        LaserCursorKind::PeerLocked
                    } else {
                        LaserCursorKind::Grab
                    }
                } else {
                    LaserCursorKind::Default
                };
                (stage_ray.origin + stage_ray.dir * len, kind)
            };
            laser_beams[beam_i] = Some(LaserBeamDraw {
                curve: QuadraticBezier3::from_raw_aim(
                    aim_pos.to_array(),
                    raw_dir.to_array(),
                    target_stage.to_array(),
                ),
                cursor,
            });
            beam_i += 1;
        }
        laser_beams
    }
}
