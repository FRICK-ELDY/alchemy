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
use super::super::XrFrameCore;
use crate::context_radial::HandSide;
use crate::scene::SharedState;
use crate::spatial_lens::{canvas_uv_to_world_pos, InteractionLaserConfig, LaserCursorKind};
use crate::virtual_keyboard::{apply_keyboard_hover_colors, build_keyboard_view, PaintDirty};
use crate::world_hit::BoxHit;

pub(in crate::surface::xr::core) struct UiPackOutput {
    pub(in crate::surface::xr::core) draw_ui_panels: bool,
    pub(super) xr_world_ui_hit: Option<crate::world_ui::WorldUiHit>,
    pub(super) xr_world_ui_tip_stage: Option<(Vec3, LaserCursorKind)>,
}

impl XrFrameCore {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::surface::xr::core) fn pack_ui_and_world_panels(
        &mut self,
        head_pos: Vec3,
        head_orient: Quat,
        smooth_aim_pose: Option<(Vec3, Quat)>,
        laser_hand: Option<HandSide>,
        trigger: [f32; 2],
        select_bool: bool,
        dash_click_target: Option<DashClickTarget>,
        world_hit_raw: Option<BoxHit>,
        world_hit_id: Option<u32>,
        grab_released_this_frame: bool,
        select_down_for_ui: bool,
        dual_editor_trigger_consumed: bool,
        spatial_laser_cfg: &InteractionLaserConfig,
        dt: f32,
        floor_model: Mat4,
        shared: &SharedState,
    ) -> UiPackOutput {
        self.ui_upload_headers.clear();
        self.ui_upload_prims.clear();
        let dash_vp = self.dash_viewport;
        let dash_key = self.ui.dash_pack_key(
            dash_vp.logical_w_dmm,
            dash_vp.logical_h_dmm,
            dash_vp.width_m,
            dash_vp.height_m,
        );
        let dash_hud_key = self.ui.dash_hud_key(
            dash_vp.logical_w_dmm,
            dash_vp.logical_h_dmm,
            dash_vp.width_m,
            dash_vp.height_m,
        );
        let boards_tier2 = self.ui.keyboard_overlay().is_some()
            || self.ui.candidates_overlay().is_some()
            || self.context_radial.open
            || self.lens.is_visible()
            || self.lens_keyboard.visible;
        let reuse_dash = self.ui.state.open && self.dash_pack.can_reuse_dash(dash_key);
        if self.ui.state.open && !reuse_dash {
            self.dash_pack.begin_dash_tier2_frame();
        }
        if boards_tier2 {
            self.dash_pack.begin_boards_tier2_frame();
        }
        let scene_snap = shared.scene_store.load();
        let display_snap = shared.epoch.display_frame_snapshot();
        let local_sub = shared.auth.lock().ok().and_then(|g| g.local_sub.clone());
        if self.lens.is_visible() {
            let lens_frame =
                crate::spatial_lens::FrameViewPair::new(display_snap.clone(), scene_snap.clone());
            self.lens
                .repack_with_tier2(shared, &lens_frame, &mut self.dash_pack.tier2_boards);
        }
        let draw_ui_panels = if self.ui.state.open {
            let (chrome, page, popup) = self.ui.dash_pack_ref();
            let hud = self.ui.dash_hud_ref();
            self.dash_pack.pack_dash_with_hud_into(
                chrome,
                dash_vp,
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
                let h = crate::system_ui::paint::pack_board_layout(
                    kb,
                    KB_CANVAS_W,
                    KB_CANVAS_H,
                    bw,
                    bh,
                    keyboard_board_world_matrix(head_pos, head_orient),
                    1,
                    prim_start,
                    &mut self.dash_pack.tier2_boards,
                    &mut self.dash_pack.prims,
                    &mut self.dash_pack.spans,
                );
                self.ui_upload_headers.push(h);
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
                let h = crate::system_ui::paint::pack_board_layout(
                    cand,
                    CAND_CANVAS_W,
                    CAND_CANVAS_H,
                    bw,
                    bh,
                    candidates_board_world_matrix(head_pos, head_orient),
                    panel_index,
                    prim_start,
                    &mut self.dash_pack.tier2_boards,
                    &mut self.dash_pack.prims,
                    &mut self.dash_pack.spans,
                );
                self.ui_upload_headers.push(h);
                self.ui_upload_prims
                    .extend_from_slice(&self.dash_pack.prims);
            }
            true
        } else if self.context_radial.open {
            self.pack_local_context_radial_fallback(&scene_snap, local_sub.as_deref(), boards_tier2)
        } else if self.lens.is_visible() || self.lens_keyboard.visible {
            if self.lens.is_visible() {
                self.lens
                    .append_panels_to(&mut self.ui_upload_headers, &mut self.ui_upload_prims);
            }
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
                let h = crate::system_ui::paint::pack_board_layout(
                    &self.lens_keyboard_view,
                    KB_CANVAS_W,
                    KB_CANVAS_H,
                    bw,
                    bh,
                    keyboard_board_world_matrix(head_pos, head_orient),
                    panel_index,
                    prim_start,
                    &mut self.dash_pack.tier2_boards,
                    &mut self.dash_pack.prims,
                    &mut self.dash_pack.spans,
                );
                self.ui_upload_headers.push(h);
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
        let inv_floor = floor_model.inverse();
        self.sync_shared_context_radial_xr(inv_floor, shared);
        let eye_world = inv_floor.transform_point3(head_pos);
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
            crate::world_ui::UixPoseSource::Shared {
                shared,
                display: display_snap.as_deref(),
            },
            Some(eye_world),
            self.world_ui_hover,
            &self.world_ui_volatile,
            boards_tier2_begun,
            Some((
                &mut self.dash_pack.tier2_boards,
                crate::spatial_lens::Tier2GpuSlot::Boards,
            )),
        );
        let world_ui_eligible =
            crate::world_ui::world_ui_allows_interaction(crate::world_ui::WorldUiGateInput {
                owns_input: true,
                dash_open: self.ui.state.open,
                context_radial_open: self.context_radial.open,
                pointer_available: true,
                higher_priority_ui_active: dash_click_target.is_some()
                    || self.lens.hit_t().is_some()
                    || self.lens.gizmo.captures_pointer()
                    || self.lens_kb_hit_active
                    || self.lens.is_holding_ref()
                    || self.dual_editor.is_active()
                    || dual_editor_trigger_consumed,
                held_grab_active: self.held_grab.is_some() || grab_released_this_frame,
            });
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
                    if !crate::world_ui::has_interactable_canvas_for_user(
                        self.world_ui.canvases(),
                        canvas_eid,
                        &scene_snap,
                        local_sub.as_deref(),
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
                crate::world_ui::pick_nearest_world_ui_canvas_for_user(
                    ray,
                    self.world_ui.canvases(),
                    &scene_snap,
                    local_sub.as_deref(),
                )
                .filter(|(canvas_eid, t, _)| {
                    !crate::world_ui::world_ui_occluded_by_world_hit(
                        &scene_snap,
                        *canvas_eid,
                        *t,
                        world_hit_id,
                        world_hit_raw.map(|wh| wh.t),
                    )
                })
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
        let next_hover = self.compute_xr_world_ui_hover(
            &scene_snap,
            local_sub.as_deref(),
            xr_world_ui_hit,
            select_down_for_ui,
        );
        if next_hover != self.world_ui_hover || volatile_updated {
            self.world_ui_hover = next_hover;
            let newly_begun = !boards_tier2_begun
                && self
                    .world_ui
                    .needs_tier2_rebake(&scene_snap, &self.world_ui_volatile);
            if newly_begun {
                self.dash_pack.begin_boards_tier2_frame();
                boards_tier2_begun = true;
            }
            self.world_ui.sync_with_volatile(
                &scene_snap,
                crate::world_ui::UixPoseSource::Shared {
                    shared,
                    display: display_snap.as_deref(),
                },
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
        let has_node_browser = self.node_browser.pack_panel(
            &mut self.dash_pack,
            &mut self.ui_upload_headers,
            &mut self.ui_upload_prims,
            &mut boards_tier2_begun,
        );

        UiPackOutput {
            draw_ui_panels: draw_ui_panels || has_nameplates || has_world_ui || has_node_browser,
            xr_world_ui_hit,
            xr_world_ui_tip_stage,
        }
    }
}
