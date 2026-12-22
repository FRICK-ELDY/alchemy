//! `winit::application::ApplicationHandler` lifecycle, device events, and event-loop pacing.
//!
//! Guarantees: manages window/GPU creation and teardown order (companion Vulkan drop before XR
//! exit signal), IME / focus / close handling, and delegates pointer/keyboard/redraw events.
//! Non-guarantees: per-input gesture decoding or frame render assembly (see sibling modules).

use std::sync::Arc;

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, Ime, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::ModifiersState;
use winit::window::{CustomCursor, Window, WindowId};

use crate::surface::hotswitch::DesktopRole;
use crate::system_ui::DashTab;

use crate::surface::desktop::gpu::DesktopGpu;
use crate::surface::desktop::{session_flow, App, UI_CANVAS_H, UI_CANVAS_W};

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
        let t_win = std::time::Instant::now();
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        self.shared
            .boot_timing
            .record_span(crate::boot_timing::BootSpan::WindowCreate, t_win);
        let t_gpu = std::time::Instant::now();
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
        self.shared
            .boot_timing
            .record_span(crate::boot_timing::BootSpan::GpuInit, t_gpu);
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
        let t_ui_rebuild = std::time::Instant::now();
        self.ui.rebuild();
        self.shared
            .boot_timing
            .record_span(crate::boot_timing::BootSpan::UiInitialRebuild, t_ui_rebuild);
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
                self.shared.cancel_boot_restore();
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
                    if !text.is_empty() && self.ui.accepts_text_input() {
                        session_flow::cancel_boot_restore_for_manual_action(
                            &mut self.ui,
                            &self.shared,
                        );
                    }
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
                        if !text.is_empty() && self.ui.accepts_text_input() {
                            session_flow::cancel_boot_restore_for_manual_action(
                                &mut self.ui,
                                &self.shared,
                            );
                        }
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
                self.handle_cursor_moved(position.x, position.y);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.handle_mouse_wheel(delta);
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                self.handle_mouse_left(state, event_loop);
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Middle,
                ..
            } => {
                self.handle_mouse_middle(state);
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Right,
                ..
            } => {
                self.handle_mouse_right(state);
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
                self.handle_keyboard_input(event, is_synthetic, event_loop);
            }
            WindowEvent::RedrawRequested => {
                self.handle_redraw_requested(event_loop);
            }
            _ => {}
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.shared.cancel_boot_restore();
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
        self.shared.boot_timing.flush_on_exit();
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
    pub(in crate::surface::desktop) fn apply_pending_world_mesh(&mut self) {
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
    pub(in crate::surface::desktop) fn poll_pending_room_bind(&mut self) {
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
