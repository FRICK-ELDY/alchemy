//! Vertex attribute, skin weight (`JOINTS_0` / `WEIGHTS_0`), and BlendShape morph target readers
//! under [`AssetDecodeBudget`] (s-1149).

use anyhow::{bail, Context, Result};
use gltf::Semantic;

use crate::asset_decode_budget::AssetDecodeBudget;

use super::super::primitives::{
    compute_vertex_normals, sanitize_normal, sanitize_tangent, sanitize_uv, DEFAULT_TANGENT,
};
use super::types::{BlendShapeDelta, BlendShapeTarget};

pub(super) struct SkinWeightsDecoded {
    pub(super) joints: Vec<[u16; 4]>,
    pub(super) weights: Vec<[f32; 4]>,
    pub(super) is_skinned: bool,
}

pub(super) fn read_finite_positions<'a, 's, F>(
    reader: &gltf::mesh::Reader<'a, 's, F>,
    n_vert: usize,
) -> Result<Vec<[f32; 3]>>
where
    F: Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
{
    let pos_iter = reader
        .read_positions()
        .context("mesh primitive missing POSITION")?;
    let mut out = Vec::with_capacity(n_vert);
    for p in pos_iter.take(n_vert) {
        if !p.iter().all(|v| v.is_finite()) {
            bail!("mesh POSITION attribute contains non-finite coordinate");
        }
        out.push(p);
    }
    if out.len() != n_vert {
        bail!("POSITION accessor count mismatch");
    }
    Ok(out)
}

pub(super) fn read_bounded_indices<'a, 's, F>(
    reader: &gltf::mesh::Reader<'a, 's, F>,
    n_vert: usize,
    n_idx: usize,
) -> Result<Vec<u32>>
where
    F: Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
{
    let mut out = Vec::with_capacity(n_idx);
    if let Some(idx_iter) = reader.read_indices() {
        for i in idx_iter.into_u32() {
            if (i as usize) >= n_vert {
                bail!("GLB index {i} out of bounds for primitive vertex count {n_vert}");
            }
            out.push(i);
        }
    } else {
        for i in 0..n_vert as u32 {
            out.push(i);
        }
    }
    if out.len() != n_idx {
        bail!("index accessor count mismatch");
    }
    Ok(out)
}

pub(super) fn read_or_compute_normals<'a, 's, F>(
    prim: &gltf::Primitive<'a>,
    reader: &gltf::mesh::Reader<'a, 's, F>,
    positions: &[[f32; 3]],
    indices: &[u32],
    n_vert: usize,
) -> Vec<[f32; 3]>
where
    F: Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
{
    if prim
        .get(&Semantic::Normals)
        .is_some_and(|a| a.count() == n_vert)
    {
        if let Some(iter) = reader.read_normals() {
            let loaded: Vec<[f32; 3]> = iter.take(n_vert).map(sanitize_normal).collect();
            if loaded.len() == n_vert {
                return loaded;
            }
        }
    }
    compute_vertex_normals(positions, indices)
}

pub(super) fn read_or_default_tangents<'a, 's, F>(
    prim: &gltf::Primitive<'a>,
    reader: &gltf::mesh::Reader<'a, 's, F>,
    n_vert: usize,
) -> Vec<[f32; 4]>
where
    F: Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
{
    if prim
        .get(&Semantic::Tangents)
        .is_some_and(|a| a.count() == n_vert)
    {
        if let Some(iter) = reader.read_tangents() {
            let loaded: Vec<[f32; 4]> = iter.take(n_vert).map(sanitize_tangent).collect();
            if loaded.len() == n_vert {
                return loaded;
            }
        }
    }
    vec![DEFAULT_TANGENT; n_vert]
}

pub(super) fn read_or_default_uv0<'a, 's, F>(
    prim: &gltf::Primitive<'a>,
    reader: &gltf::mesh::Reader<'a, 's, F>,
    n_vert: usize,
) -> (Vec<[f32; 2]>, bool)
where
    F: Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
{
    if prim
        .get(&Semantic::TexCoords(0))
        .is_some_and(|a| a.count() == n_vert)
    {
        if let Some(tc) = reader.read_tex_coords(0) {
            let loaded: Vec<[f32; 2]> = tc.into_f32().take(n_vert).map(sanitize_uv).collect();
            if loaded.len() == n_vert {
                return (loaded, true);
            }
        }
    }
    (vec![[0.0, 0.0]; n_vert], false)
}

pub(super) fn read_and_validate_skin_weights<'a, 's, F>(
    prim: &gltf::Primitive<'a>,
    reader: &gltf::mesh::Reader<'a, 's, F>,
    n_vert: usize,
    joint_remap: Option<&[u16]>,
) -> Result<SkinWeightsDecoded>
where
    F: Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
{
    let has_joints_attr = prim.get(&Semantic::Joints(0)).is_some();
    let has_weights_attr = prim.get(&Semantic::Weights(0)).is_some();
    if !has_joints_attr && !has_weights_attr {
        return Ok(SkinWeightsDecoded {
            joints: vec![[0; 4]; n_vert],
            weights: vec![[0.0; 4]; n_vert],
            is_skinned: false,
        });
    }
    if has_joints_attr != has_weights_attr {
        bail!("skinned primitive must specify both JOINTS_0 and WEIGHTS_0");
    }
    let Some(remap) = joint_remap.filter(|r| !r.is_empty()) else {
        bail!("primitive has JOINTS_0/WEIGHTS_0 without a valid skin");
    };
    let skin_joint_count = remap.len();
    if prim
        .get(&Semantic::Joints(0))
        .is_none_or(|a| a.count() != n_vert)
    {
        bail!("JOINTS_0 accessor count mismatch");
    }
    if prim
        .get(&Semantic::Weights(0))
        .is_none_or(|a| a.count() != n_vert)
    {
        bail!("WEIGHTS_0 accessor count mismatch");
    }

    let joints_iter = reader
        .read_joints(0)
        .context("failed to read JOINTS_0 accessor")?
        .into_u16();
    let weights_iter = reader
        .read_weights(0)
        .context("failed to read WEIGHTS_0 accessor")?
        .into_f32();

    let mut out_joints = Vec::with_capacity(n_vert);
    let mut out_weights = Vec::with_capacity(n_vert);

    for (v_idx, (j, w)) in joints_iter.zip(weights_iter).take(n_vert).enumerate() {
        let mut remapped = [0u16; 4];
        for (slot, &joint_idx) in j.iter().enumerate() {
            let Some(&unified_idx) = remap.get(joint_idx as usize) else {
                bail!(
                    "JOINTS_0 index {joint_idx} at vertex {v_idx} out of range for skin joint count {skin_joint_count}"
                );
            };
            remapped[slot] = unified_idx;
        }
        let normalized = validate_and_normalize_weight4(w, v_idx)?;
        out_joints.push(remapped);
        out_weights.push(normalized);
    }

    if out_joints.len() != n_vert || out_weights.len() != n_vert {
        bail!("JOINTS_0 / WEIGHTS_0 decoded length mismatch");
    }

    Ok(SkinWeightsDecoded {
        joints: out_joints,
        weights: out_weights,
        is_skinned: true,
    })
}

fn validate_and_normalize_weight4(w: [f32; 4], vertex_idx: usize) -> Result<[f32; 4]> {
    for &c in &w {
        if !c.is_finite() || c < 0.0 {
            bail!("WEIGHTS_0 at vertex {vertex_idx} contains non-finite or negative weight {c}");
        }
    }
    let sum = w[0] + w[1] + w[2] + w[3];
    if !sum.is_finite() || sum <= 1e-6 {
        bail!("WEIGHTS_0 at vertex {vertex_idx} has zero or non-finite sum ({sum})");
    }
    Ok([w[0] / sum, w[1] / sum, w[2] / sum, w[3] / sum])
}

#[allow(clippy::too_many_arguments)]
pub(super) fn read_morph_targets<'a, 's, F>(
    prim: &gltf::Primitive<'a>,
    reader: &gltf::mesh::Reader<'a, 's, F>,
    n_vert: usize,
    base_vertex: u32,
    mesh_blend_base: usize,
    target_names: &[String],
    budget: &mut AssetDecodeBudget,
    blend_shapes: &mut Vec<BlendShapeTarget>,
) -> Result<()>
where
    F: Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
{
    let target_count = prim.morph_targets().count();
    if target_count == 0 {
        return Ok(());
    }
    let total_targets = mesh_blend_base.saturating_add(target_count);
    budget.check_avatar_morph_targets(total_targets)?;

    // Validate accessor declared counts BEFORE decoding so truncated/mismatched targets fail closed.
    for (t_idx, morph) in prim.morph_targets().enumerate() {
        if let Some(acc) = morph.positions() {
            if acc.count() != n_vert {
                bail!(
                    "morph target {t_idx} POSITION accessor count {} mismatches vertex count {n_vert}",
                    acc.count()
                );
            }
        }
        if let Some(acc) = morph.normals() {
            if acc.count() != n_vert {
                bail!(
                    "morph target {t_idx} NORMAL accessor count {} mismatches vertex count {n_vert}",
                    acc.count()
                );
            }
        }
    }

    let delta_bytes = std::mem::size_of::<BlendShapeDelta>();
    for (t_idx, (mut pos_opt, mut norm_opt, _tan_opt)) in reader.read_morph_targets().enumerate() {
        let global_idx = mesh_blend_base + t_idx;
        budget.check_avatar_morph_targets(global_idx + 1)?;
        if blend_shapes.len() <= global_idx {
            blend_shapes.push(BlendShapeTarget {
                name: target_names.get(t_idx).cloned(),
                deltas: Vec::new(),
            });
        }
        let target = &mut blend_shapes[global_idx];

        let mut added_deltas = 0usize;
        for i in 0..n_vert {
            let dp = match pos_opt.as_mut() {
                Some(iter) => iter.next().ok_or_else(|| {
                    anyhow::anyhow!("morph target {t_idx} POSITION truncated at vertex {i}")
                })?,
                None => [0.0, 0.0, 0.0],
            };
            let dn = match norm_opt.as_mut() {
                Some(iter) => iter.next().ok_or_else(|| {
                    anyhow::anyhow!("morph target {t_idx} NORMAL truncated at vertex {i}")
                })?,
                None => [0.0, 0.0, 0.0],
            };
            if !dp.iter().all(|v| v.is_finite()) || !dn.iter().all(|v| v.is_finite()) {
                bail!("morph target {t_idx} contains non-finite delta at vertex {i}");
            }
            let pos_mag_sq = dp[0] * dp[0] + dp[1] * dp[1] + dp[2] * dp[2];
            let norm_mag_sq = dn[0] * dn[0] + dn[1] * dn[1] + dn[2] * dn[2];
            if pos_mag_sq > 1e-12 || norm_mag_sq > 1e-12 {
                added_deltas += 1;
                if added_deltas.is_multiple_of(64) {
                    budget.add_expanded_bytes(delta_bytes.saturating_mul(64))?;
                }
                let vertex_index = base_vertex
                    .checked_add(i as u32)
                    .context("morph target vertex index overflow")?;
                target.deltas.push(BlendShapeDelta {
                    vertex_index,
                    position_delta: dp,
                    normal_delta: dn,
                });
            }
        }
        let rem = added_deltas % 64;
        if rem > 0 {
            budget.add_expanded_bytes(delta_bytes.saturating_mul(rem))?;
        }
    }

    Ok(())
}
