//! Per-frame UI panel packing (Dash, Keyboard, Candidates, Context Radial, Spatial Lens,
//! remote nameplates, and world-space `Canvas` hit-testing/packing).
//!
//! Guarantees: Tier2 atlas frames begin once per slot when dirty; World UI headers are
//! transformed into Stage space (`floor_model`) and hit-tested against current-frame poses.
//! Non-guarantees: GPU upload/draw submission (see `wgpu_session::render`).

use glam::{Mat4, Quat, Vec3};

use super::super::super::input::pose_to_ray;
use super::super::laser::{ray_to_world, DashClickTarget};
use super::super::{XrFrameCore, UI_CANVAS_H, UI_CANVAS_W};
use crate::context_radial;
use crate::scene::SharedState;
use crate::system_ui::dash_panel::{context_board_world_matrix, QUAD_HEIGHT, QUAD_WIDTH};
use crate::virtual_keyboard::{apply_keyboard_hover_colors, build_keyboard_view, PaintDirty};
use crate::world_hit::BoxHit;

pub(super) struct UiPackOutput {
    pub(super) draw_ui_panels: bool,
    pub(super) xr_world_ui_hit: Option<crate::world_ui::WorldUiButtonHit>,
}

impl XrFrameCore {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn pack_ui_and_world_panels(
        &mut self,
        head_pos: Vec3,
        head_orient: Quat,
        smooth_aim_pose: Option<(Vec3, Quat)>,
        dash_click_target: Option<DashClickTarget>,
        world_hit_raw: Option<BoxHit>,
        select_down_for_ui: bool,
        floor_model: Mat4,
        shared: &SharedState,
    ) -> UiPackOutput {
        self.ui_upload_headers.clear();
        self.ui_upload_prims.clear();
        let ui_cw = UI_CANVAS_W as f32;
        let ui_ch = UI_CANVAS_H as f32;
        let dash_key = self.ui.dash_pack_key(ui_cw, ui_ch, QUAD_WIDTH, QUAD_HEIGHT);
        let dash_hud_key = self.ui.dash_hud_key(ui_cw, ui_ch, QUAD_WIDTH, QUAD_HEIGHT);
        let boards_tier2 = self.ui.keyboard_overlay().is_some()
            || self.ui.candidates_overlay().is_some()
            || self.context_radial.open
            || self.lens.is_visible();
        let reuse_dash = self.ui.state.open && self.dash_pack.can_reuse_dash(dash_key);
        if self.ui.state.open && !reuse_dash {
            self.dash_pack.begin_dash_tier2_frame();
        }
        if boards_tier2 {
            self.dash_pack.begin_boards_tier2_frame();
        }
        if self.lens.is_visible() {
            let lens_frame = crate::spatial_lens::FrameViewPair::new(
                shared.epoch.display_frame_snapshot(),
                shared.scene_store.load(),
            );
            self.lens
                .repack_with_tier2(shared, &lens_frame, &mut self.dash_pack.tier2_boards);
        }
        let draw_ui_panels = if self.ui.state.open {
            let (chrome, page, popup) = self.ui.dash_pack_ref();
            let hud = self.ui.dash_hud_ref();
            self.dash_pack.pack_dash_with_hud_into(
                chrome,
                ui_cw,
                ui_ch,
                head_pos,
                head_orient,
                page,
                popup,
                hud,
                0,
                0,
                dash_key,
                dash_hud_key,
                &mut self.ui_upload_headers,
                &mut self.ui_upload_prims,
            );
            if let Some(kb) = self.ui.keyboard_overlay() {
                use crate::virtual_keyboard::{
                    keyboard_board_size, keyboard_board_world_matrix, KB_CANVAS_H, KB_CANVAS_W,
                };
                let (bw, bh) = keyboard_board_size();
                let prim_start = self.ui_upload_prims.len() as u32;
                self.dash_pack.pack_board(
                    kb,
                    KB_CANVAS_W,
                    KB_CANVAS_H,
                    bw,
                    bh,
                    keyboard_board_world_matrix(head_pos, head_orient),
                    1,
                    prim_start,
                );
                if let Some(h) = self.dash_pack.header.take() {
                    self.ui_upload_headers.push(h);
                }
                self.ui_upload_prims
                    .extend_from_slice(&self.dash_pack.prims);
            }
            if let Some(cand) = self.ui.candidates_overlay() {
                use crate::ime_candidates::{
                    candidates_board_size, candidates_board_world_matrix, CAND_CANVAS_H,
                    CAND_CANVAS_W,
                };
                let (bw, bh) = candidates_board_size();
                let prim_start = self.ui_upload_prims.len() as u32;
                let panel_index = self.ui_upload_headers.len() as u16;
                self.dash_pack.pack_board(
                    cand,
                    CAND_CANVAS_W,
                    CAND_CANVAS_H,
                    bw,
                    bh,
                    candidates_board_world_matrix(head_pos, head_orient),
                    panel_index,
                    prim_start,
                );
                if let Some(h) = self.dash_pack.header.take() {
                    self.ui_upload_headers.push(h);
                }
                self.ui_upload_prims
                    .extend_from_slice(&self.dash_pack.prims);
            }
            true
        } else if self.context_radial.open {
            if self.context_view.paint.prims.is_empty() {
                context_radial::build_context_view(&mut self.context_view, &self.context_radial);
            }
            if let Some((center, orient)) = self.context_board {
                let (bw, bh) =
                    context_radial::context_board_size(UI_CANVAS_W as f32, UI_CANVAS_H as f32);
                self.dash_pack.pack_board(
                    &self.context_view,
                    UI_CANVAS_W as f32,
                    UI_CANVAS_H as f32,
                    bw,
                    bh,
                    context_board_world_matrix(center, orient),
                    0,
                    0,
                );
                if let Some(h) = self.dash_pack.header.take() {
                    self.ui_upload_headers.push(h);
                }
                self.ui_upload_prims
                    .extend_from_slice(&self.dash_pack.prims);
                true
            } else {
                false
            }
        } else if self.lens.is_visible() {
            self.lens
                .append_panels_to(&mut self.ui_upload_headers, &mut self.ui_upload_prims);
            if self.lens_keyboard.visible {
                use crate::virtual_keyboard::{
                    keyboard_board_size, keyboard_board_world_matrix, KB_CANVAS_H, KB_CANVAS_W,
                };
                match self.lens_keyboard.take_paint_dirty() {
                    PaintDirty::Full => {
                        build_keyboard_view(&mut self.lens_keyboard_view, &mut self.lens_keyboard);
                    }
                    PaintDirty::Hover => {
                        if self.lens_keyboard_view.paint.prims.is_empty() {
                            build_keyboard_view(
                                &mut self.lens_keyboard_view,
                                &mut self.lens_keyboard,
                            );
                        } else {
                            apply_keyboard_hover_colors(
                                &mut self.lens_keyboard_view,
                                &self.lens_keyboard,
                            );
                        }
                    }
                    PaintDirty::Clean => {
                        if self.lens_keyboard_view.paint.prims.is_empty() {
                            build_keyboard_view(
                                &mut self.lens_keyboard_view,
                                &mut self.lens_keyboard,
                            );
                        }
                    }
                }
                let (bw, bh) = keyboard_board_size();
                let prim_start = self.ui_upload_prims.len() as u32;
                let panel_index = self.ui_upload_headers.len() as u16;
                self.dash_pack.pack_board(
                    &self.lens_keyboard_view,
                    KB_CANVAS_W,
                    KB_CANVAS_H,
                    bw,
                    bh,
                    keyboard_board_world_matrix(head_pos, head_orient),
                    panel_index,
                    prim_start,
                );
                if let Some(h) = self.dash_pack.header.take() {
                    self.ui_upload_headers.push(h);
                }
                self.ui_upload_prims
                    .extend_from_slice(&self.dash_pack.prims);
            }
            !self.ui_upload_headers.is_empty()
        } else {
            false
        };

        // Official default nameplates (x0152 Phase 2): world-space, Dash-independent.
        // `boards_tier2` already began the Tier2 atlas when KB / candidates / context packed.
        let mut boards_tier2_begun = boards_tier2;
        let anchors = shared.remote_nameplate_anchors();
        let has_nameplates = self.nameplate_cache.pack_from_shared(
            shared,
            &mut self.dash_pack,
            &anchors,
            head_pos,
            &mut self.ui_upload_headers,
            &mut self.ui_upload_prims,
            &mut boards_tier2_begun,
        );

        // World-space component-driven UIX (`Canvas` / `LayoutElement` / `Mask` / `Button` / `Text`).
        // Sync first so hit-testing uses current-frame poses/pulses (no 1-frame lag), then
        // upload headers transformed into Stage space (`floor_model`) to match `view_stage`.
        let scene_snap = shared.scene_store.load();
        let display_snap = shared.epoch.display_frame_snapshot();
        let eye_world = floor_model.inverse().transform_point3(head_pos);
        if !boards_tier2_begun && self.world_ui.needs_tier2_rebake(&scene_snap) {
            self.dash_pack.begin_boards_tier2_frame();
            boards_tier2_begun = true;
        }
        self.world_ui.sync(
            &scene_snap,
            crate::world_ui::UixPoseSource::DisplayFrame(display_snap.as_deref()),
            Some(eye_world),
            self.world_ui_hover,
            boards_tier2_begun,
            Some((
                &mut self.dash_pack.tier2_boards,
                crate::spatial_lens::Tier2GpuSlot::Boards,
            )),
        );
        let xr_world_ui_hit = if !self.ui.state.open
            && !self.context_radial.open
            && dash_click_target.is_none()
            && self.lens.hit_t().is_none()
            && !self.lens.gizmo.captures_pointer()
            && !self.lens_kb_hit_active
            && self.held_grab.is_none()
        {
            smooth_aim_pose
                .map(|(p, o)| ray_to_world(pose_to_ray(p, o), floor_model))
                .and_then(|ray| {
                    crate::world_ui::pick_world_ui_button(ray, self.world_ui.canvases())
                        .filter(|h| world_hit_raw.is_none_or(|wh| h.t <= wh.t))
                })
        } else {
            None
        };
        let next_hover = crate::world_ui::WorldUiHoverState {
            hovered_button: xr_world_ui_hit.map(|h| h.button_component_id),
            pressed_button: select_down_for_ui
                .then_some(xr_world_ui_hit.map(|h| h.button_component_id))
                .flatten(),
        };
        if next_hover != self.world_ui_hover {
            self.world_ui_hover = next_hover;
            // Tier-2 glyphs were already re-pinned in the first sync of this frame if needed;
            // passing `false` keeps hover transitions on the O(1) in-place patch fast path.
            self.world_ui.sync(
                &scene_snap,
                crate::world_ui::UixPoseSource::DisplayFrame(display_snap.as_deref()),
                Some(eye_world),
                self.world_ui_hover,
                false,
                Some((
                    &mut self.dash_pack.tier2_boards,
                    crate::spatial_lens::Tier2GpuSlot::Boards,
                )),
            );
        }
        let has_world_ui = {
            let before = self.ui_upload_headers.len();
            self.world_ui.append_to_upload_transformed(
                &mut self.ui_upload_headers,
                &mut self.ui_upload_prims,
                floor_model,
            );
            self.ui_upload_headers.len() > before
        };

        UiPackOutput {
            draw_ui_panels: draw_ui_panels || has_nameplates || has_world_ui,
            xr_world_ui_hit,
        }
    }
}
