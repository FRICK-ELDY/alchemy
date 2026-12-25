//! Context Radial item dispatch, Save peer enqueueing, and magnetic pointer resolution.
//!
//! Guarantees: Context Radial pointer uses magnetic stickiness and press-lock (#556);
//! Save requests are fail-closed when blocked or already in flight.
//! Non-guarantees: Context button edges / Safe Mode chord / Hold PTT (see [`super::context_input`]).

use std::time::Instant;

use glam::{Quat, Vec3};

use super::super::super::input::{classify_context_board_ray, pose_to_ray, ContextBoardRayHit};
use super::super::super::sample::XrInputSample;
use super::super::laser::{select_laser_hand, snap_and_freeze_context, UiStickySurface};
use super::super::{XrFrameCore, PRIMARY_TRIGGER_THRESHOLD, UI_CANVAS_H, UI_CANVAS_W};
use crate::context_radial::{self, ContextEvent, ContextItemId, ContextRadialMode, HandSide};
use crate::scene::SharedState;
use crate::spatial_lens::InteractionLaserConfig;
use crate::system_ui::InventoryPeerRequest;

pub(super) struct ContextRadialStepResult {
    pub(super) closed_this_frame: bool,
    pub(super) sticky_tip: Option<([f32; 2], bool)>,
}

impl XrFrameCore {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_context_radial(
        &mut self,
        input: &XrInputSample,
        head_pos: Vec3,
        head_orient: Quat,
        aim_left_pose: Option<(Vec3, Quat)>,
        aim_right_pose: Option<(Vec3, Quat)>,
        smooth_left: &mut Option<(Vec3, Quat)>,
        smooth_right: &mut Option<(Vec3, Quat)>,
        smooth_owner_aim: &mut Option<(Vec3, Quat)>,
        select_bool: bool,
        select_down_for_ui: bool,
        spatial_laser_cfg: &InteractionLaserConfig,
        dt: f32,
        floor_model: glam::Mat4,
        shared: &SharedState,
    ) -> ContextRadialStepResult {
        let trigger_l = input.trigger[0];
        let trigger_r = input.trigger[1];
        let mut context_save_eid: Option<u32> = None;
        let mut context_closed_this_frame = false;
        let mut context_sticky_tip: Option<([f32; 2], bool)> = None;

        if self.context_radial.open && !self.ui.state.open {
            if self.context_board.is_none() {
                let late_hand = match self.context_radial.owner {
                    Some(h) => Some(h),
                    None if aim_right_pose.is_some() => Some(HandSide::Right),
                    None if aim_left_pose.is_some() => Some(HandSide::Left),
                    None => None,
                };
                if let Some(hand) = late_hand {
                    let raw = match hand {
                        HandSide::Left => aim_left_pose,
                        HandSide::Right => aim_right_pose,
                    };
                    if let Some(raw) = raw {
                        let (board, snapped) =
                            snap_and_freeze_context(&mut self.laser, hand, raw, head_orient);
                        match hand {
                            HandSide::Left => *smooth_left = Some(snapped),
                            HandSide::Right => *smooth_right = Some(snapped),
                        }
                        self.context_board = Some(board);
                        self.context_leave_miss = 0;
                        let smooth_aim_pose = (*smooth_right).or(*smooth_left);
                        *smooth_owner_aim = match self.context_radial.owner {
                            Some(HandSide::Left) => *smooth_left,
                            Some(HandSide::Right) => *smooth_right,
                            None => smooth_aim_pose,
                        };
                    }
                }
            }
            let scene = shared.scene_store.load();
            if let ContextRadialMode::AvatarWear { target_entity_id } = self.context_radial.mode {
                if !self.sync_xr_avatar_wear_radial_items(&scene, shared, target_entity_id) {
                    self.context_radial.close();
                    self.context_board = None;
                    self.context_leave_miss = 0;
                    self.context_pending_anchor = None;
                    self.laser.clear_all_ui_stickiness();
                    return ContextRadialStepResult {
                        closed_this_frame: true,
                        sticky_tip: None,
                    };
                }
            }
            // `None` = not grabbing (Save / Duplicate hidden, #408 / S11);
            // `Some(ok)` = grabbing, `ok` = item enabled.
            let grab_save = self.held_grab.map(|held| {
                !self.ui.state.inventory_blocked()
                    && shared
                        .scene_meshes()
                        .iter()
                        .any(|(id, b)| *id == held.entity_id && b.len() == 64)
            });
            let grab_duplicate = self.held_grab.map(|_| self.ui.state.room_save_live());
            let (can_undo, can_redo) = shared
                .undo_stack
                .lock()
                .map(|s| (s.can_undo(), s.can_redo()))
                .unwrap_or((false, false));
            let scale_mode = shared.scale_mode.load(std::sync::atomic::Ordering::Relaxed);
            if self.context_radial.mode == ContextRadialMode::Standard {
                self.context_radial
                    .set_items(context_radial::build_items_with_history(
                        self.build_xr_context_items_input(
                            &scene,
                            shared,
                            grab_save,
                            grab_duplicate,
                            can_undo,
                            can_redo,
                            scale_mode,
                        ),
                    ));
            }
            if let Ok(mut st) = shared.undo_status.lock() {
                if let Some(msg) = st.take() {
                    self.context_radial.set_status(msg);
                }
            }
            // Save is no longer disabled-while-grabbing: drop a stale "Save needs ..." hint (#408).
            if grab_save != Some(false) && self.context_radial.status.starts_with("Save needs") {
                self.context_radial.set_status("");
            }
            self.context_radial.primary_down = match self.context_radial.owner {
                Some(HandSide::Left) => trigger_l >= PRIMARY_TRIGGER_THRESHOLD,
                Some(HandSide::Right) => trigger_r >= PRIMARY_TRIGGER_THRESHOLD,
                None => select_down_for_ui,
            };
            let ctx_hand = select_laser_hand(
                true,
                self.context_radial.owner,
                None,
                *smooth_left,
                *smooth_right,
                input.trigger,
                spatial_laser_cfg.laser_show_primary_min,
            );
            let ctx_trigger = match ctx_hand {
                Some(HandSide::Left) => trigger_l.max(if select_bool { 1.0 } else { 0.0 }),
                Some(HandSide::Right) => trigger_r.max(if select_bool { 1.0 } else { 0.0 }),
                None => {
                    if select_down_for_ui {
                        1.0
                    } else {
                        0.0
                    }
                }
            };
            let mut leave_close = false;
            if let (Some((board_center, board_orient)), Some((aim_pos, aim_orient))) =
                (self.context_board, *smooth_owner_aim)
            {
                let (sticky_tip, should_leave) = self.resolve_context_pointer_step(
                    board_center,
                    board_orient,
                    aim_pos,
                    aim_orient,
                    ctx_hand,
                    ctx_trigger,
                    spatial_laser_cfg,
                    dt,
                );
                context_sticky_tip = sticky_tip;
                leave_close = should_leave;
            }
            if leave_close {
                context_closed_this_frame = true;
                self.context_radial.close();
                self.context_board = None;
                self.context_leave_miss = 0;
                self.context_pending_anchor = None;
                context_sticky_tip = None;
                self.laser.clear_all_ui_stickiness();
            } else {
                let avatar_wear_target = self.context_radial.avatar_wear_target();
                match self.context_radial.tick_interaction() {
                    ContextEvent::Fired(ContextItemId::Save) => {
                        context_save_eid = self.held_grab.map(|g| g.entity_id);
                    }
                    ContextEvent::Fired(ContextItemId::Duplicate) => {
                        if let Some(held) = self.held_grab {
                            if let Ok(mut q) = shared.duplicate_requests.lock() {
                                q.push(held.entity_id);
                            }
                            self.context_radial.set_status("Duplicate queued");
                        }
                    }
                    ContextEvent::Fired(ContextItemId::CreateEntity) => {
                        self.handle_xr_create_entity(shared);
                    }
                    ContextEvent::Fired(ContextItemId::Undo) => {
                        if let Ok(mut q) = shared.undo_requests.lock() {
                            q.push(alchemy_client_core::undo_stack::UndoFlightKind::Undo);
                        }
                        self.context_radial.set_status("Undo queued");
                    }
                    ContextEvent::Fired(ContextItemId::Redo) => {
                        if let Ok(mut q) = shared.undo_requests.lock() {
                            q.push(alchemy_client_core::undo_stack::UndoFlightKind::Redo);
                        }
                        self.context_radial.set_status("Redo queued");
                    }
                    ContextEvent::Fired(ContextItemId::Scale) => {
                        let next = shared.toggle_scale_mode();
                        self.context_radial.set_status(if next {
                            "Scale mode ON (self)"
                        } else {
                            "Scale mode OFF"
                        });
                        // Same-frame ON/OFF label (set_items ran before tick_interaction).
                        self.context_radial
                            .set_items(context_radial::build_items_with_history(
                                self.build_xr_context_items_input(
                                    &scene,
                                    shared,
                                    grab_save,
                                    grab_duplicate,
                                    can_undo,
                                    can_redo,
                                    next,
                                ),
                            ));
                    }
                    ContextEvent::Fired(ContextItemId::ToolEquip) => {
                        self.handle_xr_tool_equip(&scene, shared);
                        if self.context_radial.open {
                            self.context_radial.set_items(
                                context_radial::build_items_with_history(
                                    self.build_xr_context_items_input(
                                        &scene, shared, None, None, can_undo, can_redo, scale_mode,
                                    ),
                                ),
                            );
                        }
                    }
                    ContextEvent::Fired(ContextItemId::ToolUnequip) => {
                        self.handle_xr_tool_unequip();
                        if self.context_radial.open {
                            self.context_radial.set_items(
                                context_radial::build_items_with_history(
                                    self.build_xr_context_items_input(
                                        &scene,
                                        shared,
                                        grab_save,
                                        grab_duplicate,
                                        can_undo,
                                        can_redo,
                                        scale_mode,
                                    ),
                                ),
                            );
                        }
                    }
                    ContextEvent::Fired(ContextItemId::GizmoMode) => {
                        self.handle_xr_gizmo_mode();
                        // Same-frame Gizmo mode label update (set_items ran before tick_interaction).
                        self.context_radial
                            .set_items(context_radial::build_items_with_history(
                                self.build_xr_context_items_input(
                                    &scene,
                                    shared,
                                    grab_save,
                                    grab_duplicate,
                                    can_undo,
                                    can_redo,
                                    scale_mode,
                                ),
                            ));
                    }
                    ContextEvent::Fired(ContextItemId::OpenNodeBrowser) => {
                        self.handle_xr_flux_open_node_browser(
                            head_pos,
                            head_orient,
                            *smooth_owner_aim,
                            floor_model,
                            shared,
                        );
                    }
                    ContextEvent::Fired(ContextItemId::PackUnpack) => {
                        self.handle_xr_flux_pack_unpack(&scene, shared);
                        if self.context_radial.open {
                            self.context_radial.set_items(
                                context_radial::build_items_with_history(
                                    self.build_xr_context_items_input(
                                        &scene,
                                        shared,
                                        grab_save,
                                        grab_duplicate,
                                        can_undo,
                                        can_redo,
                                        scale_mode,
                                    ),
                                ),
                            );
                        }
                    }
                    ContextEvent::Fired(ContextItemId::SetPackingRoot) => {
                        self.handle_xr_flux_set_packing_root(&scene);
                        if self.context_radial.open {
                            self.context_radial.set_items(
                                context_radial::build_items_with_history(
                                    self.build_xr_context_items_input(
                                        &scene,
                                        shared,
                                        grab_save,
                                        grab_duplicate,
                                        can_undo,
                                        can_redo,
                                        scale_mode,
                                    ),
                                ),
                            );
                        }
                    }
                    ContextEvent::Fired(ContextItemId::DeleteNode) => {
                        self.handle_xr_flux_delete_node(&scene, shared);
                    }
                    ContextEvent::Fired(ContextItemId::Inspector) => {
                        let visible = self.handle_xr_context_inspector(
                            head_pos,
                            head_orient,
                            *smooth_owner_aim,
                            floor_model,
                            shared,
                        );
                        if !visible {
                            self.lens_keyboard.set_visible(false);
                            self.lens_kb_primary_was_down = false;
                            self.lens_kb_hit_active = false;
                        }
                    }
                    ContextEvent::Fired(ContextItemId::AvatarWear) => {
                        if let Some(eid) = avatar_wear_target {
                            shared.avatar_wear.enqueue_request(eid);
                        }
                    }
                    ContextEvent::Fired(ContextItemId::AvatarCancel) | ContextEvent::None => {}
                }
                // Any `close_on_press: true` item (Inspector / CreateEntity / ToolEquip /
                // ToolUnequip) closes `context_radial` inside `tick_interaction()`. Perform
                // uniform same-frame board/stickiness cleanup so downstream steps see the 1-frame
                // `context_closed_this_frame` guard (s-936).
                if !self.context_radial.open {
                    context_closed_this_frame = true;
                    self.context_board = None;
                    self.context_leave_miss = 0;
                    self.context_pending_anchor = None;
                    context_sticky_tip = None;
                    self.laser.clear_all_ui_stickiness();
                }
            }
        } else {
            self.context_leave_miss = 0;
        }
        if let Some(eid) = context_save_eid {
            if self.ui.state.inventory_blocked() {
                self.context_radial.set_status("Save needs Live session");
            } else if self.context_save_pending {
                self.context_radial.set_status("Save already in flight");
            } else {
                match shared.inventory_peer_actions.lock() {
                    Ok(mut q) => {
                        self.context_save_corr_seq = self.context_save_corr_seq.wrapping_add(1);
                        let corr = self.context_save_corr_seq;
                        q.push(InventoryPeerRequest::PutBack {
                            entity_ids: vec![eid],
                            correlation: Some(corr),
                        });
                        self.context_save_owner = self.context_radial.owner;
                        self.context_save_correlation = Some(corr);
                        self.context_save_pending = true;
                        self.context_save_started_at = Some(Instant::now());
                        self.context_radial.set_status("Saving…");
                    }
                    Err(_) => {
                        self.context_radial.set_status("Save queue unavailable");
                        log::warn!("inventory_peer_actions lock poisoned — XR Save dropped");
                    }
                }
            }
        }

        ContextRadialStepResult {
            closed_this_frame: context_closed_this_frame,
            sticky_tip: context_sticky_tip,
        }
    }

    /// Resolves Context Radial pointer UV with magnetic stickiness and trigger press-lock (#556).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::surface::xr::core) fn resolve_context_pointer_step(
        &mut self,
        board_center: Vec3,
        board_orient: Quat,
        aim_pos: Vec3,
        aim_orient: Quat,
        ctx_hand: Option<HandSide>,
        ctx_trigger: f32,
        cfg: &InteractionLaserConfig,
        dt: f32,
    ) -> (Option<([f32; 2], bool)>, bool) {
        if let Some(hand) = ctx_hand {
            self.laser.clear_other_hand_ui_stickiness(hand);
        }
        let ray = pose_to_ray(aim_pos, aim_orient);
        match classify_context_board_ray(
            board_center,
            board_orient,
            ray,
            UI_CANVAS_W as f32,
            UI_CANVAS_H as f32,
        ) {
            ContextBoardRayHit::Inside { px, py } | ContextBoardRayHit::Edge { px, py } => {
                let (hovered_binding, hovered_rect) = self
                    .context_radial
                    .hit_item_with_rect(px, py)
                    .unwrap_or((0, [0.0; 4]));
                let (visual_uv, hit_uv, sticky_binding) = if let Some(hand) = ctx_hand {
                    let res = self.laser.apply_ui_stickiness(
                        hand,
                        UiStickySurface::Context,
                        [px, py],
                        hovered_binding,
                        hovered_rect,
                        ctx_trigger,
                        cfg,
                        dt,
                    );
                    (res.visual_uv, res.hit_uv, res.binding)
                } else {
                    ([px, py], [px, py], hovered_binding)
                };
                // Keep the board crosshair aligned with the visual laser tip whenever `visual_uv`
                // already lands in the same sticky item's arc; only fall back to the rect-clamped
                // `hit_uv` when press-lock or margin stickiness holds the item from outside its arc.
                let pointer_uv = if sticky_binding != 0
                    && !self
                        .context_radial
                        .hit_item_with_rect(visual_uv[0], visual_uv[1])
                        .is_some_and(|(b, _)| b == sticky_binding)
                {
                    hit_uv
                } else {
                    visual_uv
                };
                self.context_radial
                    .set_pointer(pointer_uv[0], pointer_uv[1]);
                self.context_leave_miss = 0;
                (Some((visual_uv, sticky_binding != 0)), false)
            }
            ContextBoardRayHit::Miss => {
                if let Some(hand) = ctx_hand {
                    self.laser.clear_ui_stickiness(hand);
                    self.laser.sync_ui_trigger(hand, ctx_trigger);
                }
                self.context_radial.clear_pointer();
                let mut leave_close = false;
                if !self.context_save_pending {
                    self.context_leave_miss = self.context_leave_miss.saturating_add(1);
                    if self.context_leave_miss >= context_radial::LEAVE_MISS_FRAMES {
                        leave_close = true;
                    }
                }
                (None, leave_close)
            }
        }
    }
}
