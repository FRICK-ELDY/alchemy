//! Desktop wgpu surface, depth buffer, and overlay pipelines (`DesktopGpu`).
//!
//! Guarantees: owns swapchain surface configuration, depth view, `SceneGpu`, `SpatialLensGpu`,
//! `LaserBeamOverlay`, and `GizmoOverlay` for one Desktop window.
//! Non-guarantees: winit event loop policy, input capture, or session/auth state.

use std::sync::Arc;

use anyhow::{Context, Result};
use winit::window::Window;

use crate::context_radial;
use crate::dual_editor::DualEditorRenderer;
use crate::mesh::CpuMesh;
use crate::scene::{
    create_depth_view, create_wgpu_for_window, desktop_camera_position, desktop_display_eye,
    DesktopPov, SceneGpu, SharedState,
};
use crate::spatial_lens::{FrameViewPair, SpatialLensGpu, SpatialLensState};
use crate::surface::xr::input::LASER_RADIUS;
use crate::surface::xr::wgpu_overlays::{GizmoOverlay, LaserBeamDraw, LaserBeamOverlay};
use crate::system_ui::dash_panel::{
    context_board_world_matrix, desktop_dash_view_proj, DashPanelPack,
};
use crate::system_ui::paint::AdaptedLayout;
use crate::system_ui::SystemUi;

use super::{UI_CANVAS_H, UI_CANVAS_W};

/// Field order = drop order (Rust: struct fields drop **first → last**, not reverse).
/// So Device/`Instance` stay alive while Surface / Lens / depth views tear down.
pub(super) struct DesktopGpu {
    pub(super) surface: wgpu::Surface<'static>,
    /// Zero-SubSlot 3D instanced FormulaNode cards & Bezier wires (s-913; drops before `spatial_lens`).
    pub(super) dual_editor: DualEditorRenderer,
    /// Spatial Lens Uber-SDF pipeline (x00ba); personal panels only.
    pub(super) spatial_lens: SpatialLensGpu,
    /// Desktop ShowInDesktop laser beam + tip cursor overlay (#556).
    pub(super) laser: LaserBeamOverlay,
    /// 3D Direct-Manipulation Gizmo overlay (S14).
    pub(super) gizmo: GizmoOverlay,
    pub(super) depth_view: wgpu::TextureView,
    pub(super) config: wgpu::SurfaceConfiguration,
    /// Billboard nameplate pack cache (#574; pure CPU memory).
    pub(super) nameplate_cache: crate::nameplate::NameplateCache,
    /// Outlives `surface` (must not be dropped at end of `new`).
    pub(super) _instance: wgpu::Instance,
    /// Device/queue owner — declared last so it drops last.
    pub(super) scene: SceneGpu,
    #[cfg(feature = "xr-emulator")]
    pub(super) emu_blit: Option<crate::surface::xr_emu::EmuBlitPipeline>,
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
    pub(super) async fn new(
        window: Arc<Window>,
        mesh: &CpuMesh,
        shared: Arc<SharedState>,
        #[cfg(feature = "xr-emulator")] emu: Option<&crate::surface::xr_emu::EmuShared>,
    ) -> Result<Self> {
        let boot_timing = Arc::clone(&shared.boot_timing);
        let t_wgpu = std::time::Instant::now();
        let (instance, surface, _adapter, device, queue, config, format) =
            create_wgpu_for_window(Arc::clone(&window)).await?;
        boot_timing.record_span(crate::boot_timing::BootSpan::WgpuDeviceInit, t_wgpu);
        let t_pipe = std::time::Instant::now();
        #[cfg(feature = "xr-emulator")]
        let emu_blit = if let Some(shared_emu) = emu {
            shared_emu
                .handoff
                .publish(crate::surface::xr_emu::EmuGpuOffer {
                    device: device.clone(),
                    queue: queue.clone(),
                    format,
                });
            Some(crate::surface::xr_emu::EmuBlitPipeline::new(
                &device, format,
            )?)
        } else {
            None
        };
        let depth_view = create_depth_view(&device, config.width, config.height);
        let scene = SceneGpu::from_device(device, queue, format, mesh, shared)?;
        let spatial_lens = SpatialLensGpu::new(&scene.device, &scene.queue, scene.surface_format)?;
        let (msdf_view, msdf_samp) = spatial_lens.msdf_atlas();
        let dual_editor =
            DualEditorRenderer::new(&scene.device, scene.surface_format, msdf_view, msdf_samp);
        let laser = LaserBeamOverlay::new(&scene.device, &scene.queue, scene.surface_format);
        let gizmo = GizmoOverlay::new(&scene.device, &scene.queue, scene.surface_format);
        boot_timing.record_span(crate::boot_timing::BootSpan::GpuPipelinesInit, t_pipe);
        Ok(Self {
            surface,
            dual_editor,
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

    pub(super) fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.scene.device, &self.config);
        self.depth_view = create_depth_view(&self.scene.device, width, height);
    }

    #[allow(clippy::too_many_arguments)] // frame inputs: lens + dash/context packs + upload scratch
    pub(super) fn render(
        &mut self,
        ui: &mut SystemUi,
        shared: &crate::scene::SharedState,
        highlight_entity: Option<u32>,
        frame_pair: &FrameViewPair,
        lens: &SpatialLensState,
        lens_headers: &[crate::spatial_lens::GpuPanelHeader],
        lens_prims: &[crate::spatial_lens::GpuUiPrim],
        dash_pack: &mut DashPanelPack,
        world_ui: &mut crate::world_ui::UixEngine,
        world_ui_hover: crate::world_ui::WorldUiHoverState,
        world_ui_volatile: &crate::world_ui::WorldUiVolatileState,
        dual_editor_inter: &crate::dual_editor::DualEditorInteraction,
        context_uix: Option<(
            &mut context_radial::ContextRadialUix,
            &context_radial::ContextRadialState,
        )>,
        context_board: Option<(glam::Vec3, glam::Quat)>,
        hud_toast: Option<&AdaptedLayout>,
        hud_help: Option<&AdaptedLayout>,
        upload_headers: &mut Vec<crate::spatial_lens::GpuPanelHeader>,
        upload_prims: &mut Vec<crate::spatial_lens::GpuUiPrim>,
        laser_draw: Option<LaserBeamDraw>,
        gizmo_mesh: Option<&alchemy_client_core::gizmo::GizmoMeshData>,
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
            shared.boot_timing.mark_present();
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
        } else if let (Some((ctx_uix, ctx_state)), Some((center, orient))) =
            (context_uix, context_board)
        {
            if !boards_tier2_begun {
                dash_pack.begin_boards_tier2_frame();
                boards_tier2_begun = true;
            }
            ctx_uix.sync_and_append(
                ctx_state,
                context_board_world_matrix(center, orient),
                boards_tier2_begun,
                Some((
                    &mut dash_pack.tier2_boards,
                    crate::spatial_lens::Tier2GpuSlot::Boards,
                )),
                upload_headers,
                upload_prims,
            );
        }

        // Transient in-world HUD overlays (Desktop 3D view only, mutually exclusive with Dash: #407 / #361).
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
        // Face boards toward the render camera (TPS offset when s-700 ThirdPerson).
        let eye_pos = desktop_camera_position(eye.position(), look, desktop_pov);
        {
            let anchors = shared.remote_nameplate_anchors();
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

        // World-space component-driven UIX (`Canvas` / `LayoutElement` / `Mask` / `Button` / `Checkbox` / `Slider` / `ScrollRect` / `Text`).
        {
            if !boards_tier2_begun
                && world_ui.needs_tier2_rebake(&frame_pair.scene, world_ui_volatile)
            {
                dash_pack.begin_boards_tier2_frame();
                boards_tier2_begun = true;
            }
            world_ui.sync_with_volatile(
                &frame_pair.scene,
                crate::world_ui::UixPoseSource::Shared {
                    shared,
                    display: frame_pair.display.as_deref(),
                },
                Some(eye_pos),
                world_ui_hover,
                world_ui_volatile,
                boards_tier2_begun,
                Some((
                    &mut dash_pack.tier2_boards,
                    crate::spatial_lens::Tier2GpuSlot::Boards,
                )),
            );
            world_ui.append_to_upload(upload_headers, upload_prims);
        }

        let enc_desc = wgpu::CommandEncoderDescriptor {
            label: Some("desktop-encoder"),
        };
        let mut encoder = self.scene.device.create_command_encoder(&enc_desc);
        let clear = wgpu::Color {
            r: 0.05,
            g: 0.06,
            b: 0.09,
            a: 1.0,
        };

        // Once per frame (not inside draw_world — XR shares that path per-eye).
        self.scene.sync_epoch_gpu(&mut encoder);
        self.scene.apply_frame_material_light(frame_pair);
        self.scene.draw_world(
            &mut encoder,
            &frame_view,
            &self.depth_view,
            view,
            proj,
            wgpu::LoadOp::Clear(clear),
            highlight_entity,
        );

        self.dual_editor.sync_and_draw_desktop(
            &self.scene,
            shared,
            frame_pair,
            Some(dual_editor_inter),
            &mut encoder,
            &frame_view,
            &self.depth_view,
            view,
            proj,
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
        shared.boot_timing.mark_present();
        Ok(())
    }
}
