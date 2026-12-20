//! Per-frame UI panel packing (Dash, Keyboard, Candidates, Context Radial, Spatial Lens,
//! remote nameplates, and world-space `Canvas` hit-testing/packing).
//!
//! Guarantees: Tier2 atlas frames begin once per slot when dirty; World UI headers are
//! transformed into Stage space (`floor_model`) and hit-tested against current-frame poses.
//! Non-guarantees: GPU upload/draw submission (see `wgpu_session::render`).

use glam::{Mat4, Quat, Vec3};

use super::super::super::input::{pose_to_ray, LASER_TIP_GAP};
use super::super::grab_scale::hand_index;
use super::super::laser::{ray_to_world, DashClickTarget, UiStickySurface};
use super::super::{XrFrameCore, UI_CANVAS_H, UI_CANVAS_W};
use crate::context_radial::{self, HandSide};
use crate::scene::SharedState;
use crate::spatial_lens::{canvas_uv_to_world_pos, InteractionLaserConfig, LaserCursorKind};
use crate::system_ui::dash_panel::{context_board_world_matrix, QUAD_HEIGHT, QUAD_WIDTH};
use crate::virtual_keyboard::{apply_keyboard_hover_colors, build_keyboard_view, PaintDirty};
use crate::world_hit::BoxHit;

pub(super) struct UiPackOutput {
    pub(super) draw_ui_panels: bool,
    pub(super) xr_world_ui_hit: Option<crate::world_ui::WorldUiHit>,
    pub(super) xr_world_ui_tip_stage: Option<(Vec3, LaserCursorKind)>,
}

impl XrFrameCore {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn pack_ui_and_world_panels(
        &mut self,
        head_pos: Vec3,
        head_orient: Quat,
        smooth_aim_pose: Option<(Vec3, Quat)>,
        laser_hand: Option<HandSide>,
        trigger: [f32; 2],
        select_bool: bool,
        dash_click_target: Option<DashClickTarget>,
        world_hit_raw: Option<BoxHit>,
        select_down_for_ui: bool,
        spatial_laser_cfg: &InteractionLaserConfig,
        dt: f32,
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

        // World-space component-driven UIX (`Canvas` / `LayoutElement` / `Mask` / `Button` / `Checkbox` / `Slider` / `ScrollRect` / `Text`).
        // Sync first so hit-testing uses current-frame poses/pulses (no 1-frame lag), then
        // upload headers transformed into Stage space (`floor_model`) to match `view_stage`.
        let scene_snap = shared.scene_store.load();
        let display_snap = shared.epoch.display_frame_snapshot();
        let eye_world = floor_model.inverse().transform_point3(head_pos);
        if !boards_tier2_begun
            && self
                .world_ui
                .needs_tier2_rebake(&scene_snap, &self.world_ui_volatile)
        {
            self.dash_pack.begin_boards_tier2_frame();
            boards_tier2_begun = true;
        }
        self.world_ui.sync_with_volatile(
            &scene_snap,
            crate::world_ui::UixPoseSource::DisplayFrame(display_snap.as_deref()),
            Some(eye_world),
            self.world_ui_hover,
            &self.world_ui_volatile,
            boards_tier2_begun,
            Some((
                &mut self.dash_pack.tier2_boards,
                crate::spatial_lens::Tier2GpuSlot::Boards,
            )),
        );
        let world_ui_eligible = !self.ui.state.open
            && !self.context_radial.open
            && dash_click_target.is_none()
            && self.lens.hit_t().is_none()
            && !self.lens.gizmo.captures_pointer()
            && !self.lens_kb_hit_active
            && self.held_grab.is_none();
        let mut volatile_updated = false;
        let mut xr_world_ui_tip_stage: Option<(Vec3, LaserCursorKind)> = None;
        let xr_world_ui_hit = if world_ui_eligible {
            let aim_world_ray =
                smooth_aim_pose.map(|(p, o)| ray_to_world(pose_to_ray(p, o), floor_model));
            let world_ui_trigger = match laser_hand {
                Some(h) => trigger[hand_index(h)],
                None => 0.0,
            }
            .max(if select_bool { 1.0 } else { 0.0 });
            if select_down_for_ui && self.world_ui_volatile.is_dragging() {
                if let Some(canvas_eid) = self.world_ui_volatile.active_drag_canvas() {
                    if !crate::world_ui::has_interactable_canvas(
                        self.world_ui.canvases(),
                        canvas_eid,
                    ) {
                        self.world_ui_volatile.cancel_drags();
                        volatile_updated = true;
                    } else if let Some(ray) = aim_world_ray {
                        if let Some((_, uv)) = crate::world_ui::pick_world_ui_canvas_uv(
                            ray,
                            self.world_ui.canvases(),
                            canvas_eid,
                        ) {
                            volatile_updated |= self.world_ui_volatile.update_slider_drag(uv);
                            volatile_updated |= self.world_ui_volatile.update_scroll_drag(uv);
                            if let Some(canvas) = self
                                .world_ui
                                .canvases()
                                .iter()
                                .find(|c| c.entity_id == canvas_eid)
                            {
                                let tip_world = canvas_uv_to_world_pos(
                                    &canvas.header,
                                    uv[0],
                                    uv[1],
                                    LASER_TIP_GAP,
                                );
                                xr_world_ui_tip_stage = Some((
                                    floor_model.transform_point3(tip_world),
                                    LaserCursorKind::Slider,
                                ));
                            }
                        }
                    }
                }
            }
            let nearest_canvas = aim_world_ray.and_then(|ray| {
                crate::world_ui::pick_nearest_world_ui_canvas(ray, self.world_ui.canvases())
                    .filter(|(_, t, _)| world_hit_raw.is_none_or(|wh| *t <= wh.t))
            });
            if let Some((canvas_eid, canvas_t, canvas_uv)) = nearest_canvas {
                let raw = crate::world_ui::pick_world_ui_widget_at_uv(
                    self.world_ui.canvases(),
                    canvas_eid,
                    canvas_uv,
                    canvas_t,
                );
                let on_slider_or_scroll = raw.is_some_and(|r| {
                    matches!(
                        r.kind,
                        crate::world_ui::WorldUiWidgetKind::Slider { .. }
                            | crate::world_ui::WorldUiWidgetKind::ScrollRect { .. }
                    )
                });
                let press_locked = laser_hand.is_some_and(|h| self.laser.is_ui_press_locked(h));
                let (visual_uv, resolved_hit) = if self.world_ui_volatile.is_dragging()
                    || (on_slider_or_scroll && !press_locked)
                {
                    if let Some(hand) = laser_hand {
                        self.laser.clear_ui_stickiness(hand);
                        self.laser.sync_ui_trigger(hand, world_ui_trigger);
                        let other = match hand {
                            HandSide::Left => HandSide::Right,
                            HandSide::Right => HandSide::Left,
                        };
                        self.laser
                            .sync_ui_trigger(other, trigger[hand_index(other)]);
                    }
                    (canvas_uv, raw)
                } else if let Some(hand) = laser_hand {
                    self.laser.clear_other_hand_ui_stickiness(hand);
                    let other = match hand {
                        HandSide::Left => HandSide::Right,
                        HandSide::Right => HandSide::Left,
                    };
                    self.laser
                        .sync_ui_trigger(other, trigger[hand_index(other)]);
                    let (binding, rect_arr) = match raw {
                        Some(r) => (r.sticky_binding(), r.rect_array()),
                        None => (0, [0.0; 4]),
                    };
                    let res = self.laser.apply_ui_stickiness(
                        hand,
                        UiStickySurface::WorldUi(canvas_eid),
                        canvas_uv,
                        binding,
                        rect_arr,
                        world_ui_trigger,
                        spatial_laser_cfg,
                        dt,
                    );
                    let resolved = crate::world_ui::pick_world_ui_widget_at_uv(
                        self.world_ui.canvases(),
                        canvas_eid,
                        res.hit_uv,
                        canvas_t,
                    )
                    .or(raw);
                    (res.visual_uv, resolved)
                } else {
                    (canvas_uv, raw)
                };
                if xr_world_ui_tip_stage.is_none() {
                    if let Some(hit) = resolved_hit {
                        if let Some(canvas) = self
                            .world_ui
                            .canvases()
                            .iter()
                            .find(|c| c.entity_id == hit.canvas_entity_id)
                        {
                            let tip_world = canvas_uv_to_world_pos(
                                &canvas.header,
                                visual_uv[0],
                                visual_uv[1],
                                LASER_TIP_GAP,
                            );
                            xr_world_ui_tip_stage =
                                Some((floor_model.transform_point3(tip_world), hit.cursor_kind()));
                        }
                    }
                }
                resolved_hit
            } else {
                self.laser.clear_world_ui_stickiness();
                self.laser.sync_ui_trigger(HandSide::Left, trigger[0]);
                self.laser.sync_ui_trigger(HandSide::Right, trigger[1]);
                None
            }
        } else {
            self.laser.clear_world_ui_stickiness();
            if !self.ui.state.open && !self.context_radial.open {
                self.laser.sync_ui_trigger(HandSide::Left, trigger[0]);
                self.laser.sync_ui_trigger(HandSide::Right, trigger[1]);
            }
            if self.world_ui_volatile.is_dragging() {
                self.world_ui_volatile.cancel_drags();
                volatile_updated = true;
            }
            None
        };
        let next_hover = crate::world_ui::WorldUiHoverState {
            hovered_widget: xr_world_ui_hit.map(|h| h.component_id),
            pressed_widget: select_down_for_ui
                .then_some(xr_world_ui_hit.map(|h| h.component_id))
                .flatten(),
        };
        if next_hover != self.world_ui_hover || volatile_updated {
            self.world_ui_hover = next_hover;
            let newly_begun = !boards_tier2_begun
                && self
                    .world_ui
                    .needs_tier2_rebake(&scene_snap, &self.world_ui_volatile);
            if newly_begun {
                self.dash_pack.begin_boards_tier2_frame();
            }
            self.world_ui.sync_with_volatile(
                &scene_snap,
                crate::world_ui::UixPoseSource::DisplayFrame(display_snap.as_deref()),
                Some(eye_world),
                self.world_ui_hover,
                &self.world_ui_volatile,
                newly_begun,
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
            xr_world_ui_tip_stage,
        }
    }
}
