//! Bounded GPU bone palette + `SkinParamsUniform` staging pool (s-1150).
//!
//! Guarantees:
//! - Pre-allocates fixed SoA CPU staging arrays for up to [`MAX_SKINNED_AVATARS`] avatars ×
//!   [`MAX_AVATAR_JOINTS`] 4×4 matrices (zero steady-frame heap allocations).
//! - Uploads active palette matrices and `SkinParamsUniform` slots via single zero-copy
//!   `queue.write_buffer` calls using `bytemuck::cast_slice`.
//! - Fails closed (returns `None`) when all slots are occupied; immediately recycles slots on
//!   [`SkinnedPalettePool::release_avatar`] and [`SkinnedPalettePool::clear`] without leaks.

use std::collections::HashMap;

use alchemy_client_core::avatar_import::MAX_AVATAR_JOINTS;
use glam::Mat4;

use super::super::uniform_pool::align_uniform_stride;
use super::params::{SkinParamsUniform, MAX_SKINNED_AVATARS};

/// Slot handle owned by one active skinned avatar in [`SkinnedPalettePool`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SkinnedPaletteSlot {
    /// Slot index in `0..max_avatars`.
    pub slot_index: usize,
    /// First matrix index in `bone_palette` (`slot_index * MAX_AVATAR_JOINTS`).
    pub joint_base: u32,
    /// Dynamic uniform byte offset in `skin_params_buffer` for unmasked submeshes (`Both` / `FirstPersonOnly` / 3P / Remote).
    pub params_offset: u32,
    /// Dynamic uniform byte offset in `skin_params_buffer` for head-masked submeshes (`Auto` in local 1P).
    pub params_offset_masked: u32,
}

/// CPU-only slot allocator and contiguous SoA bone palette / uniform staging buffer.
///
/// Separated from `wgpu::Buffer` so unit tests can exhaustively verify cap enforcement,
/// zero-allocation steady-state updates, and leak-free slot recycling without a GPU device.
pub struct SkinnedPaletteCpuPool {
    max_avatars: usize,
    params_stride: u32,
    entity_to_slot: HashMap<u32, usize>,
    free_slots: Vec<usize>,
    /// Contiguous `max_avatars * MAX_AVATAR_JOINTS` bone matrices (`[f32; 16]`).
    palette_staging: Vec<[f32; 16]>,
    /// Contiguous aligned `SkinParamsUniform` bytes (`max_avatars * params_stride`).
    params_staging: Vec<u8>,
    dirty: bool,
}

impl SkinnedPaletteCpuPool {
    /// Create a pre-allocated CPU staging pool for up to `max_avatars` (clamped to `1..=MAX_SKINNED_AVATARS`).
    #[must_use]
    pub fn new(max_avatars: usize, min_uniform_alignment: usize) -> Self {
        let cap = max_avatars.clamp(1, MAX_SKINNED_AVATARS);
        let params_stride = align_uniform_stride(
            std::mem::size_of::<SkinParamsUniform>(),
            min_uniform_alignment,
        );
        let identity = Mat4::IDENTITY.to_cols_array();
        let palette_staging = vec![identity; cap * MAX_AVATAR_JOINTS];
        // Two aligned SkinParamsUniform sub-slots per avatar (unmasked + head-masked).
        let params_staging = vec![0u8; cap * 2 * (params_stride as usize)];
        let free_slots = (0..cap).rev().collect();
        Self {
            max_avatars: cap,
            params_stride,
            entity_to_slot: HashMap::with_capacity(cap),
            free_slots,
            palette_staging,
            params_staging,
            dirty: true,
        }
    }

    /// Acquire or return the existing palette slot for `entity_id`.
    ///
    /// Returns `None` fail-closed if the pool is at capacity.
    pub fn acquire_slot(&mut self, entity_id: u32) -> Option<SkinnedPaletteSlot> {
        if let Some(&slot_index) = self.entity_to_slot.get(&entity_id) {
            return Some(self.slot_handle(slot_index));
        }
        let slot_index = self.free_slots.pop()?;
        self.entity_to_slot.insert(entity_id, slot_index);
        self.reset_slot_to_identity(slot_index);
        Some(self.slot_handle(slot_index))
    }

    /// Lookup an existing slot without allocating.
    #[cfg(test)]
    #[inline]
    #[must_use]
    pub fn slot_for(&self, entity_id: u32) -> Option<SkinnedPaletteSlot> {
        self.entity_to_slot
            .get(&entity_id)
            .copied()
            .map(|idx| self.slot_handle(idx))
    }

    /// Mutable slice of `MAX_AVATAR_JOINTS` bone matrices for `slot`.
    #[inline]
    pub fn palette_slice_mut(&mut self, slot: SkinnedPaletteSlot) -> &mut [[f32; 16]] {
        self.dirty = true;
        let start = slot.slot_index * MAX_AVATAR_JOINTS;
        &mut self.palette_staging[start..start + MAX_AVATAR_JOINTS]
    }

    /// Write one avatar's unmasked [`SkinParamsUniform`] into its aligned dynamic-offset sub-slot.
    #[inline]
    pub fn write_params(&mut self, slot: SkinnedPaletteSlot, params: &SkinParamsUniform) {
        self.write_params_at_offset(slot.params_offset as usize, params);
    }

    /// Write one avatar's head-masked [`SkinParamsUniform`] into its aligned dynamic-offset sub-slot.
    #[inline]
    pub fn write_params_masked(&mut self, slot: SkinnedPaletteSlot, params: &SkinParamsUniform) {
        self.write_params_at_offset(slot.params_offset_masked as usize, params);
    }

    #[inline]
    fn write_params_at_offset(&mut self, offset: usize, params: &SkinParamsUniform) {
        self.dirty = true;
        let bytes = bytemuck::bytes_of(params);
        if offset + bytes.len() <= self.params_staging.len() {
            self.params_staging[offset..offset + bytes.len()].copy_from_slice(bytes);
        }
    }

    /// Release `entity_id`'s slot immediately and reset its staging slice to identity.
    pub fn release_avatar(&mut self, entity_id: u32) -> bool {
        let Some(slot_index) = self.entity_to_slot.remove(&entity_id) else {
            return false;
        };
        self.reset_slot_to_identity(slot_index);
        self.free_slots.push(slot_index);
        true
    }

    /// Release all slots immediately (room Leave / disconnect / endpoint switch).
    pub fn clear(&mut self) {
        self.entity_to_slot.clear();
        self.free_slots.clear();
        for idx in (0..self.max_avatars).rev() {
            self.free_slots.push(idx);
        }
        let identity = Mat4::IDENTITY.to_cols_array();
        self.palette_staging.fill(identity);
        self.params_staging.fill(0);
        self.dirty = true;
    }

    #[cfg(test)]
    #[inline]
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.entity_to_slot.len()
    }

    #[cfg(test)]
    #[inline]
    #[must_use]
    pub fn free_count(&self) -> usize {
        self.free_slots.len()
    }

    #[cfg(test)]
    #[inline]
    #[must_use]
    pub fn max_avatars(&self) -> usize {
        self.max_avatars
    }

    #[inline]
    #[must_use]
    pub fn palette_bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.palette_staging)
    }

    #[inline]
    #[must_use]
    pub fn params_bytes(&self) -> &[u8] {
        &self.params_staging
    }

    #[inline]
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    #[inline]
    pub fn mark_clean(&mut self) {
        self.dirty = false;
    }

    fn slot_handle(&self, slot_index: usize) -> SkinnedPaletteSlot {
        let base_subslot = (slot_index as u32) * 2;
        SkinnedPaletteSlot {
            slot_index,
            joint_base: (slot_index * MAX_AVATAR_JOINTS) as u32,
            params_offset: base_subslot * self.params_stride,
            params_offset_masked: (base_subslot + 1) * self.params_stride,
        }
    }

    fn reset_slot_to_identity(&mut self, slot_index: usize) {
        let start = slot_index * MAX_AVATAR_JOINTS;
        let identity = Mat4::IDENTITY.to_cols_array();
        self.palette_staging[start..start + MAX_AVATAR_JOINTS].fill(identity);
        let p_start = slot_index * 2 * (self.params_stride as usize);
        let p_end = p_start + 2 * (self.params_stride as usize);
        if p_end <= self.params_staging.len() {
            self.params_staging[p_start..p_end].fill(0);
        }
        self.dirty = true;
    }
}

/// GPU-backed bone palette storage buffer + dynamic-offset `SkinParamsUniform` buffer pool (s-1150).
pub struct SkinnedPalettePool {
    pub(crate) cpu: SkinnedPaletteCpuPool,
    pub(crate) palette_buffer: wgpu::Buffer,
    pub(crate) params_buffer: wgpu::Buffer,
}

impl SkinnedPalettePool {
    /// Allocate fixed GPU buffers for up to [`MAX_SKINNED_AVATARS`] avatars.
    #[must_use]
    pub fn new(device: &wgpu::Device) -> Self {
        let min_align = device.limits().min_uniform_buffer_offset_alignment.max(256) as usize;
        let cpu = SkinnedPaletteCpuPool::new(MAX_SKINNED_AVATARS, min_align);

        let palette_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("skinned-bone-palette-pool"),
            size: cpu.palette_bytes().len() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("skinned-params-uniform-pool"),
            size: cpu.params_bytes().len() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            cpu,
            palette_buffer,
            params_buffer,
        }
    }

    /// Flush dirty bone palette + `SkinParamsUniform` staging buffers to GPU in two single writes.
    pub fn upload_if_dirty(&mut self, queue: &wgpu::Queue) {
        if !self.cpu.is_dirty() {
            return;
        }
        queue.write_buffer(&self.palette_buffer, 0, self.cpu.palette_bytes());
        queue.write_buffer(&self.params_buffer, 0, self.cpu.params_bytes());
        self.cpu.mark_clean();
    }

    /// Release one avatar's palette slot immediately.
    // 未結線 (s-1150): 単体アバター退室・切替時のパレット即時解放は s-1151 ランタイム結線で使用
    #[allow(dead_code)]
    pub fn release_avatar(&mut self, entity_id: u32) -> bool {
        self.cpu.release_avatar(entity_id)
    }

    /// Clear all palette slots immediately (room Leave / disconnect / endpoint switch).
    pub fn clear(&mut self) {
        self.cpu.clear();
    }
}
