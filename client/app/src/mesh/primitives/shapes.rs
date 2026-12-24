//! Procedural unit primitive meshes (cube, sphere, cone, octahedron, error placeholder).

use glam::Vec3;

use super::types::{sanitize_normal, CpuMesh, CpuMeshSubmesh};

fn single_slot_submesh(index_count: usize) -> Vec<CpuMeshSubmesh> {
    vec![CpuMeshSubmesh {
        index_offset: 0,
        index_count: index_count as u32,
        material_slot_index: 0,
        base_color: None,
    }]
}

/// Axis-aligned unit cube (half-extent 0.5) with per-face CCW winding, unit normals, tangents,
/// and UV0. Shared by scene box primitives and [`placeholder_error_mesh`].
pub fn unit_cube_cpu_mesh() -> CpuMesh {
    struct CubeFace {
        quad: [[f32; 3]; 4],
        normal: [f32; 3],
        tangent: [f32; 4],
    }
    // Each face is CCW when viewed from outside: (quad[1] - quad[0]) × (quad[2] - quad[0]) == +normal.
    // With face_uvs = [(0,1), (1,1), (1,0), (0,0)], +U aligns with (quad[1] - quad[0]) == tangent.xyz,
    // and +V aligns with (quad[0] - quad[3]) == cross(normal, tangent.xyz) * tangent.w (w = -1.0).
    #[rustfmt::skip]
    let faces = [
        // -Z: +U = -X, +V = -Y
        CubeFace { quad: [[ 0.5, -0.5, -0.5], [-0.5, -0.5, -0.5], [-0.5,  0.5, -0.5], [ 0.5,  0.5, -0.5]], normal: [ 0.0,  0.0, -1.0], tangent: [-1.0, 0.0,  0.0, -1.0] },
        // +Z: +U = +X, +V = -Y
        CubeFace { quad: [[-0.5, -0.5,  0.5], [ 0.5, -0.5,  0.5], [ 0.5,  0.5,  0.5], [-0.5,  0.5,  0.5]], normal: [ 0.0,  0.0,  1.0], tangent: [ 1.0, 0.0,  0.0, -1.0] },
        // -Y: +U = +X, +V = -Z
        CubeFace { quad: [[-0.5, -0.5, -0.5], [ 0.5, -0.5, -0.5], [ 0.5, -0.5,  0.5], [-0.5, -0.5,  0.5]], normal: [ 0.0, -1.0,  0.0], tangent: [ 1.0, 0.0,  0.0, -1.0] },
        // +Y: +U = +X, +V = +Z
        CubeFace { quad: [[-0.5,  0.5,  0.5], [ 0.5,  0.5,  0.5], [ 0.5,  0.5, -0.5], [-0.5,  0.5, -0.5]], normal: [ 0.0,  1.0,  0.0], tangent: [ 1.0, 0.0,  0.0, -1.0] },
        // -X: +U = +Z, +V = -Y
        CubeFace { quad: [[-0.5, -0.5, -0.5], [-0.5, -0.5,  0.5], [-0.5,  0.5,  0.5], [-0.5,  0.5, -0.5]], normal: [-1.0,  0.0,  0.0], tangent: [ 0.0, 0.0,  1.0, -1.0] },
        // +X: +U = -Z, +V = -Y
        CubeFace { quad: [[ 0.5, -0.5,  0.5], [ 0.5, -0.5, -0.5], [ 0.5,  0.5, -0.5], [ 0.5,  0.5,  0.5]], normal: [ 1.0,  0.0,  0.0], tangent: [ 0.0, 0.0, -1.0, -1.0] },
    ];
    let face_uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
    let mut positions = Vec::with_capacity(24);
    let mut normals = Vec::with_capacity(24);
    let mut tangents = Vec::with_capacity(24);
    let mut uv0 = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(36);
    for face in faces {
        let base = positions.len() as u32;
        positions.extend_from_slice(&face.quad);
        normals.extend_from_slice(&[face.normal; 4]);
        tangents.extend_from_slice(&[face.tangent; 4]);
        uv0.extend_from_slice(&face_uvs);
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    let submeshes = single_slot_submesh(indices.len());
    CpuMesh {
        positions,
        normals,
        tangents,
        uv0,
        indices,
        base_color: None,
        submeshes,
        radius: 0.5_f32 * 3.0_f32.sqrt(),
    }
}

/// UV sphere centered at origin with radius `0.5` (unit diameter `1.0`, matching
/// [`unit_cube_cpu_mesh`] bounding convention so uniform scale `radius * 2.0` yields
/// world radius `radius`), CCW outward winding, unit normals, orthogonal tangents, and UV0 (s-772).
///
/// `segments` is clamped to `6..=64`; latitude rings equal `(lon_segs / 2).max(4)`.
pub fn unit_sphere_cpu_mesh(segments: u32) -> CpuMesh {
    let lon_segs = segments.clamp(6, 64);
    let lat_segs = (lon_segs / 2).max(4);
    let stride = lon_segs + 1;
    let vert_count = ((lat_segs + 1) * stride) as usize;
    let index_count = (lat_segs * lon_segs * 6) as usize;

    let mut positions = Vec::with_capacity(vert_count);
    let mut normals = Vec::with_capacity(vert_count);
    let mut tangents = Vec::with_capacity(vert_count);
    let mut uv0 = Vec::with_capacity(vert_count);
    let mut indices = Vec::with_capacity(index_count);

    const RADIUS: f32 = 0.5;
    for ring in 0..=lat_segs {
        let v = ring as f32 / lat_segs as f32;
        let theta = v * std::f32::consts::PI;
        let sin_theta = theta.sin();
        let cos_theta = theta.cos();
        for seg in 0..=lon_segs {
            let u = seg as f32 / lon_segs as f32;
            let phi = u * std::f32::consts::TAU;
            let sin_phi = phi.sin();
            let cos_phi = phi.cos();
            let nx = sin_theta * cos_phi;
            let ny = cos_theta;
            let nz = sin_theta * sin_phi;
            positions.push([RADIUS * nx, RADIUS * ny, RADIUS * nz]);
            normals.push([nx, ny, nz]);
            // Tangent along +U (increasing phi) = (-sin_phi, 0, cos_phi);
            // cross(N, T) aligns with +V (increasing theta), so handedness w = +1.0.
            tangents.push([-sin_phi, 0.0, cos_phi, 1.0]);
            uv0.push([u, v]);
        }
    }

    // Outward CCW winding: (c - a) × (b - a) aligns with outward normal.
    for ring in 0..lat_segs {
        for seg in 0..lon_segs {
            let a = ring * stride + seg;
            let b = (ring + 1) * stride + seg;
            let c = a + 1;
            let d = b + 1;
            indices.extend_from_slice(&[a, c, b, c, d, b]);
        }
    }

    let submeshes = single_slot_submesh(indices.len());
    CpuMesh {
        positions,
        normals,
        tangents,
        uv0,
        indices,
        base_color: None,
        submeshes,
        radius: RADIUS,
    }
}

/// Right circular cone centered at origin (apex `(0, +0.5, 0)`, base `y = -0.5`, base radius `0.5`;
/// scale by `(radius * 2.0, height, radius * 2.0)` to yield world `radius` and `height` · s-926).
///
/// Includes side wall and base cap with CCW outward winding, unit normals, orthogonal tangents,
/// and UV0. `sides` is clamped to `3..=64`.
pub fn unit_cone_cpu_mesh(sides: u32) -> CpuMesh {
    let segs = sides.clamp(3, 64);
    const RADIUS: f32 = 0.5;
    const HALF_H: f32 = 0.5;
    const HEIGHT: f32 = 1.0;

    let slope_len = (HEIGHT * HEIGHT + RADIUS * RADIUS).sqrt();
    let ny = RADIUS / slope_len;
    let nr = HEIGHT / slope_len;

    let side_verts = (segs * 3) as usize;
    let cap_verts = (segs + 1) as usize;
    let mut positions = Vec::with_capacity(side_verts + cap_verts);
    let mut normals = Vec::with_capacity(side_verts + cap_verts);
    let mut tangents = Vec::with_capacity(side_verts + cap_verts);
    let mut uv0 = Vec::with_capacity(side_verts + cap_verts);
    let mut indices = Vec::with_capacity((segs * 6) as usize);

    // Side wall: one triangle per sector with smooth base normals and midpoint apex normal.
    for seg in 0..segs {
        let u0 = seg as f32 / segs as f32;
        let u1 = (seg + 1) as f32 / segs as f32;
        let u_mid = 0.5 * (u0 + u1);
        let phi0 = u0 * std::f32::consts::TAU;
        let phi1 = u1 * std::f32::consts::TAU;
        let phi_mid = u_mid * std::f32::consts::TAU;

        let (s0, c0) = phi0.sin_cos();
        let (s1, c1) = phi1.sin_cos();
        let (sm, cm) = phi_mid.sin_cos();

        let base = positions.len() as u32;
        // Apex
        positions.push([0.0, HALF_H, 0.0]);
        normals.push([nr * cm, ny, nr * sm]);
        tangents.push([-sm, 0.0, cm, 1.0]);
        uv0.push([u_mid, 0.0]);
        // Base next (phi1)
        positions.push([RADIUS * c1, -HALF_H, RADIUS * s1]);
        normals.push([nr * c1, ny, nr * s1]);
        tangents.push([-s1, 0.0, c1, 1.0]);
        uv0.push([u1, 1.0]);
        // Base curr (phi0)
        positions.push([RADIUS * c0, -HALF_H, RADIUS * s0]);
        normals.push([nr * c0, ny, nr * s0]);
        tangents.push([-s0, 0.0, c0, 1.0]);
        uv0.push([u0, 1.0]);

        indices.extend_from_slice(&[base, base + 1, base + 2]);
    }

    // Base cap disk at y = -HALF_H, outward normal -Y.
    let center_idx = positions.len() as u32;
    positions.push([0.0, -HALF_H, 0.0]);
    normals.push([0.0, -1.0, 0.0]);
    tangents.push([1.0, 0.0, 0.0, 1.0]);
    uv0.push([0.5, 0.5]);

    for seg in 0..segs {
        let phi = (seg as f32 / segs as f32) * std::f32::consts::TAU;
        let (s, c) = phi.sin_cos();
        positions.push([RADIUS * c, -HALF_H, RADIUS * s]);
        normals.push([0.0, -1.0, 0.0]);
        tangents.push([1.0, 0.0, 0.0, 1.0]);
        uv0.push([0.5 + 0.5 * c, 0.5 + 0.5 * s]);
    }
    for seg in 0..segs {
        let curr = center_idx + 1 + seg;
        let next = center_idx + 1 + ((seg + 1) % segs);
        indices.extend_from_slice(&[center_idx, curr, next]);
    }

    let radius = (RADIUS * RADIUS + HALF_H * HALF_H).sqrt();
    let submeshes = single_slot_submesh(indices.len());
    CpuMesh {
        positions,
        normals,
        tangents,
        uv0,
        indices,
        base_color: None,
        submeshes,
        radius,
    }
}

/// Regular octahedron centered at origin (vertices at `±0.5` along X/Y/Z, radius `0.5`)
/// with flat per-face CCW outward winding, unit normals, tangents, and UV0 (s-981).
pub fn unit_octahedron_cpu_mesh() -> CpuMesh {
    const R: f32 = 0.5;
    let top = [0.0, R, 0.0];
    let bot = [0.0, -R, 0.0];
    let px = [R, 0.0, 0.0];
    let nx = [-R, 0.0, 0.0];
    let pz = [0.0, 0.0, R];
    let nz = [0.0, 0.0, -R];

    // 8 triangular faces, CCW when viewed from outside: (v1 - v0) × (v2 - v0) points outward.
    let tris: [[[f32; 3]; 3]; 8] = [
        [top, pz, px],
        [top, px, nz],
        [top, nz, nx],
        [top, nx, pz],
        [bot, px, pz],
        [bot, nz, px],
        [bot, nx, nz],
        [bot, pz, nx],
    ];
    let mut positions = Vec::with_capacity(24);
    let mut normals = Vec::with_capacity(24);
    let mut tangents = Vec::with_capacity(24);
    let mut uv0 = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(24);

    for tri in tris {
        let base = positions.len() as u32;
        let v0 = Vec3::from_array(tri[0]);
        let v1 = Vec3::from_array(tri[1]);
        let v2 = Vec3::from_array(tri[2]);
        let n = sanitize_normal((v1 - v0).cross(v2 - v0).to_array());
        let t_dir = sanitize_normal((v1 - v0).to_array());
        let tangent = [t_dir[0], t_dir[1], t_dir[2], 1.0];
        positions.extend_from_slice(&tri);
        normals.extend_from_slice(&[n; 3]);
        tangents.extend_from_slice(&[tangent; 3]);
        uv0.extend_from_slice(&[[0.5, 0.0], [0.0, 1.0], [1.0, 1.0]]);
        indices.extend_from_slice(&[base, base + 1, base + 2]);
    }

    let submeshes = single_slot_submesh(indices.len());
    CpuMesh {
        positions,
        normals,
        tangents,
        uv0,
        indices,
        base_color: None,
        submeshes,
        radius: R,
    }
}

/// Unit cube (half-extent 0.5) used when authenticated assets GET / blake3 fails (x0048).
///
/// Guarantees: never the Coin fixture bytes — failure stays visually obvious.
pub fn placeholder_error_mesh() -> CpuMesh {
    unit_cube_cpu_mesh()
}
