//! CPU Bezier laser tube geometry, tip cursor octahedron, and GPU buffer creation (s-554 / #556).
//!
//! Guarantees: zero-heap-allocation 4-sided tube generation using parallel transport so
//! cross-sections stay finite and twist-free across ±Y poles; non-finite curves fail closed.
//! Non-guarantees: multi-slot draw dispatch (see [`super::laser`]).

use glam::{Quat, Vec3};

use crate::spatial_lens::{LaserCursorKind, QuadraticBezier3};

use super::pipelines::OverlayUniforms;

pub const LASER_COLOR: [f32; 4] = [0.15, 0.95, 1.0, 1.0];

/// CPU-side draw description for a Bezier laser beam and its context-sensitive tip cursor (#556).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaserBeamDraw {
    pub curve: QuadraticBezier3,
    pub cursor: LaserCursorKind,
}

/// Max concurrent XR interaction lasers (Primary trigger on each hand).
pub const LASER_BEAM_SLOTS: usize = 2;

/// Segment count for the quadratic Bezier laser tube (s-554).
pub const LASER_BEZIER_SEGMENTS: usize = 16;
const LASER_CURVE_RINGS: usize = LASER_BEZIER_SEGMENTS + 1;
pub(super) const LASER_CURVE_SIDES: usize = 4;
pub(crate) const LASER_CURVE_VERTICES: usize = LASER_CURVE_RINGS * LASER_CURVE_SIDES;
pub(super) const LASER_CURVE_INDICES: usize = LASER_BEZIER_SEGMENTS * LASER_CURVE_SIDES * 6;
pub(super) const LASER_CURSOR_INDICES: usize = 24;

pub(super) fn laser_cursor_octahedron() -> ([[f32; 3]; 6], [u32; LASER_CURSOR_INDICES]) {
    let verts = [
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ];
    let indices = [
        0, 2, 4, 4, 2, 1, 1, 2, 5, 5, 2, 0, // upper hemisphere
        4, 3, 0, 1, 3, 4, 5, 3, 1, 0, 3, 5, // lower hemisphere
    ];
    (verts, indices)
}

pub(super) fn create_laser_cursor_resources(
    device: &wgpu::Device,
    flat_bgl: &wgpu::BindGroupLayout,
) -> (wgpu::Buffer, wgpu::Buffer, wgpu::Buffer, wgpu::BindGroup) {
    use wgpu::util::DeviceExt;
    let (verts, indices) = laser_cursor_octahedron();
    let vbo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("overlay-laser-cursor-vbo"),
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ibo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("overlay-laser-cursor-ibo"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    let ubo = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("overlay-laser-cursor-ubo"),
        size: std::mem::size_of::<OverlayUniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("overlay-laser-cursor-bg"),
        layout: flat_bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: ubo.as_entire_binding(),
        }],
    });
    (vbo, ibo, ubo, bg)
}

pub(super) fn create_laser_curve_resources(
    device: &wgpu::Device,
    flat_bgl: &wgpu::BindGroupLayout,
) -> (wgpu::Buffer, wgpu::Buffer, wgpu::Buffer, wgpu::BindGroup) {
    use wgpu::util::DeviceExt;
    let vbo = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("xr-overlay-laser-curve-vbo"),
        size: (LASER_CURVE_VERTICES * std::mem::size_of::<[f32; 3]>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let indices = laser_curve_indices();
    let ibo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("xr-overlay-laser-curve-ibo"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    let ubo = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("xr-overlay-laser-curve-ubo"),
        size: std::mem::size_of::<OverlayUniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("xr-overlay-laser-curve-bg"),
        layout: flat_bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: ubo.as_entire_binding(),
        }],
    });
    (vbo, ibo, ubo, bg)
}

pub(super) fn laser_curve_indices() -> [u32; LASER_CURVE_INDICES] {
    let mut out = [0u32; LASER_CURVE_INDICES];
    let mut cursor = 0;
    for seg in 0..LASER_BEZIER_SEGMENTS {
        let a = (seg * LASER_CURVE_SIDES) as u32;
        let b = ((seg + 1) * LASER_CURVE_SIDES) as u32;
        for side in 0..LASER_CURVE_SIDES {
            let next = ((side + 1) % LASER_CURVE_SIDES) as u32;
            let s = side as u32;
            let a0 = a + s;
            let a1 = a + next;
            let b0 = b + s;
            let b1 = b + next;
            out[cursor] = a0;
            out[cursor + 1] = a1;
            out[cursor + 2] = b1;
            out[cursor + 3] = a0;
            out[cursor + 4] = b1;
            out[cursor + 5] = b0;
            cursor += 6;
        }
    }
    out
}

fn basis_from_tangent(tan: Vec3) -> (Vec3, Vec3) {
    let ref_up = if tan.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    let right = tan.cross(ref_up).normalize_or_zero();
    let up = right.cross(tan).normalize_or_zero();
    (right, up)
}

pub(super) fn laser_curve_is_drawable(curve: QuadraticBezier3, radius: f32) -> bool {
    if !radius.is_finite() || radius <= 0.0 {
        return false;
    }
    if !curve.origin.iter().all(|c| c.is_finite())
        || !curve.control.iter().all(|c| c.is_finite())
        || !curve.target.iter().all(|c| c.is_finite())
    {
        return false;
    }
    let span = Vec3::from_array(curve.target) - Vec3::from_array(curve.origin);
    let len_sq = span.length_squared();
    span.is_finite() && len_sq.is_finite() && len_sq >= 1e-8
}

/// Generates a 4-sided tube along `curve` in stage space without heap allocation (s-554).
///
/// Uses parallel transport between adjacent tangents so the cross-section never flips
/// when the laser sweeps past ±Y poles.
pub(crate) fn build_laser_curve_vertices(
    curve: QuadraticBezier3,
    radius: f32,
) -> [[f32; 3]; LASER_CURVE_VERTICES] {
    let mut verts = [[0.0f32; 3]; LASER_CURVE_VERTICES];
    let chord = Vec3::from_array(curve.target) - Vec3::from_array(curve.origin);
    let chord_len_sq = chord.length_squared();
    let fallback_tan = if chord.is_finite() && chord_len_sq.is_finite() && chord_len_sq > 1e-12 {
        chord.normalize()
    } else {
        Vec3::NEG_Z
    };

    let mut prev_tan = Vec3::ZERO;
    let mut right = Vec3::X;

    for ring in 0..LASER_CURVE_RINGS {
        let t = ring as f32 / LASER_BEZIER_SEGMENTS as f32;
        let center = Vec3::from_array(curve.sample(t));
        let raw_tan = Vec3::from_array(curve.tangent(t));
        let raw_tan_len_sq = raw_tan.length_squared();
        let tan = if raw_tan.is_finite() && raw_tan_len_sq.is_finite() && raw_tan_len_sq > 1e-12 {
            raw_tan.normalize()
        } else {
            fallback_tan
        };

        let up = if ring == 0 {
            let (r, u) = basis_from_tangent(tan);
            right = r;
            u
        } else {
            let dot = prev_tan.dot(tan).clamp(-1.0, 1.0);
            if dot < -0.999 {
                let (r, u) = basis_from_tangent(tan);
                right = r;
                u
            } else {
                let transported = Quat::from_rotation_arc(prev_tan, tan) * right;
                let u = transported.cross(tan).normalize_or_zero();
                if u.length_squared() > 1e-12 {
                    right = tan.cross(u).normalize_or_zero();
                    u
                } else {
                    let (r, u) = basis_from_tangent(tan);
                    right = r;
                    u
                }
            }
        };
        prev_tan = tan;

        let rx = right * radius;
        let uy = up * radius;
        let base = ring * LASER_CURVE_SIDES;
        verts[base] = (center - rx - uy).to_array();
        verts[base + 1] = (center + rx - uy).to_array();
        verts[base + 2] = (center + rx + uy).to_array();
        verts[base + 3] = (center - rx + uy).to_array();
    }
    verts
}
