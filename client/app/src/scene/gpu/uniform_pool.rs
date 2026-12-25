//! Dynamic-offset draw uniform staging, GPU buffer pool, and reusable per-frame draw cache (S23).
//!
//! Guarantees: device-aligned dynamic uniform strides, auto-growing GPU buffer up to
//! `MAX_DRAW_UNIFORM_CAPACITY`, and zero per-frame scratch `Vec` reallocations after warmup.
//! Non-guarantees: slots beyond device `max_buffer_size` or `MAX_DRAW_UNIFORM_CAPACITY`.

use std::sync::Arc;

use crate::material::ToonPipelineVariant;
use crate::scene::{EntityPose, ProceduralDrawShape, Uniforms, MAX_DRAW_UNIFORM_CAPACITY};

use super::mirror::MirrorCandidate;
use super::primitives::PrimitiveMeshSlot;
use super::toon_bind_group_cache::ToonBindGroupKey;

/// Align `size` up to `alignment` (power of two, minimum 1).
#[inline]
pub(crate) fn align_uniform_stride(raw_size: usize, min_alignment: usize) -> u32 {
    let align = min_alignment.max(1);
    let rem = raw_size % align;
    let aligned = if rem == 0 {
        raw_size
    } else {
        raw_size + (align - rem)
    };
    aligned as u32
}

/// Pure CPU staging buffer for dynamic-offset [`Uniforms`] packing (testable without GPU; S23).
pub(crate) struct DrawUniformStaging {
    staging: Vec<u8>,
    stride: u32,
    slot_count: usize,
    pub(super) max_slots: usize,
}

impl DrawUniformStaging {
    #[cfg(test)]
    pub(crate) fn new(min_alignment: usize, initial_capacity: usize) -> Self {
        Self::with_max_slots(min_alignment, initial_capacity, MAX_DRAW_UNIFORM_CAPACITY)
    }

    pub(crate) fn with_max_slots(
        min_alignment: usize,
        initial_capacity: usize,
        max_slots: usize,
    ) -> Self {
        let stride = align_uniform_stride(std::mem::size_of::<Uniforms>(), min_alignment);
        let max_slots = max_slots.clamp(1, MAX_DRAW_UNIFORM_CAPACITY);
        let init = initial_capacity.min(max_slots);
        Self {
            staging: Vec::with_capacity(init.saturating_mul(stride as usize)),
            stride,
            slot_count: 0,
            max_slots,
        }
    }

    #[inline]
    pub(crate) fn begin_pass(&mut self) {
        self.staging.clear();
        self.slot_count = 0;
    }

    /// Append one [`Uniforms`] block and return its dynamic byte offset, or `None` if capped.
    #[inline]
    pub(crate) fn push(&mut self, uniforms: &Uniforms) -> Option<u32> {
        if self.slot_count >= self.max_slots {
            return None;
        }
        let slot_idx = self.slot_count;
        let offset = (slot_idx as u32).checked_mul(self.stride)?;
        let bytes = bytemuck::bytes_of(uniforms);
        self.staging.extend_from_slice(bytes);
        let pad = (self.stride as usize).saturating_sub(bytes.len());
        if pad > 0 {
            self.staging.resize(self.staging.len() + pad, 0);
        }
        self.slot_count += 1;
        Some(offset)
    }

    #[inline]
    pub(crate) fn slot_count(&self) -> usize {
        self.slot_count
    }

    #[inline]
    pub(crate) fn stride(&self) -> u32 {
        self.stride
    }

    #[inline]
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.staging
    }

    #[inline]
    #[cfg(test)]
    pub(crate) fn byte_capacity(&self) -> usize {
        self.staging.capacity()
    }
}

/// Single dynamic-offset uniform buffer + bind group shared across all draws in a pass (S23).
pub(super) struct DrawUniformPool {
    buffer: wgpu::Buffer,
    pub(super) bind_group: wgpu::BindGroup,
    staging: DrawUniformStaging,
    capacity: usize,
}

impl DrawUniformPool {
    pub(super) fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        epoch_out: &wgpu::Buffer,
        initial_capacity: usize,
    ) -> Self {
        let limits = device.limits();
        let min_align = limits.min_uniform_buffer_offset_alignment.max(256) as usize;
        let stride = align_uniform_stride(std::mem::size_of::<Uniforms>(), min_align);
        let max_by_device = (limits.max_buffer_size / u64::from(stride))
            .min(MAX_DRAW_UNIFORM_CAPACITY as u64) as usize;
        let max_slots = max_by_device.max(1);
        let cap = initial_capacity.clamp(1, max_slots);
        let staging = DrawUniformStaging::with_max_slots(min_align, cap, max_slots);
        let buffer = Self::create_buffer(device, cap, staging.stride());
        let bind_group =
            make_draw_bind_group(device, layout, &buffer, epoch_out, "draw-uniforms-pool-bg");
        Self {
            buffer,
            bind_group,
            staging,
            capacity: cap,
        }
    }

    fn create_buffer(device: &wgpu::Device, capacity: usize, stride: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("draw-uniforms-pool"),
            size: (capacity as u64) * u64::from(stride),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub(super) fn rebuild_bind_group(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        epoch_out: &wgpu::Buffer,
    ) {
        self.bind_group = make_draw_bind_group(
            device,
            layout,
            &self.buffer,
            epoch_out,
            "draw-uniforms-pool-bg",
        );
    }

    #[inline]
    pub(super) fn begin_pass(&mut self) {
        self.staging.begin_pass();
    }

    #[inline]
    pub(super) fn push(&mut self, uniforms: &Uniforms) -> Option<u32> {
        self.staging.push(uniforms)
    }

    pub(super) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        epoch_out: &wgpu::Buffer,
    ) {
        let needed = self.staging.slot_count();
        if needed == 0 {
            return;
        }
        if needed > self.capacity {
            let new_cap = needed.next_power_of_two().min(self.staging.max_slots);
            self.buffer = Self::create_buffer(device, new_cap, self.staging.stride());
            self.capacity = new_cap;
            self.rebuild_bind_group(device, layout, epoch_out);
        }
        queue.write_buffer(&self.buffer, 0, self.staging.bytes());
    }
}

pub(super) struct PreparedMeshDraw {
    pub(super) pose_idx: usize,
    /// Index into `GpuWorldMesh::submeshes` when drawing a real GLB submesh; `None` for proxy box (s-1103).
    pub(super) submesh_idx: Option<usize>,
    pub(super) uniform_offset: u32,
    pub(super) entity_is_toon: bool,
    pub(super) mat_offset: u32,
    pub(super) toon_bg_key: Option<ToonBindGroupKey>,
    pub(super) toon_variant: ToonPipelineVariant,
    pub(super) dual_ast: Option<(crate::material::WgslHash, u64)>,
    pub(super) draw_outline: bool,
    pub(super) use_proxy_box: bool,
}

pub(super) struct PreparedDualAstBoxDraw {
    pub(super) uniform_offset: u32,
    pub(super) wgsl_hash: crate::material::WgslHash,
    pub(super) material_cid: u64,
    pub(super) presence_mode: f32,
    pub(super) mesh_slot: PrimitiveMeshSlot,
}

pub(super) struct PreparedToonBoxDraw {
    pub(super) uniform_offset: u32,
    pub(super) mat_offset: u32,
    pub(super) toon_bg_key: Option<ToonBindGroupKey>,
    pub(super) toon_variant: ToonPipelineVariant,
    pub(super) draw_outline: bool,
    pub(super) mesh_slot: PrimitiveMeshSlot,
}

/// Prepared opaque / cutout skinned avatar submesh draw (s-1150).
pub(super) struct PreparedSkinnedDraw {
    pub(super) entity_id: u32,
    pub(super) submesh_idx: usize,
    pub(super) uniform_offset: u32,
    pub(super) params_offset: u32,
    pub(super) entity_is_toon: bool,
    pub(super) mat_offset: u32,
    pub(super) toon_bg_key: Option<ToonBindGroupKey>,
    pub(super) toon_variant: ToonPipelineVariant,
    pub(super) draw_outline: bool,
}

/// Geometry source for a Transparent-pass Toon draw (s-1046 / s-1103 / s-1150).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TransparentDrawGeometry {
    WorldMesh {
        pose_idx: usize,
        submesh_idx: Option<usize>,
        use_proxy_box: bool,
    },
    StaticMesh {
        pose_idx: usize,
        submesh_idx: Option<usize>,
        use_proxy_box: bool,
    },
    Primitive(PrimitiveMeshSlot),
    SkinnedAvatar {
        entity_id: u32,
        submesh_idx: usize,
        params_offset: u32,
    },
}

/// Transparent-pass Toon draw sorted back-to-front by squared camera distance (s-1046).
pub(super) struct PreparedTransparentDraw {
    pub(super) dist_sq: f32,
    pub(super) uniform_offset: u32,
    pub(super) mat_offset: u32,
    pub(super) toon_bg_key: Option<ToonBindGroupKey>,
    pub(super) toon_variant: ToonPipelineVariant,
    pub(super) draw_outline: bool,
    pub(super) geometry: TransparentDrawGeometry,
}

#[derive(Default)]
pub(super) struct DrawFrameCache {
    pub(super) mesh_poses: Vec<(u32, String, EntityPose)>,
    pub(super) static_mesh_poses: Vec<(u32, Arc<str>, EntityPose)>,
    pub(super) box_poses: Vec<(u32, EntityPose, ProceduralDrawShape)>,
    pub(super) remote_poses: Vec<(u32, EntityPose)>,
    pub(super) mesh_draws: Vec<PreparedMeshDraw>,
    pub(super) static_mesh_draws: Vec<PreparedMeshDraw>,
    pub(super) pbs_box_draws: Vec<(u32, u32, f32, PrimitiveMeshSlot)>,
    pub(super) dual_ast_box_draws: Vec<PreparedDualAstBoxDraw>,
    pub(super) toon_box_draws: Vec<PreparedToonBoxDraw>,
    pub(super) transparent_draws: Vec<PreparedTransparentDraw>,
    pub(super) remote_draws: Vec<u32>,
    /// Reusable world-space secondary-bone segments populated once per frame in `sync_epoch_gpu` (s-1111).
    pub(super) avatar_bone_segments: Vec<crate::scene::avatar_rig::AvatarBoneSegment>,
    /// Dynamic uniform offsets for secondary-bone chain draws (s-1111).
    pub(super) avatar_rig_draws: Vec<u32>,
    /// Reusable entity ID scratch list for zero-allocation skinned avatar iteration (s-1150).
    pub(super) skinned_avatar_ids: Vec<u32>,
    /// Prepared opaque / cutout skinned avatar submesh draws (s-1150).
    pub(super) skinned_draws: Vec<PreparedSkinnedDraw>,
    /// Reusable planar mirror candidates populated once per frame in `refresh_draw_pose_cache`.
    pub(super) mirror_candidates: Vec<MirrorCandidate>,
    /// Dynamic uniform offset of the single active planar mirror quad in the main pass, if any.
    pub(super) active_mirror_draw: Option<u32>,
}

fn make_draw_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    epoch_out: &wgpu::Buffer,
    label: &str,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: uniform,
                    offset: 0,
                    size: std::num::NonZeroU64::new(std::mem::size_of::<Uniforms>() as u64),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: epoch_out.as_entire_binding(),
            },
        ],
    })
}

/// True when an Outline draw call must be issued for a Toon entity (s-1046).
///
/// Skips the outline draw call completely when `outline_width <= 0.0` (or non-finite)
/// AND co-editing presence is inactive (`presence_mode <= 0.5`).
#[inline]
#[must_use]
pub(crate) fn should_draw_toon_outline(outline_width: f32, presence_mode: f32) -> bool {
    (outline_width.is_finite() && outline_width > 0.0)
        || (presence_mode.is_finite() && presence_mode > 0.5)
}

/// Sort transparent draws in descending camera squared distance (back-to-front · s-1046).
///
/// Non-finite distances fail closed to `-1.0` so ordering remains total and panic-free.
pub(crate) fn sort_back_to_front_by_dist_sq<T>(items: &mut [T], dist_sq: impl Fn(&T) -> f32) {
    items.sort_by(|a, b| {
        let da = dist_sq(a);
        let db = dist_sq(b);
        let fa = if da.is_finite() { da } else { -1.0 };
        let fb = if db.is_finite() { db } else { -1.0 };
        fb.total_cmp(&fa)
    });
}
