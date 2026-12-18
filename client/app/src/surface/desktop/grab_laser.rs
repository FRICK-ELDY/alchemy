//! Desktop grab, wheel-scale, mouse-rotate, laser beam, and input-gating helpers.
//!
//! Guarantees: pure math and gating helpers for Desktop RMB grab, Shift/Ctrl wheel scaling,
//! `E` + mouse rotation, and laser beam draw assembly; plus `App` grab/wheel methods.
//! Non-guarantees: winit event dispatch or GPU rendering.

use std::collections::HashSet;

use alchemy_protocol::input_buttons;
use winit::event::MouseScrollDelta;
use winit::keyboard::{KeyCode, ModifiersState};

use crate::scene::{CameraLook, EntityPose, MoveIntent};
use crate::spatial_lens::{LaserCursorKind, QuadraticBezier3};
use crate::surface::xr::input::{laser_length_context_board, LASER_TIP_GAP, OPEN_AIR_LASER_LENGTH};
use crate::surface::xr::wgpu_overlays::LaserBeamDraw;
use crate::world_hit::{
    desktop_look_orient, desktop_look_ray, pick_grabbable_desktop, Ray, MAX_HIT_DISTANCE,
};

use super::{
    hud_toast, locomotion, App, DESKTOP_GRAB_ROT_SENS, DESKTOP_GRAB_SCALE_SCROLL_LOG_STEP,
    DESKTOP_GRAB_SCROLL_LOG_STEP, DESKTOP_MIN_GRAB_DISTANCE, DESKTOP_USER_SCALE_SCROLL_LOG_STEP,
};

/// Desktop held Grab: entity id paired with camera-local attach (#307 / #562).
///
/// Distinct from host `ActiveGrab.offset` (`entity − aim`, world-fixed). Desktop
/// stores look-local attach and maps it to world `aim_*` each Intent frame.
#[derive(Clone, Copy, Debug)]
pub(super) struct DesktopHeldGrab {
    pub(super) entity_id: u32,
    /// `inv(look) * (display − eye)` at begin; Intent aim = `eye + look * look_local`.
    pub(super) look_local: [f32; 3],
    /// Desired world-space orientation (xyzw), updated by `E` + mouse while grabbing (#562).
    pub(super) world_rot: [f32; 4],
    /// Entity display position at Grab begin (Scene Store release Commit baseline · #565).
    pub(super) start_xyz: [f64; 3],
    /// World scale at Grab begin (Scene Store Scale Commit baseline · s-696).
    pub(super) start_scale: [f64; 3],
    /// Live uniform/axis scale while held (Shift+wheel · s-696).
    pub(super) current_scale: [f32; 3],
}

/// look-captured mouse-wheel gesture (Grab distance / item Scale / self Scale · s-696 / s-699).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DesktopWheelMode {
    /// Plain wheel while Grabbing: distance (#562).
    Distance,
    /// Shift+wheel while Grabbing: uniform item Scale (s-696).
    Scale,
    /// Ctrl+wheel while Context Scale ON: client-local self Scale (s-699); wins over Shift / Lens.
    SelfScale,
}

/// Resolve Grab/look wheel intent. Self Scale only when Context `scale_mode` is ON (s-698 / s-699).
pub(super) fn desktop_wheel_mode(shift: bool, ctrl: bool, scale_mode: bool) -> DesktopWheelMode {
    if ctrl && scale_mode {
        DesktopWheelMode::SelfScale
    } else if shift {
        DesktopWheelMode::Scale
    } else {
        // scale_mode OFF + Ctrl alone → Distance (Grab) / Lens path (no Grab), not self Scale.
        DesktopWheelMode::Distance
    }
}

/// Convert a winit wheel delta into Spatial Lens scroll steps (I-1).
pub(super) fn desktop_lens_scroll_steps(delta: MouseScrollDelta) -> isize {
    match delta {
        MouseScrollDelta::LineDelta(_, y) => {
            if y > 0.0 {
                -1
            } else if y < 0.0 {
                1
            } else {
                0
            }
        }
        MouseScrollDelta::PixelDelta(p) => {
            if p.y > 0.0 {
                -1
            } else if p.y < 0.0 {
                1
            } else {
                0
            }
        }
    }
}

/// Dash chrome needs a free OS cursor; look-capture must not stick after
/// programmatic `open = true` (Host lost, enter modal, …) — #364.
pub(super) fn dash_requires_look_release(dash_open: bool, look_captured: bool) -> bool {
    dash_open && look_captured
}

/// Esc → Dash toggle edge. Ignore key-repeat and winit focus synthetics (#446).
///
/// On X11/Windows, releasing look-capture when Esc opens Dash can churn focus;
/// winit then synthesizes Pressed for keys still held (`is_synthetic`), which
/// would toggle the Dash closed on the same physical Esc.
pub(super) fn escape_toggles_dash(pressed: bool, repeat: bool, is_synthetic: bool) -> bool {
    pressed && !repeat && !is_synthetic
}

/// Ctrl/Cmd chords (without Alt) are shortcuts; AltGr = Ctrl+Alt keeps text (#362).
///
/// Checks both `ModifiersChanged` and `keys_down` so X11/Xvfb synthetic chords
/// (e.g. `xdotool key ctrl+a`) still fire when `ModifiersChanged` lags or is omitted.
pub(super) fn is_shortcut_chord(modifiers: ModifiersState, keys_down: &HashSet<KeyCode>) -> bool {
    let ctrl_or_super = modifiers.control_key()
        || modifiers.super_key()
        || keys_down.contains(&KeyCode::ControlLeft)
        || keys_down.contains(&KeyCode::ControlRight)
        || keys_down.contains(&KeyCode::SuperLeft)
        || keys_down.contains(&KeyCode::SuperRight);
    let alt = modifiers.alt_key()
        || keys_down.contains(&KeyCode::AltLeft)
        || keys_down.contains(&KeyCode::AltRight);
    ctrl_or_super && !alt
}

/// Desktop UI latch (x00ab): after reject, block new Grab until the button is released.
///
/// Kept on the surface layer (not prediction core) so XR can diverge later.
pub(super) fn desktop_grab_may_start(
    needs_release: &mut bool,
    button_held: bool,
    just_rejected: bool,
) -> bool {
    if just_rejected {
        *needs_release = true;
    }
    if !button_held {
        *needs_release = false;
    }
    button_held && !*needs_release
}

/// World Grab hold gate (s-695): **RMB only**. LMB never counts as Grab.
///
/// `gizmo_captures` suppresses Grab while a Lens gizmo owns the pointer.
pub(super) fn desktop_world_grab_button_held(rmb_down: bool, gizmo_captures: bool) -> bool {
    if gizmo_captures {
        return false;
    }
    rmb_down
}

impl App {
    /// Update held Grab from RMB + look-forward pick (x0013 / #562 / s-695).
    ///
    /// Spec (x00ab): after host reject, **re-Grab is forbidden until the grab button
    /// is released** (no press-and-hold retry loop / Intent spam).
    ///
    /// x00f4 / F1-3: dense grab coords stay on Intent (not `…/edit`).
    /// Normal release queues a 1-shot dirty `POS_{X,Y,Z}` `EditProposal` (#565); host reject does not.
    pub(super) fn update_grab_hold(&mut self) {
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
            if self.held_grab.is_some() {
                log::info!("desktop grab released (dash/look)");
                self.clear_grab_attach(true);
            }
            return;
        }
        // Context radial owns Primary (LMB) — freeze Grab begin/release while open (x00ce).
        if self.context_radial.open {
            return;
        }
        if button {
            // Looking at Spatial Lens board: do not start world Grab through the panel.
            if self.held_grab.is_none() && may_start && self.lens.hit_t().is_none() {
                let (eye, look) = self.eye_and_look();
                let ray = desktop_look_ray(eye, look);
                let (boxes, defs) = self.grabbable_boxes();
                if let Some(hit) = pick_grabbable_desktop(ray, &boxes, &defs) {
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
        } else if self.held_grab.is_some() {
            log::info!("desktop grab released");
            self.clear_grab_attach(true);
        }
    }

    pub(super) fn rebuild_intent(&mut self) {
        if !self.owns_input() {
            // XR owns Intent while VR-present. Handoff zeros Intent in
            // `on_input_ownership_edge` / XR edge — do not write here.
            return;
        }
        self.update_grab_hold();

        // Context radial must not suppress locomotion (unlike Dash · x00ce).
        // Dash and the Lens Name field both own the keyboard: no locomotion / action buttons
        // while Name is being typed (I-1). Movement keys are still tracked in `keys_down`.
        let dash_open = self.ui.state.open || self.lens.is_editing_text();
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
}

/// Camera-local offset of `display` from `eye` under current Desktop look (#307).
pub(super) fn desktop_grab_local_offset(
    eye: EntityPose,
    look: CameraLook,
    display: EntityPose,
) -> [f32; 3] {
    let world = glam::Vec3::new(display.x - eye.x, display.y - eye.y, display.z - eye.z);
    let local = desktop_look_orient(look).inverse() * world;
    [local.x, local.y, local.z]
}

/// World-space Grab aim from eye + camera-local attach (#307). Host hold = aim + offset.
pub(super) fn desktop_grab_world_aim(
    eye: EntityPose,
    look: CameraLook,
    local: [f32; 3],
) -> [f32; 3] {
    let world = desktop_look_orient(look) * glam::Vec3::from_array(local);
    [eye.x + world.x, eye.y + world.y, eye.z + world.z]
}

/// Scales camera-local Grab offset exponentially on mouse wheel scroll (#562).
/// Negative scroll (`< 0`) pulls closer; positive scroll (`> 0`) pushes farther.
pub(super) fn adjust_desktop_grab_local_distance(local: [f32; 3], scroll_steps: f32) -> [f32; 3] {
    if !scroll_steps.is_finite() || scroll_steps == 0.0 {
        return local;
    }
    let v = glam::Vec3::from_array(local);
    let len = v.length();
    let dir = if len.is_finite() && len > 1e-4 {
        v / len
    } else {
        glam::Vec3::NEG_Z
    };
    let base = if len.is_finite() {
        len.clamp(DESKTOP_MIN_GRAB_DISTANCE, MAX_HIT_DISTANCE)
    } else {
        DESKTOP_MIN_GRAB_DISTANCE
    };
    let steps_clamped = scroll_steps.clamp(-20.0, 20.0);
    let next_len = (base * (steps_clamped * DESKTOP_GRAB_SCROLL_LOG_STEP).exp())
        .clamp(DESKTOP_MIN_GRAB_DISTANCE, MAX_HIT_DISTANCE);
    let out = dir * next_len;
    if out.is_finite() {
        out.to_array()
    } else {
        local
    }
}

/// Build `SCALE_{X,Y,Z}` `(field_id, before, after)` entries for Grab-release Commit (s-696).
pub(super) fn grab_release_scale_commit_entries(
    start_scale: [f64; 3],
    current_scale: [f32; 3],
) -> Vec<(u32, f64, f64)> {
    use alchemy_client_core::gizmo::GIZMO_SCALE_COMMIT_EPS;
    [
        alchemy_protocol::edit_field_id::SCALE_X,
        alchemy_protocol::edit_field_id::SCALE_Y,
        alchemy_protocol::edit_field_id::SCALE_Z,
    ]
    .into_iter()
    .enumerate()
    .filter_map(|(axis, field_id)| {
        let before = start_scale[axis];
        let after = f64::from(current_scale[axis]);
        if !before.is_finite()
            || !after.is_finite()
            || before <= 0.0
            || after <= 0.0
            || (after - before).abs() <= f64::from(GIZMO_SCALE_COMMIT_EPS)
        {
            None
        } else {
            Some((field_id, before, after))
        }
    })
    .collect()
}

/// Client-local UserRoot uniform on Ctrl+wheel (s-699).
///
/// Positive scroll grows; negative shrinks. Clamped to [`alchemy_client_core::gizmo::GIZMO_SCALE_MIN`]
/// .. [`alchemy_client_core::gizmo::GIZMO_SCALE_MAX`] (same floor as XR empty-hand self Scale · s-698).
pub(super) fn adjust_desktop_user_scale_uniform(uniform: f32, scroll_steps: f32) -> f32 {
    use alchemy_client_core::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
    if !uniform.is_finite() || uniform <= 0.0 || !scroll_steps.is_finite() || scroll_steps == 0.0 {
        return uniform.clamp(GIZMO_SCALE_MIN, GIZMO_SCALE_MAX);
    }
    let steps_clamped = scroll_steps.clamp(-20.0, 20.0);
    let mul = (steps_clamped * DESKTOP_USER_SCALE_SCROLL_LOG_STEP).exp();
    (uniform * mul).clamp(GIZMO_SCALE_MIN, GIZMO_SCALE_MAX)
}

/// Uniform Scale adjust on Shift+wheel while Grabbing (s-696).
///
/// Positive scroll grows; negative shrinks. Clamped to [`alchemy_client_core::gizmo::GIZMO_SCALE_MIN`]
/// .. [`alchemy_client_core::gizmo::GIZMO_SCALE_MAX`] (same as 3D Gizmo / host edit).
pub(super) fn adjust_desktop_grab_uniform_scale(scale: [f32; 3], scroll_steps: f32) -> [f32; 3] {
    use alchemy_client_core::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
    if !scroll_steps.is_finite() || scroll_steps == 0.0 {
        return scale;
    }
    if !scale.iter().all(|v| v.is_finite() && *v > 0.0) {
        return scale;
    }
    let steps_clamped = scroll_steps.clamp(-20.0, 20.0);
    let mut mul = (steps_clamped * DESKTOP_GRAB_SCALE_SCROLL_LOG_STEP).exp();
    // Keep axis ratios via a shared multiplier clamped so every axis stays in range.
    let max_mul = scale
        .iter()
        .map(|v| GIZMO_SCALE_MAX / v)
        .fold(f32::INFINITY, f32::min);
    let min_mul = scale
        .iter()
        .map(|v| GIZMO_SCALE_MIN / v)
        .fold(f32::NEG_INFINITY, f32::max);
    if min_mul > max_mul {
        return scale;
    }
    mul = mul.clamp(min_mul, max_mul);
    let out = [scale[0] * mul, scale[1] * mul, scale[2] * mul];
    if out.iter().all(|v| v.is_finite() && *v > 0.0) {
        out
    } else {
        scale
    }
}

pub(super) struct DesktopLaserInput {
    pub(super) show_in_desktop: bool,
    pub(super) owns_input: bool,
    pub(super) dash_open: bool,
    pub(super) look_captured: bool,
    pub(super) spatial_lens_visible: bool,
    pub(super) context_open: bool,
    pub(super) context_hover: bool,
    pub(super) context_board: Option<(glam::Vec3, glam::Quat)>,
    pub(super) context_ray: Option<Ray>,
    pub(super) held_aim: Option<glam::Vec3>,
    /// `(smoothed_dir, hit_t, cursor_kind)` for Desktop Personal Lens.
    /// Desktop Lens uses `pick_panel`'s `t` directly (magnetic UV bending is XR-only).
    pub(super) spatial_lens_hit: Option<(glam::Vec3, f32, LaserCursorKind)>,
    pub(super) world_hit_t: Option<f32>,
    pub(super) world_hit_peer_locked: bool,
    pub(super) look_ray: Ray,
}

/// Pure resolver for Desktop `show_lasers_in_desktop_mode` gating, target priority, and cursor (#556).
///
/// Priority: Context Radial > Held Grab (matches XR tip lock) > Spatial Lens > World Hit > Open Air.
pub(super) fn resolve_desktop_laser_draw(input: DesktopLaserInput) -> Option<LaserBeamDraw> {
    if !input.show_in_desktop || !input.owns_input || input.dash_open {
        return None;
    }
    if !input.look_captured && !input.spatial_lens_visible && !input.context_open {
        return None;
    }
    let (beam_ray, target, cursor) =
        if let (true, Some((c, o))) = (input.context_open, input.context_board) {
            let ctx_ray = input.context_ray.unwrap_or(input.look_ray);
            let len = laser_length_context_board(c, o, ctx_ray);
            let kind = if input.context_hover {
                LaserCursorKind::Interaction
            } else {
                LaserCursorKind::Default
            };
            (ctx_ray, ctx_ray.origin + ctx_ray.dir * len, kind)
        } else if let Some(aim) = input.held_aim {
            (input.look_ray, aim, LaserCursorKind::Grab)
        } else if let Some((dir, lens_t, kind)) = input.spatial_lens_hit {
            let tip = input.look_ray.origin + dir * (lens_t - LASER_TIP_GAP).max(0.01);
            (input.look_ray, tip, kind)
        } else if let Some(t) = input.world_hit_t {
            let len = (t - LASER_TIP_GAP).clamp(0.01, MAX_HIT_DISTANCE);
            let kind = if input.world_hit_peer_locked {
                LaserCursorKind::PeerLocked
            } else {
                LaserCursorKind::Grab
            };
            (
                input.look_ray,
                input.look_ray.origin + input.look_ray.dir * len,
                kind,
            )
        } else {
            (
                input.look_ray,
                input.look_ray.origin + input.look_ray.dir * OPEN_AIR_LASER_LENGTH,
                LaserCursorKind::Default,
            )
        };
    Some(build_desktop_laser_draw(beam_ray, target, cursor))
}

/// Builds a Desktop 3D laser beam starting from a slight lower-right hand offset so the
/// tube never clips the near plane at screen center (#556).
pub(super) fn build_desktop_laser_draw(
    eye_ray: Ray,
    target: glam::Vec3,
    cursor: LaserCursorKind,
) -> LaserBeamDraw {
    let fwd = eye_ray.dir.normalize_or_zero();
    let ref_up = if fwd.y.abs() < 0.9 {
        glam::Vec3::Y
    } else {
        glam::Vec3::X
    };
    let right = fwd.cross(ref_up).normalize_or_zero();
    let up = right.cross(fwd).normalize_or_zero();
    let beam_origin = eye_ray.origin + right * 0.16 - up * 0.14 + fwd * 0.12;
    LaserBeamDraw {
        curve: QuadraticBezier3::from_raw_aim(
            beam_origin.to_array(),
            fwd.to_array(),
            target.to_array(),
        ),
        cursor,
    }
}

/// Sanitizes a Desktop Grab world quaternion (finite & unit-normalized; identity fallback).
pub(super) fn sanitize_desktop_grab_rot(rot: [f32; 4]) -> [f32; 4] {
    let q = glam::Quat::from_array(rot);
    if q.is_finite() && q.length_squared() > 1e-8 {
        q.normalize().to_array()
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// Rotates a Desktop-held object quaternion from mouse delta while holding `E` (#562).
///
/// - Horizontal delta (`dx > 0`, mouse right): rotate front face right (`+Y` world yaw).
/// - Vertical delta (`dy > 0`, mouse down): rotate front face down around camera right axis.
pub(super) fn apply_desktop_grab_mouse_rotate(
    world_rot: [f32; 4],
    look: CameraLook,
    dx: f64,
    dy: f64,
) -> [f32; 4] {
    if !dx.is_finite() || !dy.is_finite() {
        return world_rot;
    }
    let current = {
        let q = glam::Quat::from_array(world_rot);
        if q.is_finite() && q.length_squared() > 1e-8 {
            q.normalize()
        } else {
            glam::Quat::IDENTITY
        }
    };
    let yaw = glam::Quat::from_rotation_y((dx as f32) * DESKTOP_GRAB_ROT_SENS);
    let cam_right = (desktop_look_orient(look) * glam::Vec3::X).normalize_or_zero();
    let pitch = if cam_right.length_squared() > 1e-6 {
        glam::Quat::from_axis_angle(cam_right, (dy as f32) * DESKTOP_GRAB_ROT_SENS)
    } else {
        glam::Quat::IDENTITY
    };
    let next = (yaw * pitch * current).normalize();
    if next.is_finite() {
        next.to_array()
    } else {
        current.to_array()
    }
}
