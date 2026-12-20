//! Multi-slot pre-allocated Bezier laser + tip cursor overlay (shared by XR and Desktop · #556).
//!
//! Guarantees: up to [`LASER_BEAM_SLOTS`] beams prepare into distinct GPU slots so a single
//! submit does not clobber earlier `queue.write_buffer` uploads across stereo eyes.
//! Non-guarantees: Bezier tube vertex math (see [`super::laser_geometry`]).

use glam::{Mat4, Quat, Vec3};

use super::laser_geometry::{
    build_laser_curve_vertices, create_laser_cursor_resources, create_laser_curve_resources,
    laser_curve_is_drawable, LaserBeamDraw, LASER_BEAM_SLOTS, LASER_COLOR, LASER_CURSOR_INDICES,
    LASER_CURVE_INDICES,
};
use super::pipelines::{begin_load_pass, create_flat_bgl, create_flat_pipeline, write_uniforms};

/// Frame-local handle returned by [`LaserBeamOverlay::prepare`] for per-eye / desktop draw.
#[derive(Clone, Copy, Debug)]
pub struct PreparedLaser {
    slot: usize,
    tip_pos: Vec3,
    cursor_radius: f32,
    cursor_color: [f32; 4],
}

/// Per-slot GPU resources so multiple beams can share one encoder/submit without VBO/UBO stomping.
struct LaserBeamSlot {
    curve_vbo: wgpu::Buffer,
    curve_ubo: wgpu::Buffer,
    curve_bg: wgpu::BindGroup,
    cursor_ubo: wgpu::Buffer,
    cursor_bg: wgpu::BindGroup,
}

/// Standalone pre-allocated Bezier laser + tip cursor overlay (shared by XR and Desktop · #556).
///
/// Up to [`LASER_BEAM_SLOTS`] beams can be prepared into distinct slots before the per-eye loop
/// so a single submit does not clobber earlier `queue.write_buffer` uploads.
pub struct LaserBeamOverlay {
    queue: wgpu::Queue,
    flat_pipeline: wgpu::RenderPipeline,
    curve_ibo: wgpu::Buffer,
    cursor_vbo: wgpu::Buffer,
    cursor_ibo: wgpu::Buffer,
    slots: [LaserBeamSlot; LASER_BEAM_SLOTS],
}

impl LaserBeamOverlay {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let flat_bgl = create_flat_bgl(device);
        let flat_pipeline = create_flat_pipeline(device, &flat_bgl, format);
        Self::from_flat_pipeline(device, queue.clone(), &flat_bgl, flat_pipeline)
    }

    pub(super) fn from_flat_pipeline(
        device: &wgpu::Device,
        queue: wgpu::Queue,
        flat_bgl: &wgpu::BindGroupLayout,
        flat_pipeline: wgpu::RenderPipeline,
    ) -> Self {
        let (_, curve_ibo, _, _) = create_laser_curve_resources(device, flat_bgl);
        let (cursor_vbo, cursor_ibo, _, _) = create_laser_cursor_resources(device, flat_bgl);
        let slots = std::array::from_fn(|_| {
            let (curve_vbo, _, curve_ubo, curve_bg) =
                create_laser_curve_resources(device, flat_bgl);
            let (_, _, cursor_ubo, cursor_bg) = create_laser_cursor_resources(device, flat_bgl);
            LaserBeamSlot {
                curve_vbo,
                curve_ubo,
                curve_bg,
                cursor_ubo,
                cursor_bg,
            }
        });
        Self {
            queue,
            flat_pipeline,
            curve_ibo,
            cursor_vbo,
            cursor_ibo,
            slots,
        }
    }

    /// Uploads curve vertices into slot 0 (Desktop single-beam path).
    pub fn prepare(&self, draw: LaserBeamDraw, radius: f32) -> Option<PreparedLaser> {
        self.prepare_slot(0, draw, radius)
    }

    /// Uploads curve vertices into `slot` (`0..LASER_BEAM_SLOTS`) for multi-beam XR frames.
    pub fn prepare_slot(
        &self,
        slot: usize,
        draw: LaserBeamDraw,
        radius: f32,
    ) -> Option<PreparedLaser> {
        if slot >= LASER_BEAM_SLOTS {
            return None;
        }
        if !laser_curve_is_drawable(draw.curve, radius) {
            return None;
        }
        let verts = build_laser_curve_vertices(draw.curve, radius);
        let gpu = &self.slots[slot];
        self.queue
            .write_buffer(&gpu.curve_vbo, 0, bytemuck::cast_slice(&verts));
        let origin = Vec3::from_array(draw.curve.origin);
        let tip_pos = Vec3::from_array(draw.curve.target);
        let dist = (tip_pos - origin).length();
        Some(PreparedLaser {
            slot,
            tip_pos,
            cursor_radius: draw.cursor.tip_radius(dist),
            cursor_color: draw.cursor.color(),
        })
    }

    /// Prepare up to [`LASER_BEAM_SLOTS`] beams into distinct slots (call once before the eye loop).
    pub fn prepare_many(
        &self,
        draws: &[Option<LaserBeamDraw>],
        radius: f32,
    ) -> [Option<PreparedLaser>; LASER_BEAM_SLOTS] {
        let mut out = [None; LASER_BEAM_SLOTS];
        for (slot, draw) in draws.iter().flatten().enumerate().take(LASER_BEAM_SLOTS) {
            out[slot] = self.prepare_slot(slot, *draw, radius);
        }
        out
    }

    /// Draws the curve and tip cursor for a prepared slot (per-eye `view_proj` → slot UBO).
    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view_proj: Mat4,
        prepared: PreparedLaser,
    ) {
        let Some(gpu) = self.slots.get(prepared.slot) else {
            return;
        };
        write_uniforms(&self.queue, &gpu.curve_ubo, view_proj, LASER_COLOR);
        let cursor_model = Mat4::from_scale_rotation_translation(
            Vec3::splat(prepared.cursor_radius),
            Quat::IDENTITY,
            prepared.tip_pos,
        );
        write_uniforms(
            &self.queue,
            &gpu.cursor_ubo,
            view_proj * cursor_model,
            prepared.cursor_color,
        );
        let mut pass = begin_load_pass(encoder, color_view, depth_view, "overlay-laser-beam");
        pass.set_pipeline(&self.flat_pipeline);
        pass.set_bind_group(0, &gpu.curve_bg, &[]);
        pass.set_vertex_buffer(0, gpu.curve_vbo.slice(..));
        pass.set_index_buffer(self.curve_ibo.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..LASER_CURVE_INDICES as u32, 0, 0..1);

        pass.set_bind_group(0, &gpu.cursor_bg, &[]);
        pass.set_vertex_buffer(0, self.cursor_vbo.slice(..));
        pass.set_index_buffer(self.cursor_ibo.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..LASER_CURSOR_INDICES as u32, 0, 0..1);
    }
}
