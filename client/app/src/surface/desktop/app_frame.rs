//! Per-frame `App` logic: Dash / Context / Spatial Lens / Gizmo updates, cursor look, and render.
//!
//! Guarantees: deterministic Desktop frame step and GPU submission from current `App` state.
//! Non-guarantees: winit event-loop wiring (see `winit_handler`) or async worker HTTP I/O.

use winit::dpi::PhysicalPosition;
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::KeyCode;
use winit::window::{Cursor, CursorGrabMode, Window};

use crate::context_radial::{self, ContextEvent, ContextItemId};
use crate::scene::{desktop_display_eye, CameraLook, EntityPose, SceneGpu};
use crate::spatial_lens::inspector_edit::{
    publish_inspector_pos_commit, publish_inspector_pos_volatile,
};
use crate::spatial_lens::{
    FrameViewPair, InspectorAction, SpatialLensCommand, SpatialLensPointerInput,
};
use crate::surface::hotswitch::DesktopRole;
use crate::surface::xr::input::{
    classify_context_board_ray, freeze_context_board, ContextBoardRayHit,
};
use crate::surface::xr::wgpu_overlays::LaserBeamDraw;
use crate::system_ui::dash_panel::desktop_dash_pointer_from_cursor;
use crate::system_ui::UiAction;
use crate::world_hit::{
    desktop_look_orient, desktop_look_ray, pick_grabbable_desktop, screen_cursor_ray, Ray,
};

use super::grab_laser::{
    adjust_desktop_grab_uniform_scale, adjust_desktop_user_scale_uniform,
    apply_desktop_grab_mouse_rotate, dash_requires_look_release, desktop_grab_world_aim,
    desktop_world_grab_button_held, grab_release_scale_commit_entries, resolve_desktop_laser_draw,
    DesktopHeldGrab, DesktopLaserInput,
};
use super::session_flow::RoomBindDefer;
use super::winit_handler::handle_ui_action;
use super::{
    hotswitch_flow, inventory_flow, session_flow, App, LOOK_SENSITIVITY, PITCH_LIMIT, UI_CANVAS_H,
    UI_CANVAS_W,
};

impl App {
    pub(super) fn owns_input(&self) -> bool {
        self.role.owns_input(&self.shared.presentation)
    }

    pub(super) fn window_title(&self) -> &'static str {
        #[cfg(feature = "xr-emulator")]
        let emu = self.emu.is_some();
        #[cfg(not(feature = "xr-emulator"))]
        let emu = false;
        match self.role {
            DesktopRole::Solo => "Alchemy Client — Desktop",
            DesktopRole::Companion if !self.shared.presentation.xr_session_live() => {
                // XR init fail / exit → Solo-like.
                "Alchemy Client — Desktop"
            }
            DesktopRole::Companion if !self.shared.presentation.xr_session_started() => {
                if emu {
                    "Alchemy Client — Desktop (XR Emulator starting…)"
                } else {
                    "Alchemy Client — Desktop (XR starting…)"
                }
            }
            DesktopRole::Companion if self.shared.presentation.vr_active() => {
                if emu {
                    "Alchemy Client — XR Emulator (F8 → Desktop)"
                } else {
                    "Alchemy Client — VR active (F8 → Desktop)"
                }
            }
            DesktopRole::Companion => {
                if emu {
                    "Alchemy Client — Desktop (F8 → XR Emulator)"
                } else {
                    "Alchemy Client — Desktop (F8 → VR)"
                }
            }
        }
    }

    #[cfg(feature = "xr-emulator")]
    pub(super) fn emu_presenting(&self) -> bool {
        self.emu.is_some()
            && self.shared.presentation.xr_session_started()
            && self.shared.presentation.vr_active()
    }

    #[cfg(feature = "xr-emulator")]
    pub(super) fn forward_emu_input(&self) -> bool {
        let Some(emu) = self.emu.as_ref() else {
            return false;
        };
        // Script playback owns input (x0122); F8 / F9 still handled above this path.
        !self.owns_input() && !emu.script_active.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(super) fn refresh_window_title(&self) {
        if let Some(window) = self.window.as_ref() {
            window.set_title(self.window_title());
        }
    }

    pub(super) fn sync_hotswitch_ui(&mut self) {
        let view_changed =
            hotswitch_flow::sync_hotswitch_ui_state(&mut self.ui, &self.shared, self.role);
        // Title depends on live|started|vr, not only owns_input — refresh with UI sync.
        self.refresh_window_title();
        if view_changed && self.ui.state.open {
            self.ui.rebuild();
        }
    }

    pub(super) fn is_grab_rotate_mode(&self) -> bool {
        self.held_grab.is_some()
            && self.keys_down.contains(&KeyCode::KeyE)
            && self.look_captured
            && !self.ui.state.open
            && !self.context_radial.open
    }

    pub(super) fn apply_look_delta(&mut self, dx: f64, dy: f64) {
        if !self.owns_input() || self.ui.state.open {
            return;
        }
        // Context pointer comes from board ray in `tick_context_radial` (XR-aligned).
        // Look still updates so gaze-relative WASD (s-694) stays live while the menu is open (x00ce).
        if !self.look_captured {
            return;
        }
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        if self.is_grab_rotate_mode() {
            let look = self.shared.look.lock().ok().map(|g| *g).unwrap_or_default();
            if let Some(held) = self.held_grab.as_mut() {
                held.world_rot = apply_desktop_grab_mouse_rotate(held.world_rot, look, dx, dy);
            }
            self.rebuild_intent();
            return;
        }
        if let Ok(mut look) = self.shared.look.lock() {
            *look = look.apply_mouse_delta(dx, dy, LOOK_SENSITIVITY, PITCH_LIMIT);
        }
    }

    pub(super) fn sync_context_radial_items(&mut self) {
        // `None` = not grabbing (Save / Duplicate hidden, #408 / S11);
        // `Some(ok)` = grabbing, `ok` = item enabled.
        let grab_save = self.held_grab.map(|g| {
            !self.ui.state.inventory_blocked()
                && (self.shared.scene_store.load().is_live(g.entity_id)
                    || self
                        .shared
                        .scene_meshes()
                        .iter()
                        .any(|(id, b)| *id == g.entity_id && b.len() == 64))
        });
        let grab_duplicate = self.held_grab.map(|_| self.ui.state.room_save_live());
        let (can_undo, can_redo) = self
            .shared
            .undo_stack
            .lock()
            .map(|s| (s.can_undo(), s.can_redo()))
            .unwrap_or((false, false));
        let scale_mode = self
            .shared
            .scale_mode
            .load(std::sync::atomic::Ordering::Relaxed);
        let create_entity_enabled = self.ui.state.room_save_live();
        self.context_radial
            .set_items(context_radial::build_items_with_history(
                grab_save,
                grab_duplicate,
                can_undo,
                can_redo,
                scale_mode,
                create_entity_enabled,
            ));
        if let Ok(mut st) = self.shared.undo_status.lock() {
            if let Some(msg) = st.take() {
                self.context_radial.set_status(msg);
            }
        }
        // Surface why Save is grey while Grab is held (cuboid / not Live / no blake3).
        if self.context_radial.open && grab_save == Some(false) {
            let hint = if self.ui.state.inventory_blocked() {
                "Save needs Live session"
            } else {
                "Save needs held mesh blake3 (cuboid boxes cannot Save)"
            };
            if self.context_radial.status.is_empty()
                || self.context_radial.status.starts_with("Save needs")
            {
                self.context_radial.set_status(hint);
            }
        } else if self.context_radial.status.starts_with("Save needs") {
            self.context_radial.set_status("");
        }
    }

    pub(super) fn sync_context_canvas_size(&mut self) {
        self.context_radial.canvas_w = UI_CANVAS_W as f32;
        self.context_radial.canvas_h = UI_CANVAS_H as f32;
    }

    pub(super) fn freeze_desktop_context_board(&mut self) {
        let (eye, look) = self.eye_and_look();
        let aim_pos = eye.position();
        let aim_orient = desktop_look_orient(look);
        // XR passes (aim_orient, head_orient) separately; Desktop has one look so
        // aim == face (both args are `aim_orient`). Board faces the same yaw/pitch.
        let (c, o) = freeze_context_board(aim_pos, aim_orient, aim_orient);
        self.context_board = Some((c, o));
    }

    pub(super) fn toggle_context_radial(&mut self) {
        if self.ui.state.open {
            return;
        }
        self.sync_context_canvas_size();
        self.context_radial.toggle_desktop();
        if self.context_radial.open {
            self.freeze_desktop_context_board();
            self.context_pointer = (
                self.context_radial.canvas_w * 0.5,
                self.context_radial.canvas_h * 0.5,
            );
            self.context_leave_miss = 0;
            self.context_radial
                .set_pointer(self.context_pointer.0, self.context_pointer.1);
            self.sync_context_radial_items();
            context_radial::build_context_view(&mut self.context_view, &self.context_radial);
            self.context_radial.dirty = false;
            // Hide OS cursor so only board crosshair shows (look-capture already hidden).
            if let Some(window) = self.window.as_ref() {
                self.apply_hidden_cursor(window);
            }
            log::info!("context radial open");
        } else {
            self.context_leave_miss = 0;
            self.context_board = None;
            if !self.look_captured {
                if let Some(window) = self.window.as_ref() {
                    self.apply_default_cursor(window);
                }
            }
            log::info!("context radial closed");
        }
    }

    pub(super) fn close_context_radial(&mut self) {
        self.context_radial.close();
        self.context_leave_miss = 0;
        self.context_board = None;
        if !self.look_captured {
            if let Some(window) = self.window.as_ref() {
                self.apply_default_cursor(window);
            }
        }
    }

    /// `count_leave`: only Redraw should advance Miss frames (MouseInput also ticks
    /// for release-click; double-counting would close earlier than `LEAVE_MISS_FRAMES`).
    pub(super) fn tick_context_radial(&mut self, count_leave: bool) -> Option<UiAction> {
        if !self.context_radial.open {
            return None;
        }
        if self.ui.state.open {
            self.close_context_radial();
            return None;
        }
        self.sync_context_canvas_size();
        self.sync_context_radial_items();
        self.context_radial.primary_down = self.primary_down;

        // Leave suppress: entity held for Save (not LMB/RMB press). XR uses save-pending.
        let hold_menu = self.held_grab.is_some();
        match self.classify_context_aim() {
            Some(ContextBoardRayHit::Inside { px, py })
            | Some(ContextBoardRayHit::Edge { px, py }) => {
                self.context_pointer = (px, py);
                self.context_radial.set_pointer(px, py);
                self.context_leave_miss = 0;
            }
            Some(ContextBoardRayHit::Miss) => {
                // Clear UV + hover so release cannot fire / highlight last Arc.
                self.context_radial.clear_pointer();
                if count_leave && !hold_menu {
                    self.context_leave_miss = self.context_leave_miss.saturating_add(1);
                    if self.context_leave_miss >= context_radial::LEAVE_MISS_FRAMES {
                        self.close_context_radial();
                        log::info!("context radial closed (board ray miss)");
                        return None;
                    }
                }
            }
            None => {
                // Board/gpu gap: never resurrect UV from scratch (Miss + hold_menu
                // leaves leave_miss at 0; open already seeded pointer once).
            }
        }

        let ev = self.context_radial.tick_interaction();
        if self.context_radial.dirty {
            context_radial::build_context_view(&mut self.context_view, &self.context_radial);
            self.context_radial.dirty = false;
        }
        match ev {
            ContextEvent::Fired(ContextItemId::Save) => {
                let eid = self.held_grab?.entity_id;
                Some(UiAction::GrabRadialSave(eid))
            }
            ContextEvent::Fired(ContextItemId::Duplicate) => {
                let eid = self.held_grab?.entity_id;
                Some(UiAction::GrabRadialDuplicate(eid))
            }
            ContextEvent::Fired(ContextItemId::CreateEntity) => {
                self.handle_context_create_entity();
                None
            }
            ContextEvent::Fired(ContextItemId::Undo) => {
                self.handle_context_undo_redo(true);
                None
            }
            ContextEvent::Fired(ContextItemId::Redo) => {
                self.handle_context_undo_redo(false);
                None
            }
            ContextEvent::Fired(ContextItemId::Inspector) => {
                self.toggle_spatial_lens();
                None
            }
            ContextEvent::Fired(ContextItemId::Scale) => {
                let next = self.shared.toggle_scale_mode();
                self.context_radial.set_status(if next {
                    "Scale mode ON (self)"
                } else {
                    "Scale mode OFF"
                });
                // Same-frame ON/OFF label (sync_items ran before tick_interaction).
                self.sync_context_radial_items();
                context_radial::build_context_view(&mut self.context_view, &self.context_radial);
                self.context_radial.dirty = false;
                None
            }
            ContextEvent::None => None,
        }
    }

    /// Create a root Empty entity from Context Radial (s-717 · Live only).
    pub(super) fn handle_context_create_entity(&mut self) {
        if !self.ui.state.room_save_live() || self.zenoh.is_none() {
            self.context_radial
                .set_status("New Entity needs Live session");
            context_radial::build_context_view(&mut self.context_view, &self.context_radial);
            self.context_radial.dirty = false;
            return;
        }
        self.dispatch_inspector_action(InspectorAction::CreateNode {
            parent_entity_id: 0,
            name: "Empty".to_string(),
            primitive_kind: alchemy_protocol::primitive_kind::EMPTY,
            attach_light: false,
            attach_procedural_box: false,
            reparent_child_after_create: None,
        });
        self.context_radial.set_status("New Entity sent");
        self.sync_context_radial_items();
        context_radial::build_context_view(&mut self.context_view, &self.context_radial);
        self.context_radial.dirty = false;
    }

    /// Execute collaborative Undo / Redo from the Context Radial menu (S9 · 32B CAS).
    pub(super) fn handle_context_undo_redo(&mut self, is_undo: bool) {
        let Some(ref zenoh) = self.zenoh else {
            self.context_radial
                .set_status("Undo/Redo needs Live session");
            context_radial::build_context_view(&mut self.context_view, &self.context_radial);
            self.context_radial.dirty = false;
            return;
        };
        let res = if is_undo {
            crate::spatial_lens::inspector_edit::publish_undo(&self.shared, zenoh)
        } else {
            crate::spatial_lens::inspector_edit::publish_redo(&self.shared, zenoh)
        };
        match res {
            Ok(msg) => self.context_radial.set_status(msg),
            Err(err) => {
                log::warn!("context radial undo/redo failed: {err}");
                self.context_radial.set_status("Undo/Redo send failed");
            }
        }
        self.sync_context_radial_items();
        context_radial::build_context_view(&mut self.context_view, &self.context_radial);
        self.context_radial.dirty = false;
    }

    /// Duplicate the currently grabbed entity subtree via the live edit lane (S11).
    pub(super) fn handle_context_duplicate(&mut self, entity_id: u32) {
        let Some(ref zenoh) = self.zenoh else {
            self.context_radial
                .set_status("Duplicate needs Live session");
            context_radial::build_context_view(&mut self.context_view, &self.context_radial);
            self.context_radial.dirty = false;
            return;
        };
        match crate::spatial_lens::inspector_edit::publish_duplicate_entity(
            &self.shared,
            zenoh,
            entity_id,
            [0.6, 0.0, 0.0],
        ) {
            Ok(_) => self.context_radial.set_status("Duplicate sent"),
            Err(err) => {
                log::warn!("context radial duplicate failed entity_id={entity_id}: {err}");
                self.context_radial.set_status("Duplicate send failed");
            }
        }
        self.sync_context_radial_items();
        context_radial::build_context_view(&mut self.context_view, &self.context_radial);
        self.context_radial.dirty = false;
    }

    /// Ray used against the frozen Context board: look-forward when captured, else screen cursor ray.
    pub(super) fn context_aim_ray(&self) -> Option<Ray> {
        let (eye, look) = self.eye_and_look();
        if self.look_captured {
            return Some(desktop_look_ray(eye, look));
        }
        let gpu = self.gpu.as_ref()?;
        let aspect = gpu.config.width as f32 / gpu.config.height.max(1) as f32;
        let (view, proj) = SceneGpu::desktop_view_proj(eye, look, aspect, self.desktop_pov);
        Some(screen_cursor_ray(
            self.cursor.0 as f32,
            self.cursor.1 as f32,
            gpu.config.width as f32,
            gpu.config.height as f32,
            view,
            proj,
        ))
    }

    /// Aim vs frozen Context board: look-forward when captured, else screen cursor ray.
    pub(super) fn classify_context_aim(&self) -> Option<ContextBoardRayHit> {
        let (center, orient) = self.context_board?;
        let ray = self.context_aim_ray()?;
        Some(classify_context_board_ray(
            center,
            orient,
            ray,
            UI_CANVAS_W as f32,
            UI_CANVAS_H as f32,
        ))
    }

    /// Map screen cursor → Dash canvas pixels (screen-space rect · x00fa). None = miss.
    pub(super) fn dash_pointer_from_cursor(&self) -> Option<(f32, f32)> {
        let gpu = self.gpu.as_ref()?;
        desktop_dash_pointer_from_cursor(
            self.cursor.0 as f32,
            self.cursor.1 as f32,
            gpu.config.width as f32,
            gpu.config.height as f32,
            UI_CANVAS_W as f32,
            UI_CANVAS_H as f32,
        )
    }

    pub(super) fn ime_commit_echo_window() -> std::time::Duration {
        std::time::Duration::from_millis(100)
    }

    /// True when KeyEvent::text echoes a recent `Ime::Commit` (Commit→KeyEvent only).
    ///
    /// Note is **Commit-only** — never record on KeyEvent accept (would drop `"book"`'s
    /// second `o` / repeated chars as false self-duplicates).
    pub(super) fn take_ime_commit_echo(&mut self, text: &str) -> bool {
        let Some((sup, at)) = self.ime_suppress_key_text.as_ref() else {
            return false;
        };
        if at.elapsed() > Self::ime_commit_echo_window() {
            self.ime_suppress_key_text = None;
            return false;
        }
        if sup == text {
            self.ime_suppress_key_text = None;
            true
        } else {
            false
        }
    }

    pub(super) fn note_ime_commit_echo(&mut self, text: &str) {
        self.ime_suppress_key_text = Some((text.to_string(), std::time::Instant::now()));
    }

    /// Context Save with status on the ring (fail keeps open · x00ce review).
    pub(super) fn handle_context_save(&mut self, entity_id: u32) {
        if self.ui.state.inventory_blocked() {
            self.context_radial.set_status("Save needs Live session");
            context_radial::build_context_view(&mut self.context_view, &self.context_radial);
            self.context_radial.dirty = false;
            return;
        }
        self.ui.state.scene_meshes = self.shared.scene_meshes();
        log::info!("context Save subtree prefab begin entity={entity_id}");
        let save_res = if self.shared.scene_store.load().is_live(entity_id) {
            inventory_flow::run_put_back_subtree_prefab_result(
                &mut self.ui,
                &self.shared,
                entity_id,
            )
        } else {
            inventory_flow::run_put_back_for_entities_result(
                &mut self.ui,
                &self.shared,
                &[entity_id],
            )
        };
        match save_res {
            Ok(msg) => {
                log::info!("context Save put_back ok: {msg}");
                self.context_radial.set_status(msg);
                self.close_context_radial();
            }
            Err(msg) => {
                log::warn!("context Save put_back failed: {msg}");
                self.context_radial.set_status(msg);
                context_radial::build_context_view(&mut self.context_view, &self.context_radial);
                self.context_radial.dirty = false;
            }
        }
    }

    /// Fires when Desktop gains/loses Intent ownership (READY edge or vr_active).
    pub(super) fn on_input_ownership_edge(&mut self) {
        let owns = self.owns_input();
        if owns == self.last_owns_input {
            return;
        }
        self.last_owns_input = owns;
        self.refresh_window_title();
        // Ownership edge: drop look / Grab and zero shared Intent (no ghost WASD/stick).
        self.clear_grab_attach(false);
        self.hud_toast.clear();
        self.grab_down = false;
        self.keys_down.clear();
        // Held PTT must not survive Desktop↔XR ownership flips (x0152 Phase 2).
        self.shared.voice.control.release_ptt();
        self.ui.clear_pointer();
        self.shared.clear_move_intent();
        #[cfg(feature = "xr-emulator")]
        if let Some(emu) = self.emu.as_ref() {
            // Script owns the sample series (x0122) — do not wipe mid-playback on
            // presence / F8 ownership edges (would break determinism).
            let script = emu.script_active.load(std::sync::atomic::Ordering::SeqCst);
            if !script {
                if let Ok(mut input) = emu.input.lock() {
                    // Drop sticky W/LMB/etc. across F8 so release on the other side cannot miss.
                    input.clear_held_controls();
                }
            }
        }
        if owns {
            self.set_look_capture(false);
            log::info!("hotswitch: Desktop took input ownership");
        } else {
            #[cfg(feature = "xr-emulator")]
            if self.emu.is_some() {
                // Emulator owns look immediately after READY / F8 back to XR.
                self.set_look_capture(true);
                log::info!("hotswitch: Desktop yielded to XR Emulator (look capture on)");
            } else {
                self.set_look_capture(false);
                log::info!("hotswitch: Desktop cleared Intent / yielded to VR");
            }
            #[cfg(not(feature = "xr-emulator"))]
            {
                self.set_look_capture(false);
                log::info!("hotswitch: Desktop cleared Intent / yielded to VR");
            }
        }
    }

    /// XR-requested leave / rejoin / host shutdown (Desktop is the Zenoh owner · x00d5).
    /// Safe from `about_to_wait` (no Dash form pull required).
    pub(super) fn poll_presentation_requests(&mut self) {
        hotswitch_flow::poll_presentation_requests(
            &mut self.ui,
            &self.shared,
            &mut self.zenoh,
            &mut self.auth_job,
            session_flow::RoomBindDefer {
                pending: &mut self.pending_room_bind,
                painted: &mut self.room_bind_progress_painted,
            },
        );
    }

    /// XR Step1 / Login / Register — call only after [`SystemUi::pull_dash_logic`] (Redraw).
    pub(super) fn poll_presentation_auth_requests(&mut self) {
        hotswitch_flow::poll_presentation_auth_requests(
            &mut self.ui,
            &self.shared,
            &mut self.zenoh,
            &mut self.auth_job,
        );
    }

    pub(super) fn toggle_hotswitch_manual(&mut self) {
        if hotswitch_flow::toggle_hotswitch_manual(self.role, &self.shared) {
            self.on_input_ownership_edge();
        }
    }

    /// x0068: Token refresh installed new mTLS PEMs → reopen Zenoh while joined.
    pub(super) fn poll_mtls_reopen(&mut self) {
        session_flow::poll_mtls_reopen(&self.shared, &mut self.zenoh);
    }

    /// XR Inventory ops queued on SharedState (x007f). Desktop owns HTTP/Zenoh.
    pub(super) fn drain_inventory_peer_actions(&mut self, event_loop: &ActiveEventLoop) {
        let pending_undo = self
            .shared
            .undo_requests
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for kind in pending_undo {
            let is_undo = matches!(kind, alchemy_client_core::undo_stack::UndoFlightKind::Undo);
            if let Some(ref zenoh) = self.zenoh {
                let res = if is_undo {
                    crate::spatial_lens::inspector_edit::publish_undo(&self.shared, zenoh)
                } else {
                    crate::spatial_lens::inspector_edit::publish_redo(&self.shared, zenoh)
                };
                if let Ok(mut st) = self.shared.undo_status.lock() {
                    *st = Some(match res {
                        Ok(msg) => msg.to_string(),
                        Err(err) => {
                            log::warn!("XR context radial undo/redo failed: {err}");
                            "Undo/Redo send failed".to_string()
                        }
                    });
                }
            } else if let Ok(mut st) = self.shared.undo_status.lock() {
                *st = Some("Undo/Redo needs Live session".to_string());
            }
        }
        let pending_dup = self
            .shared
            .duplicate_requests
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for eid in pending_dup {
            if let Some(ref zenoh) = self.zenoh {
                let res = crate::spatial_lens::inspector_edit::publish_duplicate_entity(
                    &self.shared,
                    zenoh,
                    eid,
                    [0.6, 0.0, 0.0],
                );
                if let Ok(mut st) = self.shared.undo_status.lock() {
                    *st = Some(match res {
                        Ok(_) => "Duplicate sent".to_string(),
                        Err(err) => {
                            log::warn!("XR context radial duplicate failed entity_id={eid}: {err}");
                            "Duplicate send failed".to_string()
                        }
                    });
                }
            } else if let Ok(mut st) = self.shared.undo_status.lock() {
                *st = Some("Duplicate needs Live session".to_string());
            }
        }
        let pending_lens_cmds = self
            .shared
            .spatial_lens_commands
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for cmd in pending_lens_cmds {
            self.dispatch_spatial_lens_command(cmd);
        }
        // s-717: after parent-create Reparent accepts, select the new Empty parent.
        if let Ok(mut slot) = self.shared.pending_hierarchy_select.lock() {
            if let Some(eid) = slot.take() {
                if eid != 0 {
                    self.lens.state.select_entity(eid, &self.shared.epoch);
                    self.lens.state.hierarchy_root_open = true;
                }
            }
        }
        let pending = match self.shared.inventory_peer_actions.lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            Err(_) => {
                log::warn!("inventory_peer_actions lock poisoned — XR queue dropped");
                Vec::new()
            }
        };
        for req in pending {
            let action = match inventory_flow::apply_inventory_peer_request(
                &mut self.ui,
                &self.shared,
                &req,
            ) {
                Some(a) => a,
                None => continue,
            };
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

    /// XR Worlds / Join / Kick ops queued on SharedState (x0124). Desktop owns HTTP/Zenoh.
    pub(super) fn drain_worlds_peer_actions(&mut self, event_loop: &ActiveEventLoop) {
        let pending = match self.shared.worlds_peer_actions.lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            Err(_) => {
                log::warn!("worlds_peer_actions lock poisoned — XR queue dropped");
                Vec::new()
            }
        };
        for req in pending {
            let action =
                match session_flow::apply_worlds_peer_request(&mut self.ui, &self.shared, &req) {
                    Some(a) => a,
                    None => continue,
                };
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

    /// Non-blocking poll of Auth worker (x002e). Safe to call every frame.
    /// Drains `EnterProgress` without clearing the job; finals clear it.
    pub(super) fn poll_auth_job(&mut self) {
        session_flow::poll_auth_job(
            &mut self.ui,
            &self.shared,
            &mut self.auth_job,
            RoomBindDefer {
                pending: &mut self.pending_room_bind,
                painted: &mut self.room_bind_progress_painted,
            },
        );
    }

    pub(super) fn apply_hidden_cursor(&self, window: &Window) {
        window.set_cursor_visible(false);
        if let Some(blank) = self.blank_cursor.as_ref() {
            window.set_cursor(Cursor::Custom(blank.clone()));
        }
    }

    pub(super) fn apply_default_cursor(&self, window: &Window) {
        window.set_cursor(Cursor::Icon(winit::window::CursorIcon::Default));
        window.set_cursor_visible(true);
    }

    /// After look grab ends/fails: keep OS cursor hidden while Context is open.
    pub(super) fn apply_cursor_after_look_release(&self, window: &Window) {
        if self.context_radial.open {
            self.apply_hidden_cursor(window);
        } else {
            self.apply_default_cursor(window);
        }
    }

    pub(super) fn warp_cursor_center(&mut self, mark_skip: bool) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        let size = window.inner_size();
        if size.width < 2 || size.height < 2 {
            return;
        }
        let cx = size.width as f64 * 0.5;
        let cy = size.height as f64 * 0.5;
        if window
            .set_cursor_position(PhysicalPosition::new(cx, cy))
            .is_ok()
        {
            if mark_skip {
                self.skip_cursor_warp = true;
            }
            self.last_cursor = Some((cx, cy));
            self.cursor = (cx, cy);
        }
    }

    /// Esc open and programmatic Dash open (`Host connection lost`, enter modal, …)
    /// share this path so OS cursor UV can hit Leave / Join (#364).
    pub(super) fn release_look_for_dash(&mut self) {
        self.set_look_capture(false);
        self.clear_grab_attach(true);
        self.grab_down = false;
        self.ui.clear_pointer();
    }

    /// Re-assert hide + soft-confine. WSL Confined often reports Ok but still leaks.
    pub(super) fn maintain_look_capture(&mut self) {
        // Host lost / enter modal set `open` without Esc — release like Esc (#364).
        if dash_requires_look_release(self.ui.state.open, self.look_captured) {
            self.release_look_for_dash();
        }
        if self.ui.state.open {
            return;
        }
        // Context open without look-capture: keep OS cursor hidden (board crosshair only).
        if self.context_radial.open && !self.look_captured {
            if let Some(window) = self.window.as_ref() {
                self.apply_hidden_cursor(window);
            }
            return;
        }
        if !self.look_captured {
            return;
        }
        let Some(window) = self.window.clone() else {
            return;
        };
        let _ = window
            .set_cursor_grab(CursorGrabMode::Confined)
            .or_else(|_| window.set_cursor_grab(CursorGrabMode::Locked));
        self.apply_hidden_cursor(&window);
        // Warping while Context is open flings the radial pointer (leave-close / aim jump).
        if self.context_radial.open {
            return;
        }
        // Pull back only if drifted; avoid perpetual skip_cursor_warp (kills look).
        let size = window.inner_size();
        let cx = size.width as f64 * 0.5;
        let cy = size.height as f64 * 0.5;
        let (x, y) = self.cursor;
        let dist_sq = (x - cx) * (x - cx) + (y - cy) * (y - cy);
        if dist_sq > 36.0 {
            self.warp_cursor_center(true);
        }
    }

    pub(super) fn set_look_capture(&mut self, capture: bool) {
        let Some(window) = self.window.clone() else {
            return;
        };
        if capture {
            // Confined first: keeps CursorMoved on Linux/WSL. Locked often swallows motion
            // without DeviceEvent::MouseMotion (look appears frozen after "capture on").
            let mode = match window.set_cursor_grab(CursorGrabMode::Confined) {
                Ok(()) => CursorGrabMode::Confined,
                Err(err) => {
                    log::warn!("cursor Confined failed ({err}); trying Locked");
                    match window.set_cursor_grab(CursorGrabMode::Locked) {
                        Ok(()) => CursorGrabMode::Locked,
                        Err(err2) => {
                            log::warn!("cursor Locked failed: {err2}");
                            self.look_captured = false;
                            self.apply_cursor_after_look_release(&window);
                            return;
                        }
                    }
                }
            };
            self.apply_hidden_cursor(&window);
            self.look_captured = true;
            self.device_look_active = false;
            self.pending_cursor_look = (0.0, 0.0);
            self.skip_cursor_warp = false;
            self.warp_cursor_center(true);
            log::info!(
                "mouse look capture on ({mode:?}); aim at a box then hold RMB to Grab (wheel: distance, Shift+wheel: scale, Ctrl+wheel: self scale, E+mouse: rotate)"
            );
        } else if self.look_captured {
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            self.apply_cursor_after_look_release(&window);
            self.look_captured = false;
            self.device_look_active = false;
            self.pending_cursor_look = (0.0, 0.0);
            self.skip_cursor_warp = false;
            self.last_cursor = None;
            log::info!("mouse look capture off");
        }
    }

    pub(super) fn grab_button_held(&self) -> bool {
        desktop_world_grab_button_held(
            self.grab_down,
            self.lens.is_visible() && self.lens.gizmo.captures_pointer(),
        )
    }

    /// Returns `(highlight_entity, world_hit_distance)` in a single grabbable-box pass.
    pub(super) fn aim_highlight_and_hit(&self) -> (Option<u32>, Option<f32>) {
        if let Some(g) = self.held_grab {
            return (Some(g.entity_id), None);
        }
        if !self.look_captured || self.ui.state.open {
            return (None, None);
        }
        let (eye, look) = self.eye_and_look();
        let ray = desktop_look_ray(eye, look);
        let (boxes, defs) = self.grabbable_boxes();
        match pick_grabbable_desktop(ray, &boxes, &defs) {
            Some(hit) => (Some(hit.entity_id), Some(hit.t)),
            None => (None, None),
        }
    }

    /// Computes the Desktop 3D laser beam + tip cursor when `show_lasers_in_desktop_mode` is on (#556).
    pub(super) fn desktop_laser_draw(
        &self,
        world_hit_entity: Option<u32>,
        world_hit_t: Option<f32>,
    ) -> Option<LaserBeamDraw> {
        let (eye, look) = self.eye_and_look();
        let look_ray = desktop_look_ray(eye, look);
        let context_board = if self.context_radial.open {
            self.context_board
        } else {
            None
        };
        let context_ray = context_board.map(|_| self.context_aim_ray().unwrap_or(look_ray));
        let held_aim = self
            .held_grab
            .map(|held| glam::Vec3::from_array(desktop_grab_world_aim(eye, look, held.look_local)));
        let spatial_lens_hit = if self.lens.is_visible() {
            self.lens.hit_t().map(|t| {
                let smooth_dir = self.lens.smoothed_dir();
                let dir = if smooth_dir.length_squared() > 1e-6 {
                    smooth_dir
                } else {
                    look_ray.dir
                };
                (dir, t, self.lens.cursor_kind())
            })
        } else {
            None
        };
        let world_hit_peer_locked =
            world_hit_entity.is_some_and(|eid| self.shared.is_peer_soft_leased(eid));
        resolve_desktop_laser_draw(DesktopLaserInput {
            show_in_desktop: self.ui.state.laser.show_lasers_in_desktop_mode,
            owns_input: self.owns_input(),
            dash_open: self.ui.state.open,
            look_captured: self.look_captured,
            spatial_lens_visible: self.lens.is_visible(),
            context_open: self.context_radial.open,
            context_hover: self.context_radial.hover.is_some(),
            context_board,
            context_ray,
            held_aim,
            spatial_lens_hit,
            world_hit_t,
            world_hit_peer_locked,
            look_ray,
        })
    }

    pub(super) fn on_cursor_moved_look(&mut self, x: f64, y: f64) {
        if !self.look_captured || self.ui.state.open || self.device_look_active {
            self.cursor = (x, y);
            return;
        }
        if self.skip_cursor_warp {
            self.skip_cursor_warp = false;
            self.last_cursor = Some((x, y));
            self.cursor = (x, y);
            return;
        }
        // Accumulate only — DeviceEvent wins; batch-end flush in `about_to_wait` (#327).
        if let Some((lx, ly)) = self.last_cursor {
            let dx = x - lx;
            let dy = y - ly;
            if dx.abs() > 0.5 || dy.abs() > 0.5 {
                self.hud_help.note_activity(std::time::Instant::now());
            }
            self.pending_cursor_look.0 += dx;
            self.pending_cursor_look.1 += dy;
        }
        self.last_cursor = Some((x, y));
        self.cursor = (x, y);
        self.warp_cursor_center(true);
    }

    /// Apply accumulated CursorMoved at batch end when DeviceEvent has not claimed look (#327).
    /// Call only from `about_to_wait` — flushing mid-Redraw can race `CursorMoved → flush → Device`.
    pub(super) fn flush_pending_cursor_look(&mut self) {
        let pending = std::mem::replace(&mut self.pending_cursor_look, (0.0, 0.0));
        // Device owns look for this capture → discard pending (applied live on MouseMotion).
        if !self.look_captured || self.device_look_active {
            return;
        }
        #[cfg(feature = "xr-emulator")]
        if self.forward_emu_input() {
            if let Some(emu) = self.emu.as_ref() {
                if let Ok(mut input) = emu.input.lock() {
                    input.on_mouse_delta(pending.0, pending.1);
                }
            }
            return;
        }
        self.apply_look_delta(pending.0, pending.1);
    }

    pub(super) fn eye_and_look(&self) -> (EntityPose, CameraLook) {
        // Display snap (x0092): Redraw path uses begin_display_frame cache; mid-frame
        // rebuild_intent reuses that cache (or ensure freeze if cache was cleared).
        // s-699: feet-pivot display eye for Grab/look/Lens. s-700: render camera may
        // offset via DesktopPov; this helper stays on the first-person anchor.
        let eye = desktop_display_eye(
            self.shared.user_root_pose(),
            self.shared.user_scale_uniform(),
        );
        let look = self.shared.look.lock().ok().map(|g| *g).unwrap_or_default();
        (eye, look)
    }

    pub(super) fn grabbable_boxes(
        &self,
    ) -> (
        Vec<(u32, EntityPose)>,
        std::sync::Arc<crate::scene::BoxDefs>,
    ) {
        // Display TRS (epoch α twin) so OBB matches mesh/box draw (x0091).
        self.shared.grabbable_display_poses()
    }

    pub(super) fn clear_grab_attach(&mut self, commit_release: bool) {
        let prev = self.held_grab.take();
        if let Some(held) = prev {
            if commit_release {
                let scale_entries =
                    grab_release_scale_commit_entries(held.start_scale, held.current_scale);
                // Stash Scale preview only when we will Commit Scale (not cancel / !confirmed).
                if !scale_entries.is_empty() {
                    if let Ok(mut owned) = self.shared.owned_prediction.lock() {
                        if owned.is_host_confirmed_for(held.entity_id) {
                            owned.stash_released_scale(held.entity_id, held.current_scale);
                        }
                    }
                }
                let confirmed = self.shared.take_held_grab_host_confirmed(held.entity_id);
                if confirmed {
                    // Use host-authoritative live Epoch position (never uncollided client prediction)
                    // so releasing against a wall/floor cannot teleport-commit through geometry (#565).
                    if let Some(end_xyz) = crate::spatial_lens::extract::world_pos_xyz_for_entity(
                        &self.shared.epoch,
                        held.entity_id,
                    ) {
                        self.shared.queue_grab_release_commit(
                            held.entity_id,
                            held.start_xyz,
                            end_xyz,
                        );
                    }
                    // s-696: Commit uniform Scale when Shift+wheel changed it during the hold.
                    self.commit_grab_release_scale(&held);
                } else if let Ok(mut owned) = self.shared.owned_prediction.lock() {
                    owned.clear_released_scale();
                }
                return;
            }
        }
        // Drop prediction override immediately (do not wait for next predict_held_grab(None)).
        self.shared.clear_held_grab_prediction();
    }

    /// Ctrl+wheel while look-captured and Context Scale ON: UserRoot uniform Scale (s-699).
    ///
    /// Defense in depth: callers already select [`DesktopWheelMode::SelfScale`] only when
    /// `scale_mode` is ON; keep the guard so a future direct call cannot bypass the gate.
    pub(super) fn apply_user_scale_scroll(&mut self, scroll_steps: f32) {
        if !self.shared.scale_mode() {
            return;
        }
        let cur = self.shared.user_scale_uniform();
        let next = adjust_desktop_user_scale_uniform(cur, scroll_steps);
        if (next - cur).abs() > f32::EPSILON {
            self.shared.set_user_scale_uniform(next);
        }
    }

    /// Shift+wheel while Grabbing: update local Scale, prediction preview, and volatile scrub (s-696).
    pub(super) fn apply_held_grab_scale_scroll(&mut self, scroll_steps: f32) {
        let Some(held) = self.held_grab.as_mut() else {
            return;
        };
        let next = adjust_desktop_grab_uniform_scale(held.current_scale, scroll_steps);
        if next == held.current_scale {
            return;
        }
        let entity_id = held.entity_id;
        let world_rot = held.world_rot;
        let preview_ok = self
            .shared
            .owned_prediction
            .lock()
            .ok()
            .is_some_and(|mut owned| owned.set_held_scale(entity_id, next));
        if !preview_ok {
            // Reject / entity mismatch: do not advance Commit baseline without draw preview.
            return;
        }
        held.current_scale = next;
        let scale = next;
        let Some(zenoh) = self.zenoh.as_ref() else {
            return;
        };
        // Match Gizmo scrub floor (`GIZMO_SCRUB_PUT_MIN_MS`) so PixelDelta cannot flood `…/scrub`.
        let min =
            std::time::Duration::from_millis(alchemy_client_core::gizmo::GIZMO_SCRUB_PUT_MIN_MS);
        let due = self
            .last_grab_scale_scrub
            .is_none_or(|t| t.elapsed() >= min);
        if !due {
            return;
        }
        // SCALE-only dirty: pos/rot are payload fillers. Prefer Grab prediction when present.
        let pos = self
            .shared
            .owned_prediction
            .lock()
            .ok()
            .and_then(|owned| {
                if owned.held_entity == Some(entity_id) {
                    owned
                        .held_pose
                        .map(|p| [f64::from(p.x), f64::from(p.y), f64::from(p.z)])
                } else {
                    None
                }
            })
            .or_else(|| {
                crate::spatial_lens::extract::world_pos_xyz_for_entity(
                    &self.shared.epoch,
                    entity_id,
                )
            })
            .unwrap_or([0.0, 0.0, 0.0]);
        let rot = [
            f64::from(world_rot[0]),
            f64::from(world_rot[1]),
            f64::from(world_rot[2]),
            f64::from(world_rot[3]),
        ];
        let scale_f64 = [
            f64::from(scale[0]),
            f64::from(scale[1]),
            f64::from(scale[2]),
        ];
        let dirty = alchemy_protocol::scrub_dirty::SCALE_X
            | alchemy_protocol::scrub_dirty::SCALE_Y
            | alchemy_protocol::scrub_dirty::SCALE_Z;
        match crate::spatial_lens::inspector_edit::publish_inspector_transform_volatile(
            &self.shared,
            zenoh,
            entity_id,
            pos,
            rot,
            scale_f64,
            dirty,
        ) {
            Ok(()) => {
                self.last_grab_scale_scrub = Some(std::time::Instant::now());
            }
            Err(err) => {
                log::debug!("grab Scale scrub volatile skipped: {err:#}");
            }
        }
    }

    /// Publish `SCALE_{X,Y,Z}` EditProposal when Grab-held Scale differs from begin (s-696).
    ///
    /// Intentional dual path vs POS: Grab release POS stays on `queue_grab_release_commit`
    /// (Epoch CAS); Scale uses immediate `publish_set_node_scale` (same SoftLease field CAS
    /// as Inspector). Not one atomic EditBatch with POS — SoftLease is per-field.
    pub(super) fn commit_grab_release_scale(&mut self, held: &DesktopHeldGrab) {
        let entries = grab_release_scale_commit_entries(held.start_scale, held.current_scale);
        if entries.is_empty() {
            return;
        }
        let clear_sticky = |shared: &crate::scene::SharedState| {
            if let Ok(mut owned) = shared.owned_prediction.lock() {
                owned.clear_released_scale();
            }
        };
        let Some(zenoh) = self.zenoh.as_ref() else {
            log::warn!("grab-release Scale commit skipped: no zenoh");
            // No pending_edits — do not keep uncommitted sticky Scale.
            clear_sticky(&self.shared);
            return;
        };
        match crate::spatial_lens::inspector_edit::publish_set_node_scale(
            &self.shared,
            zenoh,
            held.entity_id,
            &entries,
        ) {
            Ok(_) => {
                // pending_edits now owns draw preview — drop sticky released_scale.
                clear_sticky(&self.shared);
            }
            Err(err) => {
                log::warn!(
                    "grab-release Scale commit failed entity={}: {err:#}",
                    held.entity_id
                );
                // Put failed / pending rolled back — drop sticky so draw matches peers.
                clear_sticky(&self.shared);
            }
        }
    }

    /// Toggle Personal Spatial Lens in front of the Desktop eye via shared [`SpatialLensController`] (S10).
    pub(super) fn toggle_spatial_lens(&mut self) {
        let (eye, look) = self.eye_and_look();
        let ray = desktop_look_ray(eye, look);
        let frame = FrameViewPair::new(
            self.shared.epoch.display_frame_snapshot(),
            self.shared.scene_store.load(),
        );
        let visible = self
            .lens
            .toggle(ray.origin, ray.dir, Some(ray), 1.4, &self.shared, &frame);
        log::info!("spatial_lens visible={visible}");
    }

    /// Pack Hierarchy/Inspector prims + Stickiness hover via device-agnostic controller (S10).
    pub(super) fn tick_spatial_lens(&mut self, frame: &FrameViewPair) {
        let (eye, look) = self.eye_and_look();
        let ray = desktop_look_ray(eye, look);
        let input = SpatialLensPointerInput {
            eye_pos: glam::Vec3::new(eye.x, eye.y, eye.z),
            ray: Some(ray),
            ray_already_smoothed: false,
            primary_down: self.primary_down,
            trigger_analog: if self.primary_down { 0.5 } else { 0.0 },
            active_grab_entity: self.held_grab.map(|g| g.entity_id),
        };
        let cmds = self
            .lens
            .tick(input, &self.shared, frame, &self.ui.state.laser);
        for cmd in cmds {
            self.dispatch_spatial_lens_command(cmd);
        }
        // S14: 3D Gizmo hover / drag / scrub / commit in world space.
        let blocked_by_ui =
            self.ui.state.open || self.context_radial.open || self.held_grab.is_some();
        let (gizmo_cmds, gizmo_mesh) = self.lens.tick_gizmo(
            &self.shared,
            frame,
            glam::Vec3::new(eye.x, eye.y, eye.z),
            Some(ray),
            self.primary_down && self.look_captured,
            blocked_by_ui,
        );
        self.gizmo_mesh_visible = gizmo_mesh.is_some();
        for cmd in gizmo_cmds {
            self.dispatch_spatial_lens_command(cmd);
        }
    }

    /// Dispatch a device-agnostic [`SpatialLensCommand`] (Desktop direct or XR queued · S10).
    pub(super) fn dispatch_spatial_lens_command(&mut self, cmd: SpatialLensCommand) {
        match cmd {
            SpatialLensCommand::Action(action) => self.dispatch_inspector_action(action),
            SpatialLensCommand::WorldUiButtonPulse(hit) => {
                if let Some(zenoh) = self.zenoh.as_ref() {
                    let scene = self.shared.scene_store.load();
                    if let Err(err) = crate::world_ui::publish_world_ui_button_click(
                        &self.shared,
                        zenoh,
                        &scene,
                        hit,
                    ) {
                        log::warn!("world_ui xr button click edit failed: {err:#}");
                    }
                }
            }
            SpatialLensCommand::VolatilePosScrub { scrub, preview_xyz } => {
                if let Some(zenoh) = self.zenoh.as_ref() {
                    if let Err(err) =
                        publish_inspector_pos_volatile(&self.shared, zenoh, &scrub, preview_xyz)
                    {
                        log::debug!("inspector scrub volatile skipped: {err:#}");
                    }
                }
            }
            SpatialLensCommand::CommitPosScrub(scrub) => {
                let Some(zenoh) = self.zenoh.as_ref() else {
                    log::warn!("inspector scrub commit skipped: no zenoh");
                    return;
                };
                if let Err(err) = publish_inspector_pos_commit(&self.shared, zenoh, &scrub) {
                    log::warn!("inspector scrub commit failed: {err:#}");
                }
            }
            SpatialLensCommand::VolatileTransformScrub {
                entity_id,
                pos,
                rot,
                scale,
                dirty_mask,
            } => {
                if let Some(zenoh) = self.zenoh.as_ref() {
                    if let Err(err) =
                        crate::spatial_lens::inspector_edit::publish_inspector_transform_volatile(
                            &self.shared,
                            zenoh,
                            entity_id,
                            pos,
                            rot,
                            scale,
                            dirty_mask,
                        )
                    {
                        log::debug!("gizmo transform scrub volatile skipped: {err:#}");
                    }
                }
            }
            SpatialLensCommand::CommitGizmoEntries(entries) => {
                // Drop Grab Scale sticky whether put succeeds or not (XR s-697 / Gizmo S14).
                let clear_sticky = || {
                    if let Ok(mut owned) = self.shared.owned_prediction.lock() {
                        owned.clear_released_scale();
                    }
                };
                // Scale-only single-entity commit (XR Grab release · s-697): same pending bridge
                // as Desktop `commit_grab_release_scale` / `publish_set_node_scale` (s-696).
                let scale_only = entries.len() == 1
                    && entries[0].scale_dirty
                    && !entries[0].pos_dirty
                    && !entries[0].rot_dirty;
                if scale_only {
                    let entry = &entries[0];
                    let scale_entries = [
                        (
                            alchemy_protocol::edit_field_id::SCALE_X,
                            f64::from(entry.before.scale[0]),
                            f64::from(entry.after.scale[0]),
                        ),
                        (
                            alchemy_protocol::edit_field_id::SCALE_Y,
                            f64::from(entry.before.scale[1]),
                            f64::from(entry.after.scale[1]),
                        ),
                        (
                            alchemy_protocol::edit_field_id::SCALE_Z,
                            f64::from(entry.before.scale[2]),
                            f64::from(entry.after.scale[2]),
                        ),
                    ]
                    .into_iter()
                    .filter(|&(_, before, after)| {
                        before.is_finite()
                            && after.is_finite()
                            && before > 0.0
                            && after > 0.0
                            && (after - before).abs()
                                > f64::from(alchemy_client_core::gizmo::GIZMO_SCALE_COMMIT_EPS)
                    })
                    .collect::<Vec<_>>();
                    if scale_entries.is_empty() {
                        clear_sticky();
                        return;
                    }
                    let Some(zenoh) = self.zenoh.as_ref() else {
                        log::warn!("gizmo scale-only commit skipped: no zenoh");
                        clear_sticky();
                        return;
                    };
                    if let Err(err) = crate::spatial_lens::inspector_edit::publish_set_node_scale(
                        &self.shared,
                        zenoh,
                        entry.entity_id,
                        &scale_entries,
                    ) {
                        log::warn!("gizmo scale-only commit failed: {err:#}");
                    }
                    clear_sticky();
                    return;
                }
                let Some(zenoh) = self.zenoh.as_ref() else {
                    log::warn!("gizmo commit skipped: no zenoh");
                    clear_sticky();
                    return;
                };
                if let Err(err) = crate::spatial_lens::inspector_edit::publish_gizmo_commit(
                    &self.shared,
                    zenoh,
                    &entries,
                ) {
                    log::warn!("gizmo commit failed: {err:#}");
                }
                clear_sticky();
            }
        }
    }

    /// Dispatch a pure [`InspectorAction`] to the S6 / S13 signed edit publisher or Drive Prefab save.
    pub(super) fn dispatch_inspector_action(&mut self, action: InspectorAction) {
        if let InspectorAction::SaveSubtreePrefab { root_entity_id } = action {
            let _ = inventory_flow::run_put_back_subtree_prefab_result(
                &mut self.ui,
                &self.shared,
                root_entity_id,
            );
            return;
        }
        let Some(ref zenoh) = self.zenoh else {
            return;
        };
        let res = match action {
            InspectorAction::AttachComponent {
                entity_id,
                component_id,
                kind,
            } => crate::spatial_lens::inspector_edit::publish_attach_component(
                &self.shared,
                zenoh,
                entity_id,
                component_id,
                kind,
            ),
            InspectorAction::DetachComponent { component_id } => {
                crate::spatial_lens::inspector_edit::publish_detach_component(
                    &self.shared,
                    zenoh,
                    component_id,
                )
            }
            InspectorAction::SetComponentEnabled {
                component_id,
                enabled,
            } => crate::spatial_lens::inspector_edit::publish_set_component_enabled(
                &self.shared,
                zenoh,
                component_id,
                enabled,
            ),
            InspectorAction::SetComponentField {
                entity_id,
                component_id,
                field_id,
                value,
            } => {
                let before = self
                    .shared
                    .scene_store
                    .load()
                    .component_property(component_id, field_id)
                    .cloned();
                let res = crate::spatial_lens::inspector_edit::publish_set_component_field(
                    &self.shared,
                    zenoh,
                    entity_id,
                    component_id,
                    field_id,
                    value.clone(),
                    vec![],
                );
                if res.is_ok() {
                    if let Ok(mut stack) = self.shared.undo_stack.lock() {
                        stack.record(entity_id, component_id, field_id, before, value);
                    }
                }
                res
            }
            InspectorAction::SetNodeField {
                entity_id,
                field_id,
                value,
            } => {
                let before = self
                    .shared
                    .scene_store
                    .load()
                    .property(entity_id, field_id)
                    .cloned();
                let res = crate::spatial_lens::inspector_edit::publish_set_node_field(
                    &self.shared,
                    zenoh,
                    entity_id,
                    field_id,
                    value.clone(),
                    vec![],
                );
                if res.is_ok() {
                    if let Ok(mut stack) = self.shared.undo_stack.lock() {
                        stack.record(entity_id, 0, field_id, before, value);
                    }
                }
                res
            }
            InspectorAction::CreateNode {
                parent_entity_id,
                name,
                primitive_kind,
                attach_light,
                attach_procedural_box,
                reparent_child_after_create,
            } => {
                // s-736 procedural Box: always Empty `box` seed (size/grab from hierarchy).
                // Legacy solid primitives delegate defaults to `legacy_compat` (s-773).
                let (half_extent, flags, primitive_kind) = if attach_procedural_box {
                    (0.0_f32, 0u32, alchemy_protocol::primitive_kind::EMPTY)
                } else {
                    alchemy_shared_sim::legacy_compat::legacy_primitive_create_defaults(
                        primitive_kind,
                    )
                };
                let eye_spawn = self
                    .shared
                    .eye_pose_cache
                    .lock()
                    .ok()
                    .and_then(|g| {
                        g.as_ref()
                            .map(|(_, p)| [p.x as f64, (p.y as f64).max(0.8), (p.z as f64) - 1.5])
                    })
                    .unwrap_or([0.0, 1.2, -1.5]);
                // Parent-create: spawn Empty at the selected child's world pose so the new
                // parent sits where the selection is (Reparent preserves world of the child).
                let spawn_pos = reparent_child_after_create
                    .and_then(|child| {
                        crate::spatial_lens::extract::world_pos_xyz_for_entity(
                            &self.shared.epoch,
                            child,
                        )
                    })
                    .unwrap_or(eye_spawn);
                // Host assigns `new_entity_id` (fail-closed if non-zero). Peer-band
                // `make_peer_entity_id` stays out of scope until wire/host accept client IDs (P2-2).
                let op = alchemy_protocol::EditCreateNode {
                    parent_entity_id,
                    name,
                    flags,
                    x: spawn_pos[0],
                    y: spawn_pos[1],
                    z: spawn_pos[2],
                    qx: 0.0,
                    qy: 0.0,
                    qz: 0.0,
                    qw: 1.0,
                    sx: 1.0,
                    sy: 1.0,
                    sz: 1.0,
                    half_extent,
                    primitive_kind,
                    new_entity_id: 0,
                };
                // Register Commit hooks before Zenoh put (parent-reparent / +L / s-736 Box).
                match (
                    reparent_child_after_create,
                    attach_light,
                    attach_procedural_box,
                ) {
                    (Some(_), _, true) => {
                        log::warn!(
                            "CreateNode reparent_child_after_create+attach_procedural_box; rejecting"
                        );
                        Err(anyhow::anyhow!(
                            "reparent_child_after_create and attach_procedural_box are mutually exclusive"
                        ))
                    }
                    (Some(child), light, false) => {
                        crate::spatial_lens::inspector_edit::publish_create_node_then_reparent(
                            &self.shared,
                            zenoh,
                            op,
                            child,
                            light,
                        )
                    }
                    (None, true, false) => {
                        crate::spatial_lens::inspector_edit::publish_create_node_with_light(
                            &self.shared,
                            zenoh,
                            op,
                        )
                    }
                    (None, false, true) => {
                        crate::spatial_lens::inspector_edit::publish_create_node_with_procedural_box(
                            &self.shared,
                            zenoh,
                            op,
                        )
                    }
                    (None, false, false) => {
                        crate::spatial_lens::inspector_edit::publish_create_node(
                            &self.shared,
                            zenoh,
                            op,
                        )
                    }
                    (None, true, true) => {
                        // UI never sets both; fail closed rather than silent Light-only.
                        log::warn!(
                            "CreateNode attach_light+attach_procedural_box both set; rejecting"
                        );
                        Err(anyhow::anyhow!(
                            "attach_light and attach_procedural_box are mutually exclusive"
                        ))
                    }
                }
            }
            InspectorAction::DeleteNode { entity_id } => {
                crate::spatial_lens::inspector_edit::publish_despawn_node(
                    &self.shared,
                    zenoh,
                    entity_id,
                )
            }
            InspectorAction::ReparentNode {
                child_entity_id,
                new_parent_entity_id,
            } => crate::spatial_lens::inspector_edit::publish_reparent_node(
                &self.shared,
                zenoh,
                child_entity_id,
                new_parent_entity_id,
            ),
            InspectorAction::SetNodeRotation {
                entity_id,
                before_quat,
                after_quat,
            } => crate::spatial_lens::inspector_edit::publish_set_node_rotation(
                &self.shared,
                zenoh,
                entity_id,
                before_quat,
                after_quat,
            ),
            InspectorAction::SetNodeScaleAxis {
                entity_id,
                field_id,
                before,
                after,
            } => crate::spatial_lens::inspector_edit::publish_set_node_scale(
                &self.shared,
                zenoh,
                entity_id,
                &[(field_id, before, after)],
            ),
            InspectorAction::DuplicateMulti { entity_ids } => {
                crate::spatial_lens::inspector_edit::publish_duplicate_nodes_multi(
                    &self.shared,
                    zenoh,
                    &entity_ids,
                )
                .map(|n| n as u64)
            }
            InspectorAction::DeleteMulti { entity_ids } => {
                // Selection is pruned automatically as host-confirmed deletes arrive
                // (`prune_dead_multi_selected`), preserving any peer-leased survivors.
                crate::spatial_lens::inspector_edit::publish_despawn_nodes_batch(
                    &self.shared,
                    zenoh,
                    &entity_ids,
                )
                .map(|n| n as u64)
            }
            InspectorAction::SaveSubtreePrefab { .. } => unreachable!(),
        };
        if let Err(err) = res {
            log::warn!("inspector edit publish failed: {err}");
        }
    }

    /// `F` while lens visible: select hierarchy row under sticky binding.
    pub(super) fn activate_spatial_lens_binding(&mut self) {
        let frame = FrameViewPair::new(
            self.shared.epoch.display_frame_snapshot(),
            self.shared.scene_store.load(),
        );
        if let Some(eid) = self.lens.select_hovered_binding(&self.shared, &frame) {
            log::info!("spatial_lens select entity={eid}");
        }
    }
}
