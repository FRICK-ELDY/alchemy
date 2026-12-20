//! Rigged GLB node-hierarchy decoder preserving mesh-local vertices and animatable node mapping.

use std::collections::HashMap;

use anyhow::Result;
use glam::Mat4;

use crate::asset_decode_budget::AssetDecodeBudget;

use super::glb_decode::{
    load_flattened_textured_from_glb_with_budget, node_asset_local, primitive_to_submesh,
    textured_from_first_primitive,
};
use super::image_budget::{import_glb_with_images, ImportedRgba};
use super::primitives::{framing_radius_rigged, CpuSubmesh, CpuTexturedMesh, RigNode};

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
