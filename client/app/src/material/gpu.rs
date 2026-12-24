//! GPU dynamic-offset uniform table for per-entity PBS & Toon materials (S18 / S24 / s-1040).
//!
//! # Guarantees
//! - Per-entity GPU parameters are uploaded in batched `write_buffer` calls only when
//!   [`MaterialTableCpu::sync_from_scene_with_overrides`] reports a change (no PSO rebuild).
//! - Slot 0 of both PBS and Toon dynamic buffers is seeded with sanitized defaults at creation.
//!
//! # Non-guarantees
//! - Does not manage texture atlases or glTF metallic-roughness texture sampling.
//! - `MaterialToonGpu` remains a thin helper; production draw path uses [`MaterialTableGpu`].

use alchemy_client_core::material::{MaterialPbsUniform, MaterialToonUniform};

use super::{EntityMaterialSlot, MaterialTableCpu, MAX_MATERIAL_SLOTS};

/// GPU uniform buffer holding `MaterialToonUniform` (updated without PSO rebuild).
pub struct MaterialToonGpu {
    pub buffer: wgpu::Buffer,
}

// 未結線 (s-1040): 本番描画パスは MaterialTableGpu を使用
#[allow(dead_code)]
impl MaterialToonGpu {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, initial: MaterialToonUniform) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("material-toon-uniform"),
            size: std::mem::size_of::<MaterialToonUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let gpu = Self { buffer };
        gpu.upload(queue, initial);
        gpu
    }

    /// Upload sanitized Toon parameters to the GPU without rebuilding any pipeline.
    // 未結線 (s-1040): 本番描画パスは MaterialTableGpu を使用
    #[allow(dead_code)]
    pub fn upload(&self, queue: &wgpu::Queue, params: MaterialToonUniform) {
        let sanitized = params.sanitized();
        queue.write_buffer(&self.buffer, 0, bytemuck::bytes_of(&sanitized));
    }
}

/// GPU dynamic-offset uniform table for per-entity PBS & Toon materials (S18).
pub struct MaterialTableGpu {
    pub pbs_buffer: wgpu::Buffer,
    pub toon_buffer: wgpu::Buffer,
    stride: u32,
    staging_bytes: Vec<u8>,
    pub cpu: MaterialTableCpu,
}

impl MaterialTableGpu {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let align = device.limits().min_uniform_buffer_offset_alignment.max(256);
        let max_size = std::mem::size_of::<MaterialPbsUniform>()
            .max(std::mem::size_of::<MaterialToonUniform>()) as u32;
        let stride = max_size.div_ceil(align) * align;
        let total_bytes = (MAX_MATERIAL_SLOTS as u64) * (stride as u64);

        let pbs_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("material-pbs-dynamic-table"),
            size: total_bytes,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let toon_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("material-toon-dynamic-table"),
            size: total_bytes,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let table = Self {
            pbs_buffer,
            toon_buffer,
            stride,
            staging_bytes: Vec::new(),
            cpu: MaterialTableCpu::default(),
        };
        // Seed slot 0 defaults immediately.
        let pbs0 = MaterialPbsUniform::default().sanitized();
        let toon0 = MaterialToonUniform::default().sanitized();
        queue.write_buffer(&table.pbs_buffer, 0, bytemuck::bytes_of(&pbs0));
        queue.write_buffer(&table.toon_buffer, 0, bytemuck::bytes_of(&toon0));
        table
    }

    /// Sync from `scene` (+ optional overlays) and upload in batched `write_buffer` calls
    /// only when dirty (S18).
    // 公開API (s-1040): 本番は upload_if_dirty_with_overrides を使用
    #[allow(dead_code)]
    pub fn upload_if_dirty(
        &mut self,
        queue: &wgpu::Queue,
        scene: &alchemy_shared_sim::SceneStore,
        pending: Option<&alchemy_client_core::pending_edits::PendingEditOverlay>,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
    ) -> bool {
        self.upload_if_dirty_with_overrides(queue, scene, pending, draft, None)
    }

    /// Sync from `scene` (+ optional overlays + Dual-AST Ring 2 volatile emissive overrides)
    /// and upload in batched `write_buffer` calls only when dirty (S18/S24).
    pub fn upload_if_dirty_with_overrides(
        &mut self,
        queue: &wgpu::Queue,
        scene: &alchemy_shared_sim::SceneStore,
        pending: Option<&alchemy_client_core::pending_edits::PendingEditOverlay>,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
        emissive_overrides: Option<(u64, &std::collections::HashMap<u64, [f32; 3]>)>,
    ) -> bool {
        if !self
            .cpu
            .sync_from_scene_with_overrides(scene, pending, draft, emissive_overrides)
        {
            return false;
        }
        let stride = self.stride as usize;
        let pbs_slots = self.cpu.pbs_slots();
        if pbs_slots.len() > 1 {
            let count = pbs_slots.len() - 1;
            self.staging_bytes.clear();
            self.staging_bytes.resize(count * stride, 0);
            for (idx, pbs) in pbs_slots[1..].iter().enumerate() {
                let bytes = bytemuck::bytes_of(pbs);
                let dst = idx * stride;
                self.staging_bytes[dst..dst + bytes.len()].copy_from_slice(bytes);
            }
            queue.write_buffer(&self.pbs_buffer, stride as u64, &self.staging_bytes);
        }
        let toon_slots = self.cpu.toon_slots();
        if toon_slots.len() > 1 {
            let count = toon_slots.len() - 1;
            self.staging_bytes.clear();
            self.staging_bytes.resize(count * stride, 0);
            for (idx, toon) in toon_slots[1..].iter().enumerate() {
                let bytes = bytemuck::bytes_of(toon);
                let dst = idx * stride;
                self.staging_bytes[dst..dst + bytes.len()].copy_from_slice(bytes);
            }
            queue.write_buffer(&self.toon_buffer, stride as u64, &self.staging_bytes);
        }
        true
    }

    /// Return `(is_toon, dynamic_offset_bytes)` for `entity_id` (primary slot).
    #[inline]
    pub fn resolve_entity_offset(&self, entity_id: u32) -> (bool, u32) {
        match self.cpu.resolve_entity(entity_id) {
            EntityMaterialSlot::Pbs(slot) => (false, slot * self.stride),
            EntityMaterialSlot::Toon(slot) => (true, slot * self.stride),
        }
    }

    /// Return `(is_toon, dynamic_offset_bytes)` for `(entity_id, submesh_slot_idx)` (s-1103).
    #[inline]
    pub fn resolve_entity_slot_offset(&self, entity_id: u32, slot_idx: usize) -> (bool, u32) {
        match self.cpu.resolve_entity_slot(entity_id, slot_idx) {
            EntityMaterialSlot::Pbs(slot) => (false, slot * self.stride),
            EntityMaterialSlot::Toon(slot) => (true, slot * self.stride),
        }
    }
}
