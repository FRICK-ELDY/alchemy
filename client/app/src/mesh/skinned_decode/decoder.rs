//! `.vrm` / `.glb` / `.gltf` skinned mesh, BlendShape, skeleton, material, and avatar decoder (s-1149).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use alchemy_client_core::avatar_import::{
    parse_avatar_metadata_from_gltf_json, AvatarImportBudget,
};
use alchemy_client_core::liltoon_import::{extract_materials_from_gltf_json, ImportBudget};
use alchemy_protocol::MAX_MESH_MATERIAL_SLOTS;
use anyhow::{anyhow, bail, Context, Result};
use gltf::Semantic;

use crate::asset_decode_budget::AssetDecodeBudget;

use super::super::glb_decode::extract_glb_json_chunk;
use super::super::image_budget::{
    decode_budgeted_external_image, decode_budgeted_image, import_glb_buffers_only,
};
use super::super::primitives::{framing_radius, CpuMeshSubmesh, CpuRgbaImage};
use super::attributes::{
    read_and_validate_skin_weights, read_bounded_indices, read_finite_positions,
    read_morph_targets, read_or_compute_normals, read_or_default_tangents, read_or_default_uv0,
    SkinWeightsDecoded,
};
use super::skeleton::extract_skeleton_and_skin;
use super::types::{BlendShapeTarget, CpuSkinnedMesh, Skeleton};
use super::uri_safety::{load_gltf_from_path_with_budget, resolve_safe_gltf_external_path};

/// Decode a `.vrm` or `.glb` binary into a [`CpuSkinnedMesh`] under the standard
/// [`AssetDecodeBudget`] (s-1149).
// 未結線 (s-1149): s-1150 GPU スキニング描画および s-1153 D&D アバター召喚から利用するデコーダ
#[allow(dead_code)]
pub fn load_skinned_mesh_from_glb(bytes: &[u8]) -> Result<CpuSkinnedMesh> {
    load_skinned_mesh_from_glb_with_budget(bytes, &mut AssetDecodeBudget::standard())
}

/// Same as [`load_skinned_mesh_from_glb`] with an injectable [`AssetDecodeBudget`] (s-1149).
pub fn load_skinned_mesh_from_glb_with_budget(
    bytes: &[u8],
    budget: &mut AssetDecodeBudget,
) -> Result<CpuSkinnedMesh> {
    let import_budget = ImportBudget::default();
    let gltf_json = extract_glb_json_chunk(bytes, budget, import_budget.max_json_bytes)?;
    let (doc, buffers) = import_glb_buffers_only(bytes, budget)?;
    decode_skinned_document(gltf_json, &doc, &buffers, None, budget)
}

/// Decode a standalone `.gltf` file (plus safe relative external `.bin`/image files in the same
/// directory) into a [`CpuSkinnedMesh`] under the standard [`AssetDecodeBudget`] (s-1149).
// 未結線 (s-1149): s-1153 Desktop D&D `.gltf` パイプラインから利用するデコーダ
#[allow(dead_code)]
pub fn load_skinned_mesh_from_gltf_path(gltf_path: &Path) -> Result<CpuSkinnedMesh> {
    load_skinned_mesh_from_gltf_path_with_budget(gltf_path, &mut AssetDecodeBudget::standard())
}

/// Same as [`load_skinned_mesh_from_gltf_path`] with an injectable [`AssetDecodeBudget`] (s-1149).
// 未結線 (s-1149): 予算注入可能な `.gltf` スキンドメッシュデコーダ
#[allow(dead_code)]
pub fn load_skinned_mesh_from_gltf_path_with_budget(
    gltf_path: &Path,
    budget: &mut AssetDecodeBudget,
) -> Result<CpuSkinnedMesh> {
    let base_dir = gltf_path
        .parent()
        .ok_or_else(|| anyhow!("glTF path has no parent directory"))?;
    let (gltf_json, doc, buffers) = load_gltf_from_path_with_budget(gltf_path, budget)?;
    decode_skinned_document(&gltf_json, &doc, &buffers, Some(base_dir), budget)
}

fn decode_skinned_document(
    gltf_json: &str,
    doc: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    external_base_dir: Option<&Path>,
    budget: &mut AssetDecodeBudget,
) -> Result<CpuSkinnedMesh> {
    let extracted_skel = extract_skeleton_and_skin(doc, buffers, budget)?;

    // Validate glTF JSON byte-size & nesting depth against ImportBudget BEFORE any
    // serde_json parsing (e.g. targetNames extraction).
    let mut materials = extract_materials_from_gltf_json(gltf_json, &ImportBudget::default())
        .map_err(|e| anyhow!("avatar material metadata import: {e}"))?;
    let all_target_names = parse_all_mesh_target_names(gltf_json);

    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut tangents = Vec::new();
    let mut uv0 = Vec::new();
    let mut joints = Vec::new();
    let mut weights = Vec::new();
    let mut indices = Vec::new();
    let mut submeshes = Vec::new();
    let mut blend_shapes: Vec<BlendShapeTarget> = Vec::new();
    let mut decoded_images: HashMap<usize, Option<Arc<CpuRgbaImage>>> = HashMap::new();

    let mut found_any_mesh = false;
    let mut found_any_primitive = false;
    let mut has_valid_skinned_mesh = false;

    for mesh in doc.meshes() {
        found_any_mesh = true;
        let mesh_blend_base = blend_shapes.len();
        let target_names = all_target_names
            .get(mesh.index())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mesh_joint_remap: Option<&[u16]> = extracted_skel
            .mesh_skin_map
            .get(&mesh.index())
            .and_then(|&skin_idx| extracted_skel.skin_joint_remaps.get(skin_idx))
            .or_else(|| {
                if extracted_skel.skin_joint_remaps.len() == 1 {
                    extracted_skel.skin_joint_remaps.first()
                } else {
                    None
                }
            })
            .map(Vec::as_slice);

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

            let prim_positions = read_finite_positions(&reader, n_vert)?;
            let prim_indices = read_bounded_indices(&reader, n_vert, n_idx)?;
            let prim_normals =
                read_or_compute_normals(&prim, &reader, &prim_positions, &prim_indices, n_vert);
            let prim_tangents = read_or_default_tangents(&prim, &reader, n_vert);
            let (prim_uv0, has_uv0) = read_or_default_uv0(&prim, &reader, n_vert);

            let SkinWeightsDecoded {
                joints: prim_joints,
                weights: prim_weights,
                is_skinned: prim_is_skinned,
            } = read_and_validate_skin_weights(&prim, &reader, n_vert, mesh_joint_remap)?;
            if prim_is_skinned {
                has_valid_skinned_mesh = true;
            }

            read_morph_targets(
                &prim,
                &reader,
                n_vert,
                base_vertex,
                mesh_blend_base,
                target_names,
                budget,
                &mut blend_shapes,
            )?;

            let prim_base_color = if has_uv0 {
                decode_prim_base_color(
                    &prim,
                    buffers,
                    external_base_dir,
                    budget,
                    &mut decoded_images,
                )?
            } else {
                None
            };

            positions.extend_from_slice(&prim_positions);
            normals.extend_from_slice(&prim_normals);
            tangents.extend_from_slice(&prim_tangents);
            uv0.extend_from_slice(&prim_uv0);
            joints.extend_from_slice(&prim_joints);
            weights.extend_from_slice(&prim_weights);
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

    let avatar_budget = AvatarImportBudget {
        max_joints: budget.max_avatar_joints,
        max_morph_targets: budget.max_avatar_morph_targets,
        max_skeleton_depth: budget.max_avatar_skeleton_depth,
        ..AvatarImportBudget::default()
    };
    let meta =
        parse_avatar_metadata_from_gltf_json(gltf_json, has_valid_skinned_mesh, &avatar_budget)
            .map_err(|e| anyhow!("avatar metadata parse: {e}"))?;

    let base_color = submeshes.first().and_then(|s| s.base_color.clone());
    let radius = framing_radius(&positions);

    let mut alchemy_expressions = Vec::new();
    let mut diagnostics = meta.diagnostics;
    if let Some(ext) = meta.alchemy_extension {
        let max_diag = avatar_budget.max_diagnostics;
        for (mat_idx, mapped) in ext.liltoon_materials {
            if let Some(slot) = materials.get_mut(mat_idx) {
                *slot = mapped;
            } else {
                diagnostics.push_warning(
                    max_diag,
                    alchemy_client_core::avatar_import::AvatarImportWarningKind::MalformedExtensionField,
                    format!("ALCHEMY_avatar.liltoon_materials.{mat_idx}"),
                    format!(
                        "material index {mat_idx} out of range (materials.len() = {})",
                        materials.len()
                    ),
                );
            }
        }
        for warn in ext.exporter_warnings {
            diagnostics.push_warning(
                max_diag,
                alchemy_client_core::avatar_import::AvatarImportWarningKind::MalformedExtensionField,
                "ALCHEMY_avatar.exporter_warnings",
                warn,
            );
        }
        alchemy_expressions = ext.expressions;
    }

    Ok(CpuSkinnedMesh {
        positions,
        normals,
        tangents,
        uv0,
        joints,
        weights,
        indices,
        base_color,
        submeshes,
        blend_shapes,
        skeleton: Skeleton {
            nodes: extracted_skel.nodes,
            joints: extracted_skel.joints,
            humanoid: meta.humanoid_bones,
            source_kind: meta.source_kind,
            max_depth: extracted_skel.max_depth,
        },
        materials,
        spring_bones: meta.spring_bones,
        alchemy_expressions,
        classification: meta.classification,
        diagnostics,
        radius,
    })
}

fn parse_all_mesh_target_names(gltf_json: &str) -> Vec<Vec<String>> {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(gltf_json) else {
        return Vec::new();
    };
    let Some(meshes) = root.get("meshes").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    meshes
        .iter()
        .map(|m| {
            m.get("extras")
                .and_then(|e| e.get("targetNames"))
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect()
}

fn decode_prim_base_color(
    prim: &gltf::Primitive<'_>,
    buffers: &[gltf::buffer::Data],
    external_base_dir: Option<&Path>,
    budget: &mut AssetDecodeBudget,
    decoded_images: &mut HashMap<usize, Option<Arc<CpuRgbaImage>>>,
) -> Result<Option<Arc<CpuRgbaImage>>> {
    let Some(info) = prim
        .material()
        .pbr_metallic_roughness()
        .base_color_texture()
        .filter(|info| info.tex_coord() == 0)
    else {
        return Ok(None);
    };
    let img_idx = info.texture().source().index();
    if let Some(cached) = decoded_images.get(&img_idx) {
        return Ok(cached.clone());
    }
    let decoded = match info.texture().source().source() {
        gltf::image::Source::Uri { uri, .. } if !uri.starts_with("data:") => {
            if let Some(base_dir) = external_base_dir {
                let safe_path = resolve_safe_gltf_external_path(base_dir, uri)?;
                decode_budgeted_external_image(&safe_path, budget)?
            } else {
                bail!("external image URI is not supported in GLB");
            }
        }
        source => decode_budgeted_image(source, buffers, budget)?,
    };
    decoded_images.insert(img_idx, decoded.clone());
    Ok(decoded)
}
