//! Single-draw-call 3D Gizmo overlay triangle mesh generation.

use std::f32::consts::TAU;

use glam::{Quat, Vec3};

use super::snap::{orthonormal_basis, GizmoAxis, GizmoMode};

/// Single colored vertex for `wgpu_overlays::GizmoOverlay` (triangle list).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GizmoVertex {
    pub pos: [f32; 3],
    pub color: [f32; 4],
}

/// CPU-built triangle mesh for a 3D Gizmo + optional multi-selection highlight markers.
#[derive(Clone, Debug, Default)]
pub struct GizmoMeshData {
    pub vertices: Vec<GizmoVertex>,
    pub indices: Vec<u32>,
    /// Monotonic generation stamped on rebuild so GPU overlay can skip redundant buffer writes.
    pub generation: u64,
}

impl GizmoMeshData {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

/// Build the 3D triangle mesh for the Gizmo at `(origin, orient, scale)` in `mode`,
/// plus small cyan diamond markers on secondary multi-selected entities.
#[cfg(test)]
pub fn build_gizmo_mesh(
    origin: Vec3,
    orient: Quat,
    mode: GizmoMode,
    gizmo_scale: f32,
    highlighted: Option<GizmoAxis>,
    secondary_markers: &[Vec3],
) -> GizmoMeshData {
    let mut mesh = GizmoMeshData {
        vertices: Vec::with_capacity(512),
        indices: Vec::with_capacity(1024),
        generation: 1,
    };
    build_gizmo_mesh_into(
        &mut mesh,
        origin,
        orient,
        mode,
        gizmo_scale,
        highlighted,
        secondary_markers,
    );
    mesh
}

/// Populate `mesh` in place (clearing prior geometry while reusing heap capacity).
pub fn build_gizmo_mesh_into(
    mesh: &mut GizmoMeshData,
    origin: Vec3,
    orient: Quat,
    mode: GizmoMode,
    gizmo_scale: f32,
    highlighted: Option<GizmoAxis>,
    secondary_markers: &[Vec3],
) {
    mesh.vertices.clear();
    mesh.indices.clear();
    if !origin.is_finite() || !orient.is_finite() || !gizmo_scale.is_finite() || gizmo_scale <= 0.0
    {
        return;
    }

    // Small white center pivot cube so origin is clearly anchored.
    push_box(
        mesh,
        origin,
        orient,
        Vec3::splat(0.06 * gizmo_scale),
        [0.96, 0.96, 0.98, 0.95],
    );

    match mode {
        GizmoMode::Translate => {
            let shaft_r = 0.028 * gizmo_scale;
            let shaft_len = 0.82 * gizmo_scale;
            let head_r = 0.085 * gizmo_scale;
            let head_len = 0.24 * gizmo_scale;
            for axis in GizmoAxis::ALL {
                let dir = (orient * axis.unit_vec()).normalize_or_zero();
                let color = axis.color(highlighted == Some(axis));
                push_prism_segment(
                    mesh,
                    origin + dir * (0.06 * gizmo_scale),
                    origin + dir * shaft_len,
                    shaft_r,
                    color,
                );
                push_cone(mesh, origin + dir * shaft_len, dir, head_r, head_len, color);
            }
        }
        GizmoMode::Rotate => {
            let ring_r = 0.85 * gizmo_scale;
            let tube_r = 0.026 * gizmo_scale;
            for axis in GizmoAxis::ALL {
                let normal = (orient * axis.unit_vec()).normalize_or_zero();
                let color = axis.color(highlighted == Some(axis));
                push_ring(mesh, origin, normal, ring_r, tube_r, 32, color);
            }
        }
        GizmoMode::Scale => {
            let shaft_r = 0.028 * gizmo_scale;
            let shaft_len = 0.84 * gizmo_scale;
            let tip_half = 0.075 * gizmo_scale;
            for axis in GizmoAxis::ALL {
                let dir = (orient * axis.unit_vec()).normalize_or_zero();
                let color = axis.color(highlighted == Some(axis));
                push_prism_segment(
                    mesh,
                    origin + dir * (0.06 * gizmo_scale),
                    origin + dir * shaft_len,
                    shaft_r,
                    color,
                );
                push_box(
                    mesh,
                    origin + dir * (shaft_len + tip_half),
                    orient,
                    Vec3::splat(tip_half),
                    color,
                );
            }
        }
    }

    // Secondary multi-select markers (bright cyan cubes at each selected entity center).
    let marker_half = Vec3::splat(0.055 * gizmo_scale);
    for &p in secondary_markers {
        if p.is_finite() {
            push_box(
                mesh,
                p,
                Quat::IDENTITY,
                marker_half,
                [0.20, 0.92, 1.0, 0.92],
            );
        }
    }
}

fn push_prism_segment(mesh: &mut GizmoMeshData, a: Vec3, b: Vec3, radius: f32, color: [f32; 4]) {
    let dir = (b - a).normalize_or_zero();
    if dir.length_squared() < 0.5 {
        return;
    }
    let (u, v) = orthonormal_basis(dir);
    let base = mesh.vertices.len() as u32;
    let offsets = [u * radius, v * radius, -u * radius, -v * radius];
    for &off in &offsets {
        mesh.vertices.push(GizmoVertex {
            pos: (a + off).to_array(),
            color,
        });
    }
    for &off in &offsets {
        mesh.vertices.push(GizmoVertex {
            pos: (b + off).to_array(),
            color,
        });
    }
    for i in 0..4u32 {
        let next = (i + 1) % 4;
        let a0 = base + i;
        let a1 = base + next;
        let b0 = base + 4 + i;
        let b1 = base + 4 + next;
        mesh.indices.extend_from_slice(&[a0, a1, b1, a0, b1, b0]);
    }
}

fn push_cone(
    mesh: &mut GizmoMeshData,
    base_center: Vec3,
    dir: Vec3,
    radius: f32,
    height: f32,
    color: [f32; 4],
) {
    let (u, v) = orthonormal_basis(dir);
    let sides = 8u32;
    let base_idx = mesh.vertices.len() as u32;
    let tip = base_center + dir * height;
    mesh.vertices.push(GizmoVertex {
        pos: tip.to_array(),
        color,
    });
    mesh.vertices.push(GizmoVertex {
        pos: base_center.to_array(),
        color,
    });
    for i in 0..sides {
        let ang = (i as f32 / sides as f32) * TAU;
        let p = base_center + (u * ang.cos() + v * ang.sin()) * radius;
        mesh.vertices.push(GizmoVertex {
            pos: p.to_array(),
            color,
        });
    }
    let tip_idx = base_idx;
    let center_idx = base_idx + 1;
    let ring_start = base_idx + 2;
    for i in 0..sides {
        let r0 = ring_start + i;
        let r1 = ring_start + ((i + 1) % sides);
        mesh.indices.extend_from_slice(&[tip_idx, r0, r1]);
        mesh.indices.extend_from_slice(&[center_idx, r1, r0]);
    }
}

fn push_ring(
    mesh: &mut GizmoMeshData,
    center: Vec3,
    normal: Vec3,
    radius: f32,
    tube_r: f32,
    segments: u32,
    color: [f32; 4],
) {
    let (u, v) = orthonormal_basis(normal);
    for i in 0..segments {
        let a0 = (i as f32 / segments as f32) * TAU;
        let a1 = ((i + 1) as f32 / segments as f32) * TAU;
        let p0 = center + (u * a0.cos() + v * a0.sin()) * radius;
        let p1 = center + (u * a1.cos() + v * a1.sin()) * radius;
        push_prism_segment(mesh, p0, p1, tube_r, color);
    }
}

fn push_box(mesh: &mut GizmoMeshData, center: Vec3, orient: Quat, half: Vec3, color: [f32; 4]) {
    let base = mesh.vertices.len() as u32;
    let corners = [
        Vec3::new(-half.x, -half.y, -half.z),
        Vec3::new(half.x, -half.y, -half.z),
        Vec3::new(half.x, half.y, -half.z),
        Vec3::new(-half.x, half.y, -half.z),
        Vec3::new(-half.x, -half.y, half.z),
        Vec3::new(half.x, -half.y, half.z),
        Vec3::new(half.x, half.y, half.z),
        Vec3::new(-half.x, half.y, half.z),
    ];
    for c in corners {
        let p = center + orient * c;
        mesh.vertices.push(GizmoVertex {
            pos: p.to_array(),
            color,
        });
    }
    const FACES: [[u32; 6]; 6] = [
        [0, 2, 1, 0, 3, 2],
        [4, 5, 6, 4, 6, 7],
        [0, 1, 5, 0, 5, 4],
        [2, 3, 7, 2, 7, 6],
        [0, 4, 7, 0, 7, 3],
        [1, 2, 6, 1, 6, 5],
    ];
    for f in FACES {
        for &idx in &f {
            mesh.indices.push(base + idx);
        }
    }
}
