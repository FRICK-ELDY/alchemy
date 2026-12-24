//! GLB mesh extraction: single-primitive and flattened textured decoders.

use std::sync::Arc;

use alchemy_client_core::liltoon_import::{
    extract_materials_from_gltf_json, ImportBudget, LilToonImportResult,
};
use anyhow::{anyhow, bail, Context, Result};
use glam::{Mat4, Quat, Vec3};
use gltf::Semantic;

use crate::asset_decode_budget::AssetDecodeBudget;

use super::image_budget::{
    decode_budgeted_image, import_glb_buffers_only, import_glb_with_images, ImportedRgba,
};
use super::primitives::{
    compute_vertex_normals, framing_radius, framing_radius_rigged, sanitize_normal,
    sanitize_tangent, sanitize_uv, CpuMesh, CpuSubmesh, CpuTexturedMesh, RigNode, DEFAULT_TANGENT,
};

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

pub(super) fn node_asset_local(node: &gltf::Node<'_>) -> Mat4 {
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

pub(super) fn textured_from_first_primitive(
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

pub(super) fn primitive_to_submesh(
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

const GLB_MAGIC: &[u8; 4] = b"glTF";
const GLB_VERSION_2: u32 = 2;
const GLB_CHUNK_TYPE_JSON: u32 = 0x4E4F_534A;
const GLB_HEADER_AND_CHUNK_HDR_BYTES: usize = 20;

/// Extract and map `VRMC_materials_mtoon`, `extras.lilToon`, and glTF PBR materials from a GLB
/// under the standard [`AssetDecodeBudget`] (s-1053).
// 未結線 (s-1053): GLB インポート時のマテリアル生成ワークフローから利用する抽出フック
#[allow(dead_code)]
pub fn extract_glb_materials(bytes: &[u8]) -> Result<Vec<LilToonImportResult>> {
    extract_glb_materials_with_budget(bytes, &mut AssetDecodeBudget::standard())
}

/// Same as [`extract_glb_materials`] with an injectable [`AssetDecodeBudget`] (s-1053).
// 未結線 (s-1053): 予算注入可能な GLB マテリアル拡張メタデータ抽出フック
#[allow(dead_code)]
pub fn extract_glb_materials_with_budget(
    bytes: &[u8],
    budget: &mut AssetDecodeBudget,
) -> Result<Vec<LilToonImportResult>> {
    let import_budget = ImportBudget::default();
    let json = extract_glb_json_chunk(bytes, budget, import_budget.max_json_bytes)?;
    extract_materials_from_gltf_json(json, &import_budget)
        .map_err(|e| anyhow!("GLB material metadata import: {e}"))
}

fn extract_glb_json_chunk<'a>(
    bytes: &'a [u8],
    budget: &mut AssetDecodeBudget,
    max_json_bytes: usize,
) -> Result<&'a str> {
    budget.check_input_bytes(bytes.len())?;
    if bytes.len() < GLB_HEADER_AND_CHUNK_HDR_BYTES {
        bail!("GLB too short for header and JSON chunk");
    }
    if &bytes[0..4] != GLB_MAGIC {
        bail!("invalid GLB magic header");
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != GLB_VERSION_2 {
        bail!("unsupported GLB version {version}");
    }
    let total_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if total_len < GLB_HEADER_AND_CHUNK_HDR_BYTES || total_len > bytes.len() {
        bail!("GLB declared length {total_len} out of bounds");
    }
    let chunk_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    let chunk_type = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    if chunk_type != GLB_CHUNK_TYPE_JSON {
        bail!("first GLB chunk is not JSON");
    }
    if chunk_len > max_json_bytes {
        bail!("GLB JSON chunk {chunk_len} bytes exceeds max {max_json_bytes}");
    }
    let end = GLB_HEADER_AND_CHUNK_HDR_BYTES
        .checked_add(chunk_len)
        .ok_or_else(|| anyhow!("GLB JSON chunk length overflow"))?;
    if end > total_len {
        bail!("GLB JSON chunk exceeds declared GLB length");
    }
    budget.add_expanded_bytes(chunk_len)?;
    std::str::from_utf8(&bytes[GLB_HEADER_AND_CHUNK_HDR_BYTES..end])
        .context("GLB JSON chunk is not valid UTF-8")
}
