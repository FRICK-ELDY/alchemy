//! Surface-facing facade combining [`DualEditorPacker`] and [`DualEditorGpu`] (s-913).
//!
//! Guarantees:
//! - Single-call dirty-gated `sync_and_upload` before per-eye `draw` calls.
//! - Zero draw calls when Packed or visibility toggle OFF.
//!
//! Non-guarantees:
//! - Camera / OpenXR swapchain lifecycle (owned by caller surface).

#![forbid(unsafe_code)]

use alchemy_shared_sim::SceneStore;
use glam::Mat4;

use super::gpu::DualEditorGpu;
use super::interact::DualEditorInteraction;
use super::pack::DualEditorPacker;
use super::pose::PoseSource;

/// Combined CPU packer + 3-draw-call GPU renderer owned by Desktop / XR surfaces.
pub struct DualEditorRenderer {
    packer: DualEditorPacker,
    gpu: DualEditorGpu,
}

impl DualEditorRenderer {
    pub fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        msdf_view: &wgpu::TextureView,
        msdf_samp: &wgpu::Sampler,
    ) -> Self {
        Self {
            packer: DualEditorPacker::new(),
            gpu: DualEditorGpu::new(device, surface_format, msdf_view, msdf_samp),
        }
    }

    /// Sync from `SceneStore` with optional local drag/wire preview and upload dirty buffers (s-914).
    pub fn sync_and_upload_with_interaction(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        store: &SceneStore,
        pose_source: PoseSource<'_>,
        interaction: Option<&DualEditorInteraction>,
    ) {
        let _ = self
            .packer
            .sync_with_interaction(store, pose_source, interaction);
        self.gpu.upload(device, queue, &self.packer);
    }

    /// Draw up to 3 constant instanced passes for one eye (`view` in world space).
    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view: Mat4,
        proj: Mat4,
    ) {
        self.gpu
            .draw(encoder, queue, color_view, depth_view, view, proj);
    }

    /// Single-eye convenience (`sync_and_upload` followed by `draw`) for Desktop surface.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_and_draw_desktop(
        &mut self,
        scene: &crate::scene::SceneGpu,
        shared: &crate::scene::SharedState,
        frame_pair: &crate::spatial_lens::FrameViewPair,
        interaction: Option<&DualEditorInteraction>,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view: Mat4,
        proj: Mat4,
    ) {
        let pose_source = PoseSource::Shared {
            shared,
            display: frame_pair.display.as_deref(),
        };
        self.sync_and_upload_with_interaction(
            &scene.device,
            &scene.queue,
            &frame_pair.scene,
            pose_source,
            interaction,
        );
        self.draw(encoder, &scene.queue, color_view, depth_view, view, proj);
    }
}
