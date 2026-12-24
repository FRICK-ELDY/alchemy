//! World GLB mesh decoder supporting multi-primitive submesh material slots under
//! [`AssetDecodeBudget`] (s-1103).

use std::collections::HashMap;
use std::sync::Arc;

use alchemy_protocol::MAX_MESH_MATERIAL_SLOTS;
use anyhow::{bail, Context, Result};
use gltf::Semantic;

use crate::asset_decode_budget::AssetDecodeBudget;

use super::super::image_budget::{decode_budgeted_image, import_glb_buffers_only};
use super::super::primitives::{
    compute_vertex_normals, framing_radius, sanitize_normal, sanitize_tangent, sanitize_uv,
    CpuMesh, CpuMeshSubmesh, CpuRgbaImage, DEFAULT_TANGENT,
};

pub fn load_mesh_from_glb(bytes: &[u8]) -> Result<CpuMesh> {
    load_mesh_from_glb_with_budget(bytes, &mut AssetDecodeBudget::standard())
}

/// Same as [`load_mesh_from_glb`] with an injectable budget (x0085 / s-1103).
///
/// Decodes all mesh primitives in the GLB into shared vertex/index buffers with per-primitive
/// [`CpuMeshSubmesh`] ranges (`index_offset`, `index_count`, `material_slot_index`, optional
/// embedded `baseColorTexture`), strictly enforcing [`AssetDecodeBudget`] and
/// [`MAX_MESH_MATERIAL_SLOTS`]. Single-primitive GLBs produce identical geometry and `base_color`
/// to the pre-s-1103 path.
pub fn load_mesh_from_glb_with_budget(
    bytes: &[u8],
    budget: &mut AssetDecodeBudget,
) -> Result<CpuMesh> {
    let (doc, buffers) = import_glb_buffers_only(bytes, budget)?;

    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut tangents = Vec::new();
    let mut uv0 = Vec::new();
    let mut indices = Vec::new();
    let mut submeshes = Vec::new();
    let mut decoded_images: HashMap<usize, Option<Arc<CpuRgbaImage>>> = HashMap::new();

    let mut found_any_mesh = false;
    let mut found_any_primitive = false;

    for mesh in doc.meshes() {
        found_any_mesh = true;
        for prim in mesh.primitives() {
            found_any_primitive = true;
            if submeshes.len() >= MAX_MESH_MATERIAL_SLOTS {
                bail!(
                    "GLB submesh count exceeds MAX_MESH_MATERIAL_SLOTS ({MAX_MESH_MATERIAL_SLOTS})"
                );
            }
            let material_slot_index = match prim.material().index() {
                Some(idx) if idx < MAX_MESH_MATERIAL_SLOTS => idx as u32,
                Some(idx) => {
                    bail!(
                        "GLB material slot index {idx} exceeds MAX_MESH_MATERIAL_SLOTS ({MAX_MESH_MATERIAL_SLOTS})"
                    );
                }
                None => 0,
            };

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

            let base_vertex =
                u32::try_from(positions.len()).context("GLB vertex count overflowed u32")?;
            let index_offset =
                u32::try_from(indices.len()).context("GLB index count overflowed u32")?;
            let index_count =
                u32::try_from(n_idx).context("GLB primitive index count overflowed u32")?;

            let reader = prim.reader(|buffer| buffers.get(buffer.index()).map(|b| b.0.as_slice()));
            let pos_iter = reader
                .read_positions()
                .context("mesh primitive missing POSITION")?;
            let mut prim_positions = Vec::with_capacity(n_vert);
            for p in pos_iter {
                prim_positions.push(p);
            }
            if prim_positions.len() != n_vert {
                bail!("POSITION accessor count mismatch");
            }

            let mut prim_indices = Vec::with_capacity(n_idx);
            if let Some(idx_iter) = reader.read_indices() {
                for i in idx_iter.into_u32() {
                    if (i as usize) >= n_vert {
                        bail!("GLB index {i} out of bounds for primitive vertex count {n_vert}");
                    }
                    prim_indices.push(i);
                }
            } else {
                for i in 0..n_vert as u32 {
                    prim_indices.push(i);
                }
            }
            if prim_indices.len() != n_idx {
                bail!("index accessor count mismatch");
            }

            // Verify each attribute accessor's declared count == n_vert BEFORE collecting so
            // untrusted GLBs cannot bypass `AssetDecodeBudget` via oversized attribute accessors.
            let prim_normals = if prim
                .get(&Semantic::Normals)
                .is_some_and(|a| a.count() == n_vert)
            {
                match reader.read_normals() {
                    Some(iter) => {
                        let loaded: Vec<[f32; 3]> =
                            iter.take(n_vert).map(sanitize_normal).collect();
                        if loaded.len() == n_vert {
                            loaded
                        } else {
                            compute_vertex_normals(&prim_positions, &prim_indices)
                        }
                    }
                    None => compute_vertex_normals(&prim_positions, &prim_indices),
                }
            } else {
                compute_vertex_normals(&prim_positions, &prim_indices)
            };

            let prim_tangents = if prim
                .get(&Semantic::Tangents)
                .is_some_and(|a| a.count() == n_vert)
            {
                match reader.read_tangents() {
                    Some(iter) => {
                        let loaded: Vec<[f32; 4]> =
                            iter.take(n_vert).map(sanitize_tangent).collect();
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

            let (prim_uv0, has_uv0) = if prim
                .get(&Semantic::TexCoords(0))
                .is_some_and(|a| a.count() == n_vert)
            {
                match reader.read_tex_coords(0) {
                    Some(tc) => {
                        let loaded: Vec<[f32; 2]> =
                            tc.into_f32().take(n_vert).map(sanitize_uv).collect();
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

            let prim_base_color = if has_uv0 {
                if let Some(info) = prim
                    .material()
                    .pbr_metallic_roughness()
                    .base_color_texture()
                    .filter(|info| info.tex_coord() == 0)
                {
                    let img_idx = info.texture().source().index();
                    if let Some(cached) = decoded_images.get(&img_idx) {
                        cached.clone()
                    } else {
                        let decoded = decode_budgeted_image(
                            info.texture().source().source(),
                            &buffers,
                            budget,
                        )?;
                        decoded_images.insert(img_idx, decoded.clone());
                        decoded
                    }
                } else {
                    None
                }
            } else {
                None
            };

            positions.extend_from_slice(&prim_positions);
            normals.extend_from_slice(&prim_normals);
            tangents.extend_from_slice(&prim_tangents);
            uv0.extend_from_slice(&prim_uv0);
            indices.reserve(prim_indices.len());
            for local_idx in prim_indices {
                let combined = base_vertex
                    .checked_add(local_idx)
                    .context("GLB combined vertex index overflow")?;
                indices.push(combined);
            }
            submeshes.push(CpuMeshSubmesh {
                index_offset,
                index_count,
                material_slot_index,
                base_color: prim_base_color,
            });
        }
    }

    if !found_any_mesh {
        bail!("GLB contained no meshes");
    }
    if !found_any_primitive || positions.is_empty() {
        bail!("mesh contained no primitives");
    }

    let base_color = submeshes.first().and_then(|s| s.base_color.clone());
    let radius = framing_radius(&positions);
    Ok(CpuMesh {
        positions,
        normals,
        tangents,
        uv0,
        indices,
        base_color,
        submeshes,
        radius,
    })
}
