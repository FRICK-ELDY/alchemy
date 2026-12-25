//! FBX mesh geometry, skinning clusters, and morph target extraction (s-1157).
//!
//! # Guarantees
//! - Rejects `NaN`/`Inf` positions, normals, UVs, weights, and morph deltas fail-closed.
//! - Enforces [`AssetDecodeBudget`] on vertex/index counts, bone counts (`MAX_AVATAR_JOINTS`),
//!   morph targets (`MAX_AVATAR_MORPH_TARGETS`), and dense morph target expansion bytes.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use glam::Mat4;

use crate::asset_decode_budget::{AssetDecodeBudget, MAX_AVATAR_JOINTS, MAX_AVATAR_MORPH_TARGETS};

use super::binary::FbxNode;
use super::extract::{ExtractedMorphTarget, ExtractedSkin};
use super::FbxImportError;

pub(super) struct RawGeometry {
    pub positions: Vec<[f32; 3]>,
    pub poly_indices: Vec<i32>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
}

pub(super) struct RawShape {
    pub name: String,
    pub indices: Vec<i32>,
    pub deltas: Vec<[f32; 3]>,
}

pub(super) struct RawCluster {
    pub indices: Vec<i32>,
    pub weights: Vec<f32>,
    pub inv_bind: [f32; 16],
}

pub(super) fn clean_fbx_name(raw: &str) -> String {
    let prefix = raw.split('\0').next().unwrap_or(raw);
    let after_colon = prefix.rsplit("::").next().unwrap_or(prefix).trim();
    if after_colon.is_empty() {
        "Node".to_string()
    } else {
        after_colon.to_string()
    }
}

pub(super) fn parse_mesh_geometry(
    node: &FbxNode,
    budget: &mut AssetDecodeBudget,
) -> Result<RawGeometry, FbxImportError> {
    let verts_raw = node
        .child("Vertices")
        .and_then(|c| c.properties.first())
        .and_then(|p| p.as_f64_vec())
        .ok_or(FbxImportError::NoGeometry)?;
    if verts_raw.is_empty() || !verts_raw.len().is_multiple_of(3) {
        return Err(FbxImportError::MalformedBinary);
    }
    let vcount = verts_raw.len() / 3;
    if vcount > budget.max_vertices {
        return Err(FbxImportError::BudgetExceeded);
    }
    let mut positions = Vec::with_capacity(vcount);
    for chunk in verts_raw.as_chunks::<3>().0 {
        let p = [chunk[0] as f32, chunk[1] as f32, chunk[2] as f32];
        if !p.iter().all(|v| v.is_finite()) {
            return Err(FbxImportError::NonFiniteValue);
        }
        positions.push(p);
    }

    let poly_indices = node
        .child("PolygonVertexIndex")
        .and_then(|c| c.properties.first())
        .and_then(|p| p.as_i32_slice())
        .ok_or(FbxImportError::NoGeometry)?
        .to_vec();

    let mut normals = Vec::new();
    if let Some(layer_n) = node.child("LayerElementNormal") {
        if let Some(n_raw) = layer_n
            .child("Normals")
            .and_then(|c| c.properties.first())
            .and_then(|p| p.as_f64_vec())
        {
            if n_raw.len() == vcount * 3 {
                normals.reserve(vcount);
                for chunk in n_raw.as_chunks::<3>().0 {
                    let n = [chunk[0] as f32, chunk[1] as f32, chunk[2] as f32];
                    if !n.iter().all(|v| v.is_finite()) {
                        return Err(FbxImportError::NonFiniteValue);
                    }
                    normals.push(n);
                }
            }
        }
    }

    let mut uvs = Vec::new();
    if let Some(layer_uv) = node.child("LayerElementUV") {
        if let Some(uv_raw) = layer_uv
            .child("UV")
            .and_then(|c| c.properties.first())
            .and_then(|p| p.as_f64_vec())
        {
            if uv_raw.len() == vcount * 2 {
                uvs.reserve(vcount);
                for chunk in uv_raw.as_chunks::<2>().0 {
                    let uv = [chunk[0] as f32, 1.0 - (chunk[1] as f32)];
                    if !uv.iter().all(|v| v.is_finite()) {
                        return Err(FbxImportError::NonFiniteValue);
                    }
                    uvs.push(uv);
                }
            }
        }
    }

    Ok(RawGeometry {
        positions,
        poly_indices,
        normals,
        uvs,
    })
}

pub(super) fn parse_shape(node: &FbxNode) -> Result<Option<RawShape>, FbxImportError> {
    let name = clean_fbx_name(
        node.properties
            .get(1)
            .and_then(|p| p.as_str())
            .unwrap_or("Morph"),
    );
    let Some(indices) = node
        .child("Indexes")
        .and_then(|c| c.properties.first())
        .and_then(|p| p.as_i32_slice())
    else {
        return Ok(None);
    };
    let Some(verts) = node
        .child("Vertices")
        .and_then(|c| c.properties.first())
        .and_then(|p| p.as_f64_vec())
    else {
        return Ok(None);
    };
    if verts.len() != indices.len() * 3 {
        return Err(FbxImportError::MalformedBinary);
    }
    let mut deltas = Vec::with_capacity(indices.len());
    for chunk in verts.as_chunks::<3>().0 {
        let d = [chunk[0] as f32, chunk[1] as f32, chunk[2] as f32];
        if !d.iter().all(|v| v.is_finite()) {
            return Err(FbxImportError::NonFiniteValue);
        }
        deltas.push(d);
    }
    Ok(Some(RawShape {
        name,
        indices: indices.to_vec(),
        deltas,
    }))
}

pub(super) fn parse_cluster(node: &FbxNode) -> Result<RawCluster, FbxImportError> {
    let indices = node
        .child("Indexes")
        .and_then(|c| c.properties.first())
        .and_then(|p| p.as_i32_slice())
        .unwrap_or(&[])
        .to_vec();
    let weights_f64 = node
        .child("Weights")
        .and_then(|c| c.properties.first())
        .and_then(|p| p.as_f64_vec())
        .unwrap_or_default();
    if indices.len() != weights_f64.len() {
        return Err(FbxImportError::MalformedBinary);
    }
    let mut weights = Vec::with_capacity(weights_f64.len());
    for w in weights_f64 {
        let wf = w as f32;
        if !wf.is_finite() || wf < 0.0 {
            return Err(FbxImportError::NonFiniteValue);
        }
        weights.push(wf);
    }
    let inv_bind = if let Some(mat_raw) = node
        .child("TransformLink")
        .and_then(|c| c.properties.first())
        .and_then(|p| p.as_f64_vec())
    {
        if mat_raw.len() != 16 {
            return Err(FbxImportError::MalformedBinary);
        }
        let mut arr = [0.0f32; 16];
        for (i, &v) in mat_raw.iter().enumerate() {
            let vf = v as f32;
            if !vf.is_finite() {
                return Err(FbxImportError::NonFiniteValue);
            }
            arr[i] = vf;
        }
        let m = Mat4::from_cols_array(&arr);
        let det = m.determinant();
        if det.is_finite() && det.abs() > 1e-8 {
            let inv = m.inverse().to_cols_array();
            if inv.iter().all(|v| v.is_finite()) {
                inv
            } else {
                Mat4::IDENTITY.to_cols_array()
            }
        } else {
            Mat4::IDENTITY.to_cols_array()
        }
    } else {
        Mat4::IDENTITY.to_cols_array()
    };

    Ok(RawCluster {
        indices,
        weights,
        inv_bind,
    })
}

pub(super) fn triangulate_polygons(
    poly_indices: &[i32],
    vcount: usize,
    budget: &AssetDecodeBudget,
) -> Result<Vec<u32>, FbxImportError> {
    let mut tris = Vec::new();
    let mut poly = Vec::new();
    for &raw_idx in poly_indices {
        let is_end = raw_idx < 0;
        let idx = if is_end { raw_idx ^ -1 } else { raw_idx };
        if idx < 0 || (idx as usize) >= vcount {
            return Err(FbxImportError::MalformedBinary);
        }
        poly.push(idx as u32);
        if is_end {
            if poly.len() >= 3 {
                for i in 1..(poly.len() - 1) {
                    tris.push(poly[0]);
                    tris.push(poly[i]);
                    tris.push(poly[i + 1]);
                    if tris.len() > budget.max_indices {
                        return Err(FbxImportError::BudgetExceeded);
                    }
                }
            }
            poly.clear();
        }
    }
    if tris.is_empty() {
        return Err(FbxImportError::NoGeometry);
    }
    Ok(tris)
}

#[allow(clippy::type_complexity)]
pub(super) fn extract_skinning(
    geom_id: i64,
    vcount: usize,
    skins: &[i64],
    clusters: &HashMap<i64, RawCluster>,
    parent_to_children: &HashMap<i64, Vec<i64>>,
    model_id_to_idx: &HashMap<i64, usize>,
) -> Result<
    (
        Option<ExtractedSkin>,
        Option<Vec<[u16; 4]>>,
        Option<Vec<[f32; 4]>>,
    ),
    FbxImportError,
> {
    let skin_id = parent_to_children
        .get(&geom_id)
        .and_then(|kids| kids.iter().find(|id| skins.contains(id)).copied());
    let Some(skin_id) = skin_id else {
        return Ok((None, None, None));
    };
    let cluster_ids = parent_to_children
        .get(&skin_id)
        .cloned()
        .unwrap_or_default();

    let mut joint_nodes = Vec::new();
    let mut inverse_bind_matrices = Vec::new();
    let mut per_vertex: Vec<Vec<(u16, f32)>> = vec![Vec::new(); vcount];

    for cid in cluster_ids {
        let Some(cluster) = clusters.get(&cid) else {
            continue;
        };
        let bone_model_id = parent_to_children
            .get(&cid)
            .and_then(|kids| {
                kids.iter()
                    .find(|k| model_id_to_idx.contains_key(k))
                    .copied()
            })
            .ok_or(FbxImportError::InvalidBoneReference)?;
        let &bone_node_idx = model_id_to_idx
            .get(&bone_model_id)
            .ok_or(FbxImportError::InvalidBoneReference)?;
        if joint_nodes.len() >= MAX_AVATAR_JOINTS {
            return Err(FbxImportError::BudgetExceeded);
        }
        let joint_slot = joint_nodes.len() as u16;
        joint_nodes.push(bone_node_idx);
        inverse_bind_matrices.push(cluster.inv_bind);

        for (&v_idx, &w) in cluster.indices.iter().zip(cluster.weights.iter()) {
            if v_idx < 0 || (v_idx as usize) >= vcount {
                return Err(FbxImportError::InvalidBoneReference);
            }
            if w > 0.0 {
                per_vertex[v_idx as usize].push((joint_slot, w));
            }
        }
    }

    if joint_nodes.is_empty() {
        return Ok((None, None, None));
    }

    let mut joints = Vec::with_capacity(vcount);
    let mut weights = Vec::with_capacity(vcount);
    for mut infs in per_vertex {
        infs.sort_by(|a, b| b.1.total_cmp(&a.1));
        infs.truncate(4);
        let mut j = [0u16; 4];
        let mut w = [0.0f32; 4];
        let sum: f64 = infs.iter().map(|(_, wt)| f64::from(*wt)).sum();
        if sum.is_finite() && sum > 1e-6 {
            for (slot, (ji, wt)) in infs.into_iter().enumerate() {
                j[slot] = ji;
                w[slot] = (f64::from(wt) / sum) as f32;
            }
        } else {
            w[0] = 1.0;
        }
        joints.push(j);
        weights.push(w);
    }

    Ok((
        Some(ExtractedSkin {
            joint_nodes,
            inverse_bind_matrices,
        }),
        Some(joints),
        Some(weights),
    ))
}

pub(super) fn build_morph_targets(
    shapes: &HashMap<i64, RawShape>,
    connected_shape_ids: &[i64],
    vcount: usize,
    budget: &mut AssetDecodeBudget,
) -> Result<Vec<ExtractedMorphTarget>, FbxImportError> {
    let mut sorted_ids: Vec<i64> = connected_shape_ids
        .iter()
        .copied()
        .filter(|id| shapes.contains_key(id))
        .collect();
    sorted_ids.sort_unstable();
    sorted_ids.dedup();

    if sorted_ids.len() > MAX_AVATAR_MORPH_TARGETS {
        return Err(FbxImportError::BudgetExceeded);
    }
    let bytes_per_target = vcount
        .checked_mul(std::mem::size_of::<[f32; 3]>())
        .ok_or(FbxImportError::BudgetExceeded)?;

    let mut out = Vec::with_capacity(sorted_ids.len());
    for id in sorted_ids {
        let Some(shape) = shapes.get(&id) else {
            continue;
        };
        budget
            .add_expanded_bytes(bytes_per_target)
            .map_err(|_| FbxImportError::BudgetExceeded)?;
        let mut deltas = vec![[0.0f32; 3]; vcount];
        for (&idx, &d) in shape.indices.iter().zip(shape.deltas.iter()) {
            if idx < 0 || (idx as usize) >= vcount {
                return Err(FbxImportError::MalformedBinary);
            }
            deltas[idx as usize] = d;
        }
        out.push(ExtractedMorphTarget {
            name: shape.name.clone(),
            position_deltas: deltas,
        });
    }
    Ok(out)
}
