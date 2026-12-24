//! Flattened textured GLB decoder for XR controllers and legacy callers (x000b / x000c).

use std::sync::Arc;

use anyhow::{bail, Context, Result};
use glam::{Mat4, Quat, Vec3};
use gltf::Semantic;

use crate::asset_decode_budget::AssetDecodeBudget;

use super::super::image_budget::{import_glb_with_images, ImportedRgba};
use super::super::primitives::{
    compute_vertex_normals, framing_radius, framing_radius_rigged, sanitize_uv, CpuMesh,
    CpuMeshSubmesh, CpuSubmesh, CpuTexturedMesh, RigNode, DEFAULT_TANGENT,
};
use super::world_mesh::load_mesh_from_glb;

pub(in crate::mesh) fn node_asset_local(node: &gltf::Node<'_>) -> Mat4 {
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
/// [`crate::mesh::load_textured_rigged_from_glb`].
// テスト専用 (x000b): フラット化 GLB デコードの互換テスト用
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
    let submeshes = vec![CpuMeshSubmesh {
        index_offset: 0,
        index_count: indices.len() as u32,
        material_slot_index: 0,
        base_color: None,
    }];
    Ok(CpuMesh {
        radius: framing_radius(&positions),
        positions,
        normals,
        tangents,
        uv0,
        indices,
        base_color: None,
        submeshes,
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

pub(in crate::mesh) fn textured_from_first_primitive(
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

pub(in crate::mesh) fn primitive_to_submesh(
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
