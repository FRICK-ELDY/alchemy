//! `DesktopGpu` swapchain, 3D world / pre-room garden, and SpatialLens/overlay frame rendering.

use std::sync::Arc;

use anyhow::{Context, Result};
use winit::window::Window;

use crate::context_radial;
use crate::dual_editor::DualEditorRenderer;
use crate::gateway_scene::{
    GardenFrameInput, GardenRenderOutcome, GardenSceneryFrame, GatewaySceneRenderer,
};
use crate::mesh::CpuMesh;
use crate::scene::{
    create_depth_view, create_wgpu_for_window, desktop_camera_position, desktop_display_eye,
    DesktopPov, SceneGpu, SharedState,
};
use crate::spatial_lens::{FrameViewPair, SpatialLensGpu, SpatialLensState};
use crate::surface::xr::input::LASER_RADIUS;
use crate::surface::xr::wgpu_overlays::{GizmoOverlay, LaserBeamDraw, LaserBeamOverlay};
use crate::system_ui::dash_panel::{
    context_board_world_matrix, DashPanelPack, DesktopViewportSnapshot,
};
use crate::system_ui::paint::AdaptedLayout;
use crate::system_ui::SystemUi;

use super::overlay::{
    append_fallback_static_dash_prims, push_screen_overlay_panel, screen_panel_header,
};

/// Field order = drop order (Rust: struct fields drop **first → last**, not reverse).
/// So Device/`Instance` stay alive while Surface / Lens / depth views tear down.
pub(in crate::surface::desktop) struct DesktopGpu {
    pub(in crate::surface::desktop) surface: wgpu::Surface<'static>,
    /// Zero-SubSlot 3D instanced FormulaNode cards & Bezier wires (s-913; drops before `spatial_lens`).
    pub(in crate::surface::desktop) dual_editor: DualEditorRenderer,
    /// Client-local pre-room onboarding garden (s-981; independent lifecycle + fallback).
    pub(in crate::surface::desktop) gateway_scene: GatewaySceneRenderer,
    /// Spatial Lens Uber-SDF pipeline (x00ba); personal panels only.
    pub(in crate::surface::desktop) spatial_lens: SpatialLensGpu,
    /// Desktop ShowInDesktop laser beam + tip cursor overlay (#556).
    pub(in crate::surface::desktop) laser: LaserBeamOverlay,
    /// 3D Direct-Manipulation Gizmo overlay (S14).
    pub(in crate::surface::desktop) gizmo: GizmoOverlay,
    pub(in crate::surface::desktop) depth_view: wgpu::TextureView,
    pub(in crate::surface::desktop) config: wgpu::SurfaceConfiguration,
    /// Billboard nameplate pack cache (#574; pure CPU memory).
    pub(in crate::surface::desktop) nameplate_cache: crate::nameplate::NameplateCache,
    /// Outlives `surface` (must not be dropped at end of `new`).
    pub(in crate::surface::desktop) _instance: wgpu::Instance,
    /// Device/queue owner — declared last so it drops last.
    pub(in crate::surface::desktop) scene: SceneGpu,
    #[cfg(feature = "xr-emulator")]
    pub(in crate::surface::desktop) emu_blit: Option<crate::surface::xr_emu::EmuBlitPipeline>,
}

impl DesktopGpu {
    pub(in crate::surface::desktop) async fn new(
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
        let gateway_scene = GatewaySceneRenderer::new(&scene.device, scene.surface_format).await;
        let laser = LaserBeamOverlay::new(&scene.device, &scene.queue, scene.surface_format);
        let gizmo = GizmoOverlay::new(&scene.device, &scene.queue, scene.surface_format);
        boot_timing.record_span(crate::boot_timing::BootSpan::GpuPipelinesInit, t_pipe);
        Ok(Self {
            surface,
            dual_editor,
            gateway_scene,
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

    pub(in crate::surface::desktop) fn apply_thumbnail_updates(
        &self,
        clear: bool,
        dirty: &[crate::system_ui::catalog_thumbnails::ThumbnailDirtyTile],
    ) {
        if clear {
            self.spatial_lens.clear_thumbnail_atlas(&self.scene.queue);
        }
        if !dirty.is_empty() {
            let slices: Vec<(u32, u32, u32, u32, &[u8])> = dirty
                .iter()
                .map(|t| (t.x, t.y, t.w, t.h, t.rgba.as_slice()))
                .collect();
            self.spatial_lens
                .upload_thumbnail_dirty(&self.scene.queue, &slices);
        }
    }

    pub(in crate::surface::desktop) fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.scene.device, &self.config);
        self.depth_view = create_depth_view(&self.scene.device, width, height);
    }

    #[allow(clippy::too_many_arguments)] // frame inputs: viewport + lens + dash/context packs + upload scratch
    pub(in crate::surface::desktop) fn render(
        &mut self,
        ui: &mut SystemUi,
        shared: &crate::scene::SharedState,
        viewport: DesktopViewportSnapshot,
        garden: GardenFrameInput,
        garden_scenery: &GardenSceneryFrame<'_>,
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
        node_browser: &mut crate::node_browser::NodeBrowserController,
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
    ) -> Result<bool> {
        if viewport.suspended {
            return Ok(false);
        }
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
            return Ok(false);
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

        // Single Desktop viewport snapshot shared across draw, hit, clip, IME, and surface cache (s-975).
        let cw = viewport.canvas_w;
        let ch = viewport.canvas_h;
        let mut dash_static_storage: Option<u32> = None;
        let mut dash_hud_storage: Option<u32> = None;
        let mut hud_toast_storage: Option<u32> = None;
        let mut hud_help_storage: Option<u32> = None;
        let mut pending_surface_bake: Option<(
            crate::spatial_lens::GpuPanelHeader,
            crate::spatial_lens::SurfaceCacheKey,
        )> = None;

        // Dash and boards Tier2 atlases are separate (issue #316); begin boards at most once.
        // S24: caller already called `begin_boards_tier2_frame()` before packing the visible Spatial Lens.
        let mut boards_tier2_begun = lens.visible;
        if ui.state.open {
            if let Some((fit_pw, fit_ph)) = viewport.surface_cache_dims() {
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
            }
            // Static layer composites from the 1:1 sRGB offscreen surface cache (1 quad;
            // clean frames skip static prim copy/upload/SDF shading — #574).
            dash_static_storage = Some(upload_headers.len() as u32);
            upload_headers.push(screen_panel_header(cw, ch, 0, 0));
            // Dynamic top-bar HUD overlay (clock / FPS / voice meter): tiny direct overlay
            // composited on top without invalidating the static surface cache (#574).
            if ui.dash_hud_ref().is_some() {
                let hud_panel_index = upload_headers.len() as u16;
                let hud_prim_start = upload_prims.len() as u32;
                let hud_prims = ui.ensure_dash_hud_screen(dash_pack, cw, ch, hud_panel_index);
                if !hud_prims.is_empty() {
                    dash_hud_storage = Some(upload_headers.len() as u32);
                    upload_headers.push(screen_panel_header(
                        cw,
                        ch,
                        hud_prim_start,
                        hud_prims.len() as u32,
                    ));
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

        // Transient HUD toast overlay (renders in both 3D view and Dash so D&D feedback is visible: #407 / s-1153).
        if let Some(toast) = hud_toast {
            hud_toast_storage =
                push_screen_overlay_panel(dash_pack, toast, cw, ch, upload_headers, upload_prims);
        }

        // Transient idle controls hint HUD (Desktop 3D view only, mutually exclusive with Dash: #361).
        if !ui.state.open {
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
        let _ = node_browser.pack_panel(
            dash_pack,
            upload_headers,
            upload_prims,
            &mut boards_tier2_begun,
        );

        let mut encoder = self
            .scene
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let clear = wgpu::Color {
            r: 0.05,
            g: 0.06,
            b: 0.09,
            a: 1.0,
        };

        let drew_garden = matches!(
            self.gateway_scene.render_if_visible(
                &self.scene.queue,
                &mut encoder,
                &frame_view,
                &self.depth_view,
                aspect,
                garden,
                garden_scenery,
            ),
            GardenRenderOutcome::Drawn { .. }
        );
        if !drew_garden {
            // Once per frame (not inside draw_world — XR shares that path per-eye).
            self.scene
                .set_local_avatar_first_person(desktop_pov == DesktopPov::FirstPerson);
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
                    append_fallback_static_dash_prims(
                        dash_pack,
                        dash_static_storage,
                        upload_headers,
                        upload_prims,
                    );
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
            let dash_vp = viewport.view_proj();
            let mut screen_overrides = [(0u32, glam::Mat4::IDENTITY); 4];
            let mut override_len = 0usize;
            for idx in [
                dash_static_storage,
                dash_hud_storage,
                hud_toast_storage,
                hud_help_storage,
            ]
            .into_iter()
            .flatten()
            {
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

        let laser_view_proj = if drew_garden {
            crate::gateway_scene::garden_view_proj_for_camera(aspect, garden.camera).2
        } else {
            proj * view
        };
        if let Some(prepared) = laser_draw.and_then(|beam| self.laser.prepare(beam, LASER_RADIUS)) {
            self.laser.draw(
                &mut encoder,
                &frame_view,
                &self.depth_view,
                laser_view_proj,
                prepared,
            );
        }

        self.scene.queue.submit(Some(encoder.finish()));
        frame.present();
        shared.boot_timing.mark_present();
        Ok(drew_garden)
    }
}
