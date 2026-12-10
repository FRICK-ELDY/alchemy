//! Desktop winit + wgpu surface (ESC dash + Noclip + mouse look + Grab).
//!
//! Guarantees: Dash as **screen-space** SpatialLensGpu panel (x00fa F3); Context as
//! world board; cursor → panel UV (Dash = screen rect divide; Context = ray) →
//! system_ui `on_pointer` / click; winit IME Preedit/Commit receive hook;
//! dash-closed LMB → cursor grab (`Confined` then `Locked`); mouse Δ → client-local
//! `CameraLook`; WASD projected from current yaw; look-capture + aim-down then
//! LMB/RMB hold → Grab via look-forward ray (x0013 / #307 / #562); wheel adjusts distance,
//! `E` + mouse rotates held object. Floor boxes need pitch down.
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
use crate::pending_local_ops::PendingPose;
use crate::scene::{
    create_depth_view, create_wgpu_for_window, CameraLook, EntityPose, MoveIntent, SceneGpu,
    SharedState,
};
use crate::spatial_lens::extract::{
    inspector_pos_axis, inspector_secondary_axis, world_pos_xyz, InspectorScrub,
    INSPECTOR_SCRUB_M_PER_PX, INSPECTOR_SCRUB_SECONDARY_DEADZONE_PX,
};
use crate::spatial_lens::inspector_edit::{
    expected_hash_for_axis, publish_inspector_pos_commit, publish_inspector_pos_volatile,
};
use crate::spatial_lens::{
    decode_hierarchy_binding, decode_inspector_pos_binding, is_inspector_scalar_binding,
    pack_personal_lens_with_frame, place_in_front_of_eye, row_id_for_entity, scrub_selected_entity,
    FrameViewPair, HandLaserState, InspectorAction, InspectorScalarScrub, InteractionLaserConfig,
    LaserCursorKind, QuadraticBezier3, SpatialLensGpu, SpatialLensState,
};
use crate::surface::hotswitch::DesktopRole;
use crate::surface::xr::input::{
    classify_context_board_ray, freeze_context_board, laser_length_context_board,
    ContextBoardRayHit, LASER_RADIUS, LASER_TIP_GAP, OPEN_AIR_LASER_LENGTH,
};
use crate::surface::xr::wgpu_overlays::{LaserBeamDraw, LaserBeamOverlay};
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
}

/// Field order = drop order (Rust: struct fields drop **first → last**, not reverse).
/// So Device/`Instance` stay alive while Surface / Lens / depth views tear down.
struct DesktopGpu {
    surface: wgpu::Surface<'static>,
    /// Spatial Lens Uber-SDF pipeline (x00ba); personal panels only.
    spatial_lens: SpatialLensGpu,
    /// Desktop ShowInDesktop laser beam + tip cursor overlay (#556).
    laser: LaserBeamOverlay,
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
        Ok(Self {
            surface,
            spatial_lens,
            laser,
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
        let eye = self.scene.user_root_pose();
        let look = self.scene.look();
        let aspect = self.config.width as f32 / self.config.height.max(1) as f32;
        let (view, proj) = SceneGpu::desktop_view_proj(eye, look, aspect);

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
        let mut boards_tier2_begun = false;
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
            let eye_pos = eye.position();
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
    /// RMB held.
    grab_down: bool,
    /// After look capture, require one LMB release before LMB can Grab (avoid capture-click grab).
    lmb_grab_armed: bool,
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
    /// Transient in-world HUD toast (Grab host reject / miss hint · #407).
    hud_toast: hud_toast::HudToastState,
    /// Desktop 3D idle controls hint HUD (`[Esc] Menu` after 3s idle · #361).
    hud_help: hud_help::HudHelpState,
    /// Throttle Inspector `…/scrub` volatile puts (x012a · match Intent 30Hz).
    last_inspector_scrub_put: Option<std::time::Instant>,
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
    /// Personal Spatial Lens (x00ba–x00bd). Toggle with `I`; activate row with `F`.
    spatial_lens: SpatialLensState,
    spatial_laser: HandLaserState,
    spatial_laser_cfg: InteractionLaserConfig,
    spatial_headers: Vec<crate::spatial_lens::GpuPanelHeader>,
    spatial_prims: Vec<crate::spatial_lens::GpuUiPrim>,
    /// Look ray hit distance on the Lens board (blocks world Grab start + drives Desktop beam).
    spatial_lens_hit_t: Option<f32>,
    spatial_lens_last_tick: Option<std::time::Instant>,
    /// `I` open already packed this frame — skip the next tick pack (avoid double walk).
    spatial_lens_fresh_pack: bool,
    /// Prior-frame `primary_down` for Inspector scrub rising-edge begin (x00f2).
    inspector_scrub_primary_was_down: bool,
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
        // Look still updates so WASD yaw stays live while the menu is open (x00ce).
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
        // `None` = not grabbing (Save hidden, #408); `Some(ok)` = grabbing, `ok` = Save enabled.
        let grab_save = self.held_grab.map(|g| {
            !self.ui.state.inventory_blocked()
                && self
                    .shared
                    .scene_meshes()
                    .iter()
                    .any(|(id, b)| *id == g.entity_id && b.len() == 64)
        });
        let (can_undo, can_redo) = self
            .shared
            .undo_stack
            .lock()
            .map(|s| (s.can_undo(), s.can_redo()))
            .unwrap_or((false, false));
        self.context_radial
            .set_items(context_radial::build_items_with_history(
                grab_save, can_undo, can_redo,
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
            ContextEvent::Fired(ContextItemId::Undo) => {
                self.handle_context_undo_redo(true);
                None
            }
            ContextEvent::Fired(ContextItemId::Redo) => {
                self.handle_context_undo_redo(false);
                None
            }
            ContextEvent::None => None,
        }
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

    /// Ray used against the frozen Context board: look-forward when captured, else screen cursor ray.
    fn context_aim_ray(&self) -> Option<Ray> {
        let (eye, look) = self.eye_and_look();
        if self.look_captured {
            return Some(desktop_look_ray(eye, look));
        }
        let gpu = self.gpu.as_ref()?;
        let aspect = gpu.config.width as f32 / gpu.config.height.max(1) as f32;
        let (view, proj) = SceneGpu::desktop_view_proj(eye, look, aspect);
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
        log::info!("context Save put_back begin entity={entity_id}");
        match inventory_flow::run_put_back_for_entities_result(
            &mut self.ui,
            &self.shared,
            &[entity_id],
        ) {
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
            self.lmb_grab_armed = false;
            self.device_look_active = false;
            self.pending_cursor_look = (0.0, 0.0);
            self.skip_cursor_warp = false;
            self.warp_cursor_center(true);
            log::info!(
                "mouse look capture on ({mode:?}); aim at a box then hold LMB/RMB to Grab (wheel: distance, E+mouse: rotate)"
            );
        } else if self.look_captured {
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            self.apply_cursor_after_look_release(&window);
            self.look_captured = false;
            self.lmb_grab_armed = false;
            self.device_look_active = false;
            self.pending_cursor_look = (0.0, 0.0);
            self.skip_cursor_warp = false;
            self.last_cursor = None;
            log::info!("mouse look capture off");
        }
    }

    fn grab_button_held(&self) -> bool {
        self.grab_down || (self.primary_down && self.lmb_grab_armed)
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
    fn desktop_laser_draw(&self, world_hit_t: Option<f32>) -> Option<LaserBeamDraw> {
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
        let spatial_lens_hit = if self.spatial_lens.visible {
            self.spatial_lens_hit_t.map(|t| {
                let smooth_dir =
                    glam::Vec3::from_array(self.spatial_laser.smoothed_dir).normalize_or_zero();
                let dir = if smooth_dir.length_squared() > 1e-6 {
                    smooth_dir
                } else {
                    look_ray.dir
                };
                let kind = if self.spatial_lens.scrub.is_some()
                    || self.spatial_lens.scalar_scrub.is_some()
                    || decode_inspector_pos_binding(self.spatial_lens.hovered_binding).is_some()
                    || is_inspector_scalar_binding(self.spatial_lens.hovered_binding)
                {
                    LaserCursorKind::Slider
                } else if self.spatial_lens.hovered_binding != 0 {
                    LaserCursorKind::Interaction
                } else {
                    LaserCursorKind::Default
                };
                (dir, t, kind)
            })
        } else {
            None
        };
        resolve_desktop_laser_draw(DesktopLaserInput {
            show_in_desktop: self.ui.state.laser.show_lasers_in_desktop_mode,
            owns_input: self.owns_input(),
            dash_open: self.ui.state.open,
            look_captured: self.look_captured,
            spatial_lens_visible: self.spatial_lens.visible,
            context_open: self.context_radial.open,
            context_hover: self.context_radial.hover.is_some(),
            context_board,
            context_ray,
            held_aim,
            spatial_lens_hit,
            world_hit_t,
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
        let eye = self.shared.user_root_pose();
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
                }
                return;
            }
        }
        // Drop prediction override immediately (do not wait for next predict_held_grab(None)).
        self.shared.clear_held_grab_prediction();
    }

    /// Pack Hierarchy/Inspector prims + Stickiness hover (x00bb–x00bd / S7 pure Lens).
    fn tick_spatial_lens(&mut self, frame: &FrameViewPair) {
        if !self.spatial_lens.visible {
            if let Some(prev) = self.spatial_lens.scrub.take() {
                self.shared.pending_local.clear(prev.entity_id);
            }
            self.spatial_lens.soft_lease = None;
            self.spatial_headers.clear();
            self.spatial_prims.clear();
            self.spatial_lens.hovered_binding = 0;
            self.spatial_lens_hit_t = None;
            self.spatial_lens_last_tick = None;
            self.spatial_lens_fresh_pack = false;
            self.inspector_scrub_primary_was_down = false;
            return;
        }
        let now = std::time::Instant::now();
        let dt = self
            .spatial_lens_last_tick
            .map(|t| now.duration_since(t).as_secs_f32())
            .unwrap_or(1.0 / 60.0)
            .clamp(1.0 / 240.0, 0.05);
        self.spatial_lens_last_tick = Some(now);

        if let Some(eid) = scrub_selected_entity(&mut self.spatial_lens, frame) {
            self.shared.pending_local.clear(eid);
        }
        crate::epoch_view::scrub_xray_row(&self.shared.epoch);
        // Intentional: while Lens holds a live selection, it owns Tape X-Ray
        // (Settings Hierarchy click also writes xray_row; Lens wins each tick when selected).
        if let Some(eid) = self.spatial_lens.selected_entity_id {
            if let Some(row) = row_id_for_entity(&self.shared.epoch, eid) {
                self.shared.epoch.set_xray_row(Some(row));
            }
        }
        self.refresh_soft_lease_chrome();

        // DashState.laser is SoT (Settings + chrome sync · x00ee).
        self.spatial_laser_cfg = self.ui.state.laser;
        let (eye, look) = self.eye_and_look();
        let ray = desktop_look_ray(eye, look);
        let dir = [ray.dir.x, ray.dir.y, ray.dir.z];
        let _ = self
            .spatial_laser
            .update_smoothed_direction(dir, &self.spatial_laser_cfg, dt);

        // Pack unless `I` already packed this frame. Hover fill uses prior
        // `hovered_binding` (1-frame lag by design — avoids a second hierarchy walk).
        let skip_pack = self.spatial_lens_fresh_pack;
        self.spatial_lens_fresh_pack = false;
        if !skip_pack {
            let eye_pos = glam::Vec3::new(eye.x, eye.y, eye.z);
            self.spatial_lens.refresh_lod(eye_pos);
            let pending = self
                .shared
                .pending_edits
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _ = pack_personal_lens_with_frame(
                &mut self.spatial_lens,
                frame,
                &pending,
                &self.shared.epoch,
                &mut self.spatial_headers,
                &mut self.spatial_prims,
            );
        }

        let smooth_ray = Ray {
            origin: ray.origin,
            dir: glam::Vec3::from_array(self.spatial_laser.smoothed_dir).normalize_or_zero(),
        };
        let hit =
            crate::spatial_lens::pick_panel(smooth_ray, &self.spatial_headers, &self.spatial_prims);
        self.spatial_lens_hit_t = hit.as_ref().map(|h| h.t);
        let (raw_uv, hovered, rect) = match hit {
            Some(h) => (h.uv_px, h.binding_id, h.rect_px),
            None => ([0.0, 0.0], 0, [0.0; 4]),
        };
        let trigger = if self.primary_down { 0.5 } else { 0.0 };
        let (_sticky_uv, binding) = self.spatial_laser.apply_stickiness_and_press_lock(
            raw_uv,
            hovered,
            rect,
            trigger,
            &self.spatial_laser_cfg,
            dt,
        );
        self.spatial_lens.hovered_binding = binding;
        self.spatial_lens.last_hover_uv = hit.as_ref().map(|h| h.uv_px);
        // Scrub UV is independent of stickiness/press-lock: panel hit → live UV;
        // miss while primary held → last-good UV (never miss sentinel `[0,0]`).
        let panel_hit = hit.as_ref().map(|h| (h.uv_px, h.binding_id));
        self.tick_inspector_scrub(frame, panel_hit);
    }

    /// Dispatch a pure [`InspectorAction`] to the S6 signed edit publisher (S7).
    fn dispatch_inspector_action(&self, action: InspectorAction) {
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
        };
        if let Err(err) = res {
            log::warn!("inspector edit publish failed: {err}");
        }
    }

    /// SoftLease chrome for selected entity (x00f3). Physical Grab 非対象.
    fn refresh_soft_lease_chrome(&mut self) {
        use crate::spatial_lens::extract::SoftLeaseChrome;
        let Some(entity_id) = self.spatial_lens.selected_entity_id else {
            self.spatial_lens.soft_lease = None;
            return;
        };
        let now = std::time::Instant::now();
        let holder = self
            .shared
            .soft_lease_hints
            .lock()
            .ok()
            .and_then(|mut t| t.holder_of(entity_id, now));
        let Some(holder_actor_id) = holder else {
            self.spatial_lens.soft_lease = None;
            return;
        };
        let local_actor = self
            .shared
            .auth
            .lock()
            .ok()
            .and_then(|g| g.local_sub.clone())
            .map(|sub| alchemy_shared_sim::actor_id_from_sub(&sub));
        let is_mine = local_actor == Some(holder_actor_id);
        self.spatial_lens.soft_lease = Some(SoftLeaseChrome {
            holder_actor_id,
            is_mine,
        });
    }

    /// Desktop Inspector POS scrub: drag updates draft; release → 1× proposal (x00f2 / x00f4).
    ///
    /// UV source while scrubbing: **panel hit UV** (not press-lock). On miss with
    /// primary held, reuse [`InspectorScrub::last_uv`]. Begin only on rising edge
    /// with a real panel hit on a POS field.
    ///
    /// 2D scrub (x00f4): `Δu` → primary axis; `Δv` → cyclic next axis.
    fn tick_inspector_scrub(&mut self, frame: &FrameViewPair, panel_hit: Option<([f32; 2], u32)>) {
        let rising = self.primary_down && !self.inspector_scrub_primary_was_down;
        self.inspector_scrub_primary_was_down = self.primary_down;
        // Click outside the Lens: leave Name typing and close the Attach popup (I-1).
        if rising && panel_hit.is_none() {
            self.spatial_lens.finish_name_edit();
            self.spatial_lens.attach_menu_open = false;
        }

        // S7: discrete UI clicks (Home / Clear / Hierarchy / Name / Attach / Component Header / Enum)
        // and horizontal scalar scrub (Component Float fields; drag updates draft, release commits).
        if self.primary_down {
            if self.spatial_lens.scalar_scrub.is_none()
                && self.spatial_lens.scrub.is_none()
                && rising
            {
                if let Some((uv, binding)) = panel_hit {
                    let pending = self
                        .shared
                        .pending_edits
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    let (consumed, action) = self.spatial_lens.handle_click_with_frame(
                        binding,
                        frame,
                        &pending,
                        &self.shared.epoch,
                    );
                    if let Some(act) = action {
                        self.dispatch_inspector_action(act);
                    }
                    if consumed {
                        return;
                    }
                    if let Some(base_value) = self
                        .spatial_lens
                        .scalar_value_for_binding(binding, frame, &pending)
                    {
                        self.spatial_lens.scalar_scrub = Some(InspectorScalarScrub {
                            field_binding: binding,
                            start_u: uv[0],
                            base_value,
                        });
                        return;
                    }
                }
            }
            if let Some(s) = self.spatial_lens.scalar_scrub {
                if let Some((uv, _)) = panel_hit {
                    let du_px = uv[0] - s.start_u;
                    self.spatial_lens.apply_scalar_drag_for_binding(
                        s.field_binding,
                        frame,
                        s.base_value,
                        s.start_u,
                        du_px,
                    );
                }
                return;
            }
        } else if self.spatial_lens.scalar_scrub.is_some() {
            if let Some(act) = self.spatial_lens.finish_scalar_drag() {
                self.dispatch_inspector_action(act);
            }
        }

        if self.primary_down {
            if self.spatial_lens.scrub.is_none() && rising {
                let Some((uv, binding)) = panel_hit else {
                    return;
                };
                if decode_inspector_pos_binding(binding).is_none() {
                    return;
                }
                let Some(entity_id) = self.spatial_lens.selected_entity_id else {
                    return;
                };
                if inspector_pos_axis(binding).is_none() {
                    return;
                }
                let Some(row) = row_id_for_entity(&self.shared.epoch, entity_id) else {
                    return;
                };
                let Some(base_xyz) = world_pos_xyz(&self.shared.epoch, row) else {
                    return;
                };
                let mut expected_hash = [[0u8; 32]; 3];
                for (i, &v) in base_xyz.iter().enumerate() {
                    expected_hash[i] = expected_hash_for_axis(v);
                }
                self.spatial_lens.scrub = Some(InspectorScrub {
                    field_binding: binding,
                    row,
                    entity_id,
                    start_uv: uv,
                    last_uv: uv,
                    base_xyz,
                    draft_xyz: base_xyz,
                    dirty: [false; 3],
                    expected_hash,
                });
            }

            let preview = {
                let Some(scrub) = self.spatial_lens.scrub.as_mut() else {
                    return;
                };
                let Some(primary) = inspector_pos_axis(scrub.field_binding) else {
                    return;
                };
                let secondary = inspector_secondary_axis(primary);
                let uv = match panel_hit {
                    Some((uv, _)) => {
                        scrub.last_uv = uv;
                        uv
                    }
                    None => scrub.last_uv,
                };
                let du = (uv[0] - scrub.start_uv[0]) as f64;
                let dv = (uv[1] - scrub.start_uv[1]) as f64;
                // Dirty vs press-time base (Commit absolute). Preview blends Curr for
                // non-dirty axes so physics drift follows until release (x00f2 / x00f4).
                scrub.dirty = [false; 3];
                let mut primary_v = scrub.base_xyz[primary] + du * INSPECTOR_SCRUB_M_PER_PX;
                if !primary_v.is_finite() {
                    primary_v = scrub.base_xyz[primary];
                }
                if (primary_v - scrub.base_xyz[primary]).abs() > f64::EPSILON {
                    scrub.dirty[primary] = true;
                    scrub.draft_xyz[primary] = primary_v;
                } else {
                    scrub.draft_xyz[primary] = scrub.base_xyz[primary];
                }
                let secondary_v = scrub.base_xyz[secondary] + dv * INSPECTOR_SCRUB_M_PER_PX;
                if secondary_v.is_finite()
                    && dv.abs() >= INSPECTOR_SCRUB_SECONDARY_DEADZONE_PX
                    && (secondary_v - scrub.base_xyz[secondary]).abs() > f64::EPSILON
                {
                    scrub.dirty[secondary] = true;
                    scrub.draft_xyz[secondary] = secondary_v;
                } else {
                    scrub.draft_xyz[secondary] = scrub.base_xyz[secondary];
                }
                // Third axis stays at base for Commit; Curr overlay happens below.
                let third = 3 - primary - secondary;
                scrub.dirty[third] = false;
                scrub.draft_xyz[third] = scrub.base_xyz[third];
                (scrub.entity_id, scrub.row, scrub.draft_xyz, scrub.dirty)
            };
            let (entity_id, row, draft_xyz, dirty) = preview;
            // Non-finite / missing Curr → drop scrub (no stale Commit on release).
            let Some(curr) = world_pos_xyz(&self.shared.epoch, row) else {
                self.spatial_lens.scrub = None;
                self.shared.pending_local.clear(entity_id);
                return;
            };
            // Preview: Curr for clean axes, draft for dirty (f32 PendingPose; Commit f64).
            let mut pose = PendingPose::xyz(curr[0] as f32, curr[1] as f32, curr[2] as f32);
            if dirty[0] {
                pose.x = draft_xyz[0] as f32;
            }
            if dirty[1] {
                pose.y = draft_xyz[1] as f32;
            }
            if dirty[2] {
                pose.z = draft_xyz[2] as f32;
            }
            self.shared.pending_local.push_pose(entity_id, pose);
            // x012a: net volatile scrub (other peers via host Frame overlay). Grab hold
            // on this entity skips put (Grab SSoT). Throttle ≤ Intent Hz.
            const SCRUB_PUT_MIN: std::time::Duration =
                std::time::Duration::from_nanos(1_000_000_000 / 30);
            let grab_blocks = self.held_grab.is_some_and(|g| g.entity_id == entity_id);
            let due = self
                .last_inspector_scrub_put
                .is_none_or(|t| t.elapsed() >= SCRUB_PUT_MIN);
            if dirty.iter().any(|&d| d) && !grab_blocks && due {
                if let Some(zenoh) = self.zenoh.as_ref() {
                    // Keep f64 (Commit path); do not round-trip through PendingPose f32.
                    let preview = [
                        if dirty[0] { draft_xyz[0] } else { curr[0] },
                        if dirty[1] { draft_xyz[1] } else { curr[1] },
                        if dirty[2] { draft_xyz[2] } else { curr[2] },
                    ];
                    if let Some(ref scrub) = self.spatial_lens.scrub {
                        match publish_inspector_pos_volatile(&self.shared, zenoh, scrub, preview) {
                            Ok(()) => {
                                self.last_inspector_scrub_put = Some(std::time::Instant::now())
                            }
                            Err(err) => log::debug!("inspector scrub volatile skipped: {err:#}"),
                        }
                    }
                }
            }
            return;
        }

        // Release: refresh expected_hash from live Epoch (physics drift OK; Inspector
        // absolute draft wins). SoftLease still serializes multi-actor structural edits;
        // physical Grab is a separate SSoT (not detected by this hash).
        let Some(mut scrub) = self.spatial_lens.scrub.take() else {
            return;
        };
        self.last_inspector_scrub_put = None;
        self.shared.pending_local.clear(scrub.entity_id);
        if !scrub.dirty.iter().any(|&d| d) {
            return;
        }
        if let Some(cur) = world_pos_xyz(&self.shared.epoch, scrub.row) {
            for (i, &is_dirty) in scrub.dirty.iter().enumerate() {
                if is_dirty {
                    scrub.expected_hash[i] = expected_hash_for_axis(cur[i]);
                }
            }
        }
        let Some(zenoh) = self.zenoh.as_ref() else {
            log::warn!("inspector scrub commit skipped: no zenoh");
            return;
        };
        if let Err(err) = publish_inspector_pos_commit(&self.shared, zenoh, &scrub) {
            log::warn!("inspector scrub commit failed: {err:#}");
        }
    }

    /// `F` while lens visible: select hierarchy row under sticky binding.
    fn activate_spatial_lens_binding(&mut self) {
        let frame = FrameViewPair::new(
            self.shared.epoch.display_frame_snapshot(),
            self.shared.scene_store.load(),
        );
        if let Some(eid) = scrub_selected_entity(&mut self.spatial_lens, &frame) {
            self.shared.pending_local.clear(eid);
        }
        let binding = self.spatial_lens.hovered_binding;
        if let Some(vis_idx) = decode_hierarchy_binding(binding) {
            let target = self
                .spatial_lens
                .ensure_hierarchy_cache(&frame)
                .get(vis_idx as usize)
                .map(|r| r.entity_id);
            if let Some(eid) = target {
                if let Some(prev) = self.spatial_lens.scrub.take() {
                    self.shared.pending_local.clear(prev.entity_id);
                }
                self.spatial_lens.select_entity(eid, &self.shared.epoch);
                log::info!("spatial_lens select entity={eid}");
            }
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

impl App {
    /// Update held Grab from LMB/RMB + look-forward pick (x0013 / #562).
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
        // Context radial owns LMB as Primary — freeze Grab begin/release while open (x00ce review).
        if self.context_radial.open {
            return;
        }
        if button {
            // Looking at Spatial Lens board: do not start world Grab through the panel.
            if self.held_grab.is_none() && may_start && self.spatial_lens_hit_t.is_none() {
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
                        self.held_grab = Some(DesktopHeldGrab {
                            entity_id: hit.entity_id,
                            look_local: local,
                            world_rot: rot,
                            start_xyz,
                        });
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
                            "desktop grab miss — aim at a grabbable box until it brightens, then hold LMB/RMB"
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
        let dash_open = self.ui.state.open || self.spatial_lens.is_editing_name();
        let (eye, look) = self.eye_and_look();
        // One look→aim map per frame for Intent + prediction (#307 review).
        let held_world_aim = self
            .held_grab
            .map(|held| (held, desktop_grab_world_aim(eye, look, held.look_local)));
        let yaw = look.yaw;
        let forward_x = yaw.sin();
        let forward_z = -yaw.cos();
        let right_x = yaw.cos();
        let right_z = yaw.sin();

        let mut intent = MoveIntent {
            suppress: dash_open,
            ..Default::default()
        };

        if !dash_open {
            let mut local_x = 0.0_f32;
            let mut local_z = 0.0_f32;
            let mut local_y = 0.0_f32;

            if self.keys_down.contains(&KeyCode::KeyW) {
                local_z += 1.0;
            }
            if self.keys_down.contains(&KeyCode::KeyS) {
                local_z -= 1.0;
            }
            if self.keys_down.contains(&KeyCode::KeyD) {
                local_x += 1.0;
            }
            if self.keys_down.contains(&KeyCode::KeyA) {
                local_x -= 1.0;
            }
            if self.keys_down.contains(&KeyCode::Space) {
                local_y += 1.0;
            }
            if self.keys_down.contains(&KeyCode::KeyC) {
                local_y -= 1.0;
            }

            intent.move_x = local_x * right_x + local_z * forward_x;
            intent.move_z = local_x * right_z + local_z * forward_z;
            intent.move_y = local_y;

            let horiz = (intent.move_x * intent.move_x + intent.move_z * intent.move_z).sqrt();
            if horiz > 1.0 {
                intent.move_x /= horiz;
                intent.move_z /= horiz;
            }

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
            (
                input.look_ray,
                input.look_ray.origin + input.look_ray.dir * len,
                LaserCursorKind::Grab,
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
            "system_ui ready — Esc dash (spatial plate); MMB/T context radial; F8 hotswitch (XR companion); click to look; Grab LMB/RMB (wheel: distance, E+mouse: rotate); WASD+Space+C"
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
                } else if !self.context_radial.open
                    && self.look_captured
                    && self.owns_input()
                    && self.held_grab.is_some()
                {
                    let scroll_steps = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y,
                        // Same 48 px/line conversion as Dash UI scroll above.
                        MouseScrollDelta::PixelDelta(p) => (p.y as f32) / 48.0,
                    };
                    if let Some(held) = self.held_grab.as_mut() {
                        held.look_local =
                            adjust_desktop_grab_local_distance(held.look_local, scroll_steps);
                    }
                    self.rebuild_intent();
                } else if self.spatial_lens.visible {
                    let steps = match delta {
                        MouseScrollDelta::LineDelta(_, y) => {
                            if y > 0.0 {
                                -1isize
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
                    };
                    if steps != 0 {
                        // Route to left (Hierarchy) or right (Inspector) pane based on hover UV (I-1).
                        self.spatial_lens.scroll_at_hover(steps);
                        // Open-frame `fresh_pack` would skip that walk — force a pack next tick.
                        self.spatial_lens_fresh_pack = false;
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
                    if let Some(UiAction::GrabRadialSave(eid)) = self.tick_context_radial(false) {
                        self.handle_context_save(eid);
                    }
                } else if pressed && !self.look_captured && self.owns_input() {
                    self.set_look_capture(true);
                } else if !pressed && self.look_captured {
                    // Arm Grab on LMB only after the capture click is released.
                    self.lmb_grab_armed = true;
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
                    // Talk binding (x0152): V while Dash is not accepting text (paste keeps V).
                    // Hold: press unmute+approve, release clears. Toggle: edge ToggleMic.
                    // Release always clears Hold so Ctrl/text-focus mid-press cannot stick transmit.
                    if code == KeyCode::KeyV {
                        if pressed
                            && self.owns_input()
                            && !shortcut_chord
                            && !self.ui.accepts_text_input()
                            && !self.spatial_lens.is_editing_name()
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
                    // Name field capture (I-1): consume key *presses* only. Releases fall through so
                    // held-key state (movement, PTT, grab) still clears when the key is let go.
                    if pressed
                        && !is_synthetic
                        && !shortcut_chord
                        && self.owns_input()
                        && !self.ui.state.open
                        && self.spatial_lens.is_editing_name()
                    {
                        match code {
                            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Escape => {
                                self.spatial_lens.finish_name_edit();
                            }
                            KeyCode::Backspace => {
                                self.spatial_lens.on_name_backspace();
                            }
                            _ => {
                                if let Some(text) = event.text.as_deref() {
                                    self.spatial_lens.on_name_text_input(text);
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
                        self.spatial_lens.visible = !self.spatial_lens.visible;
                        if self.spatial_lens.visible {
                            let (eye, look) = self.eye_and_look();
                            place_in_front_of_eye(&mut self.spatial_lens, eye, look, 1.4);
                            let ray = desktop_look_ray(eye, look);
                            self.spatial_laser
                                .snap_direction([ray.dir.x, ray.dir.y, ray.dir.z]);
                            let frame = FrameViewPair::new(
                                self.shared.epoch.display_frame_snapshot(),
                                self.shared.scene_store.load(),
                            );
                            if let Some(eid) = scrub_selected_entity(&mut self.spatial_lens, &frame)
                            {
                                self.shared.pending_local.clear(eid);
                            }
                            // SoftLease chrome before first pack (avoid 1–2 frame lag · x00f3).
                            // `place_in_front_of_eye` already reset lod_level=0 — no refresh_lod.
                            self.refresh_soft_lease_chrome();
                            let pending = self
                                .shared
                                .pending_edits
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            let _ = pack_personal_lens_with_frame(
                                &mut self.spatial_lens,
                                &frame,
                                &pending,
                                &self.shared.epoch,
                                &mut self.spatial_headers,
                                &mut self.spatial_prims,
                            );
                            let smooth_ray = Ray {
                                origin: ray.origin,
                                dir: glam::Vec3::from_array(self.spatial_laser.smoothed_dir)
                                    .normalize_or_zero(),
                            };
                            // Same forward as place/snap — Grab gate from real pick, not assumed.
                            self.spatial_lens_hit_t = crate::spatial_lens::pick_panel(
                                smooth_ray,
                                &self.spatial_headers,
                                &self.spatial_prims,
                            )
                            .map(|h| h.t);
                            self.spatial_lens_fresh_pack = true;
                            self.spatial_lens_last_tick = Some(std::time::Instant::now());
                        } else {
                            if let Some(prev) = self.spatial_lens.scrub.take() {
                                self.shared.pending_local.clear(prev.entity_id);
                            }
                            self.spatial_lens.reset_transient_ui();
                            self.inspector_scrub_primary_was_down = false;
                            self.spatial_headers.clear();
                            self.spatial_prims.clear();
                            self.spatial_lens_hit_t = None;
                            self.spatial_lens_last_tick = None;
                            self.spatial_lens_fresh_pack = false;
                        }
                        log::info!("spatial_lens visible={}", self.spatial_lens.visible);
                    }
                    if pressed
                        && !event.repeat
                        && code == KeyCode::KeyF
                        && self.spatial_lens.visible
                        && !self.ui.state.open
                    {
                        self.activate_spatial_lens_binding();
                    }
                    if escape_toggles_dash(pressed, event.repeat, is_synthetic)
                        && code == KeyCode::Escape
                    {
                        if self.context_radial.open {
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
                let laser_draw = self.desktop_laser_draw(world_hit_t);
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
                let rendered = if let Some(gpu) = self.gpu.as_mut() {
                    #[cfg(feature = "xr-emulator")]
                    let emu_sbs = emu_sbs_holder.as_ref().and_then(|f| f.latest_sbs_view());
                    match gpu.render(
                        &mut self.ui,
                        &self.shared,
                        highlight,
                        &frame_pair,
                        &self.spatial_lens,
                        &self.spatial_headers,
                        &self.spatial_prims,
                        &mut self.dash_pack,
                        context_view,
                        context_board,
                        hud_toast_layout,
                        hud_help_layout,
                        &mut self.ui_upload_headers,
                        &mut self.ui_upload_prims,
                        laser_draw,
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
            .overlay_asset_home_status(&mut self.ui.state.home_status)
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
    ui.state.home_room_id = shared.get_room_id().to_string();
    let prefs = operator_prefs::load();
    ui.state.operator = prefs.operator;
    ui.state.custom_host = prefs.custom_host.clone();
    // Restore Advanced individual mode only for Custom; otherwise re-expand from host.
    ui.state.custom_endpoints_manual =
        prefs.custom_endpoints_manual && prefs.operator == operator_prefs::OperatorKind::Custom;
    if ui.state.custom_endpoints_manual {
        ui.state.set_custom_endpoints(&prefs.endpoints());
    } else {
        ui.state.refresh_custom_endpoints_from_host();
    }
    ui.state.server_operator = prefs.server_operator;
    ui.state.show_desktop_hud_help = prefs.show_desktop_hud_help;
    ui.state.connection_profiles = prefs.recent_profiles();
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
        ui.state.home_logged_in_as = username;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.worlds_in_room = true;
        ui.state.home_status = "In room - use Session for Leave / Host Rescue".into();
        ui.state.worlds_status = "In room - Leave or Host Rescue from Session".into();
    } else {
        ui.state.open = true;
        ui.state.tab = DashTab::Home;
        if authenticated {
            ui.state.home_logged_in_as = username;
            ui.state.shell = OnboardingShell::MainHub;
            ui.state.main_hub_tab = crate::system_ui::MainHubTab::Participation;
            // ASCII hyphen (not em-dash) so this label stays on Tier1 MSDF until i18n lands.
            ui.state.home_status = "Signed in - join a public session".into();
        } else if !prefs.operator_chosen {
            ui.state.shell = OnboardingShell::Step1Operator;
            ui.state.home_status = "Choose where to connect".into();
        } else {
            ui.state.shell = OnboardingShell::Step2Auth;
            ui.state.home_status = "Sign in to continue".into();
        }
    }
    // x0048: sticky asset failure → Home status (not Coin fixture).
    if shared.overlay_asset_home_status(&mut ui.state.home_status) {
        ui.state.open = true;
        ui.state.tab = DashTab::Home;
        if ui.state.shell == OnboardingShell::MainHub {
            ui.state.shell = OnboardingShell::Dash;
        }
    }
    // Seed SharedState so XR can pull the same logical shell before first redraw.
    ui.mark_dash_logic_dirty();
    ui.push_dash_logic(&shared);
    let last_owns_input = role.owns_input(&shared.presentation);
    let boot_catalog = ui.state.shell == OnboardingShell::MainHub
        && ui.state.home_logged_in_as.is_some()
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
        look_captured: false,
        device_look_active: false,
        pending_cursor_look: (0.0, 0.0),
        skip_cursor_warp: false,
        last_cursor: None,
        blank_cursor: None,
        held_grab: None,
        grab_needs_release: false,
        grab_down: false,
        lmb_grab_armed: false,
        context_radial: ContextRadialState::default(),
        context_view: AdaptedLayout::default(),
        context_board: None,
        context_pointer: (480.0, 270.0),
        context_leave_miss: 0,
        dash_pack: DashPanelPack::default(),
        ui_upload_headers: Vec::new(),
        ui_upload_prims: Vec::new(),
        last_grab_miss_log: None,
        hud_toast: hud_toast::HudToastState::default(),
        hud_help: hud_help::HudHelpState::default(),
        last_inspector_scrub_put: None,
        auth_job: None,
        waiting_session_job: None,
        last_owns_input,
        mesh_epoch: 0,
        pending_room_bind: None,
        room_bind_progress_painted: false,
        ime_allowed_latched: false,
        ime_suppress_key_text: None,
        spatial_lens: SpatialLensState::default(),
        spatial_laser: HandLaserState::default(),
        spatial_laser_cfg: laser_cfg,
        spatial_headers: Vec::new(),
        spatial_prims: Vec::new(),
        spatial_lens_hit_t: None,
        spatial_lens_last_tick: None,
        spatial_lens_fresh_pack: false,
        inspector_scrub_primary_was_down: false,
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

        // World hit -> Grab cursor.
        let world = resolve_desktop_laser_draw(DesktopLaserInput {
            world_hit_t: Some(2.5),
            ..base()
        })
        .expect("world hit");
        assert_eq!(world.cursor, LaserCursorKind::Grab);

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
