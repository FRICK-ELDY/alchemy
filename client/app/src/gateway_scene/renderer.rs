//! Fail-safe Desktop wrapper around [`super::gpu::GatewaySceneGpu`] (s-981 / s-984 / s-985).
//!
//! Guarantees:
//! - Degrades cleanly to `Fallback` if GPU pipeline initialization fails so the clear background
//!   + Dash menu always remain operable.
//! - Encodes 0 garden draw calls when `phase != Active` or `should_render_garden(visibility)` is `false`.
//!
//! Non-guarantees:
//! - Direct wgpu pipeline construction (see `gpu.rs` and `scenery/gpu.rs`).

#![forbid(unsafe_code)]

use anyhow::Result;

use super::gpu::GatewaySceneGpu;
use super::handoff::GardenLifecyclePhase;
use super::lifecycle::{should_render_garden, GardenFrameInput, GardenRenderOutcome};
use super::scenery::GardenSceneryFrame;

enum RendererInner {
    Ready(Box<GatewaySceneGpu>),
    Fallback,
}

/// Fail-safe Desktop wrapper around [`GatewaySceneGpu`].
///
/// Guarantees that initialization errors degrade cleanly to `Fallback` so the application keeps
/// rendering the lightweight clear background + Dash menu.
pub struct GatewaySceneRenderer {
    inner: RendererInner,
}

impl GatewaySceneRenderer {
    /// Attempt to initialize [`GatewaySceneGpu`], falling back cleanly on error.
    pub async fn new(device: &wgpu::Device, surface_format: wgpu::TextureFormat) -> Self {
        Self::from_init_result(GatewaySceneGpu::new(device, surface_format).await)
    }

    /// Construct from an explicit initialization result (used by unit tests to verify fallback).
    pub fn from_init_result(result: Result<GatewaySceneGpu>) -> Self {
        match result {
            Ok(gpu) => Self {
                inner: RendererInner::Ready(Box::new(gpu)),
            },
            Err(err) => {
                log::warn!(
                    "gateway_scene init failed; falling back to clear background + menu: {err:#}"
                );
                Self {
                    inner: RendererInner::Fallback,
                }
            }
        }
    }

    /// True when the garden GPU pipelines are ready; false when degraded to fallback.
    #[inline]
    pub fn is_ready(&self) -> bool {
        matches!(self.inner, RendererInner::Ready(_))
    }

    /// Clear transient GPU uniform & scenery caches on room entry / Leave / Logout handoff (s-984 / s-985).
    pub fn release_transient_resources(&mut self) {
        if let RendererInner::Ready(gpu) = &mut self.inner {
            gpu.release_transient_resources();
        }
    }

    /// Drop GPU pipelines and buffers permanently on application exit (s-984).
    pub fn shutdown(&mut self) {
        self.inner = RendererInner::Fallback;
    }

    /// Render the garden iff `garden.phase` is `Active`, `garden.visibility` allows it, and GPU is ready.
    #[allow(clippy::too_many_arguments)]
    pub fn render_if_visible(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        aspect: f32,
        garden: GardenFrameInput,
        scenery: &GardenSceneryFrame<'_>,
    ) -> GardenRenderOutcome {
        if garden.phase != GardenLifecyclePhase::Active || !should_render_garden(garden.visibility)
        {
            return GardenRenderOutcome::SkippedHidden;
        }
        match &mut self.inner {
            RendererInner::Ready(gpu) => {
                let draw_calls = gpu.draw(
                    queue, encoder, color_view, depth_view, aspect, garden, scenery,
                );
                GardenRenderOutcome::Drawn { draw_calls }
            }
            RendererInner::Fallback => GardenRenderOutcome::FallbackBackground,
        }
    }

    /// Render one OpenXR stereo eye iff `garden.phase` is `Active`, `garden.visibility` allows it,
    /// and GPU pipelines are ready (s-995).
    #[allow(clippy::too_many_arguments)]
    pub fn render_stereo_eye_if_visible(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view_stage: glam::Mat4,
        proj: glam::Mat4,
        aspect: f32,
        garden: GardenFrameInput,
        scenery: &GardenSceneryFrame<'_>,
        first_eye: bool,
    ) -> GardenRenderOutcome {
        if garden.phase != GardenLifecyclePhase::Active || !should_render_garden(garden.visibility)
        {
            return GardenRenderOutcome::SkippedHidden;
        }
        match &mut self.inner {
            RendererInner::Ready(gpu) => {
                let draw_calls = gpu.draw_stereo_eye(
                    queue, encoder, color_view, depth_view, view_stage, proj, aspect, garden,
                    scenery, first_eye,
                );
                GardenRenderOutcome::Drawn { draw_calls }
            }
            RendererInner::Fallback => GardenRenderOutcome::FallbackBackground,
        }
    }
}
