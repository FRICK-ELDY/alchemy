//! CPU mesh data structures, attribute sanitization, normal generation, and BLAKE3 helpers.

use std::sync::Arc;

use anyhow::{bail, Result};
use glam::{Mat4, Vec3};

/// Expected BLAKE3 of `client/fixtures/Coin_PolygonalMind.glb`.
pub const COIN_BLAKE3_HEX: &str =
    "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";

/// Default unit normal (+Y) when a mesh has no NORMAL attribute or a degenerate face.
pub const DEFAULT_NORMAL: [f32; 3] = [0.0, 1.0, 0.0];

/// Default tangent (+X, +1 handedness) when a mesh has no TANGENT attribute.
pub const DEFAULT_TANGENT: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

/// One submesh draw range within a [`CpuMesh`] corresponding to a single glTF primitive
/// and its material slot index (s-1103).
#[derive(Clone, Debug)]
pub struct CpuMeshSubmesh {
    /// Starting index offset into [`CpuMesh::indices`].
    pub index_offset: u32,
    /// Number of indices in this submesh (`index_offset + index_count <= indices.len()`).
    pub index_count: u32,
    /// Material slot index (`0..MAX_MESH_MATERIAL_SLOTS`), matching glTF material index.
    pub material_slot_index: u32,
    /// Optional embedded glTF `baseColorTexture` (RGBA8, sRGB) when `TEXCOORD_0` is present.
    pub base_color: Option<Arc<CpuRgbaImage>>,
}

#[derive(Clone, Debug)]
pub struct CpuMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub tangents: Vec<[f32; 4]>,
    pub uv0: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    /// Optional embedded glTF baseColorTexture (RGBA8, sRGB) for single-primitive / primary slot.
    pub base_color: Option<Arc<CpuRgbaImage>>,
    /// Per-primitive submesh draw ranges (empty implies one implicit slot-0 range over `0..indices.len()`).
    pub submeshes: Vec<CpuMeshSubmesh>,
    /// Axis-aligned radius used to frame the camera.
    pub radius: f32,
}

/// RGBA8 image decoded from an embedded glTF image (x000c).
#[derive(Clone, Debug)]
pub struct CpuRgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// One node in a textured rig (x000d). World = parent_world * local.
#[derive(Clone, Copy, Debug)]
pub struct RigNode {
    pub parent: Option<usize>,
    /// Index into the runtime animatable-state array. `None` → use [`Self::asset_local`].
    pub anim_index: Option<u32>,
    /// glTF local transform. Replaced by runtime pose when `anim_index` is `Some`.
    pub asset_local: Mat4,
}

/// One glTF primitive (x000c / x000d).
#[derive(Clone, Debug)]
pub struct CpuSubmesh {
    pub positions: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    /// Present only when baseColorTexture + TEXCOORD_0 were both available.
    /// Shared across primitives that reference the same glTF image (x0085).
    pub base_color: Option<Arc<CpuRgbaImage>>,
    pub base_color_factor: [f32; 4],
    /// Index into [`CpuTexturedMesh::nodes`] (mesh-local verts).
    pub node_index: usize,
}

/// Textured GLB as per-primitive submeshes + optional rig (OpenXR controller path).
#[derive(Clone, Debug)]
pub struct CpuTexturedMesh {
    pub nodes: Vec<RigNode>,
    pub submeshes: Vec<CpuSubmesh>,
    /// Framing radius (parity with [`CpuMesh`]; XR draws at root pose).
    // 未結線 (x000d): XR コントローラ描画はルートポーズ基準でフレーミング半径を保持
    #[allow(dead_code)]
    pub radius: f32,
}

impl CpuTexturedMesh {
    pub fn vertex_count(&self) -> usize {
        self.submeshes.iter().map(|s| s.positions.len()).sum()
    }
}

pub fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

pub fn verify_blake3(bytes: &[u8], expected_hex: &str) -> Result<()> {
    let got = blake3_hex(bytes);
    if !got.eq_ignore_ascii_case(expected_hex) {
        bail!("BLAKE3 mismatch: expected {expected_hex}, got {got}");
    }
    Ok(())
}

/// MainHub / Leave shell: no world geometry (SceneGpu skips coin+floor when indices empty; x007d).
pub fn empty_shell_mesh() -> CpuMesh {
    CpuMesh {
        positions: Vec::new(),
        normals: Vec::new(),
        tangents: Vec::new(),
        uv0: Vec::new(),
        indices: Vec::new(),
        base_color: None,
        submeshes: Vec::new(),
        radius: 1.0,
    }
}

/// Normalize a raw normal vector, falling back to [`DEFAULT_NORMAL`] on zero/non-finite input.
#[inline]
pub fn sanitize_normal(n: [f32; 3]) -> [f32; 3] {
    let v = Vec3::from_array(n);
    if !v.is_finite() {
        return DEFAULT_NORMAL;
    }
    let len_sq = v.length_squared();
    if len_sq < 1e-12 {
        DEFAULT_NORMAL
    } else {
        (v / len_sq.sqrt()).to_array()
    }
}

/// Normalize a raw tangent vector (xyz unit length, w in {-1, +1}), falling back to
/// [`DEFAULT_TANGENT`] on zero/non-finite input.
#[inline]
pub fn sanitize_tangent(t: [f32; 4]) -> [f32; 4] {
    let v = Vec3::new(t[0], t[1], t[2]);
    if !v.is_finite() || !t[3].is_finite() {
        return DEFAULT_TANGENT;
    }
    let len_sq = v.length_squared();
    if len_sq < 1e-12 {
        DEFAULT_TANGENT
    } else {
        let u = v / len_sq.sqrt();
        let w = if t[3] < 0.0 { -1.0 } else { 1.0 };
        [u.x, u.y, u.z, w]
    }
}

/// Sanitize a UV0 coordinate, replacing non-finite components with `0.0`.
#[inline]
pub fn sanitize_uv(uv: [f32; 2]) -> [f32; 2] {
    [
        if uv[0].is_finite() { uv[0] } else { 0.0 },
        if uv[1].is_finite() { uv[1] } else { 0.0 },
    ]
}

/// Compute area-weighted vertex normals from triangle soup when a GLB omits `NORMAL`.
pub fn compute_vertex_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut accum = vec![Vec3::ZERO; positions.len()];
    for &[i0, i1, i2] in indices.as_chunks::<3>().0 {
        let (i0, i1, i2) = (i0 as usize, i1 as usize, i2 as usize);
        let (Some(&p0), Some(&p1), Some(&p2)) =
            (positions.get(i0), positions.get(i1), positions.get(i2))
        else {
            continue;
        };
        let e1 = Vec3::from_array(p1) - Vec3::from_array(p0);
        let e2 = Vec3::from_array(p2) - Vec3::from_array(p0);
        let face_n = e1.cross(e2);
        if face_n.is_finite() {
            accum[i0] += face_n;
            accum[i1] += face_n;
            accum[i2] += face_n;
        }
    }
    accum
        .into_iter()
        .map(|v| sanitize_normal(v.to_array()))
        .collect()
}

pub(in crate::mesh) fn framing_radius(positions: &[[f32; 3]]) -> f32 {
    let mut max_sq = 0.0_f32;
    for p in positions {
        let sq = p[0] * p[0] + p[1] * p[1] + p[2] * p[2];
        if sq > max_sq {
            max_sq = sq;
        }
    }
    max_sq.sqrt().max(0.1)
}

pub(in crate::mesh) fn framing_radius_rigged(nodes: &[RigNode], submeshes: &[CpuSubmesh]) -> f32 {
    let worlds = rest_pose_worlds(nodes);
    let mut max_sq = 0.0_f32;
    for s in submeshes {
        let world = worlds.get(s.node_index).copied().unwrap_or(Mat4::IDENTITY);
        for p in &s.positions {
            let v = world.transform_point3(Vec3::from(*p));
            let sq = v.length_squared();
            if sq > max_sq {
                max_sq = sq;
            }
        }
    }
    max_sq.sqrt().max(0.1)
}

/// Rest-pose worlds using each node's `asset_local` (including animatable nodes).
pub fn rest_pose_worlds(nodes: &[RigNode]) -> Vec<Mat4> {
    let mut worlds = vec![Mat4::IDENTITY; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        let local = n.asset_local;
        worlds[i] = match n.parent {
            Some(p) => worlds[p] * local,
            None => local,
        };
    }
    worlds
}
