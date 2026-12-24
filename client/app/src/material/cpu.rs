//! CPU-side per-entity material table, cross-entity `MeshRenderer.Material` resolution,
//! `Material.ShaderRef` / `LilToonMaterial.ShaderRef` -> `ShaderRoot` pipeline routing
//! (S18 / S24 / s-1040 / s-1041 / s-1043).
//!
//! # Guarantees
//! - Slot 0 of both `pbs_slots` and `toon_slots` is always the sanitized default material.
//! - For live entities with an enabled `MeshRenderer`, the first (minimum `ComponentId`)
//!   enabled `MeshRenderer`'s `MESH_RENDERER_MATERIAL` cross-entity `ComponentRef` is resolved
//!   fail-closed under `ComponentRole::Material` (matching `entity_renderer_view`), supporting
//!   both `ComponentKind::Material` and `ComponentKind::LilToonMaterial`.
//! - For live entities without an enabled `MeshRenderer` (legacy direct-attach compatibility),
//!   the enabled `Material` or `LilToonMaterial` with the largest `ComponentId` on the entity
//!   wins deterministically.
//! - For `Material`, `MATERIAL_SHADER_REF` (`ComponentRole::Shader`) is resolved with highest
//!   priority for pipeline routing (`ShaderMode::Pbs` -> PBS, `ShaderMode::LilToon` -> Toon,
//!   `ShaderMode::DualAst` -> Dual-AST async PSO via [`DualAstShaderEntry`] when ready, with
//!   safe PBS fallback while pending/failed). Unset (`0`), disabled, detached, non-live,
//!   wrong-role, or invalid `ShaderRoot` references fail closed to legacy `MATERIAL_SHADER`.
//! - For `LilToonMaterial`, the Toon pipeline is the default; an explicit valid
//!   `LILTOON_SHADER_REF` pointing to a live `ShaderRoot` overrides routing (`ShaderMode::Pbs` ->
//!   PBS, `ShaderMode::DualAst` -> Dual-AST async PSO when ready with safe PBS fallback), while
//!   unset / invalid references fail closed to Toon.
//! - Committed values, `PendingEditOverlay`, `InspectorDraft`, and Ring 2 volatile emissive
//!   overrides are resolved against the material owner `(mat_owner, mat_cid)` and, when
//!   applicable, the referenced `ShaderRoot` owner `(shader_owner, shader_cid)`.
//! - [`MaterialTableCpu::sync_from_scene_with_overrides`] returns `false` and performs zero work
//!   when the scene generation, pending overlay revision, active draft, and volatile revision
//!   are unchanged.
//!
//! # Non-guarantees
//! - Does not support multi-material submesh slot arrays per mesh.
//! - Does not apply per-material dynamic Dual-AST parameter overrides (s-1050).

use alchemy_client_core::material::{MaterialPbsUniform, MaterialToonUniform};

use super::dual_ast::{extract_dual_ast_shader_entry, DualAstShaderEntry};
use super::lil_toon::LilToonTextureSlots;
use super::sync_key::{MaterialSyncKey, ToonPipelineVariant};

/// Maximum per-entity material slots per shader kind (slot 0 = default material · S18).
pub const MAX_MATERIAL_SLOTS: usize = 256;

/// Resolved shader pipeline and uniform slot for a single entity (S18).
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

/// CPU-side per-entity material table (PBS + Toon · S18 / s-1040 / s-1046).
pub struct MaterialTableCpu {
    last_key: Option<MaterialSyncKey>,
    pbs_slots: Vec<MaterialPbsUniform>,
    toon_slots: Vec<MaterialToonUniform>,
    toon_texture_slots: Vec<LilToonTextureSlots>,
    toon_pipeline_variants: Vec<ToonPipelineVariant>,
    entity_slots: std::collections::HashMap<u32, EntityMaterialSlot>,
    entity_dual_ast: std::collections::HashMap<u32, u64>,
    dual_ast_shaders: std::collections::HashMap<u64, DualAstShaderEntry>,
    /// Reusable scratch buffers to avoid allocations during drag-scrub rebuilds (S18 / s-1040).
    /// Maps draw target `entity_id -> (material_owner_entity_id, material_component_id)`.
    scratch_winning: std::collections::HashMap<u32, (u32, u64)>,
    /// Tracks live entities that own at least one enabled `MeshRenderer` so the first
    /// (minimum `ComponentId`) renderer wins and unresolved refs fail closed without falling
    /// back to legacy direct-attached `Material` components.
    scratch_renderer_seen: std::collections::HashSet<u32>,
    scratch_owners: Vec<u32>,
    rebuild_count: u64,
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
            entity_dual_ast: std::collections::HashMap::new(),
            dual_ast_shaders: std::collections::HashMap::new(),
            scratch_winning: std::collections::HashMap::new(),
            scratch_renderer_seen: std::collections::HashSet::new(),
            scratch_owners: Vec::new(),
            rebuild_count: 0,
        }
    }
}

impl MaterialTableCpu {
    /// Resolve the material slot for `entity_id` (defaults to `Pbs(0)` when unassigned).
    #[inline]
    pub fn resolve_entity(&self, entity_id: u32) -> EntityMaterialSlot {
        self.entity_slots
            .get(&entity_id)
            .copied()
            .unwrap_or_default()
    }

    #[inline]
    pub fn pbs_slots(&self) -> &[MaterialPbsUniform] {
        &self.pbs_slots
    }

    #[inline]
    pub fn toon_slots(&self) -> &[MaterialToonUniform] {
        &self.toon_slots
    }

    /// Resolve the lilToon texture slots for `entity_id` (empty/default when non-Toon or unset · s-1044).
    #[inline]
    pub fn resolve_entity_toon_textures(&self, entity_id: u32) -> LilToonTextureSlots {
        match self.resolve_entity(entity_id) {
            EntityMaterialSlot::Toon(slot) => self
                .toon_texture_slots
                .get(slot as usize)
                .copied()
                .unwrap_or_default(),
            EntityMaterialSlot::Pbs(_) => LilToonTextureSlots::default(),
        }
    }

    /// Resolve the `(RenderMode, CullMode)` pipeline variant for `entity_id` (s-1046).
    #[inline]
    pub fn resolve_entity_toon_variant(&self, entity_id: u32) -> ToonPipelineVariant {
        match self.resolve_entity(entity_id) {
            EntityMaterialSlot::Toon(slot) => self
                .toon_pipeline_variants
                .get(slot as usize)
                .copied()
                .unwrap_or_default(),
            EntityMaterialSlot::Pbs(_) => ToonPipelineVariant::default(),
        }
    }

    /// Resolve the sanitized world-space outline extrusion width (meters) for `entity_id` (s-1046).
    #[inline]
    pub fn resolve_entity_toon_outline_width(&self, entity_id: u32) -> f32 {
        match self.resolve_entity(entity_id) {
            EntityMaterialSlot::Toon(slot) => self
                .toon_slots
                .get(slot as usize)
                .map_or(0.0, |u| u.outline_color[3]),
            EntityMaterialSlot::Pbs(_) => 0.0,
        }
    }

    /// Resolve the Dual-AST `ShaderRoot` `ComponentId` for `entity_id`, if valid (s-1049).
    #[inline]
    pub fn resolve_entity_dual_ast_root(&self, entity_id: u32) -> Option<u64> {
        self.entity_dual_ast.get(&entity_id).copied()
    }

    /// All currently active valid Dual-AST shader entries keyed by `ShaderRoot` `ComponentId`.
    #[inline]
    pub fn dual_ast_shaders(&self) -> &std::collections::HashMap<u64, DualAstShaderEntry> {
        &self.dual_ast_shaders
    }

    #[inline]
    // テスト専用 (s-1040): MaterialTableCpu の再構築スキップ検証用
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn rebuild_count(&self) -> u64 {
        self.rebuild_count
    }

    /// Rebuild slots from `scene` (+ optional uncommitted `pending` / `draft` overlay)
    /// only when inputs changed. Returns `true` if a GPU upload is required.
    // 公開API (s-1040): 本番は sync_from_scene_with_overrides を使用
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn sync_from_scene(
        &mut self,
        scene: &alchemy_shared_sim::SceneStore,
        pending: Option<&alchemy_client_core::pending_edits::PendingEditOverlay>,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
    ) -> bool {
        self.sync_from_scene_with_overrides(scene, pending, draft, None)
    }

    /// Rebuild slots from `scene`, applying optional Dual-AST Ring 2 volatile emissive
    /// overrides keyed by `ComponentId` without mutating Ring 1 `scene_rev` (S24 / s-1040).
    pub fn sync_from_scene_with_overrides(
        &mut self,
        scene: &alchemy_shared_sim::SceneStore,
        pending: Option<&alchemy_client_core::pending_edits::PendingEditOverlay>,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
        emissive_overrides: Option<(u64, &std::collections::HashMap<u64, [f32; 3]>)>,
    ) -> bool {
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{
            lookup_field_spec, resolve_component_ref_by_role, ComponentKind, ComponentRole,
            PropValue, ShaderMode, SHADER_ROOT_SCHEMA_VERSION_V1,
        };

        let volatile_rev = emissive_overrides.map_or(0, |(rev, _)| rev);
        let key = MaterialSyncKey::from_inputs(scene, pending, draft, volatile_rev);
        if self.last_key == Some(key) {
            return false;
        }
        self.last_key = Some(key);
        self.rebuild_count = self.rebuild_count.wrapping_add(1);

        self.pbs_slots.clear();
        self.pbs_slots.push(MaterialPbsUniform::default());
        self.toon_slots.clear();
        self.toon_slots.push(MaterialToonUniform::default());
        self.toon_texture_slots.clear();
        self.toon_texture_slots.push(LilToonTextureSlots::default());
        self.toon_pipeline_variants.clear();
        self.toon_pipeline_variants
            .push(ToonPipelineVariant::default());
        self.entity_slots.clear();
        self.entity_dual_ast.clear();
        self.dual_ast_shaders.clear();

        let empty_pending = alchemy_client_core::pending_edits::PendingEditOverlay::default();
        let pending_ref = pending.unwrap_or(&empty_pending);

        let spec_shader = lookup_field_spec(edit_field_id::MATERIAL_SHADER);
        let spec_shader_ref = lookup_field_spec(edit_field_id::MATERIAL_SHADER_REF);
        let spec_shader_mode = lookup_field_spec(edit_field_id::SHADER_ROOT_MODE);
        let spec_shader_schema_ver = lookup_field_spec(edit_field_id::SHADER_ROOT_SCHEMA_VERSION);
        let spec_metallic = lookup_field_spec(edit_field_id::MATERIAL_METALLIC);
        let spec_roughness = lookup_field_spec(edit_field_id::MATERIAL_ROUGHNESS);
        let spec_emissive = lookup_field_spec(edit_field_id::MATERIAL_EMISSIVE_RGBA);

        // Pass 1 (s-1040): resolve cross-entity `MeshRenderer.Material` refs matching
        // `entity_renderer_view` (first enabled MeshRenderer per live entity wins;
        // invalid / disabled / detached / wrong-role targets fail closed).
        self.scratch_winning.clear();
        self.scratch_renderer_seen.clear();
        for comp in scene.components_of_kind(ComponentKind::MeshRenderer) {
            if !comp.enabled || !scene.is_live(comp.owner) {
                continue;
            }
            if !self.scratch_renderer_seen.insert(comp.owner) {
                continue;
            }
            let mat_ref =
                match scene.component_property(comp.id, edit_field_id::MESH_RENDERER_MATERIAL) {
                    Some(PropValue::ComponentRef(r)) => *r,
                    _ => 0,
                };
            if let Some(mat_cid) =
                resolve_component_ref_by_role(scene, Some(ComponentRole::Material), mat_ref)
            {
                if let Some(mat_rec) = scene.component(mat_cid) {
                    self.scratch_winning
                        .insert(comp.owner, (mat_rec.owner, mat_cid));
                }
            }
        }

        // Pass 2 (legacy compat): for live entities without an enabled `MeshRenderer`,
        // pick the largest-ComponentId enabled direct-attached material (`Material` or `LilToonMaterial`).
        for kind in [ComponentKind::Material, ComponentKind::LilToonMaterial] {
            for comp in scene.components_of_kind(kind) {
                if !comp.enabled
                    || !scene.is_live(comp.owner)
                    || self.scratch_renderer_seen.contains(&comp.owner)
                {
                    continue;
                }
                let replace = self
                    .scratch_winning
                    .get(&comp.owner)
                    .is_none_or(|&(_, prev_cid)| comp.id > prev_cid);
                if replace {
                    self.scratch_winning
                        .insert(comp.owner, (comp.owner, comp.id));
                }
            }
        }

        // Sort owners ascending so slot assignment is deterministic across runs/peers.
        self.scratch_owners.clear();
        self.scratch_owners
            .extend(self.scratch_winning.keys().copied());
        self.scratch_owners.sort_unstable();

        let resolve_field =
            |mat_owner: u32, mat_cid: u64, spec: Option<&alchemy_shared_sim::FieldSpec>| {
                spec.map(|s| {
                    crate::spatial_lens::frame_view::resolve_component_field(
                        scene,
                        pending_ref,
                        draft,
                        mat_owner,
                        mat_cid,
                        s,
                    )
                })
            };

        for i in 0..self.scratch_owners.len() {
            let entity_id = self.scratch_owners[i];
            let (mat_owner, mat_cid) = self.scratch_winning[&entity_id];
            if scene
                .component(mat_cid)
                .is_some_and(|rec| rec.kind == ComponentKind::LilToonMaterial)
            {
                let (resolved, tex_slots, variant) = super::lil_toon::resolve_lil_toon_slot(
                    scene,
                    pending_ref,
                    draft,
                    emissive_overrides,
                    entity_id,
                    mat_owner,
                    mat_cid,
                );
                match resolved {
                    super::lil_toon::ResolvedLilToonSlot::Toon(toon) => {
                        if self.toon_slots.len() < MAX_MATERIAL_SLOTS {
                            let slot = self.toon_slots.len() as u32;
                            self.toon_slots.push(toon);
                            self.toon_texture_slots.push(tex_slots);
                            self.toon_pipeline_variants.push(variant);
                            self.entity_slots
                                .insert(entity_id, EntityMaterialSlot::Toon(slot));
                        } else {
                            self.entity_slots
                                .insert(entity_id, EntityMaterialSlot::Toon(0));
                        }
                    }
                    super::lil_toon::ResolvedLilToonSlot::Pbs(pbs) => {
                        if self.pbs_slots.len() < MAX_MATERIAL_SLOTS {
                            let slot = self.pbs_slots.len() as u32;
                            self.pbs_slots.push(pbs);
                            self.entity_slots
                                .insert(entity_id, EntityMaterialSlot::Pbs(slot));
                        } else {
                            self.entity_slots
                                .insert(entity_id, EntityMaterialSlot::Pbs(0));
                        }
                    }
                    super::lil_toon::ResolvedLilToonSlot::DualAst {
                        shader_root_cid,
                        fallback_pbs,
                    } => {
                        if self.pbs_slots.len() < MAX_MATERIAL_SLOTS {
                            let slot = self.pbs_slots.len() as u32;
                            self.pbs_slots.push(fallback_pbs);
                            self.entity_slots
                                .insert(entity_id, EntityMaterialSlot::Pbs(slot));
                        } else {
                            self.entity_slots
                                .insert(entity_id, EntityMaterialSlot::Pbs(0));
                        }
                        self.register_dual_ast_root(scene, entity_id, shader_root_cid);
                    }
                }
                continue;
            }
            // s-1041 / s-1049: resolve `MATERIAL_SHADER_REF` (`ComponentRole::Shader`) first;
            // unset (`0`) or invalid/disabled/detached/wrong-role refs fail closed to
            // legacy `MATERIAL_SHADER`.
            let shader_ref = match resolve_field(mat_owner, mat_cid, spec_shader_ref) {
                Some(PropValue::ComponentRef(r)) => r,
                _ => 0,
            };
            let resolved_shader = (shader_ref != 0)
                .then(|| {
                    resolve_component_ref_by_role(scene, Some(ComponentRole::Shader), shader_ref)
                })
                .flatten()
                .and_then(|shader_cid| {
                    let shader_rec = scene.component(shader_cid)?;
                    if shader_rec.kind != ComponentKind::ShaderRoot {
                        return None;
                    }
                    let schema_ver =
                        match resolve_field(shader_rec.owner, shader_cid, spec_shader_schema_ver) {
                            Some(PropValue::U32(v)) => v,
                            _ => return None,
                        };
                    if schema_ver != SHADER_ROOT_SCHEMA_VERSION_V1 {
                        return None;
                    }
                    let mode_raw =
                        match resolve_field(shader_rec.owner, shader_cid, spec_shader_mode) {
                            Some(PropValue::U32(m)) => m,
                            _ => return None,
                        };
                    ShaderMode::from_u32(mode_raw).map(|m| (shader_cid, m))
                });
            let use_toon = match resolved_shader {
                Some((_, ShaderMode::LilToon)) => true,
                Some((_, ShaderMode::Pbs)) => false,
                Some((shader_cid, ShaderMode::DualAst)) => {
                    self.register_dual_ast_root(scene, entity_id, shader_cid);
                    false
                }
                None => matches!(
                    resolve_field(mat_owner, mat_cid, spec_shader),
                    Some(PropValue::U32(1))
                ),
            };
            let metallic = match resolve_field(mat_owner, mat_cid, spec_metallic) {
                Some(PropValue::F32(m)) => m,
                _ => 0.0,
            };
            let roughness = match resolve_field(mat_owner, mat_cid, spec_roughness) {
                Some(PropValue::F32(r)) => r,
                _ => 0.5,
            };
            let emissive_rgba = match resolve_field(mat_owner, mat_cid, spec_emissive) {
                Some(PropValue::F32x4(e)) => e,
                _ => [0.0, 0.0, 0.0, 0.0],
            };
            // `emissive_rgba[3] > 0` acts as an HDR intensity multiplier; `0` means
            // "unscaled RGB" so RGB-only emissive writes still illuminate as expected.
            let emissive_scale = if emissive_rgba[3].is_finite() && emissive_rgba[3] > 0.0 {
                emissive_rgba[3]
            } else {
                1.0
            };
            let mut emissive_factor = [
                emissive_rgba[0] * emissive_scale,
                emissive_rgba[1] * emissive_scale,
                emissive_rgba[2] * emissive_scale,
                0.0,
            ];
            if let Some((_, map)) = emissive_overrides {
                if let Some(ov) = map.get(&mat_cid) {
                    if ov.iter().all(|v| v.is_finite()) {
                        emissive_factor = [ov[0].max(0.0), ov[1].max(0.0), ov[2].max(0.0), 0.0];
                    }
                }
            }
            let base_color_factor = scene
                .node_color_rgba(entity_id)
                .unwrap_or([1.0, 1.0, 1.0, 1.0]);

            if use_toon {
                if self.toon_slots.len() < MAX_MATERIAL_SLOTS {
                    let slot = self.toon_slots.len() as u32;
                    let toon = MaterialToonUniform {
                        base_color_factor,
                        emissive_factor,
                        ..Default::default()
                    }
                    .sanitized();
                    self.toon_slots.push(toon);
                    self.toon_texture_slots.push(LilToonTextureSlots::default());
                    self.toon_pipeline_variants
                        .push(ToonPipelineVariant::legacy_default());
                    self.entity_slots
                        .insert(entity_id, EntityMaterialSlot::Toon(slot));
                } else {
                    self.entity_slots
                        .insert(entity_id, EntityMaterialSlot::Toon(0));
                }
            } else if self.pbs_slots.len() < MAX_MATERIAL_SLOTS {
                let slot = self.pbs_slots.len() as u32;
                let pbs = MaterialPbsUniform {
                    base_color_factor,
                    emissive_factor,
                    pbr_params: [metallic, roughness, 1.0, 1.0],
                }
                .sanitized();
                self.pbs_slots.push(pbs);
                self.entity_slots
                    .insert(entity_id, EntityMaterialSlot::Pbs(slot));
            } else {
                self.entity_slots
                    .insert(entity_id, EntityMaterialSlot::Pbs(0));
            }
        }

        true
    }

    fn register_dual_ast_root(
        &mut self,
        scene: &alchemy_shared_sim::SceneStore,
        entity_id: u32,
        shader_root_cid: u64,
    ) {
        if let std::collections::hash_map::Entry::Vacant(e) =
            self.dual_ast_shaders.entry(shader_root_cid)
        {
            if let Some(entry) = extract_dual_ast_shader_entry(scene, shader_root_cid) {
                e.insert(entry);
            }
        }
        if self.dual_ast_shaders.contains_key(&shader_root_cid) {
            self.entity_dual_ast.insert(entity_id, shader_root_cid);
        }
    }
}
