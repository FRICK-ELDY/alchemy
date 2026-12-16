//! Desktop winit + wgpu surface (ESC dash + Noclip + mouse look + Grab).
//!
//! Guarantees: Dash as **screen-space** SpatialLensGpu panel (x00fa F3); Context as
//! world board; cursor → panel UV (Dash = screen rect divide; Context = ray) →
//! system_ui `on_pointer` / click; winit IME Preedit/Commit receive hook;
//! dash-closed LMB → cursor grab (`Confined` then `Locked`); mouse Δ → client-local
//! `CameraLook`; WASD along look (W/S include pitch, A/D horizontal; s-694);
//! Shift sprints (×2), Z toggles half-speed (×½ after sprint); F5 toggles render POV
//! (first ↔ third person offset · s-700; Grab/WASD stay on display eye); look-capture +
//! aim-down then RMB hold → Grab via look-forward ray (x0013 / #307 / #562 / s-695); wheel
//! adjusts distance, Shift+wheel uniform Scale (s-696); Ctrl+wheel self Scale (s-699); `E` +
//! mouse rotates held object. Floor boxes need pitch down.
//! Look yaw/pitch stay client-local (never on Zenoh); Desktop maps them into world
//! `aim_*` so held objects follow gaze like XR controller aim.
//! Auth login/register/logout and room start/join HTTP run on a worker thread; the UI
//! thread only polls the outcome (x002e / P3-9 / x0037).
//! x0053 Companion: F8 toggles VR↔Desktop present; Intent/Grab only while
//! `DesktopRole::owns_input`; present handoff zeros shared `MoveIntent`;
//! exit mirrors XR `presentation.exit_requested`. Zenoh Session ownership stays on
//! Desktop (XR uses presentation flags); bind / leave / mTLS reopen / operator
//! endpoint retarget run in `session_flow` (x00d0). Companion still redraws while
//! `vr_active` (best-effort mirror — extra GPU cost, not a hotswitch guarantee).
//!
//! Session-enter overlay + deferred `bind_room_after_join` (Binding progress) are
//! **Desktop-only**; XR companion does not mirror that wait UX (non-guarantee).
//!
//! Layout (x00d0 / x011a): this file keeps winit, input / look / Grab, render, Spatial Lens
//! and the `handle_ui_action` dispatch. `support` = leaf helpers (no flow deps), `job` =
//! worker epoch plumbing, `session_flow` = auth / session / Worlds / host,
//! `inventory_flow` = Inventory / Room Save, `hotswitch_flow` = x0053 Dash mirror + XR
//! leave / exit, `ime_flow` = IME allow / XR inject poll / snapshot publish.
//!
//! Linux/WSL: prefer Confined + `CursorMoved` (recenter). `Locked` often succeeds but
//! yields no `DeviceEvent::MouseMotion`, so look appears dead.

mod hotswitch_flow;
mod hud_help;
mod hud_toast;
#[cfg(windows)]
mod ime_bridge_win;
mod ime_flow;
mod inventory_flow;
mod job;
mod locomotion;
mod session_flow;
mod support;
mod tos_flow;

use std::collections::HashSet;
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use alchemy_protocol::input_buttons;
use anyhow::{Context, Result};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{DeviceEvent, ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Cursor, CursorGrabMode, CustomCursor, Window, WindowId};

use crate::context_radial::{self, ContextEvent, ContextItemId, ContextRadialState};
use crate::host_supervisor;
use crate::mesh::CpuMesh;
use crate::operator_prefs;
use crate::scene::{
    create_depth_view, create_wgpu_for_window, desktop_camera_position, desktop_display_eye,
    CameraLook, DesktopPov, EntityPose, MoveIntent, SceneGpu, SharedState,
};
use crate::spatial_lens::inspector_edit::{
    publish_inspector_pos_commit, publish_inspector_pos_volatile,
};
use crate::spatial_lens::{
    FrameViewPair, InspectorAction, LaserCursorKind, QuadraticBezier3, SpatialLensCommand,
    SpatialLensController, SpatialLensGpu, SpatialLensPointerInput, SpatialLensState,
};
use crate::surface::hotswitch::DesktopRole;
use crate::surface::xr::input::{
    classify_context_board_ray, freeze_context_board, laser_length_context_board,
    ContextBoardRayHit, LASER_RADIUS, LASER_TIP_GAP, OPEN_AIR_LASER_LENGTH,
};
use crate::surface::xr::wgpu_overlays::{GizmoOverlay, LaserBeamDraw, LaserBeamOverlay};
use crate::system_ui::dash_panel::{
    context_board_world_matrix, desktop_dash_pointer_from_cursor, desktop_dash_view_proj,
    DashPanelPack,
};
use crate::system_ui::paint::AdaptedLayout;
use crate::system_ui::{DashTab, OnboardingShell, SystemUi, UiAction};
use crate::world_hit::{
    desktop_look_orient, desktop_look_ray, pick_grabbable_desktop, screen_cursor_ray, Ray,
    MAX_HIT_DISTANCE,
};

/// Logical Dash / Context board pixels (same contract as XR · x00f8 S3).
const UI_CANVAS_W: u32 = 960;
const UI_CANVAS_H: u32 = 540;

use job::AuthJobOutcome;
use session_flow::{PendingRoomBind, RoomBindDefer, WaitingSessionSnapshot};

/// Radians per pixel (fixed; Settings Facet deferred).
const LOOK_SENSITIVITY: f32 = 0.0025;
/// Match `SceneGpu::desktop_view_proj` pitch clamp (~±88°).
const PITCH_LIMIT: f32 = 1.54;
/// Minimum Desktop Grab distance from eye (meters; #562).
const DESKTOP_MIN_GRAB_DISTANCE: f32 = 0.25;
/// Exponential distance multiplier per mouse wheel notch (`exp(0.15) ≈ 1.16x`; #562).
const DESKTOP_GRAB_SCROLL_LOG_STEP: f32 = 0.15;
/// Exponential uniform Scale multiplier per wheel notch while Shift is held (s-696).
const DESKTOP_GRAB_SCALE_SCROLL_LOG_STEP: f32 = 0.15;
/// Exponential self Scale multiplier per wheel notch while Ctrl is held (s-699).
const DESKTOP_USER_SCALE_SCROLL_LOG_STEP: f32 = 0.15;
/// Object rotation sensitivity (radians per pixel) for `E` + mouse while grabbing (#562).
const DESKTOP_GRAB_ROT_SENS: f32 = 0.005;

/// Desktop held Grab: entity id paired with camera-local attach (#307 / #562).
///
/// Distinct from host `ActiveGrab.offset` (`entity − aim`, world-fixed). Desktop
/// stores look-local attach and maps it to world `aim_*` each Intent frame.
#[derive(Clone, Copy, Debug)]
struct DesktopHeldGrab {
    entity_id: u32,
    /// `inv(look) * (display − eye)` at begin; Intent aim = `eye + look * look_local`.
    look_local: [f32; 3],
    /// Desired world-space orientation (xyzw), updated by `E` + mouse while grabbing (#562).
    world_rot: [f32; 4],
    /// Entity display position at Grab begin (Scene Store release Commit baseline · #565).
    start_xyz: [f64; 3],
    /// World scale at Grab begin (Scene Store Scale Commit baseline · s-696).
    start_scale: [f64; 3],
    /// Live uniform/axis scale while held (Shift+wheel · s-696).
    current_scale: [f32; 3],
}

/// look-captured mouse-wheel gesture (Grab distance / item Scale / self Scale · s-696 / s-699).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesktopWheelMode {
    /// Plain wheel while Grabbing: distance (#562).
    Distance,
    /// Shift+wheel while Grabbing: uniform item Scale (s-696).
    Scale,
    /// Ctrl+wheel while Context Scale ON: client-local self Scale (s-699); wins over Shift / Lens.
    SelfScale,
}

/// Resolve Grab/look wheel intent. Self Scale only when Context `scale_mode` is ON (s-698 / s-699).
fn desktop_wheel_mode(shift: bool, ctrl: bool, scale_mode: bool) -> DesktopWheelMode {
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
fn desktop_lens_scroll_steps(delta: MouseScrollDelta) -> isize {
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

/// Field order = drop order (Rust: struct fields drop **first → last**, not reverse).
/// So Device/`Instance` stay alive while Surface / Lens / depth views tear down.
struct DesktopGpu {
    surface: wgpu::Surface<'static>,
    /// Spatial Lens Uber-SDF pipeline (x00ba); personal panels only.
    spatial_lens: SpatialLensGpu,
    /// Desktop ShowInDesktop laser beam + tip cursor overlay (#556).
    laser: LaserBeamOverlay,
    /// 3D Direct-Manipulation Gizmo overlay (S14).
    gizmo: GizmoOverlay,
    depth_view: wgpu::TextureView,
    config: wgpu::SurfaceConfiguration,
    /// Billboard nameplate pack cache (#574; pure CPU memory).
    nameplate_cache: crate::nameplate::NameplateCache,
    /// Outlives `surface` (must not be dropped at end of `new`).
    _instance: wgpu::Instance,
    /// Device/queue owner — declared last so it drops last.
    scene: SceneGpu,
    #[cfg(feature = "xr-emulator")]
    emu_blit: Option<crate::surface::xr_emu::EmuBlitPipeline>,
}

fn push_screen_overlay_panel(
    dash_pack: &mut DashPanelPack,
    layout: &AdaptedLayout,
    cw: f32,
    ch: f32,
    upload_headers: &mut Vec<crate::spatial_lens::GpuPanelHeader>,
    upload_prims: &mut Vec<crate::spatial_lens::GpuUiPrim>,
) -> Option<u32> {
    let panel_index = upload_headers.len() as u16;
    let prim_start = upload_prims.len() as u32;
    let prims = dash_pack.pack_screen_overlay(layout, cw, ch, panel_index);
    if prims.is_empty() {
        return None;
    }
    let storage_index = upload_headers.len() as u32;
    upload_headers.push(crate::spatial_lens::GpuPanelHeader {
        world_matrix: glam::Mat4::IDENTITY.to_cols_array_2d(),
        dimensions: [cw, ch, cw, ch],
        prim_start_index: prim_start,
        prim_count: prims.len() as u32,
        lod_level: 0,
        _pad: 0,
    });
    upload_prims.extend_from_slice(prims);
    Some(storage_index)
}

impl DesktopGpu {
    async fn new(
        window: Arc<Window>,
        mesh: &CpuMesh,
        shared: Arc<SharedState>,
        #[cfg(feature = "xr-emulator")] emu: Option<&crate::surface::xr_emu::EmuShared>,
    ) -> Result<Self> {
        let (instance, surface, _adapter, device, queue, config, format) =
            create_wgpu_for_window(Arc::clone(&window)).await?;
        #[cfg(feature = "xr-emulator")]
        let emu_blit = if emu.is_some() {
            if let Some(shared_emu) = emu {
                shared_emu
                    .handoff
                    .publish(crate::surface::xr_emu::EmuGpuOffer {
                        device: device.clone(),
                        queue: queue.clone(),
                        format,
                    });
            }
            Some(crate::surface::xr_emu::EmuBlitPipeline::new(
                &device, format,
            )?)
        } else {
            None
        };
        let depth_view = create_depth_view(&device, config.width, config.height);
        let scene = SceneGpu::from_device(device, queue, format, mesh, shared)?;
        let spatial_lens = SpatialLensGpu::new(&scene.device, &scene.queue, scene.surface_format)?;
        let laser = LaserBeamOverlay::new(&scene.device, &scene.queue, scene.surface_format);
        let gizmo = GizmoOverlay::new(&scene.device, &scene.queue, scene.surface_format);
        Ok(Self {
            surface,
            spatial_lens,
            laser,
            gizmo,
            depth_view,
            config,
            nameplate_cache: crate::nameplate::NameplateCache::default(),
            _instance: instance,
            scene,
            #[cfg(feature = "xr-emulator")]
            emu_blit,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.scene.device, &self.config);
        self.depth_view = create_depth_view(&self.scene.device, width, height);
    }

    #[allow(clippy::too_many_arguments)] // frame inputs: lens + dash/context packs + upload scratch
    fn render(
        &mut self,
        ui: &mut SystemUi,
        shared: &crate::scene::SharedState,
        highlight_entity: Option<u32>,
        frame_pair: &FrameViewPair,
        lens: &SpatialLensState,
        lens_headers: &[crate::spatial_lens::GpuPanelHeader],
        lens_prims: &[crate::spatial_lens::GpuUiPrim],
        dash_pack: &mut DashPanelPack,
        context_view: Option<&AdaptedLayout>,
        context_board: Option<(glam::Vec3, glam::Quat)>,
        hud_toast: Option<&AdaptedLayout>,
        hud_help: Option<&AdaptedLayout>,
        upload_headers: &mut Vec<crate::spatial_lens::GpuPanelHeader>,
        upload_prims: &mut Vec<crate::spatial_lens::GpuUiPrim>,
        laser_draw: Option<LaserBeamDraw>,
        gizmo_mesh: Option<&crate::gizmo::GizmoMeshData>,
        desktop_pov: DesktopPov,
        #[cfg(feature = "xr-emulator")] emu_sbs: Option<&wgpu::TextureView>,
    ) -> Result<()> {
        let frame = self
            .surface
            .get_current_texture()
            .context("get_current_texture")?;
        let frame_view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        #[cfg(feature = "xr-emulator")]
        if let (Some(blit), Some(src)) = (self.emu_blit.as_ref(), emu_sbs) {
            let mut encoder =
                self.scene
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("emu-blit-encoder"),
                    });
            blit.blit(&self.scene.device, &mut encoder, src, &frame_view);
            self.scene.queue.submit(Some(encoder.finish()));
            frame.present();
            return Ok(());
        }

        self.scene.maybe_log_pose();
        let eye = desktop_display_eye(self.scene.user_root_pose(), shared.user_scale_uniform());
        let look = self.scene.look();
        let aspect = self.config.width as f32 / self.config.height.max(1) as f32;
        let (view, proj) = SceneGpu::desktop_view_proj(eye, look, aspect, desktop_pov);

        if ui.state.open {
            ui.prepare_dash_frame();
        }

        upload_headers.clear();
        upload_prims.clear();
        if lens.visible {
            upload_headers.extend_from_slice(lens_headers);
            upload_prims.extend_from_slice(lens_prims);
        }

        // Same fixed board px as hit (`UI_CANVAS_*`); avoid drifting from ui.state.
        let cw = UI_CANVAS_W as f32;
        let ch = UI_CANVAS_H as f32;
        let fb_w = self.config.width as f32;
        let fb_h = self.config.height as f32;
        let mut dash_static_storage: Option<u32> = None;
        let mut dash_hud_storage: Option<u32> = None;
        let mut hud_help_storage: Option<u32> = None;
        let mut pending_surface_bake: Option<(
            crate::spatial_lens::GpuPanelHeader,
            crate::spatial_lens::SurfaceCacheKey,
        )> = None;

        // Dash and boards Tier2 atlases are separate (issue #316); begin boards at most once.
        // S24: caller already called `begin_boards_tier2_frame()` before packing the visible Spatial Lens.
        let mut boards_tier2_begun = lens.visible;
        if ui.state.open {
            let fit = crate::system_ui::dash_panel::desktop_dash_screen_fit(fb_w, fb_h, cw, ch);
            let fit_pw = (fit.pw as u32).max(1);
            let fit_ph = (fit.ph as u32).max(1);
            let static_key = ui.dash_pack_key(cw, ch, cw, ch);
            let surface_key = ui.dash_static_surface_key(cw, ch, fit_pw, fit_ph);
            let need_static_pack = !dash_pack.can_reuse_dash(static_key);
            let need_surface_bake = !self.spatial_lens.surface_cache_matches(surface_key);
            if need_static_pack {
                dash_pack.begin_dash_tier2_frame();
            }
            if need_static_pack || need_surface_bake {
                let (static_hdr, _) = ui.ensure_dash_static_screen(dash_pack, cw, ch);
                pending_surface_bake = Some((static_hdr, surface_key));
            }
            // Static layer composites from the 1:1 sRGB offscreen surface cache (1 quad;
            // clean frames skip static prim copy/upload/SDF shading — #574).
            dash_static_storage = Some(upload_headers.len() as u32);
            upload_headers.push(crate::spatial_lens::GpuPanelHeader {
                world_matrix: glam::Mat4::IDENTITY.to_cols_array_2d(),
                dimensions: [cw, ch, cw, ch],
                prim_start_index: 0,
                prim_count: 0,
                lod_level: 0,
                _pad: 0,
            });
            // Dynamic top-bar HUD overlay (clock / FPS / voice meter): tiny direct overlay
            // composited on top without invalidating the static surface cache (#574).
            if ui.dash_hud_ref().is_some() {
                let hud_panel_index = upload_headers.len() as u16;
                let hud_prim_start = upload_prims.len() as u32;
                let hud_prims = ui.ensure_dash_hud_screen(dash_pack, cw, ch, hud_panel_index);
                if !hud_prims.is_empty() {
                    dash_hud_storage = Some(upload_headers.len() as u32);
                    upload_headers.push(crate::spatial_lens::GpuPanelHeader {
                        world_matrix: glam::Mat4::IDENTITY.to_cols_array_2d(),
                        dimensions: [cw, ch, cw, ch],
                        prim_start_index: hud_prim_start,
                        prim_count: hud_prims.len() as u32,
                        lod_level: 0,
                        _pad: 0,
                    });
                    upload_prims.extend_from_slice(hud_prims);
                }
            }
        } else if let (Some(layout), Some((center, orient))) = (context_view, context_board) {
            dash_pack.begin_boards_tier2_frame();
            boards_tier2_begun = true;
            let (bw, bh) = context_radial::context_board_size(cw, ch);
            let panel_index = upload_headers.len() as u16;
            let prim_start = upload_prims.len() as u32;
            dash_pack.pack_board(
                layout,
                cw,
                ch,
                bw,
                bh,
                context_board_world_matrix(center, orient),
                panel_index,
                prim_start,
            );
            if let Some(h) = dash_pack.header.take() {
                upload_headers.push(h);
            }
            upload_prims.extend_from_slice(&dash_pack.prims);
        }

        // Transient in-world HUD overlays (Desktop 3D view only):
        // - Toast (Grab host reject / miss hint · #407)
        // - Idle controls hint (`[Esc] Menu` after 3s idle · #361)
        // Both are mutually exclusive with Dash (`ui.state.open`) and use dedicated
        // screen-space override slots so they never collide with each other.
        if !ui.state.open {
            if let Some(toast) = hud_toast {
                dash_hud_storage = push_screen_overlay_panel(
                    dash_pack,
                    toast,
                    cw,
                    ch,
                    upload_headers,
                    upload_prims,
                );
            }
            if let Some(help) = hud_help {
                hud_help_storage = push_screen_overlay_panel(
                    dash_pack,
                    help,
                    cw,
                    ch,
                    upload_headers,
                    upload_prims,
                );
            }
        }

        // Official default nameplates (x0152 Phase 2): world-space boards, Dash-independent.
        {
            let anchors = shared.remote_nameplate_anchors();
            // Face boards toward the render camera (TPS offset when s-700 ThirdPerson).
            let eye_pos = desktop_camera_position(eye.position(), look, desktop_pov);
            let _ = self.nameplate_cache.pack_from_shared(
                shared,
                dash_pack,
                &anchors,
                eye_pos,
                upload_headers,
                upload_prims,
                &mut boards_tier2_begun,
            );
        }

        let mut encoder =
            self.scene
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("desktop-encoder"),
                });

        // Once per frame (not inside draw_world — XR shares that path per-eye).
        self.scene.sync_epoch_gpu(&mut encoder);
        self.scene.apply_frame_material_light(frame_pair);
        self.scene.draw_world(
            &mut encoder,
            &frame_view,
            &self.depth_view,
            view,
            proj,
            wgpu::LoadOp::Clear(wgpu::Color {
                r: 0.05,
                g: 0.06,
                b: 0.09,
                a: 1.0,
            }),
            highlight_entity,
        );

        if let Some(mesh) = gizmo_mesh {
            if self.gizmo.prepare(&self.scene.device, mesh) {
                self.gizmo
                    .draw(&mut encoder, &frame_view, &self.depth_view, proj * view);
            }
        }

        if !upload_headers.is_empty() {
            let dash_dirty = dash_pack.tier2_dash.take_dirty();
            let boards_dirty = dash_pack.tier2_boards.take_dirty();
            self.spatial_lens.upload_tier2_dirty(
                &self.scene.queue,
                &dash_dirty,
                crate::spatial_lens::Tier2GpuSlot::Dash,
            );
            self.spatial_lens.upload_tier2_dirty(
                &self.scene.queue,
                &boards_dirty,
                crate::spatial_lens::Tier2GpuSlot::Boards,
            );
            let surface_cache_panel = if let Some((static_hdr, surface_key)) = pending_surface_bake
            {
                let baked = self.spatial_lens.ensure_surface_cache(
                    &self.scene.device,
                    &self.scene.queue,
                    &mut encoder,
                    &static_hdr,
                    dash_pack.cached_dash_prims(),
                    surface_key,
                );
                if baked {
                    dash_static_storage
                } else {
                    // Fallback to direct instanced rendering if offscreen baking failed (#574).
                    if let Some(static_idx) = dash_static_storage {
                        let fallback_prims = dash_pack.cached_dash_prims();
                        if !fallback_prims.is_empty() {
                            let prim_start = upload_prims.len() as u32;
                            let panel_idx = static_idx as u16;
                            upload_prims.extend(fallback_prims.iter().map(|p| {
                                let mut q = *p;
                                q.panel_and_kind =
                                    (q.panel_and_kind & !0xffff) | u32::from(panel_idx);
                                q
                            }));
                            if let Some(hdr) = upload_headers.get_mut(static_idx as usize) {
                                hdr.prim_start_index = prim_start;
                                hdr.prim_count = fallback_prims.len() as u32;
                            }
                        }
                    }
                    None
                }
            } else {
                dash_static_storage
            };
            self.spatial_lens.upload(
                &self.scene.device,
                &self.scene.queue,
                upload_headers,
                upload_prims,
            );
            let dash_vp = desktop_dash_view_proj(fb_w, fb_h, cw, ch);
            let mut screen_overrides = [(0u32, glam::Mat4::IDENTITY); 3];
            let mut override_len = 0usize;
            if let Some(idx) = dash_static_storage {
                screen_overrides[override_len] = (idx, dash_vp);
                override_len += 1;
            }
            if let Some(idx) = dash_hud_storage {
                screen_overrides[override_len] = (idx, dash_vp);
                override_len += 1;
            }
            if let Some(idx) = hud_help_storage {
                screen_overrides[override_len] = (idx, dash_vp);
                override_len += 1;
            }
            self.spatial_lens.draw_with_overrides(
                &mut encoder,
                &self.scene.queue,
                &frame_view,
                &self.depth_view,
                view,
                proj,
                &screen_overrides[..override_len],
                surface_cache_panel,
            );
        }

        if let Some(prepared) = laser_draw.and_then(|beam| self.laser.prepare(beam, LASER_RADIUS)) {
            self.laser.draw(
                &mut encoder,
                &frame_view,
                &self.depth_view,
                proj * view,
                prepared,
            );
        }

        self.scene.queue.submit(Some(encoder.finish()));
        frame.present();
        Ok(())
    }
}

struct App {
    mesh: CpuMesh,
    shared: Arc<SharedState>,
    window: Option<Arc<Window>>,
    gpu: Option<DesktopGpu>,
    ui: SystemUi,
    zenoh: Option<zenoh::Session>,
    role: DesktopRole,
    #[cfg(feature = "xr-emulator")]
    emu: Option<Arc<crate::surface::xr_emu::EmuShared>>,
    cursor: (f64, f64),
    primary_down: bool,
    keys_down: HashSet<KeyCode>,
    /// Latest `ModifiersChanged` (Ctrl/Cmd+A and shortcut gating · #362).
    modifiers: ModifiersState,
    /// Z-edge toggle: Intent speed ×½ after Shift sprint (s-694).
    half_speed: bool,
    /// F5-edge Desktop render POV (s-700). Grab / WASD stay first-person eye.
    desktop_pov: DesktopPov,
    /// True while cursor grab is active.
    look_captured: bool,
    /// Once raw device motion arrives, skip CursorMoved look (avoid double sensitivity).
    device_look_active: bool,
    /// CursorMoved Δ accumulated this frame; flushed only if DeviceEvent never arrives (#327).
    pending_cursor_look: (f64, f64),
    /// Ignore one CursorMoved after warping to window center.
    skip_cursor_warp: bool,
    last_cursor: Option<(f64, f64)>,
    /// 1×1 transparent cursor (WSL often ignores `set_cursor_visible(false)` alone).
    blank_cursor: Option<CustomCursor>,
    /// Desktop Grab hold (entity + look-local attach; cleared on release / dash).
    held_grab: Option<DesktopHeldGrab>,
    /// After host reject: block new Grab until the grab button is fully released.
    grab_needs_release: bool,
    /// RMB held (world Grab · s-695; LMB is look-capture / UI / Lens only).
    grab_down: bool,
    /// Resonite-style Context radial (x00ce); independent of Dash.
    context_radial: ContextRadialState,
    context_view: AdaptedLayout,
    /// Frozen world board while Context is open (same contract as XR).
    context_board: Option<(glam::Vec3, glam::Quat)>,
    /// Last board-UV from Inside/Edge (scratch; SoT is `context_radial.pointer`).
    context_pointer: (f32, f32),
    /// Consecutive Redraw frames with board-ray Miss (leave-close · x00f8 S3).
    context_leave_miss: u32,
    /// Scratch pack for Dash / Context → SpatialLensGpu.
    dash_pack: DashPanelPack,
    /// Merged Lens + Dash/Context headers for one upload.
    ui_upload_headers: Vec<crate::spatial_lens::GpuPanelHeader>,
    ui_upload_prims: Vec<crate::spatial_lens::GpuUiPrim>,
    /// Rate-limit "grab miss" logs.
    last_grab_miss_log: Option<std::time::Instant>,
    /// Throttle Grab Shift+wheel Scale scrub puts (same floor as Gizmo · s-696).
    last_grab_scale_scrub: Option<std::time::Instant>,
    /// Transient in-world HUD toast (Grab host reject / miss hint · #407).
    hud_toast: hud_toast::HudToastState,
    /// Desktop 3D idle controls hint HUD (`[Esc] Menu` after 3s idle · #361).
    hud_help: hud_help::HudHelpState,
    /// In-flight Auth HTTP (+ join) worker: `(auth_work_epoch, rx)` (x002e / x007c).
    auth_job: Option<(u64, Receiver<AuthJobOutcome>)>,
    /// Waiting-shell host-session poll (x0080); off UI thread so ureq never blocks paint.
    waiting_session_job: Option<Receiver<WaitingSessionSnapshot>>,
    /// Last observed Desktop input ownership (READY / vr_active edges).
    last_owns_input: bool,
    /// Last applied [`SharedState::pending_mesh_epoch`] (x007d remount).
    mesh_epoch: u64,
    /// After Join/Host ticket OK: show "Binding room bus…" for one paint, then bind.
    pending_room_bind: Option<PendingRoomBind>,
    /// Set after "Binding…" has been drawn once; [`Self::poll_pending_room_bind`] then runs bind.
    room_bind_progress_painted: bool,
    /// Last `set_ime_allowed` value (avoid redundant winit calls · x00fa).
    ime_allowed_latched: bool,
    /// `Ime::Commit` → KeyEvent echo suppress (Commit-only note · x00fa).
    ime_suppress_key_text: Option<(String, std::time::Instant)>,
    /// Device-agnostic Personal Spatial Lens controller (S10 · shared API with OpenXR).
    /// Toggle with `I` or Context Radial `Inspector`; activate row with `F`.
    lens: SpatialLensController,
    /// Whether the 3D Gizmo cached in `lens.gizmo` should be drawn this frame (S14).
    gizmo_mesh_visible: bool,
    /// Optional frame pacing interval from `ALCHEMY_MAX_FPS` (default `None` = Poll · #574).
    frame_interval: Option<std::time::Duration>,
    /// Next scheduled redraw deadline when `frame_interval` is active.
    next_redraw_at: Option<std::time::Instant>,
}

impl App {
    fn owns_input(&self) -> bool {
        self.role.owns_input(&self.shared.presentation)
    }

    fn window_title(&self) -> &'static str {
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
    fn emu_presenting(&self) -> bool {
        self.emu.is_some()
            && self.shared.presentation.xr_session_started()
            && self.shared.presentation.vr_active()
    }

    #[cfg(feature = "xr-emulator")]
    fn forward_emu_input(&self) -> bool {
        let Some(emu) = self.emu.as_ref() else {
            return false;
        };
        // Script playback owns input (x0122); F8 / F9 still handled above this path.
        !self.owns_input() && !emu.script_active.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn refresh_window_title(&self) {
        if let Some(window) = self.window.as_ref() {
            window.set_title(self.window_title());
        }
    }

    fn sync_hotswitch_ui(&mut self) {
        let view_changed =
            hotswitch_flow::sync_hotswitch_ui_state(&mut self.ui, &self.shared, self.role);
        // Title depends on live|started|vr, not only owns_input — refresh with UI sync.
        self.refresh_window_title();
        if view_changed && self.ui.state.open {
            self.ui.rebuild();
        }
    }

    fn is_grab_rotate_mode(&self) -> bool {
        self.held_grab.is_some()
            && self.keys_down.contains(&KeyCode::KeyE)
            && self.look_captured
            && !self.ui.state.open
            && !self.context_radial.open
    }

    fn apply_look_delta(&mut self, dx: f64, dy: f64) {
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

    fn sync_context_radial_items(&mut self) {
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

    fn sync_context_canvas_size(&mut self) {
        self.context_radial.canvas_w = UI_CANVAS_W as f32;
        self.context_radial.canvas_h = UI_CANVAS_H as f32;
    }

    fn freeze_desktop_context_board(&mut self) {
        let (eye, look) = self.eye_and_look();
        let aim_pos = eye.position();
        let aim_orient = desktop_look_orient(look);
        // XR passes (aim_orient, head_orient) separately; Desktop has one look so
        // aim == face (both args are `aim_orient`). Board faces the same yaw/pitch.
        let (c, o) = freeze_context_board(aim_pos, aim_orient, aim_orient);
        self.context_board = Some((c, o));
    }

    fn toggle_context_radial(&mut self) {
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

    fn close_context_radial(&mut self) {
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
    fn tick_context_radial(&mut self, count_leave: bool) -> Option<UiAction> {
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
    fn handle_context_create_entity(&mut self) {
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
    fn handle_context_undo_redo(&mut self, is_undo: bool) {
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
    fn handle_context_duplicate(&mut self, entity_id: u32) {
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
    fn context_aim_ray(&self) -> Option<Ray> {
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
    fn classify_context_aim(&self) -> Option<ContextBoardRayHit> {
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
    fn dash_pointer_from_cursor(&self) -> Option<(f32, f32)> {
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

    fn ime_commit_echo_window() -> std::time::Duration {
        std::time::Duration::from_millis(100)
    }

    /// True when KeyEvent::text echoes a recent `Ime::Commit` (Commit→KeyEvent only).
    ///
    /// Note is **Commit-only** — never record on KeyEvent accept (would drop `"book"`'s
    /// second `o` / repeated chars as false self-duplicates).
    fn take_ime_commit_echo(&mut self, text: &str) -> bool {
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

    fn note_ime_commit_echo(&mut self, text: &str) {
        self.ime_suppress_key_text = Some((text.to_string(), std::time::Instant::now()));
    }

    /// Context Save with status on the ring (fail keeps open · x00ce review).
    fn handle_context_save(&mut self, entity_id: u32) {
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
    fn on_input_ownership_edge(&mut self) {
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
    fn poll_presentation_requests(&mut self) {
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
    fn poll_presentation_auth_requests(&mut self) {
        hotswitch_flow::poll_presentation_auth_requests(
            &mut self.ui,
            &self.shared,
            &mut self.zenoh,
            &mut self.auth_job,
        );
    }

    fn toggle_hotswitch_manual(&mut self) {
        if hotswitch_flow::toggle_hotswitch_manual(self.role, &self.shared) {
            self.on_input_ownership_edge();
        }
    }

    /// x0068: Token refresh installed new mTLS PEMs → reopen Zenoh while joined.
    fn poll_mtls_reopen(&mut self) {
        session_flow::poll_mtls_reopen(&self.shared, &mut self.zenoh);
    }

    /// XR Inventory ops queued on SharedState (x007f). Desktop owns HTTP/Zenoh.
    fn drain_inventory_peer_actions(&mut self, event_loop: &ActiveEventLoop) {
        let pending_undo = self
            .shared
            .undo_requests
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for kind in pending_undo {
            let is_undo = matches!(kind, crate::spatial_lens::undo_stack::UndoFlightKind::Undo);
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
    fn drain_worlds_peer_actions(&mut self, event_loop: &ActiveEventLoop) {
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
    fn poll_auth_job(&mut self) {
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

    fn apply_hidden_cursor(&self, window: &Window) {
        window.set_cursor_visible(false);
        if let Some(blank) = self.blank_cursor.as_ref() {
            window.set_cursor(Cursor::Custom(blank.clone()));
        }
    }

    fn apply_default_cursor(&self, window: &Window) {
        window.set_cursor(Cursor::Icon(winit::window::CursorIcon::Default));
        window.set_cursor_visible(true);
    }

    /// After look grab ends/fails: keep OS cursor hidden while Context is open.
    fn apply_cursor_after_look_release(&self, window: &Window) {
        if self.context_radial.open {
            self.apply_hidden_cursor(window);
        } else {
            self.apply_default_cursor(window);
        }
    }

    fn warp_cursor_center(&mut self, mark_skip: bool) {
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
    fn release_look_for_dash(&mut self) {
        self.set_look_capture(false);
        self.clear_grab_attach(true);
        self.grab_down = false;
        self.ui.clear_pointer();
    }

    /// Re-assert hide + soft-confine. WSL Confined often reports Ok but still leaks.
    fn maintain_look_capture(&mut self) {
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

    fn set_look_capture(&mut self, capture: bool) {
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

    fn grab_button_held(&self) -> bool {
        desktop_world_grab_button_held(
            self.grab_down,
            self.lens.is_visible() && self.lens.gizmo.captures_pointer(),
        )
    }

    /// Returns `(highlight_entity, world_hit_distance)` in a single grabbable-box pass.
    fn aim_highlight_and_hit(&self) -> (Option<u32>, Option<f32>) {
        if let Some(g) = self.held_grab {
            return (Some(g.entity_id), None);
        }
        if !self.look_captured || self.ui.state.open {
            return (None, None);
        }
        let (eye, look) = self.eye_and_look();
        let ray = desktop_look_ray(eye, look);
        let (boxes, defs) = self.grabbable_boxes();
        match pick_grabbable_desktop(ray, &boxes, &defs.half_extents) {
            Some(hit) => (Some(hit.entity_id), Some(hit.t)),
            None => (None, None),
        }
    }

    /// Computes the Desktop 3D laser beam + tip cursor when `show_lasers_in_desktop_mode` is on (#556).
    fn desktop_laser_draw(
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

    fn on_cursor_moved_look(&mut self, x: f64, y: f64) {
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
    fn flush_pending_cursor_look(&mut self) {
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

    fn eye_and_look(&self) -> (EntityPose, CameraLook) {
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

    fn grabbable_boxes(
        &self,
    ) -> (
        Vec<(u32, EntityPose)>,
        std::sync::Arc<crate::scene::BoxDefs>,
    ) {
        // Display TRS (epoch α twin) so OBB matches mesh/box draw (x0091).
        self.shared.grabbable_display_poses()
    }

    fn clear_grab_attach(&mut self, commit_release: bool) {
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
    fn apply_user_scale_scroll(&mut self, scroll_steps: f32) {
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
    fn apply_held_grab_scale_scroll(&mut self, scroll_steps: f32) {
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
        let min = std::time::Duration::from_millis(crate::gizmo::GIZMO_SCRUB_PUT_MIN_MS);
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
    fn commit_grab_release_scale(&mut self, held: &DesktopHeldGrab) {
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
    fn toggle_spatial_lens(&mut self) {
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
    fn tick_spatial_lens(&mut self, frame: &FrameViewPair) {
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
    fn dispatch_spatial_lens_command(&mut self, cmd: SpatialLensCommand) {
        match cmd {
            SpatialLensCommand::Action(action) => self.dispatch_inspector_action(action),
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
                                > f64::from(crate::gizmo::GIZMO_SCALE_COMMIT_EPS)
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
    fn dispatch_inspector_action(&mut self, action: InspectorAction) {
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
                // s-719 procedural Box: always Empty seed (size/grab from components).
                let (half_extent, flags, primitive_kind) = if attach_procedural_box {
                    (0.0_f32, 0u32, alchemy_protocol::primitive_kind::EMPTY)
                } else if primitive_kind == alchemy_protocol::primitive_kind::EMPTY {
                    (0.0_f32, 0u32, primitive_kind)
                } else {
                    (
                        0.25_f32,
                        alchemy_protocol::SCENE_FLAG_GRABBABLE,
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
                // Register Commit hooks before Zenoh put (parent-reparent / +L / s-719 Box).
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
    fn activate_spatial_lens_binding(&mut self) {
        let frame = FrameViewPair::new(
            self.shared.epoch.display_frame_snapshot(),
            self.shared.scene_store.load(),
        );
        if let Some(eid) = self.lens.select_hovered_binding(&self.shared, &frame) {
            log::info!("spatial_lens select entity={eid}");
        }
    }
}

/// Dash chrome needs a free OS cursor; look-capture must not stick after
/// programmatic `open = true` (Host lost, enter modal, …) — #364.
fn dash_requires_look_release(dash_open: bool, look_captured: bool) -> bool {
    dash_open && look_captured
}

/// Esc → Dash toggle edge. Ignore key-repeat and winit focus synthetics (#446).
///
/// On X11/Windows, releasing look-capture when Esc opens Dash can churn focus;
/// winit then synthesizes Pressed for keys still held (`is_synthetic`), which
/// would toggle the Dash closed on the same physical Esc.
fn escape_toggles_dash(pressed: bool, repeat: bool, is_synthetic: bool) -> bool {
    pressed && !repeat && !is_synthetic
}

/// Ctrl/Cmd chords (without Alt) are shortcuts; AltGr = Ctrl+Alt keeps text (#362).
///
/// Checks both `ModifiersChanged` and `keys_down` so X11/Xvfb synthetic chords
/// (e.g. `xdotool key ctrl+a`) still fire when `ModifiersChanged` lags or is omitted.
fn is_shortcut_chord(modifiers: ModifiersState, keys_down: &HashSet<KeyCode>) -> bool {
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
pub(crate) fn desktop_grab_may_start(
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
pub(crate) fn desktop_world_grab_button_held(rmb_down: bool, gizmo_captures: bool) -> bool {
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
    fn update_grab_hold(&mut self) {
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
                if let Some(hit) = pick_grabbable_desktop(ray, &boxes, &defs.half_extents) {
                    // Same `boxes` as pick — missing id is a logic bug; do not invent origin attach.
                    let Some((_, display)) =
                        boxes.iter().find(|(id, _)| *id == hit.entity_id).copied()
                    else {
                        log::warn!(
                            "desktop grab: pick entity={} missing from display pose list",
                            hit.entity_id
                        );
                        return;
                    };
                    // Camera-local attach so later look maps into world aim (#307).
                    // Host still uses aim + frozen offset; begin aim ≈ display → offset ≈ 0.
                    let local = desktop_grab_local_offset(eye, look, display);
                    let rot =
                        sanitize_desktop_grab_rot([display.qx, display.qy, display.qz, display.qw]);
                    let pred = crate::owned_prediction::PredictionPose::xyz_quat(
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

    fn rebuild_intent(&mut self) {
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
            crate::owned_prediction::PredictionPose::xyz_quat(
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
fn desktop_grab_local_offset(eye: EntityPose, look: CameraLook, display: EntityPose) -> [f32; 3] {
    let world = glam::Vec3::new(display.x - eye.x, display.y - eye.y, display.z - eye.z);
    let local = desktop_look_orient(look).inverse() * world;
    [local.x, local.y, local.z]
}

/// World-space Grab aim from eye + camera-local attach (#307). Host hold = aim + offset.
fn desktop_grab_world_aim(eye: EntityPose, look: CameraLook, local: [f32; 3]) -> [f32; 3] {
    let world = desktop_look_orient(look) * glam::Vec3::from_array(local);
    [eye.x + world.x, eye.y + world.y, eye.z + world.z]
}

/// Scales camera-local Grab offset exponentially on mouse wheel scroll (#562).
/// Negative scroll (`< 0`) pulls closer; positive scroll (`> 0`) pushes farther.
fn adjust_desktop_grab_local_distance(local: [f32; 3], scroll_steps: f32) -> [f32; 3] {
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
fn grab_release_scale_commit_entries(
    start_scale: [f64; 3],
    current_scale: [f32; 3],
) -> Vec<(u32, f64, f64)> {
    use crate::gizmo::GIZMO_SCALE_COMMIT_EPS;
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
/// Positive scroll grows; negative shrinks. Clamped to [`crate::gizmo::GIZMO_SCALE_MIN`]
/// .. [`crate::gizmo::GIZMO_SCALE_MAX`] (same floor as XR empty-hand self Scale · s-698).
fn adjust_desktop_user_scale_uniform(uniform: f32, scroll_steps: f32) -> f32 {
    use crate::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
    if !uniform.is_finite() || uniform <= 0.0 || !scroll_steps.is_finite() || scroll_steps == 0.0 {
        return uniform.clamp(GIZMO_SCALE_MIN, GIZMO_SCALE_MAX);
    }
    let steps_clamped = scroll_steps.clamp(-20.0, 20.0);
    let mul = (steps_clamped * DESKTOP_USER_SCALE_SCROLL_LOG_STEP).exp();
    (uniform * mul).clamp(GIZMO_SCALE_MIN, GIZMO_SCALE_MAX)
}

/// Uniform Scale adjust on Shift+wheel while Grabbing (s-696).
///
/// Positive scroll grows; negative shrinks. Clamped to [`crate::gizmo::GIZMO_SCALE_MIN`]
/// .. [`crate::gizmo::GIZMO_SCALE_MAX`] (same as 3D Gizmo / host edit).
fn adjust_desktop_grab_uniform_scale(scale: [f32; 3], scroll_steps: f32) -> [f32; 3] {
    use crate::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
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

struct DesktopLaserInput {
    show_in_desktop: bool,
    owns_input: bool,
    dash_open: bool,
    look_captured: bool,
    spatial_lens_visible: bool,
    context_open: bool,
    context_hover: bool,
    context_board: Option<(glam::Vec3, glam::Quat)>,
    context_ray: Option<Ray>,
    held_aim: Option<glam::Vec3>,
    /// `(smoothed_dir, hit_t, cursor_kind)` for Desktop Personal Lens.
    /// Desktop Lens uses `pick_panel`'s `t` directly (magnetic UV bending is XR-only).
    spatial_lens_hit: Option<(glam::Vec3, f32, LaserCursorKind)>,
    world_hit_t: Option<f32>,
    world_hit_peer_locked: bool,
    look_ray: Ray,
}

/// Pure resolver for Desktop `show_lasers_in_desktop_mode` gating, target priority, and cursor (#556).
///
/// Priority: Context Radial > Held Grab (matches XR tip lock) > Spatial Lens > World Hit > Open Air.
fn resolve_desktop_laser_draw(input: DesktopLaserInput) -> Option<LaserBeamDraw> {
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
fn build_desktop_laser_draw(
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
fn sanitize_desktop_grab_rot(rot: [f32; 4]) -> [f32; 4] {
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
fn apply_desktop_grab_mouse_rotate(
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
                crate::laser_prefs::flush_blocking();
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
                    self.ui.on_ime_commit(&text);
                    self.shared.ime_bridge.clear_snapshot();
                    self.ui.push_dash_logic(&self.shared);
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
                            use crate::voice_control::TalkMode;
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
                                        self.lens.on_text_input(text);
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
                                        self.lens.on_text_input(text);
                                    }
                                }
                            }
                        }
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
                                self.lens.state.gizmo_mode = crate::gizmo::GizmoMode::Translate;
                            }
                            KeyCode::Digit2 => {
                                self.lens.state.gizmo_mode = crate::gizmo::GizmoMode::Rotate;
                            }
                            KeyCode::Digit3 => {
                                self.lens.state.gizmo_mode = crate::gizmo::GizmoMode::Scale;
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
            crate::laser_prefs::flush_blocking();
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
    fn apply_pending_world_mesh(&mut self) {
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
    fn poll_pending_room_bind(&mut self) {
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

fn handle_ui_action(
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
            operator_prefs::update_prefs(|prefs| {
                prefs.server_operator = server_operator;
            });
            log::info!("server operator prefs → {server_operator}");
        }
        UiAction::DesktopHudHelpChanged => {
            let show_desktop_hud_help = ui.state.show_desktop_hud_help;
            operator_prefs::update_prefs(|prefs| {
                prefs.show_desktop_hud_help = show_desktop_hud_help;
            });
            log::info!("desktop hud help prefs → {show_desktop_hud_help}");
        }
        UiAction::LaserConfigChanged => {
            crate::laser_prefs::save(&ui.state.laser);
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
            crate::laser_prefs::flush_blocking();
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

/// Parse optional `ALCHEMY_MAX_FPS` env value into a per-frame pacing interval (#574).
///
/// Unset, empty, `0`, or non-numeric returns `None` (default uncapped `ControlFlow::Poll`).
fn parse_max_fps_interval(raw: Option<&str>) -> Option<std::time::Duration> {
    let fps: u32 = raw?.trim().parse().ok()?;
    if fps == 0 {
        return None;
    }
    let clamped = fps.min(1000);
    Some(std::time::Duration::from_nanos(
        1_000_000_000 / u64::from(clamped),
    ))
}

pub fn run(
    mesh: CpuMesh,
    shared: Arc<SharedState>,
    zenoh: Option<zenoh::Session>,
    role: DesktopRole,
    #[cfg(feature = "xr-emulator")] emu: Option<Arc<crate::surface::xr_emu::EmuShared>>,
) -> Result<()> {
    // Dev target/: build missing sibling host-server off the UI/Auth path (#433).
    host_supervisor::spawn_warm_dev_host_bin();
    let frame_interval = parse_max_fps_interval(std::env::var("ALCHEMY_MAX_FPS").ok().as_deref());
    if let Some(iv) = frame_interval {
        log::info!(
            "desktop frame pacing enabled: ALCHEMY_MAX_FPS (~{:.1} ms/frame)",
            iv.as_secs_f64() * 1000.0
        );
    }
    let event_loop = EventLoop::new()?;
    if let Some(iv) = frame_interval {
        event_loop.set_control_flow(ControlFlow::WaitUntil(std::time::Instant::now() + iv));
    } else {
        event_loop.set_control_flow(ControlFlow::Poll);
    }
    let mut ui = SystemUi::new();
    ui.state.room.home_room_id = shared.get_room_id().to_string();
    let prefs = operator_prefs::load();
    ui.state.connection.operator = prefs.operator;
    ui.state.connection.custom_host = prefs.custom_host.clone();
    // Restore Advanced individual mode only for Custom; otherwise re-expand from host.
    ui.state.connection.custom_endpoints_manual =
        prefs.custom_endpoints_manual && prefs.operator == operator_prefs::OperatorKind::Custom;
    if ui.state.connection.custom_endpoints_manual {
        ui.state.set_custom_endpoints(&prefs.endpoints());
    } else {
        ui.state.refresh_custom_endpoints_from_host();
    }
    ui.state.server_operator = prefs.server_operator;
    ui.state.show_desktop_hud_help = prefs.show_desktop_hud_help;
    ui.state.connection.connection_profiles = prefs.recent_profiles();
    let laser_cfg = crate::laser_prefs::load();
    ui.state.laser = laser_cfg;
    ui.state.hotswitch_available = role == DesktopRole::Companion;
    ui.state.hotswitch_auto = shared
        .presentation
        .hotswitch_auto
        .load(std::sync::atomic::Ordering::SeqCst);
    ui.state.hotswitch_suppressed = shared
        .presentation
        .auto_suppressed
        .load(std::sync::atomic::Ordering::SeqCst);
    ui.state.refresh_hotswitch_label();
    let (joined, authenticated, username) = shared
        .auth
        .lock()
        .ok()
        .map(|g| (g.is_joined(), g.is_authenticated(), g.username.clone()))
        .unwrap_or((false, false, None));
    // x0148: tier from the restored token (fail-closed → minor when none).
    session_flow::sync_viewer_age_tier(&mut ui, &shared);
    // Boot never auto-joins; `joined` is defensive only (should be false at surface start).
    if joined {
        ui.state.connection.home_logged_in_as = username;
        ui.state.connection.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.room.worlds_in_room = true;
        ui.state.connection.home_status = "In room - use Session for Leave / Host Rescue".into();
        ui.state.room.worlds_status = "In room - Leave or Host Rescue from Session".into();
    } else {
        ui.state.open = true;
        ui.state.tab = DashTab::Home;
        if authenticated {
            ui.state.connection.home_logged_in_as = username;
            ui.state.connection.shell = OnboardingShell::MainHub;
            ui.state.main_hub_tab = crate::system_ui::MainHubTab::Participation;
            // ASCII hyphen (not em-dash) so this label stays on Tier1 MSDF until i18n lands.
            ui.state.connection.home_status = "Signed in - join a public session".into();
        } else if !prefs.operator_chosen {
            ui.state.connection.shell = OnboardingShell::Step1Operator;
            ui.state.connection.home_status = "Choose where to connect".into();
        } else {
            ui.state.connection.shell = OnboardingShell::Step2Auth;
            ui.state.connection.home_status = "Sign in to continue".into();
        }
    }
    // x0048: sticky asset failure → Home status (not Coin fixture).
    if shared.overlay_asset_home_status(&mut ui.state.connection.home_status) {
        ui.state.open = true;
        ui.state.tab = DashTab::Home;
        if ui.state.connection.shell == OnboardingShell::MainHub {
            ui.state.connection.shell = OnboardingShell::Dash;
        }
    }
    // Seed SharedState so XR can pull the same logical shell before first redraw.
    ui.mark_dash_logic_dirty();
    ui.push_dash_logic(&shared);
    let last_owns_input = role.owns_input(&shared.presentation);
    let boot_catalog = ui.state.connection.shell == OnboardingShell::MainHub
        && ui.state.connection.home_logged_in_as.is_some()
        && !joined;
    let mut app = App {
        mesh,
        shared,
        window: None,
        gpu: None,
        ui,
        zenoh,
        role,
        #[cfg(feature = "xr-emulator")]
        emu,
        cursor: (0.0, 0.0),
        primary_down: false,
        keys_down: HashSet::new(),
        modifiers: ModifiersState::default(),
        half_speed: false,
        desktop_pov: DesktopPov::FirstPerson,
        look_captured: false,
        device_look_active: false,
        pending_cursor_look: (0.0, 0.0),
        skip_cursor_warp: false,
        last_cursor: None,
        blank_cursor: None,
        held_grab: None,
        grab_needs_release: false,
        grab_down: false,
        context_radial: ContextRadialState::default(),
        context_view: AdaptedLayout::default(),
        context_board: None,
        context_pointer: (480.0, 270.0),
        context_leave_miss: 0,
        dash_pack: DashPanelPack::default(),
        ui_upload_headers: Vec::new(),
        ui_upload_prims: Vec::new(),
        last_grab_miss_log: None,
        last_grab_scale_scrub: None,
        hud_toast: hud_toast::HudToastState::default(),
        hud_help: hud_help::HudHelpState::default(),
        auth_job: None,
        waiting_session_job: None,
        last_owns_input,
        mesh_epoch: 0,
        pending_room_bind: None,
        room_bind_progress_painted: false,
        ime_allowed_latched: false,
        ime_suppress_key_text: None,
        lens: SpatialLensController::new(),
        gizmo_mesh_visible: false,
        frame_interval,
        next_redraw_at: None,
    };
    // silent / remember-me MainHub entry — same catalog load as LoginOk / RegisterOk.
    if boot_catalog {
        session_flow::start_worlds_catalog_refresh(&mut app.ui, &app.shared, &mut app.auth_job);
    }
    event_loop.run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dash_open_with_look_capture_requires_release() {
        assert!(dash_requires_look_release(true, true));
        assert!(!dash_requires_look_release(true, false));
        assert!(!dash_requires_look_release(false, true));
        assert!(!dash_requires_look_release(false, false));
    }

    #[test]
    fn escape_dash_toggle_ignores_repeat_and_focus_synthetic() {
        assert!(escape_toggles_dash(true, false, false));
        assert!(!escape_toggles_dash(true, true, false));
        assert!(!escape_toggles_dash(true, false, true));
        assert!(!escape_toggles_dash(false, false, false));
    }

    #[test]
    fn shortcut_chord_handles_modifiers_and_keys_down() {
        let empty = HashSet::new();
        assert!(!is_shortcut_chord(ModifiersState::empty(), &empty));
        assert!(is_shortcut_chord(ModifiersState::CONTROL, &empty));
        assert!(is_shortcut_chord(ModifiersState::SUPER, &empty));
        // AltGr (Ctrl+Alt) must keep text input rather than triggering shortcuts (#362).
        assert!(!is_shortcut_chord(
            ModifiersState::CONTROL | ModifiersState::ALT,
            &empty
        ));

        // Synthetic X11/Xvfb chords may omit ModifiersChanged while ControlLeft is down (#362).
        let mut ctrl_key = HashSet::new();
        ctrl_key.insert(KeyCode::ControlLeft);
        assert!(is_shortcut_chord(ModifiersState::empty(), &ctrl_key));

        ctrl_key.insert(KeyCode::AltRight);
        assert!(!is_shortcut_chord(ModifiersState::empty(), &ctrl_key));
    }

    #[test]
    fn desktop_grab_may_start_blocks_until_release() {
        let mut needs = false;
        assert!(desktop_grab_may_start(&mut needs, true, false));
        assert!(!desktop_grab_may_start(&mut needs, true, true));
        assert!(needs);
        assert!(!desktop_grab_may_start(&mut needs, true, false));
        assert!(!desktop_grab_may_start(&mut needs, false, false));
        assert!(!needs);
        assert!(desktop_grab_may_start(&mut needs, true, false));
    }

    #[test]
    fn desktop_world_grab_is_rmb_only() {
        // s-695: LMB must never open world Grab; only RMB (unless a gizmo captures).
        assert!(!desktop_world_grab_button_held(false, false));
        assert!(desktop_world_grab_button_held(true, false));
        assert!(
            !desktop_world_grab_button_held(true, true),
            "gizmo capture must suppress RMB Grab"
        );
    }

    #[test]
    fn mouse_look_yaw_pitch_and_clamp() {
        let look = CameraLook {
            yaw: 0.0,
            pitch: 0.0,
        };
        // Mouse right → +yaw; mouse up (negative dy) → +pitch.
        let next = look.apply_mouse_delta(100.0, -50.0, 0.01, PITCH_LIMIT);
        assert!((next.yaw - 1.0).abs() < 1e-5);
        assert!((next.pitch - 0.5).abs() < 1e-5);

        let high = CameraLook {
            yaw: 0.0,
            pitch: 1.5,
        }
        .apply_mouse_delta(0.0, -1000.0, 0.01, PITCH_LIMIT);
        assert!((high.pitch - PITCH_LIMIT).abs() < 1e-5);
    }

    #[test]
    fn desktop_grab_aim_follows_look_and_eye() {
        let eye = EntityPose {
            x: 0.0,
            y: 1.6,
            z: 0.0,
            ..Default::default()
        };
        let display = EntityPose {
            x: 0.0,
            y: 0.25,
            z: -2.5,
            ..Default::default()
        };
        let look0 = CameraLook {
            yaw: 0.0,
            pitch: -0.5,
        };
        let local = desktop_grab_local_offset(eye, look0, display);
        let aim0 = desktop_grab_world_aim(eye, look0, local);
        assert!((aim0[0] - display.x).abs() < 1e-5);
        assert!((aim0[1] - display.y).abs() < 1e-5);
        assert!((aim0[2] - display.z).abs() < 1e-5);

        // Gaze-only yaw: eye fixed, aim must leave the grab-begin world point.
        let look_yaw = CameraLook {
            yaw: std::f32::consts::FRAC_PI_2,
            pitch: look0.pitch,
        };
        let aim_yaw = desktop_grab_world_aim(eye, look_yaw, local);
        let yaw_moved = (aim_yaw[0] - aim0[0]).hypot(aim_yaw[2] - aim0[2]);
        assert!(
            yaw_moved > 1.0,
            "look-only yaw should swing held aim; moved={yaw_moved}"
        );

        // Gaze-only pitch: aim leaves begin point; distance from eye preserved.
        let look_pitch = CameraLook {
            yaw: look0.yaw,
            pitch: 0.4,
        };
        let aim_pitch = desktop_grab_world_aim(eye, look_pitch, local);
        let pitch_moved = (aim_pitch[0] - aim0[0])
            .hypot(aim_pitch[1] - aim0[1])
            .hypot(aim_pitch[2] - aim0[2]);
        assert!(
            pitch_moved > 0.5,
            "look-only pitch should move held aim; moved={pitch_moved}"
        );

        let dist = |aim: [f32; 3]| (aim[0] - eye.x).hypot(aim[1] - eye.y).hypot(aim[2] - eye.z);
        let d0 = dist(aim0);
        assert!((d0 - dist(aim_yaw)).abs() < 1e-4);
        assert!((d0 - dist(aim_pitch)).abs() < 1e-4);

        // Restoring look0 returns aim to display.
        let aim_back = desktop_grab_world_aim(eye, look0, local);
        assert!((aim_back[0] - display.x).abs() < 1e-5);
        assert!((aim_back[1] - display.y).abs() < 1e-5);
        assert!((aim_back[2] - display.z).abs() < 1e-5);

        // Eye translation with fixed look: aim translates by the same delta.
        let eye2 = EntityPose {
            x: eye.x + 3.0,
            y: eye.y,
            z: eye.z - 1.0,
            ..eye
        };
        let aim_eye = desktop_grab_world_aim(eye2, look0, local);
        assert!((aim_eye[0] - (aim0[0] + 3.0)).abs() < 1e-5);
        assert!((aim_eye[1] - aim0[1]).abs() < 1e-5);
        assert!((aim_eye[2] - (aim0[2] - 1.0)).abs() < 1e-5);
    }

    #[test]
    fn desktop_grab_wheel_scroll_pulls_on_negative_and_pushes_on_positive() {
        let start = [0.0, 0.0, -100.0];
        let closer = adjust_desktop_grab_local_distance(start, -1.0);
        assert!(closer[2] > -100.0 && closer[2] < 0.0, "closer={closer:?}");
        // Positive scroll pushes back out symmetrically.
        let back = adjust_desktop_grab_local_distance(closer, 1.0);
        assert!((back[2] - start[2]).abs() < 1e-3, "back={back:?}");

        let farther = adjust_desktop_grab_local_distance(start, 2.0);
        assert!(farther[2] < -100.0, "farther={farther:?}");

        // Clamps to DESKTOP_MIN_GRAB_DISTANCE and MAX_HIT_DISTANCE.
        let min_clamped = adjust_desktop_grab_local_distance([0.0, 0.0, -0.3], -100.0);
        assert!(
            (glam::Vec3::from_array(min_clamped).length() - DESKTOP_MIN_GRAB_DISTANCE).abs() < 1e-4
        );
        let max_clamped = adjust_desktop_grab_local_distance([0.0, 0.0, -9000.0], 100.0);
        assert!((glam::Vec3::from_array(max_clamped).length() - MAX_HIT_DISTANCE).abs() < 1e-2);

        // Non-finite scroll leaves offset unchanged.
        assert_eq!(adjust_desktop_grab_local_distance(start, f32::NAN), start);
    }

    #[test]
    fn desktop_wheel_mode_self_scale_requires_context_scale_on() {
        // Context Scale OFF: Ctrl never selects SelfScale (falls to Distance / Shift→Scale).
        assert_eq!(
            desktop_wheel_mode(false, false, false),
            DesktopWheelMode::Distance
        );
        assert_eq!(
            desktop_wheel_mode(true, false, false),
            DesktopWheelMode::Scale
        );
        assert_eq!(
            desktop_wheel_mode(false, true, false),
            DesktopWheelMode::Distance
        );
        assert_eq!(
            desktop_wheel_mode(true, true, false),
            DesktopWheelMode::Scale
        );

        // Context Scale ON: Ctrl wins over Shift so self-scale does not collide with item Scale.
        assert_eq!(
            desktop_wheel_mode(false, false, true),
            DesktopWheelMode::Distance
        );
        assert_eq!(
            desktop_wheel_mode(true, false, true),
            DesktopWheelMode::Scale
        );
        assert_eq!(
            desktop_wheel_mode(true, true, true),
            DesktopWheelMode::SelfScale
        );
        assert_eq!(
            desktop_wheel_mode(false, true, true),
            DesktopWheelMode::SelfScale
        );
    }

    #[test]
    fn desktop_ctrl_scroll_user_scale_grows_shrinks_and_clamps() {
        use crate::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};

        let grown = adjust_desktop_user_scale_uniform(1.0, 1.0);
        assert!(grown > 1.0 && grown < 2.0, "grown={grown}");
        let back = adjust_desktop_user_scale_uniform(grown, -1.0);
        assert!((back - 1.0).abs() < 1e-4, "back={back}");

        let shrunk = adjust_desktop_user_scale_uniform(1.0, -2.0);
        assert!(shrunk < 1.0 && shrunk > 0.0, "shrunk={shrunk}");

        assert!((adjust_desktop_user_scale_uniform(90.0, 100.0) - GIZMO_SCALE_MAX).abs() < 1e-4);
        assert!((adjust_desktop_user_scale_uniform(0.02, -100.0) - GIZMO_SCALE_MIN).abs() < 1e-5);
        assert_eq!(adjust_desktop_user_scale_uniform(1.0, 0.0), 1.0);
        assert_eq!(adjust_desktop_user_scale_uniform(1.0, f32::NAN), 1.0);
    }

    #[test]
    fn desktop_grab_shift_scroll_uniform_scale_grows_shrinks_and_clamps() {
        use crate::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};

        let start = [1.0, 1.0, 1.0];
        let grown = adjust_desktop_grab_uniform_scale(start, 1.0);
        assert!(grown[0] > 1.0 && grown[0] < 2.0, "grown={grown:?}");
        assert_eq!(grown[0], grown[1]);
        assert_eq!(grown[1], grown[2]);
        let back = adjust_desktop_grab_uniform_scale(grown, -1.0);
        assert!((back[0] - 1.0).abs() < 1e-4, "back={back:?}");

        let shrunk = adjust_desktop_grab_uniform_scale(start, -2.0);
        assert!(shrunk[0] < 1.0 && shrunk[0] > 0.0, "shrunk={shrunk:?}");

        let maxed = adjust_desktop_grab_uniform_scale([90.0, 90.0, 90.0], 100.0);
        assert!((maxed[0] - GIZMO_SCALE_MAX).abs() < 1e-4);
        let mined = adjust_desktop_grab_uniform_scale([0.02, 0.02, 0.02], -100.0);
        assert!((mined[0] - GIZMO_SCALE_MIN).abs() < 1e-5);

        // Non-uniform start: shared mul keeps axis ratios when hitting MAX.
        let non_uni = adjust_desktop_grab_uniform_scale([50.0, 25.0, 25.0], 100.0);
        assert!((non_uni[0] - GIZMO_SCALE_MAX).abs() < 1e-3);
        assert!((non_uni[1] * 2.0 - non_uni[0]).abs() < 1e-2);
        assert!((non_uni[2] * 2.0 - non_uni[0]).abs() < 1e-2);

        assert_eq!(adjust_desktop_grab_uniform_scale(start, 0.0), start);
        assert_eq!(adjust_desktop_grab_uniform_scale(start, f32::NAN), start);
        assert_eq!(
            adjust_desktop_grab_uniform_scale([-1.0, 1.0, 1.0], 1.0),
            [-1.0, 1.0, 1.0]
        );
    }

    #[test]
    fn grab_release_scale_commit_entries_skip_unchanged_and_emit_deltas() {
        assert!(grab_release_scale_commit_entries([1.0; 3], [1.0; 3]).is_empty());
        assert!(grab_release_scale_commit_entries([1.0; 3], [1.0005; 3]).is_empty());
        let entries = grab_release_scale_commit_entries([1.0, 2.0, 3.0], [1.5, 2.0, 4.0]);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, alchemy_protocol::edit_field_id::SCALE_X);
        assert!((entries[0].1 - 1.0).abs() < 1e-9);
        assert!((entries[0].2 - 1.5).abs() < 1e-9);
        assert_eq!(entries[1].0, alchemy_protocol::edit_field_id::SCALE_Z);
        assert!(grab_release_scale_commit_entries([0.0; 3], [2.0; 3]).is_empty());
        assert!(grab_release_scale_commit_entries([1.0; 3], [-1.0; 3]).is_empty());
    }

    #[test]
    fn desktop_grab_e_mouse_rotate_turns_front_right_and_down() {
        let look = CameraLook::default();
        let id = [0.0, 0.0, 0.0, 1.0];
        // Mouse right (+dx) rotates front face (+Z) toward +X (right).
        let rot_r = apply_desktop_grab_mouse_rotate(id, look, 100.0, 0.0);
        let front_r = glam::Quat::from_array(rot_r) * glam::Vec3::Z;
        assert!(front_r.x > 0.3, "front_r={front_r:?}");

        // Mouse down (+dy) rotates front face (+Z) toward -Y (down).
        let rot_d = apply_desktop_grab_mouse_rotate(id, look, 0.0, 100.0);
        let front_d = glam::Quat::from_array(rot_d) * glam::Vec3::Z;
        assert!(front_d.y < -0.3, "front_d={front_d:?}");

        // Non-finite delta preserves current rotation.
        assert_eq!(
            apply_desktop_grab_mouse_rotate(rot_r, look, f64::NAN, 0.0),
            rot_r
        );
    }

    #[test]
    fn sanitize_desktop_grab_rot_normalizes_and_falls_back() {
        let q = sanitize_desktop_grab_rot([0.0, 2.0, 0.0, 2.0]);
        let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
        assert!((n - 1.0).abs() < 1e-5);
        assert_eq!(sanitize_desktop_grab_rot([0.0; 4]), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(
            sanitize_desktop_grab_rot([f32::NAN, 0.0, 0.0, 1.0]),
            [0.0, 0.0, 0.0, 1.0]
        );
    }

    #[test]
    fn desktop_laser_draw_starts_at_hand_offset_and_preserves_target_and_cursor() {
        let eye_ray = Ray {
            origin: glam::Vec3::new(0.0, 1.6, 0.0),
            dir: glam::Vec3::NEG_Z,
        };
        let target = glam::Vec3::new(0.0, 1.6, -3.0);
        let draw = build_desktop_laser_draw(eye_ray, target, LaserCursorKind::Grab);
        assert_eq!(draw.cursor, LaserCursorKind::Grab);
        assert_eq!(draw.curve.target, target.to_array());
        // Lower-right forward hand offset: +X, -Y, -Z from eye.
        assert!(draw.curve.origin[0] > 0.1, "origin={:?}", draw.curve.origin);
        assert!(draw.curve.origin[1] < 1.5, "origin={:?}", draw.curve.origin);
        assert!(
            draw.curve.origin[2] < -0.05,
            "origin={:?}",
            draw.curve.origin
        );
        assert!(draw.curve.control.iter().all(|c| c.is_finite()));
    }

    #[test]
    fn desktop_laser_resolver_gates_and_prioritizes_targets() {
        let look_ray = Ray {
            origin: glam::Vec3::new(0.0, 1.6, 0.0),
            dir: glam::Vec3::NEG_Z,
        };
        let base = || DesktopLaserInput {
            show_in_desktop: true,
            owns_input: true,
            dash_open: false,
            look_captured: true,
            spatial_lens_visible: false,
            context_open: false,
            context_hover: false,
            context_board: None,
            context_ray: None,
            held_aim: None,
            spatial_lens_hit: None,
            world_hit_t: None,
            world_hit_peer_locked: false,
            look_ray,
        };

        // Gating checks: off / !owns_input / dash_open / idle uncaptured all return None.
        assert!(resolve_desktop_laser_draw(DesktopLaserInput {
            show_in_desktop: false,
            ..base()
        })
        .is_none());
        assert!(resolve_desktop_laser_draw(DesktopLaserInput {
            owns_input: false,
            ..base()
        })
        .is_none());
        assert!(resolve_desktop_laser_draw(DesktopLaserInput {
            dash_open: true,
            ..base()
        })
        .is_none());
        assert!(resolve_desktop_laser_draw(DesktopLaserInput {
            look_captured: false,
            ..base()
        })
        .is_none());

        // Open air -> Default cursor at OPEN_AIR_LASER_LENGTH.
        let open = resolve_desktop_laser_draw(base()).expect("open air");
        assert_eq!(open.cursor, LaserCursorKind::Default);
        assert!((open.curve.target[2] - (-OPEN_AIR_LASER_LENGTH)).abs() < 1e-4);

        // World hit -> Grab cursor; peer-soft-leased world hit -> PeerLocked cursor (S10).
        let world = resolve_desktop_laser_draw(DesktopLaserInput {
            world_hit_t: Some(2.5),
            ..base()
        })
        .expect("world hit");
        assert_eq!(world.cursor, LaserCursorKind::Grab);

        let world_locked = resolve_desktop_laser_draw(DesktopLaserInput {
            world_hit_t: Some(2.5),
            world_hit_peer_locked: true,
            ..base()
        })
        .expect("peer locked world hit");
        assert_eq!(world_locked.cursor, LaserCursorKind::PeerLocked);

        // Held grab takes priority over Spatial Lens panel hit (matches XR tip lock).
        let held_target = glam::Vec3::new(0.5, 1.5, -2.0);
        let held = resolve_desktop_laser_draw(DesktopLaserInput {
            held_aim: Some(held_target),
            spatial_lens_visible: true,
            spatial_lens_hit: Some((glam::Vec3::NEG_Z, 1.0, LaserCursorKind::Slider)),
            ..base()
        })
        .expect("held grab");
        assert_eq!(held.cursor, LaserCursorKind::Grab);
        assert_eq!(held.curve.target, held_target.to_array());

        // Spatial Lens slider hit -> Slider cursor.
        let lens = resolve_desktop_laser_draw(DesktopLaserInput {
            look_captured: false,
            spatial_lens_visible: true,
            spatial_lens_hit: Some((glam::Vec3::NEG_Z, 1.2, LaserCursorKind::Slider)),
            ..base()
        })
        .expect("lens hit");
        assert_eq!(lens.cursor, LaserCursorKind::Slider);

        // Uncaptured Context Radial uses context_ray (screen cursor ray) and Interaction cursor.
        let ctx_ray = Ray {
            origin: glam::Vec3::new(0.0, 1.6, 0.0),
            dir: glam::Vec3::new(0.2, 0.0, -1.0).normalize(),
        };
        let ctx = resolve_desktop_laser_draw(DesktopLaserInput {
            look_captured: false,
            context_open: true,
            context_hover: true,
            context_board: Some((glam::Vec3::new(0.0, 1.6, -1.2), glam::Quat::IDENTITY)),
            context_ray: Some(ctx_ray),
            ..base()
        })
        .expect("context radial");
        assert_eq!(ctx.cursor, LaserCursorKind::Interaction);
        assert!(ctx.curve.target[0] > 0.1, "target={:?}", ctx.curve.target);
    }

    #[test]
    fn parse_max_fps_interval_handles_unset_zero_and_positive() {
        assert_eq!(parse_max_fps_interval(None), None);
        assert_eq!(parse_max_fps_interval(Some("")), None);
        assert_eq!(parse_max_fps_interval(Some("0")), None);
        assert_eq!(parse_max_fps_interval(Some("-30")), None);
        assert_eq!(parse_max_fps_interval(Some("abc")), None);

        let iv60 = parse_max_fps_interval(Some(" 60 ")).expect("60 fps");
        assert_eq!(iv60, std::time::Duration::from_nanos(1_000_000_000 / 60));

        let clamped = parse_max_fps_interval(Some("5000")).expect("clamped");
        assert_eq!(clamped, std::time::Duration::from_millis(1));
    }
}
