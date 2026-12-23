//! Desktop Grab hold state and `MoveIntent` assembly.
//!
//! Guarantees: manages `App::held_grab` lifecycle (RMB pick, host-reject latch, release commit)
//! and publishes per-frame `MoveIntent` + owned prediction while Desktop owns input.
//! Non-guarantees: winit event decoding or laser beam rendering.

use alchemy_protocol::input_buttons;
use winit::keyboard::KeyCode;

use crate::scene::MoveIntent;
use crate::world_hit::{desktop_look_ray, pick_grabbable_desktop};

use super::input_gate::desktop_grab_may_start;
use super::math::{desktop_grab_local_offset, desktop_grab_world_aim, sanitize_desktop_grab_rot};
use crate::surface::desktop::{hud_toast, locomotion, App};

/// Desktop held Grab: entity id paired with camera-local attach (#307 / #562).
///
/// Distinct from host `ActiveGrab.offset` (`entity − aim`, world-fixed). Desktop
/// stores look-local attach and maps it to world `aim_*` each Intent frame.
#[derive(Clone, Copy, Debug)]
pub(in crate::surface::desktop) struct DesktopHeldGrab {
    pub(in crate::surface::desktop) entity_id: u32,
    /// `inv(look) * (display − eye)` at begin; Intent aim = `eye + look * look_local`.
    pub(in crate::surface::desktop) look_local: [f32; 3],
    /// Desired world-space orientation (xyzw), updated by `E` + mouse while grabbing (#562).
    pub(in crate::surface::desktop) world_rot: [f32; 4],
    /// Entity display position at Grab begin (Scene Store release Commit baseline · #565).
    pub(in crate::surface::desktop) start_xyz: [f64; 3],
    /// World scale at Grab begin (Scene Store Scale Commit baseline · s-696).
    pub(in crate::surface::desktop) start_scale: [f64; 3],
    /// Live uniform/axis scale while held (Shift+wheel · s-696).
    pub(in crate::surface::desktop) current_scale: [f32; 3],
}

impl App {
    /// Update held Grab from RMB + look-forward pick (x0013 / #562 / s-695).
    ///
    /// Spec (x00ab): after host reject, **re-Grab is forbidden until the grab button
    /// is released** (no press-and-hold retry loop / Intent spam).
    ///
    /// x00f4 / F1-3: dense grab coords stay on Intent (not `…/edit`).
    /// Normal release queues a 1-shot dirty `POS_{X,Y,Z}` `EditProposal` (#565); host reject does not.
    pub(in crate::surface::desktop) fn update_grab_hold(&mut self) {
        // Host reject Snap (Entity.holder authority via OwnedPrediction; distance heuristic fallback when holder unavailable, #558).
        let just_rejected = self
            .shared
            .owned_prediction
            .lock()
            .ok()
            .is_some_and(|mut o| o.take_grab_rejected());
        if just_rejected {
            if self.held_grab.is_some() {
                log::info!("desktop grab released (host reject)");
                self.clear_grab_attach(false);
            }
            if !self.ui.state.open {
                self.hud_toast.show_warning(
                    hud_toast::GRAB_HOST_REJECT_MSG,
                    hud_toast::GRAB_HOST_REJECT_DURATION,
                    std::time::Instant::now(),
                );
            }
        }
        let button = self.grab_button_held();
        let may_start = desktop_grab_may_start(&mut self.grab_needs_release, button, just_rejected);
        if self.ui.state.open || !self.look_captured {
            if self.ui.state.open {
                self.hud_toast.clear();
            }
            self.lens.release_held_ref();
            self.dual_editor.cancel();
            if self.held_grab.is_some() {
                log::info!("desktop grab released (dash/look)");
                self.clear_grab_attach(true);
            }
            return;
        }
        // Context radial owns Primary (LMB) — freeze world Grab while open (x00ce) and release
        // any volatile reference grab to match XR (`step_xr_ref_grab` · s-905).
        if self.context_radial.open {
            self.dual_editor.cancel();
            if self.lens.release_held_ref() {
                self.grab_needs_release = true;
            }
            return;
        }
        if button {
            if self.lens.is_holding_ref() {
                return;
            }
            if self.dual_editor.drag_node.is_some() {
                let (eye, look) = self.eye_and_look();
                self.dual_editor
                    .update_node_move(desktop_look_ray(eye, look));
                return;
            }
            // Dragging a World UI Slider/ScrollRect, scrubbing Spatial Lens fields, or
            // dragging a Formula port wire: do not start world Grab or steal an active drag.
            let suppressed_by_world_ui =
                crate::world_ui::grab_suppressed_by_world_ui(self.world_ui_volatile.is_dragging())
                    || crate::spatial_lens::shared_slot::inspector_suppresses_grab(
                        &self.lens.state,
                    )
                    || self.dual_editor.is_active();
            if self.held_grab.is_none() && suppressed_by_world_ui {
                // Latch until RMB is released so ending a Slider/ScrollRect drag while RMB is held
                // cannot unexpectedly fire a Grab on the release frame (matches XR rising-edge grip).
                self.grab_needs_release = true;
            }
            if self.held_grab.is_none() && may_start && !suppressed_by_world_ui {
                let (eye, look) = self.eye_and_look();
                let ray = desktop_look_ray(eye, look);
                let flux_equipped = self
                    .tools
                    .is_equipped_kind(crate::tools::CommonToolKind::FluxTool);
                let display_snap = self.shared.epoch.display_frame_snapshot();
                let scene = self.shared.scene_store.load();
                let dual_hit = {
                    let pose_source = crate::dual_editor::PoseSource::Shared {
                        shared: &self.shared,
                        display: display_snap.as_deref(),
                    };
                    self.dual_editor.pick(&scene, pose_source, ray)
                };
                let is_body = matches!(
                    dual_hit.map(|h| h.kind),
                    Some(crate::dual_editor::DualEditorHitKind::NodeBody)
                );
                let is_in_port = matches!(
                    dual_hit.map(|h| h.kind),
                    Some(crate::dual_editor::DualEditorHitKind::Port(p)) if p.as_input().is_some()
                );
                let is_out_port = matches!(
                    dual_hit.map(|h| h.kind),
                    Some(crate::dual_editor::DualEditorHitKind::Port(p)) if p.as_output().is_some()
                );
                let lens_visible = self.lens.is_visible();
                // s-905 / s-914 / s-1058: Single arbitration decision using `arbitrate_desktop_rmb`.
                // When FluxTool is equipped, Unpacked node/port ops outrank InspectorRefGrab;
                // otherwise InspectorRefGrab runs first before DualEditor / world Grab.
                let rmb_target = crate::dual_editor::arbitrate_desktop_rmb(
                    flux_equipped,
                    lens_visible,
                    is_body,
                    is_in_port,
                    is_out_port,
                );
                let handled = match rmb_target {
                    crate::dual_editor::DesktopRmbTarget::InspectorRefGrab => {
                        let frame = crate::spatial_lens::FrameViewPair::new(
                            display_snap.clone(),
                            scene.clone(),
                        );
                        if self.lens.try_begin_ref_grab_for_ray(ray, &frame).is_some() {
                            // Latch `grab_needs_release` so cancelling via Esc or read-only while RMB
                            // remains held cannot immediately re-grab or fall through to world Grab.
                            self.grab_needs_release = true;
                            self.world_ui_volatile.cancel_drags();
                            self.world_ui_hit = None;
                            self.world_ui_hover = crate::world_ui::WorldUiHoverState::default();
                            true
                        } else if dual_hit.is_some() {
                            // Inspector panel margin / miss: fall back to DualEditor if hit.
                            let fallback = crate::dual_editor::arbitrate_desktop_rmb(
                                flux_equipped,
                                false,
                                is_body,
                                is_in_port,
                                is_out_port,
                            );
                            self.try_handle_dual_editor_rmb(
                                fallback,
                                &scene,
                                display_snap.as_deref(),
                                ray,
                            )
                        } else {
                            false
                        }
                    }
                    other => {
                        self.try_handle_dual_editor_rmb(other, &scene, display_snap.as_deref(), ray)
                    }
                };
                if handled {
                    return;
                }
                let (boxes, defs) = self.grabbable_boxes();
                let (inspector_slot_ids, inspector_slot_len) = self.lens.shared_slot_entity_ids();
                if let Some(hit) = pick_grabbable_desktop(ray, &boxes, &defs).filter(|h| {
                    crate::spatial_lens::shared_slot::inspector_allows_grab_hit_multi(
                        &inspector_slot_ids[..inspector_slot_len],
                        self.lens.hit_t(),
                        h.entity_id,
                        h.t,
                    )
                }) {
                    // Prefer ObjectRoot Frame pose; if missing (Empty upsert gap), seed from hit.
                    let Some(display) = self.shared.grab_begin_display_pose(hit.entity_id, &boxes)
                    else {
                        log::warn!(
                            "desktop grab: pick entity={} missing move-target and hit pose",
                            hit.entity_id
                        );
                        return;
                    };
                    // Camera-local attach so later look maps into world aim (#307).
                    // Host still uses aim + frozen offset; begin aim ≈ display → offset ≈ 0.
                    let local = desktop_grab_local_offset(eye, look, display);
                    let rot =
                        sanitize_desktop_grab_rot([display.qx, display.qy, display.qz, display.qw]);
                    let pred = crate::sync::owned_prediction::PredictionPose::xyz_quat(
                        display.x, display.y, display.z, rot[0], rot[1], rot[2], rot[3],
                    );
                    // Only mirror Desktop held state when prediction begin succeeds
                    // (avoids Intent GRAB while grab_rejected made begin_held a no-op).
                    if self.shared.begin_held_grab(hit.entity_id, pred) {
                        let start_xyz = crate::spatial_lens::extract::world_pos_xyz_for_entity(
                            &self.shared.epoch,
                            hit.entity_id,
                        )
                        .unwrap_or([
                            display.x as f64,
                            display.y as f64,
                            display.z as f64,
                        ]);
                        // Prefer Epoch curr TRS (same source as release CAS baseline); fall back to display.
                        let scale_f32 = crate::spatial_lens::extract::world_trs_for_entities(
                            &self.shared.epoch,
                            &[hit.entity_id],
                        )
                        .into_iter()
                        .next()
                        .map(|p| p.scale)
                        .filter(|s| s.iter().all(|v| v.is_finite() && *v > 0.0))
                        .unwrap_or([display.sx, display.sy, display.sz]);
                        let scale_f32 = if scale_f32.iter().all(|v| v.is_finite() && *v > 0.0) {
                            scale_f32
                        } else {
                            [1.0, 1.0, 1.0]
                        };
                        let start_scale = [
                            f64::from(scale_f32[0]),
                            f64::from(scale_f32[1]),
                            f64::from(scale_f32[2]),
                        ];
                        self.held_grab = Some(DesktopHeldGrab {
                            entity_id: hit.entity_id,
                            look_local: local,
                            world_rot: rot,
                            start_xyz,
                            start_scale,
                            current_scale: scale_f32,
                        });
                        self.world_ui_volatile.cancel_drags();
                        self.world_ui_hit = None;
                        self.world_ui_hover = crate::world_ui::WorldUiHoverState::default();
                        self.last_grab_scale_scrub = None;
                        self.hud_toast.clear();
                        log::info!("desktop grab begin entity={}", hit.entity_id);
                    } else if self
                        .shared
                        .owned_prediction
                        .lock()
                        .ok()
                        .is_some_and(|mut o| o.take_grab_rejected())
                    {
                        self.grab_needs_release = true;
                        self.hud_toast.show_warning(
                            hud_toast::GRAB_HOST_REJECT_MSG,
                            hud_toast::GRAB_HOST_REJECT_DURATION,
                            std::time::Instant::now(),
                        );
                        log::info!("desktop grab begin blocked (pending host reject)");
                    } else {
                        // Lock poison / transient false: leave needs_release alone; retry next tick.
                        log::warn!("desktop grab begin skipped (prediction lock/begin failed)");
                    }
                } else {
                    let now = std::time::Instant::now();
                    let should_log = self
                        .last_grab_miss_log
                        .map(|t| now.duration_since(t).as_secs_f32() > 1.0)
                        .unwrap_or(true);
                    if should_log {
                        self.last_grab_miss_log = Some(now);
                        self.hud_toast.show_hint(
                            hud_toast::GRAB_MISS_HINT_MSG,
                            hud_toast::GRAB_MISS_HINT_DURATION,
                            now,
                        );
                        log::info!(
                            "desktop grab miss — aim at a grabbable box until it brightens, then hold RMB"
                        );
                    }
                }
            }
        } else {
            // s-905 / s-906: releasing RMB over a valid Hierarchy row / `* Root` while holding
            // an Entity reference emits ReparentNode; otherwise cancels without applying a ref bind.
            if self.lens.is_holding_ref() {
                let (eye, look) = self.eye_and_look();
                let ray = desktop_look_ray(eye, look);
                let frame = crate::spatial_lens::FrameViewPair::new(
                    self.shared.epoch.display_frame_snapshot(),
                    self.shared.scene_store.load(),
                );
                if let Some(cmd) = self.lens.release_held_ref_for_ray(Some(ray), &frame) {
                    self.dispatch_spatial_lens_command(cmd);
                }
            }
            if self.dual_editor.drag_node.is_some() {
                let scene = self.shared.scene_store.load();
                if let Some(cmd) = self.dual_editor.end_node_move(&scene) {
                    self.dispatch_dual_editor_command(cmd);
                }
            }
            if self.held_grab.is_some() {
                log::info!("desktop grab released");
                self.clear_grab_attach(true);
            }
        }
    }

    pub(in crate::surface::desktop) fn rebuild_intent(&mut self) {
        if !self.owns_input() {
            // XR owns Intent while VR-present. Handoff zeros Intent in
            // `on_input_ownership_edge` / XR edge — do not write here.
            return;
        }
        self.update_grab_hold();

        // Context radial must not suppress locomotion (unlike Dash · x00ce).
        // Dash, Lens Name editing, and pre-room onboarding garden (s-1027) all keep shared
        // MoveIntent suppressed so local garden WASD never leaks into shared-world Intent.
        let garden_active = self
            .garden_handoff
            .allows_render(self.garden_visibility_input());
        let dash_open = self.ui.state.open || self.lens.is_editing_text() || garden_active;
        let (eye, look) = self.eye_and_look();
        // One look→aim map per frame for Intent + prediction (#307 review).
        let held_world_aim = self
            .held_grab
            .map(|held| (held, desktop_grab_world_aim(eye, look, held.look_local)));

        let mut intent = MoveIntent {
            suppress: dash_open,
            ..Default::default()
        };

        if !dash_open {
            let sprint = self.keys_down.contains(&KeyCode::ShiftLeft)
                || self.keys_down.contains(&KeyCode::ShiftRight)
                || self.modifiers.shift_key();
            let move_v = locomotion::desktop_move_vector(
                look,
                locomotion::DesktopMoveKeys {
                    forward: self.keys_down.contains(&KeyCode::KeyW),
                    back: self.keys_down.contains(&KeyCode::KeyS),
                    left: self.keys_down.contains(&KeyCode::KeyA),
                    right: self.keys_down.contains(&KeyCode::KeyD),
                    up: self.keys_down.contains(&KeyCode::Space),
                    down: self.keys_down.contains(&KeyCode::KeyC),
                },
                sprint,
                self.half_speed,
                self.shared.user_scale_uniform(),
            );
            intent.move_x = move_v.x;
            intent.move_y = move_v.y;
            intent.move_z = move_v.z;

            let mut buttons = 0u32;
            if self.keys_down.contains(&KeyCode::KeyY) {
                buttons |= input_buttons::PRIMARY;
            }
            if self.keys_down.contains(&KeyCode::KeyT) {
                buttons |= input_buttons::CONTEXT;
            }
            if self.keys_down.contains(&KeyCode::KeyR) {
                buttons |= input_buttons::SECONDARY;
            }
            if self.keys_down.contains(&KeyCode::Space) {
                buttons |= input_buttons::JUMP;
            }
            if let Some((held, aim)) = held_world_aim {
                buttons |= input_buttons::GRAB;
                intent.grab_entity_id = held.entity_id;
                intent.aim_x = aim[0];
                intent.aim_y = aim[1];
                intent.aim_z = aim[2];
                intent.grab_rot = held.world_rot;
            }
            intent.buttons = buttons;
        }

        // x00ab: predict only (look-mapped aim). Reconcile runs on Applied Frame.
        let predicted_held = held_world_aim.map(|(held, aim)| {
            let rot = held.world_rot;
            crate::sync::owned_prediction::PredictionPose::xyz_quat(
                aim[0], aim[1], aim[2], rot[0], rot[1], rot[2], rot[3],
            )
        });
        self.shared
            .predict_held_grab(held_world_aim.map(|(g, _)| g.entity_id), predicted_held);

        if let Ok(mut guard) = self.shared.intent.lock() {
            *guard = intent;
        }
    }

    /// Execute a DualEditor RMB target decided by `arbitrate_desktop_rmb` (s-914 / s-1058).
    /// Returns `true` when the RMB press was consumed (suppressing world Grab).
    fn try_handle_dual_editor_rmb(
        &mut self,
        target: crate::dual_editor::DesktopRmbTarget,
        scene: &alchemy_shared_sim::SceneStore,
        display: Option<&crate::sync::epoch_view::DisplayFrame>,
        ray: crate::world_hit::Ray,
    ) -> bool {
        let pose_source = crate::dual_editor::PoseSource::Shared {
            shared: &self.shared,
            display,
        };
        match target {
            crate::dual_editor::DesktopRmbTarget::DualEditorDisconnectPort => {
                let read_only = self.lens.state.read_only
                    || !crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
                if let Some(cmd) =
                    self.dual_editor
                        .try_disconnect_port_at_ray(scene, pose_source, ray, read_only)
                {
                    self.dispatch_dual_editor_command(cmd);
                }
                self.grab_needs_release = true;
                true
            }
            crate::dual_editor::DesktopRmbTarget::DualEditorNodeMove => {
                let read_only = self.lens.state.read_only
                    || !crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
                let _ = self
                    .dual_editor
                    .begin_node_move(scene, pose_source, ray, None, read_only);
                self.grab_needs_release = true;
                self.world_ui_volatile.cancel_drags();
                self.world_ui_hit = None;
                self.world_ui_hover = crate::world_ui::WorldUiHoverState::default();
                true
            }
            crate::dual_editor::DesktopRmbTarget::DualEditorSuppressGrab => {
                self.grab_needs_release = true;
                true
            }
            crate::dual_editor::DesktopRmbTarget::InspectorRefGrab
            | crate::dual_editor::DesktopRmbTarget::WorldGrab => false,
        }
    }
}
