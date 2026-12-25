//! Skeleton node hierarchy, cycle/depth validation, and skin `inverseBindMatrices` extraction (s-1149).

use std::collections::{hash_map::Entry, HashMap};

use alchemy_client_core::avatar_import::MAX_AVATAR_NODES;
use anyhow::{anyhow, bail, Result};
use glam::Mat4;

use crate::asset_decode_budget::AssetDecodeBudget;

use super::super::glb_decode::node_asset_local;
use super::types::{SkeletonNode, SkinJoint};

/// Intermediate skeleton extraction result prior to Humanoid metadata attachment.
pub(super) struct ExtractedSkeleton {
    pub(super) nodes: Vec<SkeletonNode>,
    pub(super) joints: Vec<SkinJoint>,
    /// Per-skin mapping from local `JOINTS_0` index to unified `joints` index.
    pub(super) skin_joint_remaps: Vec<Vec<u16>>,
    /// Mapping from glTF `mesh.index()` to its referencing node's `skin.index()`.
    pub(super) mesh_skin_map: HashMap<usize, usize>,
    pub(super) max_depth: usize,
}

/// Extract and validate the glTF node tree (acyclic, depth-bounded, finite transforms) and
/// all skins' joints (deduplicated) + `inverseBindMatrices` under [`AssetDecodeBudget`] (s-1149).
pub(super) fn extract_skeleton_and_skin(
    doc: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    budget: &AssetDecodeBudget,
) -> Result<ExtractedSkeleton> {
    let node_count = doc.nodes().count();
    if node_count > MAX_AVATAR_NODES {
        bail!("avatar node count {node_count} exceeds max {MAX_AVATAR_NODES}");
    }

    let mut names: Vec<Option<String>> = vec![None; node_count];
    let mut locals: Vec<Mat4> = vec![Mat4::IDENTITY; node_count];
    let mut parents: Vec<Option<usize>> = vec![None; node_count];
    let mut mesh_skin_map: HashMap<usize, usize> = HashMap::new();

    for node in doc.nodes() {
        let idx = node.index();
        names[idx] = node.name().map(ToString::to_string);
        if let (Some(mesh), Some(skin)) = (node.mesh(), node.skin()) {
            match mesh_skin_map.entry(mesh.index()) {
                Entry::Vacant(slot) => {
                    slot.insert(skin.index());
                }
                Entry::Occupied(slot) => {
                    if *slot.get() != skin.index() {
                        bail!(
                            "mesh {} is referenced with multiple skins ({} and {}); not supported",
                            mesh.index(),
                            slot.get(),
                            skin.index()
                        );
                    }
                }
            }
        }
        let local = node_asset_local(&node);
        if !mat4_is_finite(&local) {
            bail!("glTF node {idx} has non-finite transform");
        }
        locals[idx] = local;
        for child in node.children() {
            let c_idx = child.index();
            if c_idx >= node_count {
                bail!("glTF node {idx} references out-of-range child {c_idx}");
            }
            if let Some(prev) = parents[c_idx] {
                bail!("glTF node {c_idx} has multiple parents ({prev} and {idx})");
            }
            parents[c_idx] = Some(idx);
        }
    }

    // Validate acyclicity and depth cap in O(N) without recursion, and build topological order.
    let (topo_order, max_depth) = validate_and_toposort(&parents, budget)?;

    let mut rest_worlds = vec![Mat4::IDENTITY; node_count];
    for &idx in &topo_order {
        let world = match parents[idx] {
            Some(p) => rest_worlds[p] * locals[idx],
            None => locals[idx],
        };
        if !mat4_is_finite(&world) {
            bail!("glTF node {idx} produced non-finite world transform");
        }
        rest_worlds[idx] = world;
    }

    let mut nodes = Vec::with_capacity(node_count);
    for idx in 0..node_count {
        nodes.push(SkeletonNode {
            node_index: idx,
            name: names[idx].take(),
            parent: parents[idx],
            local_transform: locals[idx],
            rest_world: rest_worlds[idx],
        });
    }

    let (joints, skin_joint_remaps) = extract_all_skin_joints(doc, buffers, node_count, budget)?;

    Ok(ExtractedSkeleton {
        nodes,
        joints,
        skin_joint_remaps,
        mesh_skin_map,
        max_depth,
    })
}

fn validate_and_toposort(
    parents: &[Option<usize>],
    budget: &AssetDecodeBudget,
) -> Result<(Vec<usize>, usize)> {
    let n = parents.len();
    let mut state: Vec<u8> = vec![0; n]; // 0 = unvisited, 1 = visiting, 2 = done
    let mut depths: Vec<usize> = vec![0; n];
    let mut topo = Vec::with_capacity(n);
    let mut path = Vec::new();
    let mut max_depth = 0usize;

    for start in 0..n {
        if state[start] == 2 {
            continue;
        }
        path.clear();
        let mut cur = start;
        let base_depth = loop {
            if state[cur] == 1 {
                bail!("cyclic bone hierarchy detected at node {cur}");
            }
            if state[cur] == 2 {
                break depths[cur];
            }
            state[cur] = 1;
            path.push(cur);
            match parents[cur] {
                None => break 0,
                Some(p) if p >= n => bail!("node {cur} references out-of-range parent {p}"),
                Some(p) => cur = p,
            }
        };

        let start_depth = if parents[path[path.len() - 1]].is_none() {
            0
        } else {
            base_depth + 1
        };
        for (d, &node) in (start_depth..).zip(path.iter().rev()) {
            budget.check_avatar_skeleton_depth(d)?;
            depths[node] = d;
            state[node] = 2;
            topo.push(node);
            if d > max_depth {
                max_depth = d;
            }
        }
    }

    Ok((topo, max_depth))
}

fn extract_all_skin_joints(
    doc: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    node_count: usize,
    budget: &AssetDecodeBudget,
) -> Result<(Vec<SkinJoint>, Vec<Vec<u16>>)> {
    let mut unified: Vec<SkinJoint> = Vec::new();
    let mut remaps: Vec<Vec<u16>> = Vec::new();

    for skin in doc.skins() {
        // Check the declared count before collecting so oversized skins never allocate.
        budget.check_avatar_joints(skin.joints().len())?;
        let joint_nodes: Vec<usize> = skin.joints().map(|j| j.index()).collect();
        budget.check_avatar_joints(joint_nodes.len())?;

        for &node_idx in &joint_nodes {
            if node_idx >= node_count {
                bail!("skin joint references out-of-range node {node_idx}");
            }
        }

        let reader = skin.reader(|buffer| buffers.get(buffer.index()).map(|b| b.0.as_slice()));
        let ibms: Vec<Mat4> = if skin.inverse_bind_matrices().is_some() {
            let iter = reader
                .read_inverse_bind_matrices()
                .ok_or_else(|| anyhow!("skin inverseBindMatrices accessor could not be read"))?;
            let mut mats = Vec::with_capacity(joint_nodes.len());
            for cols in iter.take(joint_nodes.len()) {
                let m = Mat4::from_cols_array_2d(&cols);
                if !mat4_is_finite(&m) {
                    bail!("skin inverseBindMatrices contains non-finite value");
                }
                mats.push(m);
            }
            if mats.len() != joint_nodes.len() {
                bail!(
                    "skin inverseBindMatrices count {} mismatches joint count {}",
                    mats.len(),
                    joint_nodes.len()
                );
            }
            mats
        } else {
            vec![Mat4::IDENTITY; joint_nodes.len()]
        };

        let mut remap = Vec::with_capacity(joint_nodes.len());
        for (node_index, inverse_bind_matrix) in joint_nodes.into_iter().zip(ibms) {
            let unified_idx = if let Some(existing) = unified.iter().position(|j| {
                j.node_index == node_index
                    && mat4_approx_eq(&j.inverse_bind_matrix, &inverse_bind_matrix)
            }) {
                existing
            } else {
                let next_idx = unified.len();
                unified.push(SkinJoint {
                    node_index,
                    inverse_bind_matrix,
                });
                budget.check_avatar_joints(unified.len())?;
                next_idx
            };
            let unified_u16 = u16::try_from(unified_idx)
                .map_err(|_| anyhow!("unified skin joint index {unified_idx} exceeds u16"))?;
            remap.push(unified_u16);
        }
        remaps.push(remap);
    }

    Ok((unified, remaps))
}

#[inline]
fn mat4_approx_eq(a: &Mat4, b: &Mat4) -> bool {
    a.to_cols_array()
        .iter()
        .zip(b.to_cols_array().iter())
        .all(|(x, y)| (x - y).abs() <= 1e-4)
}

#[inline]
fn mat4_is_finite(m: &Mat4) -> bool {
    m.to_cols_array().iter().all(|v| v.is_finite())
}
