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
        floor_model: Mat4,
        spatial_laser_cfg: &InteractionLaserConfig,
        shared: &SharedState,
    ) -> LensStepOutput {
        // Drain XR Formula / Shader two-phase Apply publish results and EditCommits even when
        // the Lens panel is closed or returning from a hotswitch yield (s-1113).
        self.drain_xr_text_apply_results_and_commits(shared);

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
        self.node_browser.sync_from_scene(
            shared,
            &frame.scene,
            frame.display.as_deref(),
            floor_model,
        );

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
        let stage_ray_opt = smooth_aim_pose.map(|(p, o)| pose_to_ray(p, o));
        let world_tf_active = !self.ui.state.open
            && !self.context_radial.open
            && !context_closed_this_frame
            && self.world_ui_volatile.text_field().is_focused();
        let editing_text = (lens_active && self.lens.is_editing_text()) || world_tf_active;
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
                            if world_tf_active && !(lens_active && self.lens.is_editing_text()) {
                                let outcome = self
                                    .world_ui_volatile
                                    .text_field_mut()
                                    .apply_virtual_keyboard(ev);
                                match outcome {
                                    crate::world_ui::TextFieldKeyOutcome::Submit => {
                                        let scene = shared.scene_store.load();
                                        if let Some(commit) =
                                            self.world_ui_volatile.blur_text_field(&scene)
                                        {
                                            if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                                                q.push(SpatialLensCommand::WorldUiCommit(commit));
                                            }
                                        }
                                    }
                                    crate::world_ui::TextFieldKeyOutcome::Cancel => {
                                        self.world_ui_volatile.text_field_mut().blur();
                                    }
                                    crate::world_ui::TextFieldKeyOutcome::Changed
                                    | crate::world_ui::TextFieldKeyOutcome::NoOp => {}
                                }
                            } else if let Some(act) = self.apply_lens_keyboard_event(ev) {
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
        self.lens_kb_primary_was_down = lens_primary_down;
        self.lens_kb_hit_active = kb_consumed_ray;

        if lens_active {
            let cmds = self.lens.tick_without_slot_sync(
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
            if !cmds.is_empty() {
                self.route_xr_lens_commands(cmds, &frame, shared);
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
                || self.ref_grab_hand.is_some()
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
            self.lens_keyboard.set_visible(
                self.lens.is_editing_text() || self.world_ui_volatile.text_field().is_focused(),
            );
        } else {
            if self.lens.is_visible() && !context_closed_this_frame {
                self.lens.suspend_interaction(shared);
            }
            self.lens.gizmo.cancel();
            if !self.world_ui_volatile.text_field().is_focused() || self.ui.state.open {
                self.lens_keyboard.set_visible(false);
            }
        }

        LensStepOutput {
            lens_active,
            kb_tip_stage: lens_kb_tip_stage,
            gizmo_mesh,
        }
    }

    /// Handle an XR trigger-down event against world-space UIX widgets (or outside click blur · s-1119).
    pub(super) fn handle_xr_world_ui_click(
        &mut self,
        shared: &SharedState,
        xr_world_ui_hit: Option<crate::world_ui::WorldUiHit>,
        laser_hand: Option<HandSide>,
    ) {
        if let Some(hit) = xr_world_ui_hit {
            let scene = shared.scene_store.load();
            let hit_tf_cid = matches!(
                hit.kind,
                crate::world_ui::WorldUiWidgetKind::TextField { .. }
            )
            .then_some(hit.component_id);
            if self.world_ui_volatile.text_field().is_focused()
                && self.world_ui_volatile.text_field().focused_component() != hit_tf_cid
            {
                if let Some(commit) = self.world_ui_volatile.blur_text_field(&scene) {
                    if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                        q.push(SpatialLensCommand::WorldUiCommit(commit));
                    }
                }
            }
            match hit.kind {
                crate::world_ui::WorldUiWidgetKind::Button { .. }
                | crate::world_ui::WorldUiWidgetKind::Checkbox { .. } => {
                    if let Some(commit) =
                        crate::world_ui::WorldUiVolatileState::build_click_commit(&scene, &hit)
                    {
                        if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                            q.push(SpatialLensCommand::WorldUiCommit(commit));
                        }
                    }
                    if let Some(hand) = laser_hand {
                        self.laser.clear_ui_stickiness(hand);
                    }
                }
                crate::world_ui::WorldUiWidgetKind::Slider { .. } => {
                    let _ = self
                        .world_ui_volatile
                        .begin_slider_drag(&scene, &hit, hit.canvas_uv);
                }
                crate::world_ui::WorldUiWidgetKind::ScrollRect { .. } => {
                    let _ = self
                        .world_ui_volatile
                        .begin_scroll_drag(&hit, hit.canvas_uv);
                }
                crate::world_ui::WorldUiWidgetKind::TextField { .. } => {
                    if self.world_ui_volatile.text_field().focused_component()
                        != Some(hit.component_id)
                    {
                        self.world_ui_volatile.focus_text_field(
                            &scene,
                            hit.canvas_entity_id,
                            hit.entity_id,
                            hit.component_id,
                        );
                    }
                }
                crate::world_ui::WorldUiWidgetKind::InteractionBlock { .. }
                | crate::world_ui::WorldUiWidgetKind::ModalBackdrop { .. } => {}
            }
        } else if self.world_ui_volatile.text_field().is_focused() && !self.lens_kb_hit_active {
            let scene = shared.scene_store.load();
            if let Some(commit) = self.world_ui_volatile.blur_text_field(&scene) {
                if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                    q.push(SpatialLensCommand::WorldUiCommit(commit));
                }
            }
        }
    }

    /// Route an XR Virtual Keyboard event into Name, Hierarchy-filter, or Formula code editor (S10 / S13 / P2-2 / s-1061).
    pub(in crate::surface::xr::core) fn apply_lens_keyboard_event(
        &mut self,
        ev: KeyboardEvent,
    ) -> Option<crate::spatial_lens::InspectorAction> {
        apply_lens_keyboard_event_to_controller(&mut self.lens, ev)
    }
}

fn apply_lens_keyboard_event_to_controller(
    lens: &mut crate::spatial_lens::SpatialLensController,
    ev: KeyboardEvent,
) -> Option<crate::spatial_lens::InspectorAction> {
    match ev {
        KeyboardEvent::Text(text) => {
            lens.on_text_input(&text);
            None
        }
        KeyboardEvent::Backspace => {
            lens.on_backspace();
            None
        }
        KeyboardEvent::Enter => {
            if lens.is_editing_formula_text() {
                lens.on_code_editor_key(
                    crate::code_editor::CodeEditorKey::Enter,
                    crate::code_editor::CodeEditorModifiers::default(),
                );
                None
            } else if lens.is_editing_hierarchy_filter() {
                lens.finish_hierarchy_filter_edit();
                None
            } else {
                lens.finish_name_edit()
            }
        }
        KeyboardEvent::Hide => {
            if lens.is_editing_formula_text() {
                lens.end_formula_text_edit();
                None
            } else if lens.is_editing_hierarchy_filter() {
                lens.finish_hierarchy_filter_edit();
                None
            } else {
                lens.finish_name_edit()
            }
        }
        KeyboardEvent::ImeToggle | KeyboardEvent::ImeCycleProfile => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spatial_lens::SpatialLensController;

    #[test]
    fn xr_virtual_keyboard_routes_enter_newline_and_hide_for_formula_code_editor() {
        let mut lens = SpatialLensController::new();
        lens.state.visible = true;
        lens.state.formula_text.root_entity_id = Some(10);
        lens.state.formula_text.begin_edit(false);
        assert!(lens.is_editing_formula_text());

        assert!(apply_lens_keyboard_event_to_controller(
            &mut lens,
            KeyboardEvent::Text("var a: f32 = 1.0;".to_owned())
        )
        .is_none());
        assert!(apply_lens_keyboard_event_to_controller(&mut lens, KeyboardEvent::Enter).is_none());
        assert!(apply_lens_keyboard_event_to_controller(
            &mut lens,
            KeyboardEvent::Text("let b: f32 = a;".to_owned())
        )
        .is_none());
        assert_eq!(
            lens.state.formula_text.buffer(),
            "var a: f32 = 1.0;\nlet b: f32 = a;"
        );
        assert!(lens.is_editing_formula_text());

        assert!(apply_lens_keyboard_event_to_controller(&mut lens, KeyboardEvent::Hide).is_none());
        assert!(!lens.is_editing_formula_text());
    }
}
