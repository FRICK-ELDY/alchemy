//! Desktop pointer, mouse-wheel, and mouse-button event handlers.
//!
//! Guarantees: routes cursor movement, scroll gestures, and LMB/MMB/RMB transitions across
//! Dash UI, Context radial, Spatial Lens, World UI buttons, and Grab intent.
//! Non-guarantees: keyboard shortcuts or frame rendering.

#[cfg(feature = "xr-emulator")]
use winit::event::MouseButton;
use winit::event::{ElementState, MouseScrollDelta};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::KeyCode;

use crate::system_ui::UiAction;

use super::ui_action::handle_ui_action;
use crate::surface::desktop::grab_laser::{
    adjust_desktop_grab_local_distance, desktop_lens_scroll_steps, desktop_wheel_mode,
    DesktopWheelMode,
};
use crate::surface::desktop::session_flow::RoomBindDefer;
use crate::surface::desktop::App;

impl App {
    pub(super) fn handle_cursor_moved(&mut self, x: f64, y: f64) {
        if self.ui.state.open {
            self.cursor = (x, y);
            if let Some((px, py)) = self.dash_pointer_from_cursor() {
                self.ui.on_pointer(px, py, self.primary_down);
            } else {
                self.ui.clear_pointer();
            }
        } else if self.context_radial.open && self.look_captured {
            // Same dual path as look: DeviceEvent sets device_look_active; if it never
            // arrives (Linux/WSL Confined), CursorMoved relative is the fallback.
            // Board UV / leave are applied in `tick_context_radial` via look ray.
            self.on_cursor_moved_look(x, y);
        } else if self.context_radial.open {
            // Uncaptured: store cursor; board UV / leave in `tick_context_radial`.
            self.cursor = (x, y);
        } else if self.look_captured {
            self.on_cursor_moved_look(x, y);
        } else {
            if (x - self.cursor.0).abs() > 0.5 || (y - self.cursor.1).abs() > 0.5 {
                self.hud_help.note_activity(std::time::Instant::now());
            }
            self.cursor = (x, y);
        }
    }

    pub(super) fn handle_mouse_wheel(&mut self, delta: MouseScrollDelta) {
        if !self.ui.state.open {
            self.hud_help.note_activity(std::time::Instant::now());
        }
        if self.ui.state.open {
            let dy = match delta {
                MouseScrollDelta::LineDelta(_, y) => -y * 48.0,
                MouseScrollDelta::PixelDelta(p) => -p.y as f32,
            };
            if let Some((px, py)) = self.dash_pointer_from_cursor() {
                self.ui.on_scroll(px, py, dy);
            }
        } else if !self.context_radial.open && self.look_captured && self.owns_input() {
            let scroll_steps = match delta {
                MouseScrollDelta::LineDelta(_, y) => y,
                // Same 48 px/line conversion as Dash UI scroll above.
                MouseScrollDelta::PixelDelta(p) => (p.y as f32) / 48.0,
            };
            let shift = self.keys_down.contains(&KeyCode::ShiftLeft)
                || self.keys_down.contains(&KeyCode::ShiftRight)
                || self.modifiers.shift_key();
            let ctrl = self.keys_down.contains(&KeyCode::ControlLeft)
                || self.keys_down.contains(&KeyCode::ControlRight)
                || self.modifiers.control_key();
            let mode = desktop_wheel_mode(shift, ctrl, self.shared.scale_mode());
            if self.held_grab.is_some() {
                match mode {
                    DesktopWheelMode::Distance => {
                        if let Some(held) = self.held_grab.as_mut() {
                            held.look_local =
                                adjust_desktop_grab_local_distance(held.look_local, scroll_steps);
                        }
                        self.rebuild_intent();
                    }
                    DesktopWheelMode::Scale => {
                        self.apply_held_grab_scale_scroll(scroll_steps);
                    }
                    DesktopWheelMode::SelfScale => {
                        self.apply_user_scale_scroll(scroll_steps);
                    }
                }
            } else if mode == DesktopWheelMode::SelfScale {
                // look-captured, no Grab, Context Scale ON: Ctrl+wheel self-scales (s-699).
                // Wins over Spatial Lens scroll while look-captured.
                self.apply_user_scale_scroll(scroll_steps);
            } else if self.lens.is_visible() && self.lens.hit_t().is_some() {
                let steps = desktop_lens_scroll_steps(delta);
                if steps != 0 {
                    self.lens.scroll_at_hover(steps);
                }
            } else if let Some(hit) = self.world_ui_hit {
                if let Some(scroll_cid) = hit.scroll_parent {
                    if let Some((rect, horiz, vert, cw, ch, sens)) =
                        crate::world_ui::find_scroll_rect_on_canvas(
                            self.world_ui.canvases(),
                            hit.canvas_entity_id,
                            scroll_cid,
                        )
                    {
                        let (dx, dy) = match delta {
                            MouseScrollDelta::LineDelta(x, y) => (-x * 48.0, -y * 48.0),
                            MouseScrollDelta::PixelDelta(p) => (-p.x as f32, -p.y as f32),
                        };
                        let _ = self.world_ui_volatile.scroll_by(
                            scroll_cid, dx, dy, horiz, vert, rect.w, rect.h, cw, ch, sens,
                        );
                    }
                }
            }
        } else if self.lens.is_visible() {
            let steps = desktop_lens_scroll_steps(delta);
            if steps != 0 {
                // Route to left (Hierarchy) or right (Inspector) pane based on hover UV (I-1).
                self.lens.scroll_at_hover(steps);
            }
        }
    }

    pub(super) fn handle_mouse_left(&mut self, state: ElementState, event_loop: &ActiveEventLoop) {
        let pressed = state == ElementState::Pressed;
        self.primary_down = pressed;
        #[cfg(feature = "xr-emulator")]
        if self.forward_emu_input() {
            if let Some(emu) = self.emu.as_ref() {
                if let Ok(mut input) = emu.input.lock() {
                    input.on_mouse_button(MouseButton::Left, pressed);
                }
            }
            return;
        }
        if !self.ui.state.open {
            self.hud_help.note_activity(std::time::Instant::now());
        }
        if self.ui.state.open {
            if let Some((px, py)) = self.dash_pointer_from_cursor() {
                self.ui.on_pointer(px, py, self.primary_down);
                if self.primary_down {
                    let action = self.ui.on_click(px, py);
                    handle_ui_action(
                        action,
                        &mut self.ui,
                        &self.shared,
                        &mut self.zenoh,
                        &mut self.auth_job,
                        RoomBindDefer {
                            pending: &mut self.pending_room_bind,
                            painted: &mut self.room_bind_progress_painted,
                        },
                        event_loop,
                    );
                }
            } else {
                self.ui.clear_pointer();
            }
            self.sync_ime_allowed();
        } else if self.context_radial.open {
            self.context_radial.primary_down = pressed;
            // Interaction only — leave Miss frames advance on Redraw.
            match self.tick_context_radial(false) {
                Some(UiAction::GrabRadialSave(eid)) => self.handle_context_save(eid),
                Some(UiAction::GrabRadialDuplicate(eid)) => {
                    self.handle_context_duplicate(eid);
                }
                _ => {}
            }
        } else if pressed && !self.look_captured && self.owns_input() {
            self.set_look_capture(true);
        } else if pressed
            && self.look_captured
            && self.lens.is_visible()
            && self.lens.state.is_ref_bind_pending()
            && self.lens.hit_t().is_none()
            && !self.lens.gizmo.captures_pointer()
        {
            // S15: LMB on a 3D world entity while reference-bind mode is active binds
            // the targeted EntityRef / ComponentRef (world Grab is RMB-only · s-695).
            if let (Some(eid), _) = self.aim_highlight_and_hit() {
                let frame = crate::spatial_lens::FrameViewPair::new(
                    self.shared.epoch.display_frame_snapshot(),
                    self.shared.scene_store.load(),
                );
                if let Some(act) = self.lens.state.try_complete_world_ref_bind(eid, &frame) {
                    self.dispatch_inspector_action(act);
                }
            }
        } else if pressed
            && self.look_captured
            && self.lens.is_visible()
            && self.modifiers.shift_key()
            && self.lens.hit_t().is_none()
            && !self.lens.gizmo.captures_pointer()
        {
            // S14: Shift+LMB toggles multi-selection (world Grab is RMB-only · s-695).
            if let (Some(eid), _) = self.aim_highlight_and_hit() {
                self.lens.state.toggle_multi_select(eid, &self.shared.epoch);
            }
        } else if !pressed && self.world_ui_volatile.is_dragging() {
            // Release of local volatile Slider / ScrollRect drag: emit at most 1 signed EditSetField.
            if let Some(commit) = self.world_ui_volatile.end_slider_drag() {
                if let Some(zenoh) = self.zenoh.as_ref() {
                    if let Err(err) =
                        crate::world_ui::publish_world_ui_commit(&self.shared, zenoh, &commit)
                    {
                        log::warn!("world_ui slider commit edit failed: {err:#}");
                    }
                }
            }
            self.world_ui_volatile.end_scroll_drag();
        } else if pressed
            && crate::world_ui::world_ui_allows_interaction(crate::world_ui::WorldUiGateInput {
                owns_input: self.owns_input(),
                dash_open: self.ui.state.open,
                context_radial_open: self.context_radial.open,
                pointer_available: self.look_captured,
                higher_priority_ui_active: self.lens.hit_t().is_some()
                    || self.lens.gizmo.captures_pointer()
                    || (self.lens.is_visible() && self.lens.state.is_ref_bind_pending()),
                held_grab_active: self.held_grab.is_some(),
            })
        {
            // World UI widget interaction (occluded by foreign world geometry, not self collider · s-885).
            // Sync cached canvas poses against current SharedState before picking so clicks
            // immediately after Grab release or Frame arrival never hit stale 1-frame-old OBBs.
            let (eye, look) = self.eye_and_look();
            let cam_pos =
                crate::scene::desktop_camera_position(eye.position(), look, self.desktop_pov);
            let display_snap = self.shared.epoch.display_frame_snapshot();
            self.world_ui.sync_poses(
                crate::world_ui::UixPoseSource::Shared {
                    shared: &self.shared,
                    display: display_snap.as_deref(),
                },
                Some(cam_pos),
            );
            if let Some(ray) = self.context_aim_ray() {
                let (world_hit_entity, world_hit_t) = self.aim_highlight_and_hit();
                let scene = self.shared.scene_store.load();
                let local_sub = self
                    .shared
                    .auth
                    .lock()
                    .ok()
                    .and_then(|g| g.local_sub.clone());
                if let Some(hit) = crate::world_ui::pick_world_ui_widget_for_user(
                    ray,
                    self.world_ui.canvases(),
                    &scene,
                    local_sub.as_deref(),
                )
                .filter(|h| {
                    !crate::world_ui::world_ui_occluded_by_world_hit(
                        &scene,
                        h.canvas_entity_id,
                        h.t,
                        world_hit_entity,
                        world_hit_t,
                    )
                }) {
                    match hit.kind {
                        crate::world_ui::WorldUiWidgetKind::Button { .. }
                        | crate::world_ui::WorldUiWidgetKind::Checkbox { .. } => {
                            if let Some(commit) =
                                crate::world_ui::WorldUiVolatileState::build_click_commit(
                                    &scene, &hit,
                                )
                            {
                                if let Some(zenoh) = self.zenoh.as_ref() {
                                    if let Err(err) = crate::world_ui::publish_world_ui_commit(
                                        &self.shared,
                                        zenoh,
                                        &commit,
                                    ) {
                                        log::warn!("world_ui click edit failed: {err:#}");
                                    }
                                }
                            }
                        }
                        crate::world_ui::WorldUiWidgetKind::Slider { .. } => {
                            let _ = self.world_ui_volatile.begin_slider_drag(
                                &scene,
                                &hit,
                                hit.canvas_uv,
                            );
                        }
                        crate::world_ui::WorldUiWidgetKind::ScrollRect { .. } => {
                            let _ = self
                                .world_ui_volatile
                                .begin_scroll_drag(&hit, hit.canvas_uv);
                        }
                        crate::world_ui::WorldUiWidgetKind::InteractionBlock { .. } => {}
                    }
                }
            }
        }
        self.rebuild_intent();
    }

    pub(super) fn handle_mouse_middle(&mut self, state: ElementState) {
        if !self.ui.state.open {
            self.hud_help.note_activity(std::time::Instant::now());
        }
        if state == ElementState::Pressed && self.owns_input() && !self.ui.state.open {
            self.toggle_context_radial();
        }
    }

    pub(super) fn handle_mouse_right(&mut self, state: ElementState) {
        #[cfg(feature = "xr-emulator")]
        if self.forward_emu_input() {
            if let Some(emu) = self.emu.as_ref() {
                if let Ok(mut input) = emu.input.lock() {
                    input.on_mouse_button(MouseButton::Right, state == ElementState::Pressed);
                }
            }
            return;
        }
        if !self.ui.state.open {
            self.hud_help.note_activity(std::time::Instant::now());
        }
        if self.owns_input() {
            self.grab_down = state == ElementState::Pressed;
        }
        self.rebuild_intent();
    }
}
