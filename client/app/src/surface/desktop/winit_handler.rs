//! `winit::application::ApplicationHandler` implementation and `handle_ui_action` dispatch.
//!
//! Guarantees: translates winit window/device/IME events into `App` state transitions and
//! dispatches `UiAction`s to flow modules (`session_flow`, `inventory_flow`, `hotswitch_flow`).
//! Non-guarantees: wgpu rendering details (see `gpu` / `app_frame`).

use std::sync::mpsc::Receiver;
use std::sync::Arc;

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{CustomCursor, Window, WindowId};

use crate::prefs;
use crate::scene::{DesktopPov, SharedState};
use crate::spatial_lens::FrameViewPair;
use crate::surface::hotswitch::DesktopRole;
use crate::system_ui::{DashTab, SystemUi, UiAction};

use super::gpu::DesktopGpu;
use super::grab_laser::{
    adjust_desktop_grab_local_distance, desktop_lens_scroll_steps, desktop_wheel_mode,
    escape_toggles_dash, is_shortcut_chord, DesktopWheelMode,
};
use super::job::AuthJobOutcome;
use super::session_flow::RoomBindDefer;
use super::{
    hotswitch_flow, inventory_flow, session_flow, tos_flow, App, UI_CANVAS_H, UI_CANVAS_W,
};

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        if self.blank_cursor.is_none() {
            match CustomCursor::from_rgba(vec![0, 0, 0, 0], 1, 1, 0, 0) {
                Ok(source) => {
                    self.blank_cursor = Some(event_loop.create_custom_cursor(source));
                }
                Err(err) => log::warn!("blank cursor rgba failed: {err}"),
            }
        }
        let attrs = Window::default_attributes()
            .with_title(self.window_title())
            .with_inner_size(LogicalSize::new(960.0, 540.0));
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        #[cfg(feature = "xr-emulator")]
        let gpu = pollster::block_on(DesktopGpu::new(
            Arc::clone(&window),
            &self.mesh,
            Arc::clone(&self.shared),
            self.emu.as_deref(),
        ))
        .expect("init gpu");
        #[cfg(not(feature = "xr-emulator"))]
        let gpu = pollster::block_on(DesktopGpu::new(
            Arc::clone(&window),
            &self.mesh,
            Arc::clone(&self.shared),
        ))
        .expect("init gpu");
        self.ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
        self.sync_context_canvas_size();
        self.window = Some(window);
        self.gpu = Some(gpu);
        // Fresh SceneGpu has an empty blake3 cache; re-pull cumulative pending even if
        // mesh_epoch already advanced during a prior window lifetime (#354).
        self.mesh_epoch = 0;
        self.apply_pending_world_mesh();
        // Window may have been absent while latch tracked `want` — push to HWND now.
        self.ime_allowed_latched = !self.ui.wants_ime();
        self.sync_ime_allowed();
        self.sync_hotswitch_ui();
        self.ui.rebuild();
        log::info!(
            "system_ui ready — Esc dash (spatial plate); MMB/T context radial; F5 POV; F8 hotswitch (XR companion); click to look; Grab RMB (wheel: distance, Shift+wheel: scale, Ctrl+wheel: self scale, E+mouse: rotate); WASD look-relative + Space/C; Shift sprint; Z half-speed toggle"
        );
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: winit::event::DeviceId,
        event: DeviceEvent,
    ) {
        if let DeviceEvent::MouseMotion { delta } = event {
            #[cfg(feature = "xr-emulator")]
            if self.forward_emu_input() && self.look_captured {
                self.device_look_active = true;
                self.pending_cursor_look = (0.0, 0.0);
                if let Some(emu) = self.emu.as_ref() {
                    if let Ok(mut input) = emu.input.lock() {
                        input.on_mouse_delta(delta.0, delta.1);
                    }
                }
                return;
            }
            if self.context_radial.open && !self.ui.state.open {
                // Look-captured: Device Δ only (discard pending CursorMoved so the same
                // frame cannot double-add — #327). Uncaptured: ignore Device.
                if self.look_captured {
                    self.device_look_active = true;
                    self.pending_cursor_look = (0.0, 0.0);
                    self.apply_look_delta(delta.0, delta.1);
                }
            } else if self.look_captured && !self.ui.state.open {
                self.device_look_active = true;
                self.pending_cursor_look = (0.0, 0.0);
                if delta.0.abs() > 0.5 || delta.1.abs() > 0.5 {
                    self.hud_help.note_activity(std::time::Instant::now());
                }
                self.apply_look_delta(delta.0, delta.1);
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                // Same leave / host-stop path as Dash Exit (then `exiting` drops GPU → XR).
                log::info!("window close: handover stub + stop supervised host if any");
                session_flow::exit_stop_supervised_host(&self.shared);
                crate::leave_room(&self.shared, &mut self.zenoh);
                crate::prefs::laser::flush_blocking();
                event_loop.exit();
            }
            WindowEvent::Focused(false) => {
                self.set_look_capture(false);
                self.keys_down.clear();
                self.modifiers = ModifiersState::default();
                // Hold-to-talk must not keep transmitting after focus loss (x0152 Phase 2).
                self.shared.voice.control.release_ptt();
                // Companion + active text focus: focus flickers during SendInput / HMD
                // overlay. Keep preedit + candidate strip so XR does not lose the band.
                // Solo / no-focus: clear as before (stale composition must not linger).
                if !(self.role == DesktopRole::Companion && self.ui.wants_ime()) {
                    self.ui.on_ime_disabled();
                    self.shared.ime_bridge.clear_snapshot();
                }
                self.sync_ime_allowed();
                self.rebuild_intent();
            }
            WindowEvent::Ime(ime) => match ime {
                Ime::Enabled => {
                    self.sync_ime_allowed();
                }
                Ime::Preedit(text, cursor) => {
                    self.ui.on_ime_preedit(&text, cursor);
                    self.publish_ime_snapshot_from_ui();
                    self.ui.push_dash_logic(&self.shared);
                }
                Ime::Commit(text) => {
                    // One-shot echo arm for the next matching KeyEvent (cleared on take or
                    // timeout). Intentional second key of the same char within 100ms is rare
                    // and may be dropped — accepted · x00fa.
                    self.note_ime_commit_echo(&text);
                    if self.owns_input() && !self.ui.state.open && self.lens.is_editing_text() {
                        self.lens.on_text_input(&text);
                    } else {
                        self.ui.on_ime_commit(&text);
                        self.shared.ime_bridge.clear_snapshot();
                        self.ui.push_dash_logic(&self.shared);
                    }
                }
                Ime::Disabled => {
                    self.ui.on_ime_disabled();
                    self.ime_suppress_key_text = None;
                    self.shared.ime_bridge.clear_snapshot();
                    self.ui.push_dash_logic(&self.shared);
                }
            },
            WindowEvent::Resized(size) => {
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.resize(size.width, size.height);
                }
                // Dash/Context canvas stays fixed 960×540 (spatial plate · x00f8 S3).
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.ui.state.open {
                    self.cursor = (position.x, position.y);
                    if let Some((px, py)) = self.dash_pointer_from_cursor() {
                        self.ui.on_pointer(px, py, self.primary_down);
                    } else {
                        self.ui.clear_pointer();
                    }
                } else if self.context_radial.open && self.look_captured {
                    // Same dual path as look: DeviceEvent sets device_look_active; if it never
                    // arrives (Linux/WSL Confined), CursorMoved relative is the fallback.
                    // Board UV / leave are applied in `tick_context_radial` via look ray.
                    self.on_cursor_moved_look(position.x, position.y);
                } else if self.context_radial.open {
                    // Uncaptured: store cursor; board UV / leave in `tick_context_radial`.
                    self.cursor = (position.x, position.y);
                } else if self.look_captured {
                    self.on_cursor_moved_look(position.x, position.y);
                } else {
                    if (position.x - self.cursor.0).abs() > 0.5
                        || (position.y - self.cursor.1).abs() > 0.5
                    {
                        self.hud_help.note_activity(std::time::Instant::now());
                    }
                    self.cursor = (position.x, position.y);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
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
                                    held.look_local = adjust_desktop_grab_local_distance(
                                        held.look_local,
                                        scroll_steps,
                                    );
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
                    } else if self.lens.is_visible() {
                        let steps = desktop_lens_scroll_steps(delta);
                        if steps != 0 {
                            self.lens.scroll_at_hover(steps);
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
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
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
                        if let Some(act) = self.lens.state.try_complete_world_ref_bind(eid, &frame)
                        {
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
                } else if pressed
                    && self.owns_input()
                    && self.look_captured
                    && self.lens.hit_t().is_none()
                    && !self.lens.gizmo.captures_pointer()
                {
                    // World UI button click → signed EditSetField(UI_BUTTON_PULSE), occluded by world geometry.
                    if let Some(ray) = self.context_aim_ray() {
                        let (_, world_hit_t) = self.aim_highlight_and_hit();
                        if let Some(hit) =
                            crate::world_ui::pick_world_ui_button(ray, self.world_ui.canvases())
                                .filter(|h| world_hit_t.is_none_or(|wt| h.t <= wt))
                        {
                            if let Some(zenoh) = self.zenoh.as_ref() {
                                let scene = self.shared.scene_store.load();
                                if let Err(err) = crate::world_ui::publish_world_ui_button_click(
                                    &self.shared,
                                    zenoh,
                                    &scene,
                                    hit,
                                ) {
                                    log::warn!("world_ui button click edit failed: {err:#}");
                                }
                            }
                        }
                    }
                }
                self.rebuild_intent();
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Middle,
                ..
            } => {
                if !self.ui.state.open {
                    self.hud_help.note_activity(std::time::Instant::now());
                }
                if state == ElementState::Pressed && self.owns_input() && !self.ui.state.open {
                    self.toggle_context_radial();
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Right,
                ..
            } => {
                #[cfg(feature = "xr-emulator")]
                if self.forward_emu_input() {
                    if let Some(emu) = self.emu.as_ref() {
                        if let Ok(mut input) = emu.input.lock() {
                            input.on_mouse_button(
                                MouseButton::Right,
                                state == ElementState::Pressed,
                            );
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
            WindowEvent::MouseInput { .. } => {
                if !self.ui.state.open {
                    self.hud_help.note_activity(std::time::Instant::now());
                }
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                let pressed = event.state == ElementState::Pressed;
                if !is_synthetic && !self.ui.state.open {
                    self.hud_help.note_activity(std::time::Instant::now());
                }
                let physical_code = match event.physical_key {
                    PhysicalKey::Code(code) => {
                        if pressed {
                            self.keys_down.insert(code);
                        } else {
                            self.keys_down.remove(&code);
                        }
                        Some(code)
                    }
                    _ => None,
                };
                let shortcut_chord = is_shortcut_chord(self.modifiers, &self.keys_down);
                if let Some(code) = physical_code {
                    // Safe Mode (x0152 Phase 3): F6 works with Dash closed (panic without Voice panel).
                    // Ignore synthetic focus-restore presses (same as Escape). Text focus must not
                    // block a panic key (F6 is not a character).
                    if pressed
                        && !event.repeat
                        && !is_synthetic
                        && code == KeyCode::F6
                        && self.owns_input()
                        && !shortcut_chord
                    {
                        use crate::system_ui::voice_ui::{self, VoiceUiOp};
                        voice_ui::apply_op(
                            &self.shared.voice.control,
                            VoiceUiOp::ToggleSafeMode,
                            None,
                        );
                    }
                    // Half-speed toggle (s-694): Z edge; ignore while typing / synthetic / chords.
                    if pressed
                        && !event.repeat
                        && !is_synthetic
                        && code == KeyCode::KeyZ
                        && self.owns_input()
                        && !shortcut_chord
                        && !self.ui.accepts_text_input()
                        && !self.lens.is_editing_text()
                    {
                        self.half_speed = !self.half_speed;
                        log::info!(
                            "desktop half-speed {}",
                            if self.half_speed { "ON" } else { "OFF" }
                        );
                    }
                    // POV toggle (s-700): F5 edge; Grab/WASD stay first-person eye.
                    if pressed
                        && !event.repeat
                        && !is_synthetic
                        && code == KeyCode::F5
                        && self.owns_input()
                        && !shortcut_chord
                    {
                        self.desktop_pov = match self.desktop_pov {
                            DesktopPov::FirstPerson => DesktopPov::ThirdPerson,
                            DesktopPov::ThirdPerson => DesktopPov::FirstPerson,
                        };
                        log::info!(
                            "desktop POV {}",
                            match self.desktop_pov {
                                DesktopPov::FirstPerson => "first-person",
                                DesktopPov::ThirdPerson => "third-person",
                            }
                        );
                    }
                    // Talk binding (x0152): V while Dash is not accepting text (paste keeps V).
                    // Hold: press unmute+approve, release clears. Toggle: edge ToggleMic.
                    // Release always clears Hold so Ctrl/text-focus mid-press cannot stick transmit.
                    if code == KeyCode::KeyV {
                        if pressed
                            && self.owns_input()
                            && !shortcut_chord
                            && !self.ui.accepts_text_input()
                            && !self.lens.is_editing_text()
                        {
                            use crate::system_ui::voice_ui::{self, VoiceUiOp};
                            use crate::voice::control::TalkMode;
                            match self.shared.voice.control.talk_mode() {
                                // Ignore OS key-repeat: release_ptt from focus/device loss must
                                // not be undone by a repeat while V is still physically down.
                                TalkMode::Hold if !event.repeat => {
                                    self.shared.voice.control.set_ptt_held(true);
                                }
                                TalkMode::Toggle if !event.repeat => {
                                    voice_ui::apply_op(
                                        &self.shared.voice.control,
                                        VoiceUiOp::ToggleMic,
                                        None,
                                    );
                                }
                                TalkMode::Hold | TalkMode::Toggle => {}
                            }
                        } else if !pressed {
                            self.shared.voice.control.release_ptt();
                        }
                    }
                    if pressed && shortcut_chord && !event.repeat && self.ui.accepts_text_input() {
                        // Ignore key-repeat: avoids redundant rebuilds on Ctrl+A and
                        // duplicate clipboard appends on Ctrl+V (#362 / #432).
                        match code {
                            KeyCode::KeyA => self.ui.on_select_all(),
                            KeyCode::KeyV => {
                                if let Some(text) = crate::clipboard::read_text() {
                                    self.ui.on_text_input(&text);
                                }
                            }
                            _ => {}
                        }
                    }
                    // Name / Hierarchy-filter capture (I-1 / P2-2): consume key *presses* only.
                    // Releases fall through so held-key state (movement, PTT, grab) still clears.
                    if pressed
                        && !is_synthetic
                        && !shortcut_chord
                        && self.owns_input()
                        && !self.ui.state.open
                        && self.lens.is_editing_text()
                    {
                        if self.lens.is_editing_hierarchy_filter() {
                            match code {
                                KeyCode::Enter | KeyCode::NumpadEnter => {
                                    self.lens.finish_hierarchy_filter_edit();
                                }
                                KeyCode::Escape => {
                                    self.lens.cancel_hierarchy_filter_edit();
                                }
                                KeyCode::Backspace => {
                                    self.lens.on_backspace();
                                }
                                _ => {
                                    if let Some(text) = event.text.as_deref() {
                                        if !self.take_ime_commit_echo(text) {
                                            self.lens.on_text_input(text);
                                        }
                                    }
                                }
                            }
                        } else if self.lens.is_editing_name() {
                            match code {
                                KeyCode::Enter | KeyCode::NumpadEnter => {
                                    if let Some(act) = self.lens.finish_name_edit() {
                                        self.dispatch_inspector_action(act);
                                    }
                                }
                                KeyCode::Escape => {
                                    self.lens.cancel_name_edit();
                                }
                                KeyCode::Backspace => {
                                    self.lens.on_backspace();
                                }
                                _ => {
                                    if let Some(text) = event.text.as_deref() {
                                        if !self.take_ime_commit_echo(text) {
                                            self.lens.on_text_input(text);
                                        }
                                    }
                                }
                            }
                        }
                        self.sync_ime_allowed();
                        return;
                    }
                    if pressed && !event.repeat && code == KeyCode::F8 {
                        self.toggle_hotswitch_manual();
                        return;
                    }
                    #[cfg(feature = "xr-emulator")]
                    if pressed && !event.repeat && code == KeyCode::F9 {
                        if let Some(emu) = self.emu.as_ref() {
                            if self.shared.presentation.xr_session_started() {
                                emu.request_capture("f9");
                                log::info!("xr-emu: F9 capture requested");
                            }
                            return;
                        }
                    }
                    #[cfg(feature = "xr-emulator")]
                    if self.forward_emu_input() {
                        // Skip OS key-repeat for edge toggles (Tab / 1 / 2); holds still update.
                        let edge_only =
                            matches!(code, KeyCode::Tab | KeyCode::Digit1 | KeyCode::Digit2);
                        if !(edge_only && event.repeat) {
                            if let Some(emu) = self.emu.as_ref() {
                                if let Ok(mut input) = emu.input.lock() {
                                    input.on_key(code, pressed);
                                }
                            }
                        }
                        return;
                    }
                    if pressed && !event.repeat && code == KeyCode::KeyI && !self.ui.state.open {
                        self.toggle_spatial_lens();
                    }
                    if pressed
                        && !event.repeat
                        && code == KeyCode::KeyF
                        && self.lens.is_visible()
                        && !self.ui.state.open
                    {
                        self.activate_spatial_lens_binding();
                    }
                    // S14: Desktop 3D Gizmo shortcuts (1=Move, 2=Rotate, 3=Scale, X=World/Local, G=Snap).
                    if pressed
                        && !event.repeat
                        && self.lens.is_visible()
                        && !self.ui.state.open
                        && !self.context_radial.open
                        && !self.lens.is_editing_text()
                        && !self.modifiers.control_key()
                        && !self.modifiers.alt_key()
                        && !self.modifiers.super_key()
                        && !self.modifiers.shift_key()
                    {
                        match code {
                            KeyCode::Digit1 => {
                                self.lens.state.gizmo_mode =
                                    alchemy_client_core::gizmo::GizmoMode::Translate;
                            }
                            KeyCode::Digit2 => {
                                self.lens.state.gizmo_mode =
                                    alchemy_client_core::gizmo::GizmoMode::Rotate;
                            }
                            KeyCode::Digit3 => {
                                self.lens.state.gizmo_mode =
                                    alchemy_client_core::gizmo::GizmoMode::Scale;
                            }
                            KeyCode::KeyX => {
                                self.lens.state.gizmo_space = self.lens.state.gizmo_space.toggle();
                            }
                            KeyCode::KeyG => {
                                let mode = self.lens.state.gizmo_mode;
                                self.lens.state.gizmo_snap.cycle_for_mode(mode);
                            }
                            _ => {}
                        }
                    }
                    if escape_toggles_dash(pressed, event.repeat, is_synthetic)
                        && code == KeyCode::Escape
                    {
                        if self.lens.state.cancel_ref_bind() {
                            log::info!("spatial lens ref-bind cancelled (Esc)");
                        } else if self.context_radial.open {
                            self.close_context_radial();
                            log::info!("context radial closed (Esc)");
                        } else {
                            self.ui.toggle();
                            if self.ui.state.open {
                                self.release_look_for_dash();
                            } else {
                                self.ui.on_ime_disabled();
                            }
                            self.sync_ime_allowed();
                            log::info!("system_ui open={}", self.ui.state.open);
                        }
                    }
                    if pressed
                        && !event.repeat
                        && code == KeyCode::KeyT
                        && self.owns_input()
                        && !self.ui.state.open
                    {
                        self.toggle_context_radial();
                    }
                    if pressed {
                        match code {
                            KeyCode::Backspace if self.ui.accepts_text_input() => {
                                self.ui.on_home_backspace();
                            }
                            KeyCode::Tab if self.ui.state.open => {
                                self.ui.on_home_tab_key();
                            }
                            KeyCode::Enter | KeyCode::NumpadEnter
                                if !event.repeat && self.ui.state.open =>
                            {
                                let action = self.ui.on_home_enter();
                                if action != UiAction::None {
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
                            }
                            _ => {}
                        }
                    }
                }
                if pressed {
                    if let Some(text) = event.text.as_ref() {
                        if self.ui.accepts_text_input()
                            && !shortcut_chord
                            && text != "\u{8}"
                            && text != "\t"
                            && text != "\r"
                            && text != "\n"
                        {
                            // Composing → skip. Commit echo → skip. Non-ASCII+IME → Commit SoT.
                            // Companion + IMM **open**: XR VK romanji must not ASCII-dump via
                            // KeyEvent (Preedit/Commit are SSoT). Companion + IMM **closed**:
                            // accept ASCII KeyEvent (ImeToggle OFF = Latin). Solo unchanged.
                            if !self.ui.ime_preedit().is_empty() {
                                // skip
                            } else if self.take_ime_commit_echo(text) {
                                // One-shot: consume Commit echo suppress (cleared here).
                            } else if self.role == DesktopRole::Companion
                                && self.ime_allowed_latched
                                && self.shared.ime_bridge.ime_open()
                            {
                                // skip — wait for Ime::Preedit / Ime::Commit
                            } else if self.ime_allowed_latched && !text.is_ascii() {
                                // skip — wait for Ime::Commit
                            } else {
                                self.ui.on_text_input(text);
                            }
                        }
                    }
                }
                // Tab / Enter / shell advances can grant focus without a click.
                if self.ui.state.open {
                    self.sync_ime_allowed();
                }
                // Mid-frame Grab: `ensure_display_frame` reuses last Redraw freeze
                // (what is still on screen) until the next `begin_display_frame`.
                self.rebuild_intent();
            }
            WindowEvent::RedrawRequested => {
                self.ui.pull_dash_logic(&self.shared);
                if self.ui.pull_voice(&self.shared) {
                    self.ui.rebuild();
                }
                session_flow::tick_worlds_session_ui(
                    &mut self.ui,
                    &self.shared,
                    &mut self.zenoh,
                    &mut self.auth_job,
                    &mut self.waiting_session_job,
                );
                self.on_input_ownership_edge();
                self.refresh_window_title();
                self.sync_hotswitch_ui();
                self.poll_presentation_requests();
                // After pull_dash_logic above — never from about_to_wait (stale operator/host).
                self.poll_presentation_auth_requests();
                self.poll_auth_job();
                // LoginOk / RegisterOk clear editable focus without a key/pointer event.
                self.sync_ime_allowed();
                self.poll_ime_bridge();
                self.drain_inventory_peer_actions(event_loop);
                self.drain_worlds_peer_actions(event_loop);
                self.poll_mtls_reopen();
                // Freeze display α/PrevCurr and SceneStore once per frame (S7 single FrameViewPair).
                self.shared.begin_display_frame();
                let frame_pair = FrameViewPair::new(
                    self.shared.epoch.display_frame_snapshot(),
                    self.shared.scene_store.load(),
                );
                // Lens hit before Grab so panel look blocks world pick this frame.
                self.tick_spatial_lens(&frame_pair);
                if self.owns_input() {
                    self.maintain_look_capture();
                    self.rebuild_intent();
                } else {
                    #[cfg(feature = "xr-emulator")]
                    if self.forward_emu_input() {
                        if !self.look_captured {
                            self.set_look_capture(true);
                        }
                    } else if self.look_captured {
                        self.set_look_capture(false);
                    }
                    #[cfg(not(feature = "xr-emulator"))]
                    if self.look_captured {
                        self.set_look_capture(false);
                    }
                }
                if let Some(action) = self.tick_context_radial(true) {
                    match action {
                        UiAction::GrabRadialSave(eid) => self.handle_context_save(eid),
                        UiAction::GrabRadialDuplicate(eid) => self.handle_context_duplicate(eid),
                        other => handle_ui_action(
                            other,
                            &mut self.ui,
                            &self.shared,
                            &mut self.zenoh,
                            &mut self.auth_job,
                            RoomBindDefer {
                                pending: &mut self.pending_room_bind,
                                painted: &mut self.room_bind_progress_painted,
                            },
                            event_loop,
                        ),
                    }
                }
                // Mirror while VR-active is intentional (non-guarantee GPU cost).
                // Emulator path blits SBS instead of world mirror.
                let (highlight, world_hit_t) = if self.owns_input() {
                    self.aim_highlight_and_hit()
                } else {
                    (None, None)
                };
                let context_view = if self.context_radial.open && !self.ui.state.open {
                    Some(&self.context_view)
                } else {
                    None
                };
                let context_board = self.context_board;
                let laser_draw = self.desktop_laser_draw(highlight, world_hit_t);
                #[cfg(feature = "xr-emulator")]
                let emu_sbs_holder: Option<
                    Arc<crate::surface::xr_emu::EmuFrameSlot>,
                > = if self.emu_presenting() {
                    self.emu
                        .as_ref()
                        .and_then(|e| e.frames.lock().ok().and_then(|g| g.clone()))
                } else {
                    None
                };
                let now = std::time::Instant::now();
                let owns_input = self.owns_input();
                self.world_ui_hover = if owns_input
                    && !self.ui.state.open
                    && !self.context_radial.open
                    && self.look_captured
                    && self.lens.hit_t().is_none()
                    && !self.lens.gizmo.captures_pointer()
                {
                    let hovered = self.context_aim_ray().and_then(|ray| {
                        crate::world_ui::pick_world_ui_button(ray, self.world_ui.canvases())
                            .filter(|h| world_hit_t.is_none_or(|wt| h.t <= wt))
                            .map(|h| h.button_component_id)
                    });
                    crate::world_ui::WorldUiHoverState {
                        hovered_button: hovered,
                        pressed_button: self.primary_down.then_some(hovered).flatten(),
                    }
                } else {
                    crate::world_ui::WorldUiHoverState::default()
                };
                let hud_toast_layout = (!self.ui.state.open && owns_input)
                    .then(|| {
                        self.hud_toast
                            .layout_at(now, UI_CANVAS_W as f32, UI_CANVAS_H as f32)
                    })
                    .flatten();
                let hud_help_eligible = !self.ui.state.open
                    && !self.context_radial.open
                    && owns_input
                    && self.ui.state.show_desktop_hud_help
                    && self.keys_down.is_empty()
                    && !self.primary_down
                    && !self.grab_down;
                let hud_help_layout = self.hud_help.layout_at(
                    hud_help_eligible,
                    now,
                    UI_CANVAS_W as f32,
                    UI_CANVAS_H as f32,
                );
                if self.lens.is_visible() {
                    self.dash_pack.begin_boards_tier2_frame();
                    self.lens.repack_with_tier2(
                        &self.shared,
                        &frame_pair,
                        &mut self.dash_pack.tier2_boards,
                    );
                }
                let rendered = if let Some(gpu) = self.gpu.as_mut() {
                    #[cfg(feature = "xr-emulator")]
                    let emu_sbs = emu_sbs_holder.as_ref().and_then(|f| f.latest_sbs_view());
                    match gpu.render(
                        &mut self.ui,
                        &self.shared,
                        highlight,
                        &frame_pair,
                        &self.lens.state,
                        &self.lens.headers,
                        &self.lens.prims,
                        &mut self.dash_pack,
                        &mut self.world_ui,
                        self.world_ui_hover,
                        context_view,
                        context_board,
                        hud_toast_layout,
                        hud_help_layout,
                        &mut self.ui_upload_headers,
                        &mut self.ui_upload_prims,
                        laser_draw,
                        self.gizmo_mesh_visible
                            .then(|| self.lens.gizmo.cached_mesh())
                            .flatten(),
                        self.desktop_pov,
                        #[cfg(feature = "xr-emulator")]
                        emu_sbs,
                    ) {
                        Ok(()) => true,
                        Err(err) => {
                            log::error!("render failed: {err:#}");
                            false
                        }
                    }
                } else {
                    false
                };
                // Only after a successful paint — never skip the Binding frame on gpu miss/fail.
                if rendered && self.pending_room_bind.is_some() {
                    self.room_bind_progress_painted = true;
                }
                self.ui.push_dash_logic(&self.shared);
                // After context / UI actions that may change focus this frame.
                self.sync_ime_allowed();
                if let Some(interval) = self.frame_interval {
                    self.next_redraw_at = Some(std::time::Instant::now() + interval);
                } else if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        // Companion teardown order (Windows STATUS_ACCESS_VIOLATION):
        // Do not wait for XR while Desktop Vulkan is still alive. Drop Desktop
        // GPU / HWND first; signal XR after; `run_xr_with_companion` joins the
        // XR thread once `desktop::run` returns.
        if let Some(gpu) = self.gpu.as_ref() {
            let _ = gpu.scene.device.poll(wgpu::Maintain::Wait);
        }
        self.gpu = None;
        // Idempotent: Dash Exit / window Close already `leave_room`; XR-driven exit may not.
        crate::close_zenoh(&mut self.zenoh);
        self.window = None;
        // XR may tear down only after companion Vulkan is gone.
        self.shared.presentation.request_exit();
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // XR injects may arrive between redraws — keep OS IME fed (x0102).
        self.poll_ime_bridge();
        self.poll_presentation_requests();
        if self.shared.presentation.exit_requested() {
            crate::prefs::laser::flush_blocking();
            event_loop.exit();
            return;
        }
        self.on_input_ownership_edge();
        self.poll_auth_job();
        self.sync_ime_allowed();
        self.drain_inventory_peer_actions(event_loop);
        self.drain_worlds_peer_actions(event_loop);
        // After Join/Host ticket: bind only once "Binding room bus…" has painted.
        self.poll_pending_room_bind();
        self.poll_mtls_reopen();
        self.apply_pending_world_mesh();
        // Batch-end CursorMoved flush (Device already applied live). Mid-Redraw flush
        // would allow CursorMoved → flush → DeviceEvent double-add (#327).
        // Linux/WSL Confined may see ~1 poll-cycle look latency; intentional tradeoff.
        // Emulator owns look while `!owns_input` — still flush into EmuInputState (x0121).
        #[cfg(feature = "xr-emulator")]
        let flush_look = self.owns_input() || self.forward_emu_input();
        #[cfg(not(feature = "xr-emulator"))]
        let flush_look = self.owns_input();
        if flush_look {
            self.flush_pending_cursor_look();
        }
        // x0048: re-apply sticky asset failure after Login/Start/Join settle (skips "…").
        if self
            .shared
            .overlay_asset_home_status(&mut self.ui.state.connection.home_status)
        {
            self.ui.state.open = true;
            self.ui.state.tab = DashTab::Home;
            self.ui.mark_dash_logic_dirty();
            // Publish before next Redraw so XR cannot interleave an older push.
            self.ui.push_dash_logic(&self.shared);
        }
        if let Some(interval) = self.frame_interval {
            let now = std::time::Instant::now();
            match self.next_redraw_at {
                Some(deadline) if now < deadline => {
                    event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
                }
                _ => {
                    let next = now + interval;
                    self.next_redraw_at = Some(next);
                    event_loop.set_control_flow(ControlFlow::WaitUntil(next));
                    if let Some(window) = self.window.as_ref() {
                        window.request_redraw();
                    }
                }
            }
        } else if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }
}

impl App {
    /// Manifest remount / Leave empty shell (x007d).
    pub(super) fn apply_pending_world_mesh(&mut self) {
        let Some(state) = self.shared.pending_mesh_if_newer(&mut self.mesh_epoch) else {
            return;
        };
        // CPU fallback for SceneGpu recreate only; GPU cache is blake3-keyed (#354).
        self.mesh = if state.empty_shell || state.meshes.is_empty() {
            crate::mesh::empty_shell_mesh()
        } else {
            // Stable pick: lexicographically smallest blake3 (HashMap iter order is random).
            let key = state.meshes.keys().min().cloned().unwrap_or_default();
            state
                .meshes
                .get(&key)
                .cloned()
                .unwrap_or_else(crate::mesh::empty_shell_mesh)
        };
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.scene.apply_world_mesh_state(&state);
        }
    }

    /// Run deferred bind only after "Binding room bus…" has painted once.
    pub(super) fn poll_pending_room_bind(&mut self) {
        let Some(pending) = self.pending_room_bind.take() else {
            return;
        };
        if !self.room_bind_progress_painted {
            self.pending_room_bind = Some(pending);
            return;
        }
        self.room_bind_progress_painted = false;
        session_flow::complete_pending_room_bind(
            &mut self.ui,
            &self.shared,
            &mut self.zenoh,
            &mut self.auth_job,
            pending,
        );
    }
}

pub(super) fn handle_ui_action(
    action: UiAction,
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
    room_bind: RoomBindDefer<'_>,
    event_loop: &ActiveEventLoop,
) {
    match action {
        UiAction::HotswitchAutoChanged => hotswitch_flow::apply_hotswitch_auto_changed(ui, shared),
        UiAction::ServerOperatorChanged => {
            let server_operator = ui.state.server_operator;
            prefs::operator::update_prefs(|prefs| {
                prefs.server_operator = server_operator;
            });
            log::info!("server operator prefs → {server_operator}");
        }
        UiAction::DesktopHudHelpChanged => {
            let show_desktop_hud_help = ui.state.show_desktop_hud_help;
            prefs::operator::update_prefs(|prefs| {
                prefs.show_desktop_hud_help = show_desktop_hud_help;
            });
            log::info!("desktop hud help prefs → {show_desktop_hud_help}");
        }
        UiAction::LaserConfigChanged => {
            crate::prefs::laser::save(&ui.state.laser);
            log::info!(
                "laser prefs → primary_min={:.2} stick={:.2} show_desktop={}",
                ui.state.laser.laser_show_primary_min,
                ui.state.laser.laser_stickiness,
                ui.state.laser.show_lasers_in_desktop_mode
            );
        }
        UiAction::ExitClientOnly | UiAction::ExitClientAndHost => {
            // Intentional thin glue (x00d0): host stop is session_flow; process teardown
            // needs `ActiveEventLoop` so it stays in the dispatcher (not a flow).
            // Exit Client only abolished: stop supervisor-owned host only.
            // Handover needs room + live host; stop next; then leave_room closes Zenoh
            // before GPU / JobObject teardown races bus threads.
            // Do **not** request_exit yet — `exiting` drops Desktop GPU first, then
            // signals XR so OpenXR teardown does not race companion Vulkan.
            log::info!("system_ui: exit (handover stub + stop supervised host if any)");
            session_flow::exit_stop_supervised_host(shared);
            crate::leave_room(shared, zenoh);
            crate::prefs::laser::flush_blocking();
            event_loop.exit();
        }
        UiAction::ApplyOperatorEndpoints => {
            session_flow::apply_operator_endpoints(ui, shared, zenoh)
        }
        UiAction::AuthLogin => session_flow::auth_login(ui, shared, auth_job),
        UiAction::AuthRegister => session_flow::auth_register(ui, shared, auth_job),
        UiAction::AuthLogout => session_flow::auth_logout(ui, shared, zenoh, auth_job, room_bind),
        UiAction::StartSession => session_flow::start_session(ui, shared, zenoh, auth_job),
        UiAction::JoinRoom => session_flow::join_room(ui, shared, zenoh, auth_job),
        UiAction::WorldsRefresh => session_flow::start_worlds_catalog_refresh(ui, shared, auth_job),
        UiAction::TosReconsentAccept => tos_flow::accept(ui, shared, auth_job),
        UiAction::WorldsJoinGuest => session_flow::worlds_join_guest(ui, shared, zenoh, auth_job),
        UiAction::WorldsHostRoom => session_flow::worlds_host_room(ui, shared, zenoh, auth_job),
        UiAction::WorldsHostRescue => session_flow::worlds_host_rescue(ui, shared, zenoh, auth_job),
        UiAction::WorldsTakeover => session_flow::worlds_takeover(ui, shared, zenoh, auth_job),
        UiAction::WorldsLeave => session_flow::worlds_leave(ui, shared, zenoh, auth_job, room_bind),
        UiAction::WorldsRejoin => {
            session_flow::worlds_rejoin(ui, shared, zenoh, auth_job, room_bind)
        }
        UiAction::InventoryRefresh => inventory_flow::inventory_refresh(ui, shared),
        UiAction::InventoryTakeOut => {
            inventory_flow::inventory_take_out(ui, shared, zenoh, auth_job)
        }
        UiAction::InventoryOpen => inventory_flow::inventory_open(ui, shared),
        UiAction::InventoryPutBack => inventory_flow::inventory_put_back(ui, shared),
        UiAction::GrabRadialSave(_entity_id) => {
            // Desktop handles this via `App::handle_context_save` (radial status).
        }
        UiAction::GrabRadialDuplicate(_entity_id) => {
            // Desktop handles this via `App::handle_context_duplicate` (radial status).
        }
        UiAction::InventoryDespawn => inventory_flow::inventory_despawn(ui, shared, zenoh),
        UiAction::RoomSaveChanges => inventory_flow::room_save_changes(ui, shared, zenoh),
        UiAction::RoomKick => session_flow::room_kick(ui, shared),
        UiAction::Voice(op) => ui.apply_voice_op(shared, op),
        UiAction::Report(op) => {
            let _ = ui.apply_report_op(shared, op);
        }
        UiAction::ReportKeepAndLeave => {
            // x0154: keep the explicit draft first; if nothing could be kept the user still
            // leaves (and can report without audio from the recent participants).
            let _ = ui.apply_report_op(shared, crate::system_ui::ReportOp::KeepDraft);
            session_flow::worlds_leave(ui, shared, zenoh, auth_job, room_bind);
        }
        UiAction::None => {}
    }
}
