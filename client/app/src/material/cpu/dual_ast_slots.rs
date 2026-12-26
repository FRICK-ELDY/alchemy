//! Generational `SlotPool` storage for Dual-AST CPU shader / material entries (s-1093).
//!
//! # Guarantees
//! - `DualAstShaderEntry` / `DualAstMaterialInstance` live in [`alchemy_pool::SlotPool`]s.
//!   `ComponentId` maps store generation handles, never owned copies of the heap buffers.
//! - Rebuild, delete, shader re-extract, and room-switch recycle bump 24-bit generations so
//!   stale handles fail closed (`None`).
//! - [`SlotPool::remove_recycle`] clears `wgsl` / `default_uniform_bytes` / `uniform_bytes`
//!   while retaining capacity; [`SlotPool::alloc_reused`] writes into those buffers in place.
//! - Pool OOM or capacity exhaustion fails closed: the material is not registered and callers
//!   keep the existing PBS / 1×1 fallback path. If a shader slot was inserted in the same
//!   `register` call and the material alloc then fails, that shader slot is recycled too.
//!
//! # Non-guarantees
//! - GPU bind-group / PSO caches (`scene/gpu/dual_ast_pipeline.rs`, `async_pso`).
//! - Immutable `wgpu` handle caches (`ToonBindGroupCacheIndex`, `TextureCacheIndex`).

#![forbid(unsafe_code)]

use alchemy_pool::{SlotHandle, SlotPool};
use alchemy_shared_sim::{MaterialDynamicParams, SceneStore};

use super::super::dual_ast::{
    fill_material_slot, fill_shader_slot, DualAstMaterialInstance, DualAstShaderEntry,
};

/// CPU Dual-AST slots keyed by `ComponentId` through generational handles.
pub(super) struct DualAstCpuSlots {
    shaders: SlotPool<DualAstShaderEntry>,
    materials: SlotPool<DualAstMaterialInstance>,
    shader_ids: std::collections::HashMap<u64, SlotHandle>,
    material_ids: std::collections::HashMap<u64, SlotHandle>,
}

impl Default for DualAstCpuSlots {
    fn default() -> Self {
        Self::new()
    }
}

impl DualAstCpuSlots {
    pub(super) fn new() -> Self {
        Self {
            shaders: SlotPool::new(),
            materials: SlotPool::new(),
            shader_ids: std::collections::HashMap::new(),
            material_ids: std::collections::HashMap::new(),
        }
    }

    /// Recycle every live Dual-AST slot, bumping generations and retaining buffer capacity.
    pub(super) fn recycle_all(&mut self) {
        for (_, handle) in self.shader_ids.drain() {
            let _ = self
                .shaders
                .remove_recycle(handle, DualAstShaderEntry::recycle_reset);
        }
        for (_, handle) in self.material_ids.drain() {
            let _ = self
                .materials
                .remove_recycle(handle, DualAstMaterialInstance::recycle_reset);
        }
    }

    pub(super) fn shader(&self, shader_root_cid: u64) -> Option<&DualAstShaderEntry> {
        let handle = *self.shader_ids.get(&shader_root_cid)?;
        self.shaders.get(handle)
    }

    pub(super) fn material(&self, mat_cid: u64) -> Option<&DualAstMaterialInstance> {
        let handle = *self.material_ids.get(&mat_cid)?;
        self.materials.get(handle)
    }

    pub(super) fn contains_shader(&self, shader_root_cid: u64) -> bool {
        self.shader(shader_root_cid).is_some()
    }

    pub(super) fn contains_material(&self, mat_cid: u64) -> bool {
        self.material(mat_cid).is_some()
    }

    #[cfg(test)]
    pub(super) fn shader_count(&self) -> usize {
        self.shader_ids.len()
    }

    pub(super) fn shader_map(&self) -> DualAstShaderMap<'_> {
        DualAstShaderMap { slots: self }
    }

    pub(super) fn material_map(&self) -> DualAstMaterialMap<'_> {
        DualAstMaterialMap { slots: self }
    }

    /// Extract + register a Dual-AST material. Fail-closed on extract error or pool OOM.
    pub(super) fn register(
        &mut self,
        scene: &SceneStore,
        mat_cid: u64,
        shader_root_cid: u64,
        overrides: &MaterialDynamicParams,
    ) -> bool {
        let shader_already_live = self.contains_shader(shader_root_cid);
        if !shader_already_live {
            let mut filled = false;
            let Some(handle) = self
                .shaders
                .alloc_reused(DualAstShaderEntry::empty_slot, |slot| {
                    filled = fill_shader_slot(scene, shader_root_cid, slot);
                })
            else {
                return false;
            };
            if !filled {
                let _ = self
                    .shaders
                    .remove_recycle(handle, DualAstShaderEntry::recycle_reset);
                return false;
            }
            self.shader_ids.insert(shader_root_cid, handle);
        }
        if self.contains_material(mat_cid) {
            return self.contains_shader(shader_root_cid);
        }
        let Some(&shader_handle) = self.shader_ids.get(&shader_root_cid) else {
            return false;
        };
        let Some(mat_handle) = self
            .materials
            .alloc_reused(DualAstMaterialInstance::empty_slot, |_| {})
        else {
            if !shader_already_live {
                self.recycle_shader(shader_root_cid);
            }
            return false;
        };
        let filled = match (
            self.shaders.get(shader_handle),
            self.materials.get_mut(mat_handle),
        ) {
            (Some(entry), Some(slot)) => {
                fill_material_slot(scene, shader_root_cid, entry, overrides, slot);
                true
            }
            _ => false,
        };
        if !filled {
            let _ = self
                .materials
                .remove_recycle(mat_handle, DualAstMaterialInstance::recycle_reset);
            if !shader_already_live {
                self.recycle_shader(shader_root_cid);
            }
            return false;
        }
        self.material_ids.insert(mat_cid, mat_handle);
        true
    }

    fn recycle_shader(&mut self, shader_root_cid: u64) {
        if let Some(handle) = self.shader_ids.remove(&shader_root_cid) {
            let _ = self
                .shaders
                .remove_recycle(handle, DualAstShaderEntry::recycle_reset);
        }
    }

    #[cfg(test)]
    pub(super) fn shader_handle(&self, shader_root_cid: u64) -> Option<SlotHandle> {
        self.shader_ids.get(&shader_root_cid).copied()
    }

    #[cfg(test)]
    pub(super) fn material_handle(&self, mat_cid: u64) -> Option<SlotHandle> {
        self.material_ids.get(&mat_cid).copied()
    }

    #[cfg(test)]
    pub(super) fn shader_by_handle(&self, handle: SlotHandle) -> Option<&DualAstShaderEntry> {
        self.shaders.get(handle)
    }

    #[cfg(test)]
    pub(super) fn material_by_handle(
        &self,
        handle: SlotHandle,
    ) -> Option<&DualAstMaterialInstance> {
        self.materials.get(handle)
    }

    #[cfg(test)]
    pub(super) fn shader_buffer_capacities(&self, shader_root_cid: u64) -> Option<(usize, usize)> {
        let entry = self.shader(shader_root_cid)?;
        Some((
            entry.wgsl.capacity(),
            entry.default_uniform_bytes.capacity(),
        ))
    }

    #[cfg(test)]
    pub(super) fn material_uniform_capacity(&self, mat_cid: u64) -> Option<usize> {
        Some(self.material(mat_cid)?.uniform_bytes.capacity())
    }
}

/// Read-only view of live Dual-AST shader entries keyed by `ShaderRoot` `ComponentId`.
#[derive(Clone, Copy)]
pub struct DualAstShaderMap<'a> {
    slots: &'a DualAstCpuSlots,
}

impl<'a> DualAstShaderMap<'a> {
    /// Look up a live shader entry. Missing or recycled ids return `None`.
    #[must_use]
    pub fn get(&self, shader_root_cid: &u64) -> Option<&'a DualAstShaderEntry> {
        self.slots.shader(*shader_root_cid)
    }

    /// True when `shader_root_cid` currently maps to a live generation handle.
    #[cfg(test)]
    #[must_use]
    pub fn contains_key(&self, shader_root_cid: &u64) -> bool {
        self.slots.contains_shader(*shader_root_cid)
    }

    /// Number of live Dual-AST shader entries.
    #[cfg(test)]
    #[must_use]
    pub fn len(&self) -> usize {
        self.slots.shader_count()
    }

    /// True when no Dual-AST shader is live.
    #[cfg(test)]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Iterate live shader entries. Recycled / stale handles are skipped fail-closed.
    pub fn values(self) -> DualAstShaderValues<'a> {
        DualAstShaderValues {
            ids: self.slots.shader_ids.values(),
            pool: &self.slots.shaders,
        }
    }
}

impl<'a> IntoIterator for DualAstShaderMap<'a> {
    type Item = (&'a u64, &'a DualAstShaderEntry);
    type IntoIter = DualAstShaderIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        DualAstShaderIter {
            ids: self.slots.shader_ids.iter(),
            pool: &self.slots.shaders,
        }
    }
}

/// Iterator over live `(ShaderRoot cid, DualAstShaderEntry)` pairs.
pub struct DualAstShaderIter<'a> {
    ids: std::collections::hash_map::Iter<'a, u64, SlotHandle>,
    pool: &'a SlotPool<DualAstShaderEntry>,
}

impl<'a> Iterator for DualAstShaderIter<'a> {
    type Item = (&'a u64, &'a DualAstShaderEntry);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let (cid, handle) = self.ids.next()?;
            if let Some(entry) = self.pool.get(*handle) {
                return Some((cid, entry));
            }
        }
    }
}

/// Iterator over live Dual-AST shader entries.
pub struct DualAstShaderValues<'a> {
    ids: std::collections::hash_map::Values<'a, u64, SlotHandle>,
    pool: &'a SlotPool<DualAstShaderEntry>,
}

impl<'a> Iterator for DualAstShaderValues<'a> {
    type Item = &'a DualAstShaderEntry;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let handle = self.ids.next()?;
            if let Some(entry) = self.pool.get(*handle) {
                return Some(entry);
            }
        }
    }
}

/// Read-only view of live Dual-AST material instances keyed by `Material` `ComponentId`.
#[derive(Clone, Copy)]
pub struct DualAstMaterialMap<'a> {
    slots: &'a DualAstCpuSlots,
}

impl<'a> DualAstMaterialMap<'a> {
    /// Look up a live material instance. Missing or recycled ids return `None`.
    #[must_use]
    pub fn get(&self, mat_cid: &u64) -> Option<&'a DualAstMaterialInstance> {
        self.slots.material(*mat_cid)
    }

    /// True when `mat_cid` currently maps to a live generation handle.
    #[must_use]
    pub fn contains_key(&self, mat_cid: &u64) -> bool {
        self.slots.contains_material(*mat_cid)
    }

    /// Number of live Dual-AST material instances.
    #[cfg(test)]
    #[must_use]
    pub fn len(&self) -> usize {
        self.slots.material_ids.len()
    }

    /// True when no Dual-AST material instance is live.
    #[cfg(test)]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<'a> IntoIterator for DualAstMaterialMap<'a> {
    type Item = (&'a u64, &'a DualAstMaterialInstance);
    type IntoIter = DualAstMaterialIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        DualAstMaterialIter {
            ids: self.slots.material_ids.iter(),
            pool: &self.slots.materials,
        }
    }
}

/// Iterator over live `(Material cid, DualAstMaterialInstance)` pairs.
pub struct DualAstMaterialIter<'a> {
    ids: std::collections::hash_map::Iter<'a, u64, SlotHandle>,
    pool: &'a SlotPool<DualAstMaterialInstance>,
}

impl<'a> Iterator for DualAstMaterialIter<'a> {
    type Item = (&'a u64, &'a DualAstMaterialInstance);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let (cid, handle) = self.ids.next()?;
            if let Some(instance) = self.pool.get(*handle) {
                return Some((cid, instance));
            }
        }
    }
}
