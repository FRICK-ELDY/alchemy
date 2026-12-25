//! GPU skinned mesh upload, CSR sparse BlendShape delta packing, and `@group(3)` bind group
//! construction (s-1150).
//!
//! Guarantees:
//! - Enforces `MAX_AVATAR_JOINTS`, `MAX_AVATAR_MORPH_TARGETS`, and `MAX_GPU_MORPH_DELTAS`
//!   fail-closed without panicking or OOM.
//! - Sanitizes vertex joint indices and normalizes weights before uploading.
//! - Stores BlendShape deltas in per-vertex CSR format (`morph_ranges` + `morph_deltas`) so
//!   non-facial vertices skip the morph loop completely.

use alchemy_client_core::avatar_import::{MAX_AVATAR_JOINTS, MAX_AVATAR_MORPH_TARGETS};
use anyhow::{bail, Result};
use wgpu::util::DeviceExt;

use crate::mesh::{BlendShapeTarget, CpuSkinnedMesh, Skeleton};
use crate::scene::mesh_gpu::create_srgb_texture_and_bind_group;

use super::palette_pool::SkinnedPalettePool;
use super::params::{
    compute_head_joint_mask, sanitize_vertex_skin_weights, FirstPersonMode, GpuMorphDelta,
    SkinParamsUniform, SkinnedMeshVertex, MAX_GPU_MORPH_DELTAS,
};

/// One submesh draw range inside a [`GpuSkinnedMesh`].
pub struct GpuSkinnedSubmesh {
    pub index_offset: u32,
    pub index_count: u32,
    pub material_slot_index: u32,
    pub first_person_mode: FirstPersonMode,
    pub base_color_bg: Option<wgpu::BindGroup>,
    pub base_color_view: Option<wgpu::TextureView>,
    pub base_color_tex_id: u64,
}

/// GPU-resident skinned mesh with sparse BlendShape buffers and `@group(3)` skinning bind group.
pub struct GpuSkinnedMesh {
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    // テスト専用 (s-1150): headless_gpu_tests での全インデックス描画検証に使用
    #[allow(dead_code)]
    pub index_count: u32,
    pub vertex_count: u32,
    // テスト専用 (s-1150): headless_gpu_tests の SkinParamsUniform 構築に使用
    #[allow(dead_code)]
    pub joint_count: u32,
    pub morph_target_count: u32,
    // 未結線 (s-1150): フラスタムカリング・LOD 距離計算の s-1151/後続結線用に保持
    #[allow(dead_code)]
    pub radius: f32,
    pub submeshes: Vec<GpuSkinnedSubmesh>,
    pub head_joint_mask: [[u32; 4]; 2],
    pub skeleton: Skeleton,
    pub skinning_bg: wgpu::BindGroup,
    /// Kept alive for bind group ownership.
    _morph_ranges_buffer: wgpu::Buffer,
    _morph_deltas_buffer: wgpu::Buffer,
}

/// Build CSR sparse BlendShape tables `(morph_ranges, morph_deltas)` for `vertex_count` vertices.
///
/// Fails closed if `blend_shapes.len() > MAX_AVATAR_MORPH_TARGETS` or if total retained deltas
/// exceed [`MAX_GPU_MORPH_DELTAS`]. Always returns at least 1 dummy entry per buffer so wgpu
/// storage bindings are never zero-sized.
pub fn build_sparse_morph_buffers(
    vertex_count: usize,
    blend_shapes: &[BlendShapeTarget],
) -> Result<(Vec<[u32; 2]>, Vec<GpuMorphDelta>)> {
    if blend_shapes.len() > MAX_AVATAR_MORPH_TARGETS {
        bail!(
            "skinned mesh morph target count {} exceeds max {MAX_AVATAR_MORPH_TARGETS}",
            blend_shapes.len()
        );
    }
    if vertex_count == 0 {
        return Ok((
            vec![[0, 0]],
            vec![GpuMorphDelta {
                pos_delta: [0.0; 3],
                target_idx: 0,
                normal_delta: [0.0; 3],
                _pad: 0,
            }],
        ));
    }

    let mut counts = vec![0u32; vertex_count];
    let mut total_deltas = 0usize;
    for target in blend_shapes {
        for d in &target.deltas {
            let v = d.vertex_index as usize;
            if v >= vertex_count {
                continue;
            }
            if !(d.position_delta.iter().all(|c| c.is_finite())
                && d.normal_delta.iter().all(|c| c.is_finite()))
            {
                continue;
            }
            total_deltas = total_deltas.saturating_add(1);
            if total_deltas > MAX_GPU_MORPH_DELTAS {
                bail!(
                    "skinned mesh sparse morph deltas {total_deltas} exceed max {MAX_GPU_MORPH_DELTAS}"
                );
            }
            counts[v] = counts[v].saturating_add(1);
        }
    }

    let mut ranges = vec![[0u32; 2]; vertex_count];
    let mut cursor = 0u32;
    for v in 0..vertex_count {
        ranges[v] = [cursor, counts[v]];
        cursor = cursor.saturating_add(counts[v]);
    }

    if total_deltas == 0 {
        return Ok((
            ranges,
            vec![GpuMorphDelta {
                pos_delta: [0.0; 3],
                target_idx: 0,
                normal_delta: [0.0; 3],
                _pad: 0,
            }],
        ));
    }

    let mut deltas = vec![
        GpuMorphDelta {
            pos_delta: [0.0; 3],
            target_idx: 0,
            normal_delta: [0.0; 3],
            _pad: 0,
        };
        total_deltas
    ];
    let mut write_heads: Vec<u32> = ranges.iter().map(|r| r[0]).collect();

    for (t_idx, target) in blend_shapes.iter().enumerate() {
        for d in &target.deltas {
            let v = d.vertex_index as usize;
            if v >= vertex_count {
                continue;
            }
            if !(d.position_delta.iter().all(|c| c.is_finite())
                && d.normal_delta.iter().all(|c| c.is_finite()))
            {
                continue;
            }
            let pos = write_heads[v] as usize;
            if pos < deltas.len() {
                deltas[pos] = GpuMorphDelta {
                    pos_delta: d.position_delta,
                    target_idx: t_idx as u32,
                    normal_delta: d.normal_delta,
                    _pad: 0,
                };
                write_heads[v] = write_heads[v].saturating_add(1);
            }
        }
    }

    Ok((ranges, deltas))
}

/// Upload a decoded [`CpuSkinnedMesh`] onto the GPU, failing closed when joint / morph / vertex
/// budgets are exceeded or geometry is empty.
// 未結線 (s-1150): s-1151 アバターランタイムおよび headless_gpu_tests からの GPU アップロード入口
#[allow(clippy::too_many_arguments, dead_code)]
pub fn upload_gpu_skinned_mesh(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    skinning_bgl: &wgpu::BindGroupLayout,
    palette_pool: &SkinnedPalettePool,
    material_bgl: &wgpu::BindGroupLayout,
    base_color_sampler: &wgpu::Sampler,
    material_pbs_buffer: &wgpu::Buffer,
    mesh: &CpuSkinnedMesh,
    next_glb_tex_id: &mut u64,
) -> Result<GpuSkinnedMesh> {
    if mesh.positions.is_empty() || mesh.indices.is_empty() {
        bail!("skinned mesh has empty geometry");
    }
    if mesh.skeleton.joints.len() > MAX_AVATAR_JOINTS {
        bail!(
            "skinned mesh joint count {} exceeds max {MAX_AVATAR_JOINTS}",
            mesh.skeleton.joints.len()
        );
    }

    let joint_count = mesh.skeleton.joints.len();
    let vertex_count = mesh.positions.len();
    let mut vertices = Vec::with_capacity(vertex_count);
    for (i, &position) in mesh.positions.iter().enumerate() {
        let normal = mesh
            .normals
            .get(i)
            .copied()
            .unwrap_or(crate::mesh::DEFAULT_NORMAL);
        let tangent = mesh
            .tangents
            .get(i)
            .copied()
            .unwrap_or(crate::mesh::DEFAULT_TANGENT);
        let uv0 = mesh.uv0.get(i).copied().unwrap_or([0.0, 0.0]);
        let raw_joints = mesh.joints.get(i).copied().unwrap_or([0; 4]);
        let raw_weights = mesh.weights.get(i).copied().unwrap_or([1.0, 0.0, 0.0, 0.0]);
        let (joints, weights) = sanitize_vertex_skin_weights(raw_joints, raw_weights, joint_count);
        vertices.push(SkinnedMeshVertex {
            position,
            normal,
            tangent,
            uv0,
            joints,
            weights,
        });
    }

    let (morph_ranges, morph_deltas) =
        build_sparse_morph_buffers(vertex_count, &mesh.blend_shapes)?;

    let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("skinned-mesh-vertices"),
        contents: bytemuck::cast_slice(&vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("skinned-mesh-indices"),
        contents: bytemuck::cast_slice(&mesh.indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    let morph_ranges_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("skinned-morph-ranges"),
        contents: bytemuck::cast_slice(&morph_ranges),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let morph_deltas_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("skinned-morph-deltas"),
        contents: bytemuck::cast_slice(&morph_deltas),
        usage: wgpu::BufferUsages::STORAGE,
    });

    let skinning_bg =
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("skinned-mesh-group3-bg"),
            layout: skinning_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &palette_pool.params_buffer,
                        offset: 0,
                        size: std::num::NonZeroU64::new(
                            std::mem::size_of::<SkinParamsUniform>() as u64
                        ),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: palette_pool.palette_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: morph_ranges_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: morph_deltas_buffer.as_entire_binding(),
                },
            ],
        });

    let mut uploaded_cache: Vec<(usize, wgpu::BindGroup, wgpu::TextureView, u64)> = Vec::new();
    let mut upload_tex = |img: Option<&std::sync::Arc<crate::mesh::CpuRgbaImage>>| {
        let Some(im) = img else {
            return (None, None, 0);
        };
        let key = std::sync::Arc::as_ptr(im) as usize;
        if let Some((_, bg, view, id)) = uploaded_cache.iter().find(|(k, _, _, _)| *k == key) {
            return (Some(bg.clone()), Some(view.clone()), *id);
        }
        match create_srgb_texture_and_bind_group(
            device,
            queue,
            material_bgl,
            base_color_sampler,
            material_pbs_buffer,
            im.width,
            im.height,
            &im.pixels,
            "skinned-mesh-base-color",
        ) {
            Some((bg, view)) => {
                let id = *next_glb_tex_id;
                *next_glb_tex_id = next_glb_tex_id.wrapping_add(1).max(1);
                uploaded_cache.push((key, bg.clone(), view.clone(), id));
                (Some(bg), Some(view), id)
            }
            None => (None, None, 0),
        }
    };

    let mut submeshes = Vec::new();
    let total_indices = mesh.indices.len();
    if !mesh.submeshes.is_empty() {
        submeshes.reserve(mesh.submeshes.len());
        for sub in &mesh.submeshes {
            if sub.index_count == 0 {
                continue;
            }
            let Some(end) = sub.index_offset.checked_add(sub.index_count) else {
                bail!(
                    "skinned submesh index range overflow: offset={}, count={}",
                    sub.index_offset,
                    sub.index_count
                );
            };
            if (end as usize) > total_indices {
                bail!(
                    "skinned submesh index range {}..{} exceeds index buffer length {total_indices}",
                    sub.index_offset,
                    end
                );
            }
            let (base_color_bg, base_color_view, base_color_tex_id) =
                upload_tex(sub.base_color.as_ref());
            submeshes.push(GpuSkinnedSubmesh {
                index_offset: sub.index_offset,
                index_count: sub.index_count,
                material_slot_index: sub.material_slot_index,
                first_person_mode: FirstPersonMode::Auto,
                base_color_bg,
                base_color_view,
                base_color_tex_id,
            });
        }
    } else {
        let (base_color_bg, base_color_view, base_color_tex_id) =
            upload_tex(mesh.base_color.as_ref());
        submeshes.push(GpuSkinnedSubmesh {
            index_offset: 0,
            index_count: mesh.indices.len() as u32,
            material_slot_index: 0,
            first_person_mode: FirstPersonMode::Auto,
            base_color_bg,
            base_color_view,
            base_color_tex_id,
        });
    }

    let head_joint_mask = compute_head_joint_mask(&mesh.skeleton);

    Ok(GpuSkinnedMesh {
        vertex_buffer,
        index_buffer,
        index_count: mesh.indices.len() as u32,
        vertex_count: vertex_count as u32,
        joint_count: joint_count as u32,
        morph_target_count: mesh.blend_shapes.len() as u32,
        radius: mesh.radius.max(1e-3),
        submeshes,
        head_joint_mask,
        skeleton: mesh.skeleton.clone(),
        skinning_bg,
        _morph_ranges_buffer: morph_ranges_buffer,
        _morph_deltas_buffer: morph_deltas_buffer,
    })
}
