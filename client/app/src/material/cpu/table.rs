//! `MaterialTableCpu` state definition and read-only per-entity / per-submesh-slot resolvers.

use alchemy_client_core::material::{MaterialPbsUniform, MaterialToonUniform};
use alchemy_protocol::MAX_MESH_MATERIAL_SLOTS;

use super::super::dual_ast::DualAstMaterialInstance;
use super::super::lil_toon::LilToonTextureSlots;
use super::super::sync_key::{MaterialSyncKey, ToonPipelineVariant};
use super::dual_ast_slots::{DualAstCpuSlots, DualAstMaterialMap, DualAstShaderMap};

/// Maximum per-entity material slots per shader kind (slot 0 = default material · S18).
pub const MAX_MATERIAL_SLOTS: usize = 256;

/// Resolved shader pipeline and uniform slot for a single entity or submesh slot (S18 / s-1103).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityMaterialSlot {
    /// Standard Cook-Torrance PBS pipeline (`slot` into `pbs_slots`).
    Pbs(u32),
    /// Toon (lilToon core) pipeline (`slot` into `toon_slots`).
    Toon(u32),
}

impl Default for EntityMaterialSlot {
    fn default() -> Self {
        Self::Pbs(0)
    }
}

/// Per-entity resolved submesh material slot table (s-1103).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct EntitySubmeshMaterials {
    /// Primary fallback slot (first valid entry in `MESH_RENDERER_MATERIALS`, legacy
    /// `MESH_RENDERER_MATERIAL`, or legacy direct-attached material).
    pub(super) primary: EntityMaterialSlot,
    /// Primary Dual-AST `Material` `ComponentId` when `primary` routes to Dual-AST.
    pub(super) primary_dual_ast: Option<u64>,
    /// Per-slot resolved GPU material slots (`0..slot_count`), `None` = fall back to `primary`.
    pub(super) slots: [Option<EntityMaterialSlot>; MAX_MESH_MATERIAL_SLOTS],
    /// Per-slot Dual-AST `Material` `ComponentId` (`0..slot_count`), `None` = non-DualAST or fallback.
    pub(super) dual_ast_slots: [Option<u64>; MAX_MESH_MATERIAL_SLOTS],
    /// Number of declared slots in `MESH_RENDERER_MATERIALS` (`0..=MAX_MESH_MATERIAL_SLOTS`).
    pub(super) slot_count: u8,
}

impl Default for EntitySubmeshMaterials {
    fn default() -> Self {
        Self {
            primary: EntityMaterialSlot::Pbs(0),
            primary_dual_ast: None,
            slots: [None; MAX_MESH_MATERIAL_SLOTS],
            dual_ast_slots: [None; MAX_MESH_MATERIAL_SLOTS],
            slot_count: 0,
        }
    }
}

impl EntitySubmeshMaterials {
    #[inline]
    pub(super) fn resolve_slot(&self, slot_idx: usize) -> EntityMaterialSlot {
        if slot_idx < self.slot_count as usize {
            if let Some(slot) = self.slots[slot_idx] {
                return slot;
            }
        }
        self.primary
    }

    #[inline]
    pub(super) fn resolve_dual_ast(&self, slot_idx: usize) -> Option<u64> {
        if slot_idx < self.slot_count as usize && self.slots[slot_idx].is_some() {
            return self.dual_ast_slots[slot_idx];
        }
        self.primary_dual_ast
    }
}

/// Scratch target entry collected during Pass 1 / Pass 2 before deterministic slot assignment.
#[derive(Clone, Copy, Debug)]
pub(super) struct EntityMaterialBinding {
    pub(super) primary: (u32, u64),
    pub(super) slots: [Option<(u32, u64)>; MAX_MESH_MATERIAL_SLOTS],
    pub(super) slot_count: u8,
}

/// CPU-side per-entity / per-submesh material table (PBS + Toon + Dual-AST · S18 / s-1040 / s-1046 / s-1103).
pub struct MaterialTableCpu {
    pub(super) last_key: Option<MaterialSyncKey>,
    pub(super) pbs_slots: Vec<MaterialPbsUniform>,
    pub(super) toon_slots: Vec<MaterialToonUniform>,
    pub(super) toon_texture_slots: Vec<LilToonTextureSlots>,
    pub(super) toon_pipeline_variants: Vec<ToonPipelineVariant>,
    pub(super) entity_slots: std::collections::HashMap<u32, EntitySubmeshMaterials>,
    pub(super) dual_ast: DualAstCpuSlots,
    /// Reusable scratch buffers to avoid allocations during drag-scrub rebuilds (S18 / s-1040 / s-1103).
    pub(super) scratch_bindings: std::collections::HashMap<u32, EntityMaterialBinding>,
    pub(super) scratch_renderer_seen: std::collections::HashSet<u32>,
    pub(super) scratch_owners: Vec<u32>,
    /// Deduplicates `(entity_id, mat_cid)` slot allocation within one sync pass.
    pub(super) scratch_resolved_cache:
        std::collections::HashMap<(u32, u64), (EntityMaterialSlot, Option<u64>)>,
    pub(super) rebuild_count: u64,
}

impl Default for MaterialTableCpu {
    fn default() -> Self {
        Self {
            last_key: None,
            pbs_slots: vec![MaterialPbsUniform::default()],
            toon_slots: vec![MaterialToonUniform::default()],
            toon_texture_slots: vec![LilToonTextureSlots::default()],
            toon_pipeline_variants: vec![ToonPipelineVariant::default()],
            entity_slots: std::collections::HashMap::new(),
            dual_ast: DualAstCpuSlots::new(),
            scratch_bindings: std::collections::HashMap::new(),
            scratch_renderer_seen: std::collections::HashSet::new(),
            scratch_owners: Vec::new(),
            scratch_resolved_cache: std::collections::HashMap::new(),
            rebuild_count: 0,
        }
    }
}

impl MaterialTableCpu {
    /// Resolve the primary material slot for `entity_id` (defaults to `Pbs(0)` when unassigned).
    #[inline]
    pub fn resolve_entity(&self, entity_id: u32) -> EntityMaterialSlot {
        self.entity_slots
            .get(&entity_id)
            .map_or(EntityMaterialSlot::Pbs(0), |entry| entry.primary)
    }

    /// Resolve the material slot for `(entity_id, submesh_slot_idx)` (defaults to primary or `Pbs(0)` · s-1103).
    #[inline]
    pub fn resolve_entity_slot(&self, entity_id: u32, slot_idx: usize) -> EntityMaterialSlot {
        self.entity_slots
            .get(&entity_id)
            .map_or(EntityMaterialSlot::Pbs(0), |entry| {
                entry.resolve_slot(slot_idx)
            })
    }

    #[inline]
    pub fn pbs_slots(&self) -> &[MaterialPbsUniform] {
        &self.pbs_slots
    }

    #[inline]
    pub fn toon_slots(&self) -> &[MaterialToonUniform] {
        &self.toon_slots
    }

    /// Resolve the lilToon texture slots for `entity_id` (primary slot · s-1044).
    #[inline]
    pub fn resolve_entity_toon_textures(&self, entity_id: u32) -> LilToonTextureSlots {
        self.toon_textures_for_slot(self.resolve_entity(entity_id))
    }

    /// Resolve the lilToon texture slots for `(entity_id, submesh_slot_idx)` (s-1103).
    #[inline]
    pub fn resolve_entity_slot_toon_textures(
        &self,
        entity_id: u32,
        slot_idx: usize,
    ) -> LilToonTextureSlots {
        self.toon_textures_for_slot(self.resolve_entity_slot(entity_id, slot_idx))
    }

    #[inline]
    fn toon_textures_for_slot(&self, resolved: EntityMaterialSlot) -> LilToonTextureSlots {
        match resolved {
            EntityMaterialSlot::Toon(slot) => self
                .toon_texture_slots
                .get(slot as usize)
                .copied()
                .unwrap_or_default(),
            EntityMaterialSlot::Pbs(_) => LilToonTextureSlots::default(),
        }
    }

    /// Resolve the `(RenderMode, CullMode)` pipeline variant for `entity_id` (primary slot · s-1046).
    #[inline]
    pub fn resolve_entity_toon_variant(&self, entity_id: u32) -> ToonPipelineVariant {
        self.toon_variant_for_slot(self.resolve_entity(entity_id))
    }

    /// Resolve the `(RenderMode, CullMode)` pipeline variant for `(entity_id, submesh_slot_idx)` (s-1103).
    #[inline]
    pub fn resolve_entity_slot_toon_variant(
        &self,
        entity_id: u32,
        slot_idx: usize,
    ) -> ToonPipelineVariant {
        self.toon_variant_for_slot(self.resolve_entity_slot(entity_id, slot_idx))
    }

    #[inline]
    fn toon_variant_for_slot(&self, resolved: EntityMaterialSlot) -> ToonPipelineVariant {
        match resolved {
            EntityMaterialSlot::Toon(slot) => self
                .toon_pipeline_variants
                .get(slot as usize)
                .copied()
                .unwrap_or_default(),
            EntityMaterialSlot::Pbs(_) => ToonPipelineVariant::default(),
        }
    }

    /// Resolve the sanitized world-space outline extrusion width (meters) for `entity_id` (primary slot · s-1046).
    #[inline]
    pub fn resolve_entity_toon_outline_width(&self, entity_id: u32) -> f32 {
        self.toon_outline_width_for_slot(self.resolve_entity(entity_id))
    }

    /// Resolve the sanitized world-space outline extrusion width (meters) for `(entity_id, submesh_slot_idx)` (s-1103).
    #[inline]
    pub fn resolve_entity_slot_toon_outline_width(&self, entity_id: u32, slot_idx: usize) -> f32 {
        self.toon_outline_width_for_slot(self.resolve_entity_slot(entity_id, slot_idx))
    }

    #[inline]
    fn toon_outline_width_for_slot(&self, resolved: EntityMaterialSlot) -> f32 {
        match resolved {
            EntityMaterialSlot::Toon(slot) => self
                .toon_slots
                .get(slot as usize)
                .map_or(0.0, |u| u.outline_color[3]),
            EntityMaterialSlot::Pbs(_) => 0.0,
        }
    }

    /// Resolve the Dual-AST `ShaderRoot` `ComponentId` for `entity_id`, if valid (s-1049).
    #[inline]
    // テスト専用 (s-1050): Dual-AST ShaderRoot 解決の後方互換テスト用
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn resolve_entity_dual_ast_root(&self, entity_id: u32) -> Option<u64> {
        let mat_cid = self.resolve_entity_dual_ast_material(entity_id)?;
        self.dual_ast
            .material(mat_cid)
            .map(|inst: &DualAstMaterialInstance| inst.shader_root_cid)
    }

    /// Resolve the Dual-AST `Material` `ComponentId` for `entity_id` (primary slot · s-1050).
    #[inline]
    pub fn resolve_entity_dual_ast_material(&self, entity_id: u32) -> Option<u64> {
        self.entity_slots
            .get(&entity_id)
            .and_then(|entry| entry.primary_dual_ast)
    }

    /// Resolve the Dual-AST `Material` `ComponentId` for `(entity_id, submesh_slot_idx)` (s-1103).
    #[inline]
    pub fn resolve_entity_slot_dual_ast_material(
        &self,
        entity_id: u32,
        slot_idx: usize,
    ) -> Option<u64> {
        self.entity_slots
            .get(&entity_id)
            .and_then(|entry| entry.resolve_dual_ast(slot_idx))
    }

    /// All currently active valid Dual-AST shader entries keyed by `ShaderRoot` `ComponentId`.
    #[inline]
    pub fn dual_ast_shaders(&self) -> DualAstShaderMap<'_> {
        self.dual_ast.shader_map()
    }

    /// All currently active Dual-AST material instances keyed by `Material` `ComponentId` (s-1050).
    #[inline]
    pub fn dual_ast_materials(&self) -> DualAstMaterialMap<'_> {
        self.dual_ast.material_map()
    }

    #[inline]
    // テスト専用 (s-1040): MaterialTableCpu の再構築スキップ検証用
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn rebuild_count(&self) -> u64 {
        self.rebuild_count
    }

    pub(super) fn alloc_pbs_slot(&mut self, pbs: MaterialPbsUniform) -> EntityMaterialSlot {
        let slot = if self.pbs_slots.len() < MAX_MATERIAL_SLOTS {
            let s = self.pbs_slots.len() as u32;
            self.pbs_slots.push(pbs);
            s
        } else {
            0
        };
        EntityMaterialSlot::Pbs(slot)
    }

    pub(super) fn alloc_toon_slot(
        &mut self,
        toon: MaterialToonUniform,
        tex_slots: LilToonTextureSlots,
        variant: ToonPipelineVariant,
    ) -> EntityMaterialSlot {
        let slot = if self.toon_slots.len() < MAX_MATERIAL_SLOTS {
            let s = self.toon_slots.len() as u32;
            self.toon_slots.push(toon);
            self.toon_texture_slots.push(tex_slots);
            self.toon_pipeline_variants.push(variant);
            s
        } else {
            0
        };
        EntityMaterialSlot::Toon(slot)
    }

    #[cfg(test)]
    pub fn dual_ast_shader_handle(&self, shader_root_cid: u64) -> Option<alchemy_pool::SlotHandle> {
        self.dual_ast.shader_handle(shader_root_cid)
    }

    #[cfg(test)]
    pub fn dual_ast_material_handle(&self, mat_cid: u64) -> Option<alchemy_pool::SlotHandle> {
        self.dual_ast.material_handle(mat_cid)
    }

    #[cfg(test)]
    pub fn dual_ast_shader_by_handle(
        &self,
        handle: alchemy_pool::SlotHandle,
    ) -> Option<&super::super::dual_ast::DualAstShaderEntry> {
        self.dual_ast.shader_by_handle(handle)
    }

    #[cfg(test)]
    pub fn dual_ast_material_by_handle(
        &self,
        handle: alchemy_pool::SlotHandle,
    ) -> Option<&DualAstMaterialInstance> {
        self.dual_ast.material_by_handle(handle)
    }

    #[cfg(test)]
    pub fn dual_ast_shader_buffer_capacities(
        &self,
        shader_root_cid: u64,
    ) -> Option<(usize, usize)> {
        self.dual_ast.shader_buffer_capacities(shader_root_cid)
    }

    #[cfg(test)]
    pub fn dual_ast_material_uniform_capacity(&self, mat_cid: u64) -> Option<usize> {
        self.dual_ast.material_uniform_capacity(mat_cid)
    }
}
