//! GLB → CPU mesh (Slice C-B / x000b flatten / x000c baseColor / x000d rig / x0048 / x0085).
//!
//! Guarantees: BLAKE3 verify before decode; first mesh positions (+ indices if present);
//! `load_flattened_mesh_from_glb` bakes node transforms across primitives;
//! `load_flattened_textured_from_glb` adds TEXCOORD_0 + optional baseColor RGBA + factor;
//! `load_textured_rigged_from_glb` keeps a node hierarchy for runtime-replaced locals;
//! [`placeholder_error_mesh`] is visually distinct from the Coin fixture (auth asset failure).
//! [`empty_shell_mesh`] is the MainHub / post-Leave display (no world draw; x007d).
//! Decode respects [`crate::asset_decode_budget::AssetDecodeBudget`] (x0085 / x00d1) — over budget → `Err`.
//! Auth remount (`load_mesh_from_glb`) decodes `baseColorTexture` (when `TEXCOORD_0` is present)
//! under the same pre-decode dimension & pixel budget as the textured paths.
//! Textured paths: **header dimensions → pixel budget → decode**; decoded size must match
//! the probed header (mismatch → `Err`); then RGBA **once** via [`std::sync::Arc`].
//! Dimension probe supports embedded **PNG / JPEG** only (other encodings fail before decode).
//! Non-guarantees: PBR maps beyond baseColor, glTF custom sampler wrap/filter modes (world
//! draw uses a shared linear-repeat sampler), skins, morphs, external URI textures,
//! WebP/GIF/etc. textures; peak RAM inside a single `image` crate decode of one embedded texture.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use glam::{Mat4, Quat, Vec3};
use gltf::Semantic;

use crate::asset_decode_budget::AssetDecodeBudget;

/// Expected BLAKE3 of `client/fixtures/Coin_PolygonalMind.glb`.
pub const COIN_BLAKE3_HEX: &str =
    "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";

/// Default unit normal (+Y) when a mesh has no NORMAL attribute or a degenerate face.
pub const DEFAULT_NORMAL: [f32; 3] = [0.0, 1.0, 0.0];

/// Default tangent (+X, +1 handedness) when a mesh has no TANGENT attribute.
pub const DEFAULT_TANGENT: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

#[derive(Clone, Debug)]
pub struct CpuMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub tangents: Vec<[f32; 4]>,
    pub uv0: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    /// Optional embedded glTF baseColorTexture (RGBA8, sRGB) when TEXCOORD_0 is present.
    pub base_color: Option<Arc<CpuRgbaImage>>,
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

/// Per-image RGBA slot after import (`None` = unsupported / truncated decode).
type ImportedRgba = Option<Arc<CpuRgbaImage>>;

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
        radius: 1.0,
    }
}

/// Normalize a raw normal vector, falling back to [`DEFAULT_NORMAL`] on zero/non-finite input.
#[inline]
pub fn sanitize_normal(n: [f32; 3]) -> [f32; 3] {
    let v = glam::Vec3::from_array(n);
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
    let v = glam::Vec3::new(t[0], t[1], t[2]);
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
    let mut accum = vec![glam::Vec3::ZERO; positions.len()];
    for &[i0, i1, i2] in indices.as_chunks::<3>().0 {
        let (i0, i1, i2) = (i0 as usize, i1 as usize, i2 as usize);
        let (Some(&p0), Some(&p1), Some(&p2)) =
            (positions.get(i0), positions.get(i1), positions.get(i2))
        else {
            continue;
        };
        let e1 = glam::Vec3::from_array(p1) - glam::Vec3::from_array(p0);
        let e2 = glam::Vec3::from_array(p2) - glam::Vec3::from_array(p0);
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
    CpuMesh {
        positions,
        normals,
        tangents,
        uv0,
        indices,
        base_color: None,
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

    CpuMesh {
        positions,
        normals,
        tangents,
        uv0,
        indices,
        base_color: None,
        radius: RADIUS,
    }
}

/// Unit cube (half-extent 0.5) used when authenticated assets GET / blake3 fails (x0048).
///
/// Guarantees: never the Coin fixture bytes — failure stays visually obvious.
pub fn placeholder_error_mesh() -> CpuMesh {
    unit_cube_cpu_mesh()
}

pub fn load_mesh_from_glb(bytes: &[u8]) -> Result<CpuMesh> {
    load_mesh_from_glb_with_budget(bytes, &mut AssetDecodeBudget::standard())
}

/// Same as [`load_mesh_from_glb`] with an injectable budget (x0085 tests / tooling).
///
/// Decodes `baseColorTexture` (when `TEXCOORD_0` is present) under the same pixel/byte budget.
pub fn load_mesh_from_glb_with_budget(
    bytes: &[u8],
    budget: &mut AssetDecodeBudget,
) -> Result<CpuMesh> {
    let (doc, buffers) = import_glb_buffers_only(bytes, budget)?;

    // C-B: first mesh / first primitive only.
    let mesh = doc.meshes().next().context("GLB contained no meshes")?;
    let prim = mesh
        .primitives()
        .next()
        .context("mesh contained no primitives")?;

    let n_vert = prim
        .get(&Semantic::Positions)
        .map(|a| a.count())
        .context("mesh primitive missing POSITION")?;
    if n_vert == 0 {
        bail!("GLB contained no mesh positions");
    }
    budget.add_vertices(n_vert)?;

    let n_idx = prim.indices().map(|a| a.count()).unwrap_or(n_vert);
    budget.add_indices(n_idx)?;

    let mut positions = Vec::with_capacity(n_vert);
    let mut indices = Vec::with_capacity(n_idx);
    let reader = prim.reader(|buffer| Some(&buffers[buffer.index()].0));
    let pos_iter = reader
        .read_positions()
        .context("mesh primitive missing POSITION")?;
    for p in pos_iter {
        positions.push(p);
    }
    if positions.len() != n_vert {
        bail!("POSITION accessor count mismatch");
    }

    if let Some(idx) = reader.read_indices() {
        for i in idx.into_u32() {
            indices.push(i);
        }
    } else {
        for i in 0..positions.len() as u32 {
            indices.push(i);
        }
    }
    if indices.len() != n_idx {
        bail!("index accessor count mismatch");
    }

    // Verify each attribute accessor's declared count == n_vert BEFORE collecting so untrusted
    // GLBs cannot bypass `AssetDecodeBudget` via oversized attribute accessors.
    let normals = if prim
        .get(&Semantic::Normals)
        .is_some_and(|a| a.count() == n_vert)
    {
        match reader.read_normals() {
            Some(iter) => {
                let loaded: Vec<[f32; 3]> = iter.take(n_vert).map(sanitize_normal).collect();
                if loaded.len() == n_vert {
                    loaded
                } else {
                    compute_vertex_normals(&positions, &indices)
                }
            }
            None => compute_vertex_normals(&positions, &indices),
        }
    } else {
        compute_vertex_normals(&positions, &indices)
    };

    let tangents = if prim
        .get(&Semantic::Tangents)
        .is_some_and(|a| a.count() == n_vert)
    {
        match reader.read_tangents() {
            Some(iter) => {
                let loaded: Vec<[f32; 4]> = iter.take(n_vert).map(sanitize_tangent).collect();
                if loaded.len() == n_vert {
                    loaded
                } else {
                    vec![DEFAULT_TANGENT; n_vert]
                }
            }
            None => vec![DEFAULT_TANGENT; n_vert],
        }
    } else {
        vec![DEFAULT_TANGENT; n_vert]
    };

    let (uv0, has_uv0) = if prim
        .get(&Semantic::TexCoords(0))
        .is_some_and(|a| a.count() == n_vert)
    {
        match reader.read_tex_coords(0) {
            Some(tc) => {
                let loaded: Vec<[f32; 2]> = tc.into_f32().take(n_vert).map(sanitize_uv).collect();
                if loaded.len() == n_vert {
                    (loaded, true)
                } else {
                    (vec![[0.0, 0.0]; n_vert], false)
                }
            }
            None => (vec![[0.0, 0.0]; n_vert], false),
        }
    } else {
        (vec![[0.0, 0.0]; n_vert], false)
    };

    let base_color = if has_uv0 {
        if let Some(info) = prim
            .material()
            .pbr_metallic_roughness()
            .base_color_texture()
            .filter(|info| info.tex_coord() == 0)
        {
            decode_budgeted_image(info.texture().source().source(), &buffers, budget)?
        } else {
            None
        }
    } else {
        None
    };

    let radius = framing_radius(&positions);
    Ok(CpuMesh {
        positions,
        normals,
        tangents,
        uv0,
        indices,
        base_color,
        radius,
    })
}

/// Parse GLB, enforce input + declared/actual buffer budgets, load buffers only.
fn import_glb_buffers_only(
    bytes: &[u8],
    budget: &mut AssetDecodeBudget,
) -> Result<(gltf::Document, Vec<gltf::buffer::Data>)> {
    budget.check_input_bytes(bytes.len())?;
    let gltf = gltf::Gltf::from_slice(bytes).context("gltf Gltf::from_slice")?;
    let declared: usize = gltf.buffers().map(|b| b.length()).sum();
    budget.add_expanded_bytes(declared)?;
    let buffers = gltf::import_buffers(&gltf.document, None, gltf.blob)
        .map_err(|e| anyhow!("gltf import_buffers: {e}"))?;
    // Reconcile actual sizes (padding may grow slightly; never shrink below declared).
    let actual: usize = buffers.iter().map(|b| b.0.len()).sum();
    if actual > declared {
        budget.add_expanded_bytes(actual - declared)?;
    }
    Ok((gltf.document, buffers))
}

/// Decode one embedded glTF image with pre-decode header dimension & expanded-byte budgets.
fn decode_budgeted_image(
    source: gltf::image::Source<'_>,
    buffers: &[gltf::buffer::Data],
    budget: &mut AssetDecodeBudget,
) -> Result<ImportedRgba> {
    let encoded = embedded_image_bytes(&source, buffers)
        .context("embedded image bytes for dimension probe")?;
    let (decl_w, decl_h) = probe_image_dimensions(encoded.as_ref())
        .context("image header dimensions (before decode)")?;
    budget.add_image_pixels(decl_w, decl_h)?;
    let data = gltf::image::Data::from_source(source, None, buffers)
        .map_err(|e| anyhow!("gltf image decode: {e}"))?;
    ensure_decoded_matches_header(decl_w, decl_h, &data)?;
    // Source decode bytes always (transient). RGBA retain only if conversion keeps it.
    budget.add_expanded_bytes(data.pixels.len())?;
    let rgba = image_to_rgba8(&data).map(Arc::new);
    if let Some(ref img) = rgba {
        budget.add_expanded_bytes(img.pixels.len())?;
    }
    Ok(rgba)
}

/// Buffers + images; dimensions are budgeted **before** full decode (x00d1 / P2-3).
fn import_glb_with_images(
    bytes: &[u8],
    budget: &mut AssetDecodeBudget,
) -> Result<(gltf::Document, Vec<gltf::buffer::Data>, Vec<ImportedRgba>)> {
    let (doc, buffers) = import_glb_buffers_only(bytes, budget)?;
    let mut images = Vec::with_capacity(doc.images().count());
    for image in doc.images() {
        images.push(decode_budgeted_image(image.source(), &buffers, budget)?);
    }
    Ok((doc, buffers, images))
}

/// BufferView / data-URI bytes only. External filesystem URIs stay non-guaranteed.
fn embedded_image_bytes<'a>(
    source: &gltf::image::Source<'a>,
    buffers: &'a [gltf::buffer::Data],
) -> Result<Cow<'a, [u8]>> {
    match source {
        gltf::image::Source::View { view, .. } => {
            let parent = buffers
                .get(view.buffer().index())
                .ok_or_else(|| anyhow!("image bufferView buffer index out of range"))?;
            let begin = view.offset();
            let end = begin
                .checked_add(view.length())
                .ok_or_else(|| anyhow!("image bufferView range overflow"))?;
            let slice = parent
                .0
                .get(begin..end)
                .ok_or_else(|| anyhow!("image bufferView out of buffer bounds"))?;
            Ok(Cow::Borrowed(slice))
        }
        gltf::image::Source::Uri { uri, .. } => {
            if !uri.starts_with("data:") {
                bail!("external image URI is not supported");
            }
            let payload = uri
                .split_once(',')
                .map(|(_, b)| b)
                .ok_or_else(|| anyhow!("malformed data: image URI"))?;
            // glTF data: URIs are base64 (gltf import path).
            use base64::Engine as _;
            let raw = base64::engine::general_purpose::STANDARD
                .decode(payload)
                .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload))
                .context("data: image URI base64")?;
            Ok(Cow::Owned(raw))
        }
    }
}

/// Fail closed when full decode disagrees with the pre-decode header probe (x00d1).
fn ensure_decoded_matches_header(decl_w: u32, decl_h: u32, data: &gltf::image::Data) -> Result<()> {
    if data.width != decl_w || data.height != decl_h {
        bail!(
            "image dimensions mismatch header {}x{} vs decode {}x{}",
            decl_w,
            decl_h,
            data.width,
            data.height
        );
    }
    Ok(())
}

fn probe_image_dimensions(encoded: &[u8]) -> Result<(u32, u32)> {
    if encoded.len() >= 8 && encoded.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut decoder = png::Decoder::new(Cursor::new(encoded));
        let info = decoder
            .read_header_info()
            .map_err(|e| anyhow!("png header: {e}"))?;
        return Ok((info.width, info.height));
    }
    if let Some(dims) = jpeg_sof_dimensions(encoded) {
        return Ok(dims);
    }
    bail!("unsupported image encoding for dimension probe")
}

/// SOF0–SOF15 (excluding DHT/DAC/…) width/height without Huffman decode.
fn jpeg_sof_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 9 < data.len() {
        if data[i] != 0xFF {
            return None;
        }
        let marker = data[i + 1];
        i += 2;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        // Standalone markers have no length.
        if matches!(marker, 0xD0..=0xD7 | 0x01) {
            continue;
        }
        if i + 2 > data.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > data.len() {
            return None;
        }
        if matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        ) {
            let height = u16::from_be_bytes([data[i + 3], data[i + 4]]) as u32;
            let width = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
            return Some((width, height));
        }
        i += seg_len;
    }
    None
}

fn framing_radius(positions: &[[f32; 3]]) -> f32 {
    let mut max_sq = 0.0_f32;
    for p in positions {
        let sq = p[0] * p[0] + p[1] * p[1] + p[2] * p[2];
        if sq > max_sq {
            max_sq = sq;
        }
    }
    max_sq.sqrt().max(0.1)
}

fn framing_radius_rigged(nodes: &[RigNode], submeshes: &[CpuSubmesh]) -> f32 {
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

fn node_asset_local(node: &gltf::Node<'_>) -> Mat4 {
    let (t, r, s) = node.transform().decomposed();
    Mat4::from_scale_rotation_translation(
        Vec3::from(s),
        Quat::from_xyzw(r[0], r[1], r[2], r[3]),
        Vec3::from(t),
    )
}

fn root_only_nodes() -> Vec<RigNode> {
    vec![RigNode {
        parent: None,
        anim_index: None,
        asset_local: Mat4::IDENTITY,
    }]
}

/// Flatten every mesh primitive under the default scene, baking node local transforms.
/// Retained for Coin / x000b callers and tests; XR controllers use
/// [`load_textured_rigged_from_glb`]. Skins / morphs are ignored; because this legacy path
/// goes through [`CpuTexturedMesh`] (which does not carry `NORMAL`), normals are recomputed
/// from triangle geometry via [`compute_vertex_normals`], and `base_color` is left `None`.
#[allow(dead_code)]
pub fn load_flattened_mesh_from_glb(bytes: &[u8]) -> Result<CpuMesh> {
    let textured = load_flattened_textured_from_glb(bytes)?;
    let mut positions = Vec::new();
    let mut uv0 = Vec::new();
    let mut indices = Vec::new();
    for sub in textured.submeshes {
        let base = positions.len() as u32;
        let sub_len = sub.positions.len();
        positions.extend(sub.positions);
        if sub.uvs.len() == sub_len {
            uv0.extend(sub.uvs.into_iter().map(sanitize_uv));
        } else {
            uv0.resize(uv0.len() + sub_len, [0.0, 0.0]);
        }
        indices.extend(sub.indices.into_iter().map(|i| base + i));
    }
    if positions.is_empty() {
        return load_mesh_from_glb(bytes);
    }
    let normals = compute_vertex_normals(&positions, &indices);
    let tangents = vec![DEFAULT_TANGENT; positions.len()];
    Ok(CpuMesh {
        radius: framing_radius(&positions),
        positions,
        normals,
        tangents,
        uv0,
        indices,
        base_color: None,
    })
}

/// Flatten with per-primitive UVs and optional embedded baseColor (x000c).
/// Produces a single identity rig node; verts are already in root space.
pub fn load_flattened_textured_from_glb(bytes: &[u8]) -> Result<CpuTexturedMesh> {
    load_flattened_textured_from_glb_with_budget(bytes, &mut AssetDecodeBudget::standard())
}

pub fn load_flattened_textured_from_glb_with_budget(
    bytes: &[u8],
    budget: &mut AssetDecodeBudget,
) -> Result<CpuTexturedMesh> {
    let (doc, buffers, images) = import_glb_with_images(bytes, budget)?;

    let mut submeshes = Vec::new();

    let Some(scene) = doc.default_scene().or_else(|| doc.scenes().next()) else {
        return textured_from_first_primitive(&doc, &buffers, &images, budget);
    };

    for node in scene.nodes() {
        flatten_textured_node(
            node,
            Mat4::IDENTITY,
            &buffers,
            &images,
            budget,
            &mut submeshes,
        )?;
    }

    if submeshes.is_empty() {
        return textured_from_first_primitive(&doc, &buffers, &images, budget);
    }

    let radius = framing_radius_rigged(&root_only_nodes(), &submeshes);
    Ok(CpuTexturedMesh {
        nodes: root_only_nodes(),
        submeshes,
        radius,
    })
}

/// Keep glTF node hierarchy; verts stay mesh-local. Names in `animatable_names` map to
/// `RigNode::anim_index` (runtime replaces `asset_local`). Empty names → static hierarchy.
pub fn load_textured_rigged_from_glb(
    bytes: &[u8],
    animatable_names: &[&str],
) -> Result<CpuTexturedMesh> {
    load_textured_rigged_from_glb_with_budget(
        bytes,
        animatable_names,
        &mut AssetDecodeBudget::standard(),
    )
}

pub fn load_textured_rigged_from_glb_with_budget(
    bytes: &[u8],
    animatable_names: &[&str],
    budget: &mut AssetDecodeBudget,
) -> Result<CpuTexturedMesh> {
    if animatable_names.is_empty() {
        return load_flattened_textured_from_glb_with_budget(bytes, budget);
    }

    let (doc, buffers, images) = import_glb_with_images(bytes, budget)?;
    let name_to_anim: HashMap<&str, u32> = animatable_names
        .iter()
        .enumerate()
        .map(|(i, n)| (*n, i as u32))
        .collect();

    let mut nodes = Vec::new();
    let mut submeshes = Vec::new();

    let Some(scene) = doc.default_scene().or_else(|| doc.scenes().next()) else {
        return textured_from_first_primitive(&doc, &buffers, &images, budget);
    };

    for node in scene.nodes() {
        walk_rigged_node(
            node,
            None,
            &name_to_anim,
            &buffers,
            &images,
            budget,
            &mut nodes,
            &mut submeshes,
        )?;
    }

    if submeshes.is_empty() {
        return textured_from_first_primitive(&doc, &buffers, &images, budget);
    }

    let radius = framing_radius_rigged(&nodes, &submeshes);
    Ok(CpuTexturedMesh {
        nodes,
        submeshes,
        radius,
    })
}

fn textured_from_first_primitive(
    doc: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    images: &[ImportedRgba],
    budget: &mut AssetDecodeBudget,
) -> Result<CpuTexturedMesh> {
    let mesh = doc.meshes().next().context("GLB contained no meshes")?;
    let prim = mesh
        .primitives()
        .next()
        .context("mesh contained no primitives")?;
    let Some(mut sub) = primitive_to_submesh(&prim, Mat4::IDENTITY, buffers, images, budget)?
    else {
        bail!("GLB contained no mesh positions");
    };
    sub.node_index = 0;
    let radius = framing_radius(&sub.positions);
    Ok(CpuTexturedMesh {
        nodes: root_only_nodes(),
        submeshes: vec![sub],
        radius,
    })
}

fn flatten_textured_node(
    node: gltf::Node<'_>,
    parent: Mat4,
    buffers: &[gltf::buffer::Data],
    images: &[ImportedRgba],
    budget: &mut AssetDecodeBudget,
    out: &mut Vec<CpuSubmesh>,
) -> Result<()> {
    let local = node_asset_local(&node);
    let world = parent * local;

    if let Some(mesh) = node.mesh() {
        for prim in mesh.primitives() {
            if let Some(mut sub) = primitive_to_submesh(&prim, world, buffers, images, budget)? {
                sub.node_index = 0;
                out.push(sub);
            }
        }
    }

    for child in node.children() {
        flatten_textured_node(child, world, buffers, images, budget, out)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)] // glTF walk + budget counters; keep flat for clarity
fn walk_rigged_node(
    node: gltf::Node<'_>,
    parent: Option<usize>,
    name_to_anim: &HashMap<&str, u32>,
    buffers: &[gltf::buffer::Data],
    images: &[ImportedRgba],
    budget: &mut AssetDecodeBudget,
    nodes: &mut Vec<RigNode>,
    out: &mut Vec<CpuSubmesh>,
) -> Result<()> {
    let asset_local = node_asset_local(&node);
    let anim_index = node.name().and_then(|n| name_to_anim.get(n).copied());
    let idx = nodes.len();
    nodes.push(RigNode {
        parent,
        anim_index,
        asset_local,
    });

    if let Some(mesh) = node.mesh() {
        for prim in mesh.primitives() {
            // Mesh-local verts; node world is applied at draw time.
            if let Some(mut sub) =
                primitive_to_submesh(&prim, Mat4::IDENTITY, buffers, images, budget)?
            {
                sub.node_index = idx;
                out.push(sub);
            }
        }
    }

    for child in node.children() {
        walk_rigged_node(
            child,
            Some(idx),
            name_to_anim,
            buffers,
            images,
            budget,
            nodes,
            out,
        )?;
    }
    Ok(())
}

fn primitive_to_submesh(
    prim: &gltf::Primitive<'_>,
    world: Mat4,
    buffers: &[gltf::buffer::Data],
    images: &[ImportedRgba],
    budget: &mut AssetDecodeBudget,
) -> Result<Option<CpuSubmesh>> {
    let Some(pos_acc) = prim.get(&Semantic::Positions) else {
        return Ok(None);
    };
    let n_vert = pos_acc.count();
    if n_vert == 0 {
        return Ok(None);
    }
    // Accessor count **before** Vec growth (x0085 review).
    budget.add_vertices(n_vert)?;
    let n_idx = prim.indices().map(|a| a.count()).unwrap_or(n_vert);
    budget.add_indices(n_idx)?;

    let reader = prim.reader(|buffer| Some(&buffers[buffer.index()].0));
    let Some(pos_iter) = reader.read_positions() else {
        bail!("POSITION accessor present but read_positions failed");
    };

    let mut positions = Vec::with_capacity(n_vert);
    for p in pos_iter {
        let v = world.transform_point3(Vec3::from(p));
        positions.push([v.x, v.y, v.z]);
    }
    if positions.len() != n_vert {
        bail!("POSITION accessor count mismatch");
    }

    let mut uvs = Vec::with_capacity(n_vert);
    let has_uv = if let Some(tc) = reader.read_tex_coords(0) {
        for uv in tc.into_f32() {
            uvs.push(uv);
        }
        uvs.len() == positions.len()
    } else {
        false
    };
    if !has_uv {
        uvs.clear();
        uvs.resize(positions.len(), [0.0, 0.0]);
    }

    let mut indices = Vec::with_capacity(n_idx);
    if let Some(idx) = reader.read_indices() {
        for i in idx.into_u32() {
            indices.push(i);
        }
    } else {
        for i in 0..positions.len() as u32 {
            indices.push(i);
        }
    }
    if indices.len() != n_idx {
        bail!("index accessor count mismatch");
    }

    let pbr = prim.material().pbr_metallic_roughness();
    let base_color_factor = pbr.base_color_factor();
    // RGBA already converted once at import; Arc-clone only (no per-primitive Vec growth).
    let base_color = if has_uv {
        pbr.base_color_texture().and_then(|info| {
            let idx = info.texture().source().index();
            images
                .get(idx)
                .and_then(|slot| slot.as_ref().map(Arc::clone))
        })
    } else {
        None
    };

    Ok(Some(CpuSubmesh {
        positions,
        uvs,
        indices,
        base_color,
        base_color_factor,
        node_index: 0,
    }))
}

/// Convert imported image to RGBA8 (called once per glTF image at import).
fn image_to_rgba8(img: &gltf::image::Data) -> Option<CpuRgbaImage> {
    use gltf::image::Format;
    let n = (img.width as usize).checked_mul(img.height as usize)?;
    let pixels = match img.format {
        Format::R8 => {
            if img.pixels.len() < n {
                return None;
            }
            img.pixels[..n]
                .iter()
                .flat_map(|&r| [r, r, r, 255])
                .collect()
        }
        Format::R8G8 => {
            if img.pixels.len() < n * 2 {
                return None;
            }
            img.pixels[..n * 2]
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|c| [c[0], c[0], c[0], c[1]])
                .collect()
        }
        Format::R8G8B8 => {
            if img.pixels.len() < n * 3 {
                return None;
            }
            img.pixels[..n * 3]
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|c| [c[0], c[1], c[2], 255])
                .collect()
        }
        Format::R8G8B8A8 => {
            if img.pixels.len() < n * 4 {
                return None;
            }
            img.pixels[..n * 4].to_vec()
        }
        _ => return None,
    };
    Some(CpuRgbaImage {
        width: img.width,
        height: img.height,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &[u8] = include_bytes!("../../fixtures/Coin_PolygonalMind.glb");

    #[test]
    fn coin_blake3_matches() {
        assert_eq!(blake3_hex(FIXTURE), COIN_BLAKE3_HEX);
    }

    #[test]
    fn coin_gltf_loads_vertices() {
        verify_blake3(FIXTURE, COIN_BLAKE3_HEX).unwrap();
        let mesh = load_mesh_from_glb(FIXTURE).unwrap();
        assert!(!mesh.positions.is_empty());
        assert!(!mesh.indices.is_empty());
        assert!(mesh.radius > 0.0);
    }

    #[test]
    fn coin_flatten_loads_vertices() {
        let mesh = load_flattened_mesh_from_glb(FIXTURE).unwrap();
        assert!(!mesh.positions.is_empty());
        assert!(!mesh.indices.is_empty());
    }

    #[test]
    fn coin_textured_flatten_has_submeshes() {
        let mesh = load_flattened_textured_from_glb(FIXTURE).unwrap();
        assert!(!mesh.submeshes.is_empty());
        assert_eq!(mesh.nodes.len(), 1);
        assert!(mesh.vertex_count() > 0);
        for s in &mesh.submeshes {
            assert_eq!(s.positions.len(), s.uvs.len());
            assert!(!s.indices.is_empty());
            assert_eq!(s.node_index, 0);
        }
    }

    #[test]
    fn coin_rigged_empty_names_matches_flatten() {
        let flat = load_flattened_textured_from_glb(FIXTURE).unwrap();
        let rigged = load_textured_rigged_from_glb(FIXTURE, &[]).unwrap();
        assert_eq!(flat.submeshes.len(), rigged.submeshes.len());
        assert_eq!(flat.vertex_count(), rigged.vertex_count());
    }

    #[test]
    fn placeholder_error_mesh_is_not_empty_and_not_coin() {
        let mesh = placeholder_error_mesh();
        assert_eq!(mesh.positions.len(), 24);
        assert_eq!(mesh.indices.len(), 36);
        assert!(mesh.radius > 0.0);
        // Distinct from Coin fixture vertex count (smoke: not a silent Coin swap).
        let coin = load_mesh_from_glb(FIXTURE).unwrap();
        assert_ne!(mesh.positions.len(), coin.positions.len());
    }

    #[test]
    fn empty_shell_mesh_has_no_geometry() {
        let mesh = empty_shell_mesh();
        assert!(mesh.positions.is_empty());
        assert!(mesh.indices.is_empty());
    }

    #[test]
    fn oversized_input_rejected_before_import() {
        let mut budget = AssetDecodeBudget::for_test(16, 1024, 100, 100, 100);
        let bomb = vec![0u8; 17];
        let err = load_mesh_from_glb_with_budget(&bomb, &mut budget).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("input") && msg.contains("budget"),
            "unexpected err: {msg}"
        );
    }

    #[test]
    fn coin_rejected_when_vertex_budget_tiny() {
        let mut budget = AssetDecodeBudget::for_test(
            AssetDecodeBudget::standard().max_input_bytes,
            AssetDecodeBudget::standard().max_expanded_bytes,
            1, // Coin has many vertices
            AssetDecodeBudget::standard().max_indices,
            AssetDecodeBudget::standard().max_image_pixels,
        );
        let err = load_mesh_from_glb_with_budget(FIXTURE, &mut budget).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("vertices"), "unexpected err: {msg}");
    }

    #[test]
    fn coin_rejected_when_index_budget_tiny() {
        let mut budget = AssetDecodeBudget::for_test(
            AssetDecodeBudget::standard().max_input_bytes,
            AssetDecodeBudget::standard().max_expanded_bytes,
            AssetDecodeBudget::standard().max_vertices,
            1,
            AssetDecodeBudget::standard().max_image_pixels,
        );
        let err = load_mesh_from_glb_with_budget(FIXTURE, &mut budget).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("indices"), "unexpected err: {msg}");
    }

    #[test]
    fn coin_rejected_when_expanded_budget_tiny() {
        let mut budget = AssetDecodeBudget::for_test(
            AssetDecodeBudget::standard().max_input_bytes,
            64, // below Coin buffer payload
            AssetDecodeBudget::standard().max_vertices,
            AssetDecodeBudget::standard().max_indices,
            AssetDecodeBudget::standard().max_image_pixels,
        );
        let err = load_mesh_from_glb_with_budget(FIXTURE, &mut budget).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("expanded"), "unexpected err: {msg}");
    }

    /// Minimal GLB: triangle(s) + TEXCOORD_0 + embedded 1×1 PNG baseColor (bufferView image).
    fn tiny_textured_glb_bytes(primitive_count: usize) -> Vec<u8> {
        assert!(primitive_count >= 1);
        // 1×1 RGBA PNG (70 bytes)
        const PNG: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0xDA, 0x63, 0xFC, 0xCF, 0xC0, 0x50, 0x0F, 0x00, 0x04, 0x85, 0x01, 0x80, 0x84, 0xA9,
            0x8C, 0x21, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let mut bin = Vec::with_capacity(36 + 24 + PNG.len());
        for p in [[0f32, 0., 0.], [1., 0., 0.], [0., 1., 0.]] {
            for f in p {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        for p in [[0f32, 0.], [1., 0.], [0., 1.]] {
            for f in p {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        let png_off = bin.len();
        bin.extend_from_slice(PNG);
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let bin_len = bin.len();
        let prim = r#"{"attributes":{"POSITION":0,"TEXCOORD_0":1},"material":0}"#;
        let prims = std::iter::repeat(prim)
            .take(primitive_count)
            .collect::<Vec<_>>()
            .join(",");
        let json = format!(
            concat!(
                r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"#,
                r#""nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{prims}]}}],"#,
                r#""materials":[{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0}}}}}}],"#,
                r#""textures":[{{"source":0}}],"images":[{{"bufferView":2,"mimeType":"image/png"}}],"#,
                r#""accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","max":[1,1,0],"min":[0,0,0]}},"#,
                r#"{{"bufferView":1,"componentType":5126,"count":3,"type":"VEC2"}}],"#,
                r#""bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36}},"#,
                r#"{{"buffer":0,"byteOffset":36,"byteLength":24}},"#,
                r#"{{"buffer":0,"byteOffset":{png_off},"byteLength":{png_len}}}],"#,
                r#""buffers":[{{"byteLength":{bin_len}}}]}}"#
            ),
            prims = prims,
            png_off = png_off,
            png_len = PNG.len(),
            bin_len = bin_len
        );
        let mut json_bytes = json.into_bytes();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&0x46546C67u32.to_le_bytes()); // glTF
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F534Au32.to_le_bytes()); // JSON
        out.extend_from_slice(&json_bytes);
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E4942u32.to_le_bytes()); // BIN
        out.extend_from_slice(&bin);
        out
    }

    #[test]
    fn textured_rejected_when_pixel_budget_zero() {
        let bytes = tiny_textured_glb_bytes(1);
        let mut budget = AssetDecodeBudget::for_test(
            AssetDecodeBudget::standard().max_input_bytes,
            AssetDecodeBudget::standard().max_expanded_bytes,
            AssetDecodeBudget::standard().max_vertices,
            AssetDecodeBudget::standard().max_indices,
            0,
        );
        let err = load_flattened_textured_from_glb_with_budget(&bytes, &mut budget).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("image pixels"), "unexpected err: {msg}");
    }

    /// PNG with IHDR claiming 8192×8192 but a tiny IDAT — must fail on header budget
    /// **before** a full pixel decode (x00d1 / P2-3).
    fn png_huge_ihdr_tiny_idat() -> Vec<u8> {
        fn chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(12 + data.len());
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(tag);
            out.extend_from_slice(data);
            let mut crc_data = Vec::with_capacity(4 + data.len());
            crc_data.extend_from_slice(tag);
            crc_data.extend_from_slice(data);
            out.extend_from_slice(&crc32fast_png(&crc_data).to_be_bytes());
            out
        }
        // ISO-3309 CRC used by PNG (poly 0xEDB88320).
        fn crc32fast_png(bytes: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFFu32;
            for &b in bytes {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
                }
            }
            !crc
        }
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&8192u32.to_be_bytes());
        ihdr.extend_from_slice(&8192u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&chunk(b"IHDR", &ihdr));
        // Minimal/invalid IDAT is fine: we must not reach inflate.
        png.extend_from_slice(&chunk(b"IDAT", &[0x78, 0x01, 0x01, 0x00, 0x00, 0xFF, 0xFF]));
        png.extend_from_slice(&chunk(b"IEND", &[]));
        png
    }

    fn tiny_glb_with_png(png: &[u8]) -> Vec<u8> {
        let mut bin = Vec::with_capacity(36 + 24 + png.len());
        for p in [[0f32, 0., 0.], [1., 0., 0.], [0., 1., 0.]] {
            for f in p {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        for p in [[0f32, 0.], [1., 0.], [0., 1.]] {
            for f in p {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        let png_off = bin.len();
        bin.extend_from_slice(png);
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let bin_len = bin.len();
        let json = format!(
            concat!(
                r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"#,
                r#""nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"TEXCOORD_0":1}},"material":0}}]}}],"#,
                r#""materials":[{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0}}}}}}],"#,
                r#""textures":[{{"source":0}}],"images":[{{"bufferView":2,"mimeType":"image/png"}}],"#,
                r#""accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","max":[1,1,0],"min":[0,0,0]}},"#,
                r#"{{"bufferView":1,"componentType":5126,"count":3,"type":"VEC2"}}],"#,
                r#""bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36}},"#,
                r#"{{"buffer":0,"byteOffset":36,"byteLength":24}},"#,
                r#"{{"buffer":0,"byteOffset":{png_off},"byteLength":{png_len}}}],"#,
                r#""buffers":[{{"byteLength":{bin_len}}}]}}"#
            ),
            png_off = png_off,
            png_len = png.len(),
            bin_len = bin_len
        );
        let mut json_bytes = json.into_bytes();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&0x46546C67u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
        out.extend_from_slice(&json_bytes);
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E4942u32.to_le_bytes());
        out.extend_from_slice(&bin);
        out
    }

    #[test]
    fn huge_ihdr_rejected_before_full_decode() {
        let png = png_huge_ihdr_tiny_idat();
        // Header-only probe must see 8192² without needing a valid IDAT inflate.
        let (w, h) = probe_image_dimensions(&png).expect("IHDR probe");
        assert_eq!((w, h), (8192, 8192));
        let bytes = tiny_glb_with_png(&png);
        let mut budget = AssetDecodeBudget::standard(); // max_image_pixels = 16_777_216
        let err = load_flattened_textured_from_glb_with_budget(&bytes, &mut budget).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("image pixels"),
            "must reject on pixel budget before decode; got: {msg}"
        );
    }

    #[test]
    fn decoded_dims_must_match_header_probe() {
        let data = gltf::image::Data {
            pixels: vec![0, 0, 0, 255],
            format: gltf::image::Format::R8G8B8A8,
            width: 2,
            height: 2,
        };
        let err = ensure_decoded_matches_header(1, 1, &data).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("dimensions mismatch") && msg.contains("1x1") && msg.contains("2x2"),
            "unexpected err: {msg}"
        );
        ensure_decoded_matches_header(2, 2, &data).expect("matching dims ok");
    }

    #[test]
    fn shared_base_color_is_one_arc_across_primitives() {
        let bytes = tiny_textured_glb_bytes(2);
        let mut budget = AssetDecodeBudget::standard();
        let mesh = load_flattened_textured_from_glb_with_budget(&bytes, &mut budget).unwrap();
        assert_eq!(mesh.submeshes.len(), 2);
        let a = mesh.submeshes[0].base_color.as_ref().expect("baseColor");
        let b = mesh.submeshes[1].base_color.as_ref().expect("baseColor");
        assert!(Arc::ptr_eq(a, b), "baseColor must be shared by Arc");
    }

    #[test]
    fn coin_passes_standard_budget() {
        let mut budget = AssetDecodeBudget::standard();
        let mesh = load_mesh_from_glb_with_budget(FIXTURE, &mut budget).unwrap();
        assert!(!mesh.positions.is_empty());
        assert_eq!(mesh.normals.len(), mesh.positions.len());
        assert_eq!(mesh.tangents.len(), mesh.positions.len());
        assert_eq!(mesh.uv0.len(), mesh.positions.len());
    }

    #[test]
    fn compute_vertex_normals_computes_unit_normal_and_handles_degenerate() {
        // CCW triangle in XZ plane facing +Y: (0,0,0), (0,0,1), (1,0,0)
        let positions = [
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0],
            // Isolated vertex → fallback DEFAULT_NORMAL
            [5.0, 5.0, 5.0],
        ];
        let indices = [0u32, 1, 2];
        let normals = compute_vertex_normals(&positions, &indices);
        assert_eq!(normals.len(), 4);
        for n in &normals[..3] {
            assert!((n[0]).abs() < 1e-6);
            assert!((n[1] - 1.0).abs() < 1e-6);
            assert!((n[2]).abs() < 1e-6);
        }
        assert_eq!(normals[3], DEFAULT_NORMAL);
    }

    #[test]
    fn placeholder_error_mesh_has_24_verts_with_unit_normals_and_uv0() {
        let cube = placeholder_error_mesh();
        assert_eq!(cube.positions.len(), 24);
        assert_eq!(cube.normals.len(), 24);
        assert_eq!(cube.tangents.len(), 24);
        assert_eq!(cube.uv0.len(), 24);
        assert_eq!(cube.indices.len(), 36);
        for face in 0..6 {
            let base = face * 4;
            let p0 = glam::Vec3::from_array(cube.positions[base]);
            let p1 = glam::Vec3::from_array(cube.positions[base + 1]);
            let p2 = glam::Vec3::from_array(cube.positions[base + 2]);
            let geom_n = (p1 - p0).cross(p2 - p0).normalize();
            let stored_n = glam::Vec3::from_array(cube.normals[base]);
            assert!(
                (geom_n - stored_n).length() < 1e-5,
                "face {face} winding mismatch: geom={geom_n:?} stored={stored_n:?}"
            );
            let u_dir = (p1 - p0).normalize();
            let t = cube.tangents[base];
            let stored_t = glam::Vec3::new(t[0], t[1], t[2]);
            assert!(
                (u_dir - stored_t).length() < 1e-5,
                "face {face} tangent mismatch: u_dir={u_dir:?} stored={stored_t:?}"
            );
            // glTF 2.0 handedness: cross(N, T.xyz) * T.w == +V == (p0 - p3)
            let p3 = glam::Vec3::from_array(cube.positions[base + 3]);
            let v_dir = (p0 - p3).normalize();
            let bitangent = stored_n.cross(stored_t) * t[3];
            assert!(
                (bitangent - v_dir).length() < 1e-5,
                "face {face} bitangent mismatch: bitangent={bitangent:?} v_dir={v_dir:?}"
            );
        }
    }

    #[test]
    fn sanitize_helpers_handle_non_finite_and_zero_inputs() {
        assert_eq!(sanitize_normal([0.0, 0.0, 0.0]), DEFAULT_NORMAL);
        assert_eq!(sanitize_normal([f32::NAN, 1.0, 0.0]), DEFAULT_NORMAL);
        assert_eq!(sanitize_normal([f32::INFINITY, 0.0, 0.0]), DEFAULT_NORMAL);
        let n = sanitize_normal([0.0, 3.0, 4.0]);
        assert!((n[1] - 0.6).abs() < 1e-6 && (n[2] - 0.8).abs() < 1e-6);

        assert_eq!(sanitize_tangent([0.0, 0.0, 0.0, 1.0]), DEFAULT_TANGENT);
        assert_eq!(sanitize_tangent([f32::NAN, 0.0, 0.0, 1.0]), DEFAULT_TANGENT);
        assert_eq!(sanitize_tangent([1.0, 0.0, 0.0, f32::NAN]), DEFAULT_TANGENT);
        assert_eq!(
            sanitize_tangent([2.0, 0.0, 0.0, -0.5]),
            [1.0, 0.0, 0.0, -1.0]
        );

        assert_eq!(sanitize_uv([f32::NAN, f32::NEG_INFINITY]), [0.0, 0.0]);
        assert_eq!(sanitize_uv([0.25, 0.75]), [0.25, 0.75]);
    }

    #[test]
    fn glb_without_normals_falls_back_to_computed_normals_and_defaults() {
        // tiny_textured_glb_bytes emits POSITION + TEXCOORD_0 only (no NORMAL / TANGENT).
        let bytes = tiny_textured_glb_bytes(1);
        let mut budget = AssetDecodeBudget::standard();
        let mesh = load_mesh_from_glb_with_budget(&bytes, &mut budget).unwrap();
        assert_eq!(mesh.normals.len(), mesh.positions.len());
        assert_eq!(mesh.tangents.len(), mesh.positions.len());
        assert_eq!(mesh.uv0.len(), mesh.positions.len());
        for n in &mesh.normals {
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-5, "fallback normal not unit: {n:?}");
        }
        assert!(mesh.tangents.iter().all(|&t| t == DEFAULT_TANGENT));
        let base_color = mesh
            .base_color
            .as_ref()
            .expect("textured GLB should decode baseColorTexture into CpuMesh");
        assert!(base_color.width >= 1 && base_color.height >= 1);
        assert_eq!(
            base_color.pixels.len(),
            (base_color.width * base_color.height * 4) as usize
        );
        assert!(placeholder_error_mesh().base_color.is_none());

        // Pixel budget enforcement also applies on the `load_mesh_from_glb_with_budget` path.
        let mut zero_px = AssetDecodeBudget::standard();
        zero_px.max_image_pixels = 0;
        assert!(load_mesh_from_glb_with_budget(&bytes, &mut zero_px).is_err());
    }
}
