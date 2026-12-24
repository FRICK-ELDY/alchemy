//! `MaterialTableCpu` scene synchronization: `MeshRenderer.Materials` (700) + legacy
//! `MeshRenderer.Material` (64) + direct-attach material resolution (s-1040 / s-1046 / s-1103).

use alchemy_client_core::material::{MaterialPbsUniform, MaterialToonUniform};
use alchemy_protocol::{decode_component_ref_list, edit_field_id, MAX_MESH_MATERIAL_SLOTS};
use alchemy_shared_sim::{
    lookup_field_spec, resolve_component_ref_by_role, ComponentKind, ComponentRole, FieldSpec,
    PropValue, ShaderMode,
};

use super::super::dual_ast::{register_dual_ast_instance, resolve_shader_root_mode};
use super::super::lil_toon::LilToonTextureSlots;
use super::super::sync_key::{MaterialSyncKey, ToonPipelineVariant};
use super::table::{
    EntityMaterialBinding, EntityMaterialSlot, EntitySubmeshMaterials, MaterialTableCpu,
};

impl MaterialTableCpu {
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
    /// overrides keyed by `ComponentId` without mutating Ring 1 `scene_rev` (S24 / s-1040 / s-1103).
    pub fn sync_from_scene_with_overrides(
        &mut self,
        scene: &alchemy_shared_sim::SceneStore,
        pending: Option<&alchemy_client_core::pending_edits::PendingEditOverlay>,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
        emissive_overrides: Option<(u64, &std::collections::HashMap<u64, [f32; 3]>)>,
    ) -> bool {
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
        self.dual_ast_shaders.clear();
        self.dual_ast_materials.clear();

        let empty_pending = alchemy_client_core::pending_edits::PendingEditOverlay::default();
        let pending_ref = pending.unwrap_or(&empty_pending);

        self.collect_entity_bindings(scene, pending_ref, draft);

        // Sort owners ascending so slot assignment is deterministic across runs/peers.
        self.scratch_owners.clear();
        self.scratch_owners
            .extend(self.scratch_bindings.keys().copied());
        self.scratch_owners.sort_unstable();
        self.scratch_resolved_cache.clear();

        let specs = MaterialFieldSpecs::lookup();

        for i in 0..self.scratch_owners.len() {
            let entity_id = self.scratch_owners[i];
            let binding = self.scratch_bindings[&entity_id];
            let (primary, primary_dual_ast) = self.resolve_or_alloc_material(
                scene,
                pending_ref,
                draft,
                emissive_overrides,
                &specs,
                entity_id,
                binding.primary.0,
                binding.primary.1,
            );
            let mut submesh_table = EntitySubmeshMaterials {
                primary,
                primary_dual_ast,
                slots: [None; MAX_MESH_MATERIAL_SLOTS],
                dual_ast_slots: [None; MAX_MESH_MATERIAL_SLOTS],
                slot_count: binding.slot_count,
            };
            for slot_idx in 0..binding.slot_count as usize {
                if let Some((mat_owner, mat_cid)) = binding.slots[slot_idx] {
                    let (slot, da_cid) = self.resolve_or_alloc_material(
                        scene,
                        pending_ref,
                        draft,
                        emissive_overrides,
                        &specs,
                        entity_id,
                        mat_owner,
                        mat_cid,
                    );
                    submesh_table.slots[slot_idx] = Some(slot);
                    submesh_table.dual_ast_slots[slot_idx] = da_cid;
                }
            }
            self.entity_slots.insert(entity_id, submesh_table);
        }

        true
    }

    fn collect_entity_bindings(
        &mut self,
        scene: &alchemy_shared_sim::SceneStore,
        pending_ref: &alchemy_client_core::pending_edits::PendingEditOverlay,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
    ) {
        let spec_mr_mat = lookup_field_spec(edit_field_id::MESH_RENDERER_MATERIAL);
        let spec_mr_mats = lookup_field_spec(edit_field_id::MESH_RENDERER_MATERIALS);

        // Pass 1 (s-1040 / s-1103): resolve cross-entity `MeshRenderer.Materials` (700) and
        // legacy `MeshRenderer.Material` (64) refs matching `entity_renderer_view`.
        self.scratch_bindings.clear();
        self.scratch_renderer_seen.clear();
        for comp in scene.components_of_kind(ComponentKind::MeshRenderer) {
            if !comp.enabled || !scene.is_live(comp.owner) {
                continue;
            }
            if !self.scratch_renderer_seen.insert(comp.owner) {
                continue;
            }

            let mut slots = [None; MAX_MESH_MATERIAL_SLOTS];
            let mut slot_count: u8 = 0;
            let mut first_valid: Option<(u32, u64)> = None;

            let materials_prop = spec_mr_mats.map(|s| {
                crate::spatial_lens::frame_view::resolve_component_field(
                    scene,
                    pending_ref,
                    draft,
                    comp.owner,
                    comp.id,
                    s,
                )
            });
            if let Some(PropValue::Bytes(raw)) = materials_prop {
                if let Some(refs) = decode_component_ref_list(&raw) {
                    slot_count = refs.len() as u8;
                    for (idx, raw_ref) in refs.into_iter().enumerate() {
                        if let Some(mat_cid) = resolve_component_ref_by_role(
                            scene,
                            Some(ComponentRole::Material),
                            raw_ref,
                        ) {
                            if let Some(mat_rec) = scene.component(mat_cid) {
                                let pair = (mat_rec.owner, mat_cid);
                                slots[idx] = Some(pair);
                                if first_valid.is_none() {
                                    first_valid = Some(pair);
                                }
                            }
                        }
                    }
                }
            }

            let primary = match first_valid {
                Some(pair) => Some(pair),
                None => {
                    let legacy_ref = match spec_mr_mat.map(|s| {
                        crate::spatial_lens::frame_view::resolve_component_field(
                            scene,
                            pending_ref,
                            draft,
                            comp.owner,
                            comp.id,
                            s,
                        )
                    }) {
                        Some(PropValue::ComponentRef(r)) => r,
                        _ => 0,
                    };
                    resolve_component_ref_by_role(scene, Some(ComponentRole::Material), legacy_ref)
                        .and_then(|mat_cid| scene.component(mat_cid).map(|r| (r.owner, mat_cid)))
                }
            };

            if let Some(primary_pair) = primary {
                self.scratch_bindings.insert(
                    comp.owner,
                    EntityMaterialBinding {
                        primary: primary_pair,
                        slots,
                        slot_count,
                    },
                );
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
                    .scratch_bindings
                    .get(&comp.owner)
                    .is_none_or(|prev| comp.id > prev.primary.1);
                if replace {
                    self.scratch_bindings.insert(
                        comp.owner,
                        EntityMaterialBinding {
                            primary: (comp.owner, comp.id),
                            slots: [None; MAX_MESH_MATERIAL_SLOTS],
                            slot_count: 0,
                        },
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_or_alloc_material(
        &mut self,
        scene: &alchemy_shared_sim::SceneStore,
        pending_ref: &alchemy_client_core::pending_edits::PendingEditOverlay,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
        emissive_overrides: Option<(u64, &std::collections::HashMap<u64, [f32; 3]>)>,
        specs: &MaterialFieldSpecs,
        entity_id: u32,
        mat_owner: u32,
        mat_cid: u64,
    ) -> (EntityMaterialSlot, Option<u64>) {
        if let Some(&cached) = self.scratch_resolved_cache.get(&(entity_id, mat_cid)) {
            return cached;
        }

        let result = if scene
            .component(mat_cid)
            .is_some_and(|rec| rec.kind == ComponentKind::LilToonMaterial)
        {
            let (resolved, tex_slots, variant) = super::super::lil_toon::resolve_lil_toon_slot(
                scene,
                pending_ref,
                draft,
                emissive_overrides,
                entity_id,
                mat_owner,
                mat_cid,
            );
            match resolved {
                super::super::lil_toon::ResolvedLilToonSlot::Toon(toon) => {
                    (self.alloc_toon_slot(toon, tex_slots, variant), None)
                }
                super::super::lil_toon::ResolvedLilToonSlot::Pbs(pbs) => {
                    (self.alloc_pbs_slot(pbs), None)
                }
                super::super::lil_toon::ResolvedLilToonSlot::DualAst {
                    shader_root_cid,
                    fallback_pbs,
                } => {
                    let slot = self.alloc_pbs_slot(fallback_pbs);
                    let da = register_dual_ast_instance(
                        &mut self.dual_ast_shaders,
                        &mut self.dual_ast_materials,
                        scene,
                        mat_cid,
                        shader_root_cid,
                        &alchemy_shared_sim::MaterialDynamicParams::default(),
                    )
                    .then_some(mat_cid);
                    (slot, da)
                }
            }
        } else {
            self.alloc_pbs_or_legacy_toon_material(
                scene,
                pending_ref,
                draft,
                emissive_overrides,
                specs,
                entity_id,
                mat_owner,
                mat_cid,
            )
        };

        self.scratch_resolved_cache
            .insert((entity_id, mat_cid), result);
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn alloc_pbs_or_legacy_toon_material(
        &mut self,
        scene: &alchemy_shared_sim::SceneStore,
        pending_ref: &alchemy_client_core::pending_edits::PendingEditOverlay,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
        emissive_overrides: Option<(u64, &std::collections::HashMap<u64, [f32; 3]>)>,
        specs: &MaterialFieldSpecs,
        entity_id: u32,
        mat_owner: u32,
        mat_cid: u64,
    ) -> (EntityMaterialSlot, Option<u64>) {
        let resolve_field = |owner: u32, cid: u64, spec: Option<&FieldSpec>| {
            spec.map(|s| {
                crate::spatial_lens::frame_view::resolve_component_field(
                    scene,
                    pending_ref,
                    draft,
                    owner,
                    cid,
                    s,
                )
            })
        };

        let shader_ref = match resolve_field(mat_owner, mat_cid, specs.shader_ref) {
            Some(PropValue::ComponentRef(r)) => r,
            _ => 0,
        };
        let resolved_shader = resolve_shader_root_mode(scene, shader_ref, &resolve_field);
        let mut dual_ast_cid = None;
        let use_toon = match resolved_shader {
            Some((_, ShaderMode::LilToon)) => true,
            Some((_, ShaderMode::Pbs)) => false,
            Some((shader_cid, ShaderMode::DualAst)) => {
                let overrides = match resolve_field(mat_owner, mat_cid, specs.dynamic_params) {
                    Some(PropValue::Bytes(raw)) => {
                        alchemy_shared_sim::MaterialDynamicParams::decode(&raw).unwrap_or_default()
                    }
                    _ => alchemy_shared_sim::MaterialDynamicParams::default(),
                };
                if register_dual_ast_instance(
                    &mut self.dual_ast_shaders,
                    &mut self.dual_ast_materials,
                    scene,
                    mat_cid,
                    shader_cid,
                    &overrides,
                ) {
                    dual_ast_cid = Some(mat_cid);
                }
                false
            }
            None => matches!(
                resolve_field(mat_owner, mat_cid, specs.shader),
                Some(PropValue::U32(1))
            ),
        };
        let metallic = match resolve_field(mat_owner, mat_cid, specs.metallic) {
            Some(PropValue::F32(m)) => m,
            _ => 0.0,
        };
        let roughness = match resolve_field(mat_owner, mat_cid, specs.roughness) {
            Some(PropValue::F32(r)) => r,
            _ => 0.5,
        };
        let emissive_rgba = match resolve_field(mat_owner, mat_cid, specs.emissive) {
            Some(PropValue::F32x4(e)) => e,
            _ => [0.0, 0.0, 0.0, 0.0],
        };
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

        let slot = if use_toon {
            let toon = MaterialToonUniform {
                base_color_factor,
                emissive_factor,
                ..Default::default()
            }
            .sanitized();
            self.alloc_toon_slot(
                toon,
                LilToonTextureSlots::default(),
                ToonPipelineVariant::legacy_default(),
            )
        } else {
            let pbs = MaterialPbsUniform {
                base_color_factor,
                emissive_factor,
                pbr_params: [metallic, roughness, 1.0, 1.0],
            }
            .sanitized();
            self.alloc_pbs_slot(pbs)
        };
        (slot, dual_ast_cid)
    }
}

struct MaterialFieldSpecs {
    shader: Option<&'static FieldSpec>,
    shader_ref: Option<&'static FieldSpec>,
    dynamic_params: Option<&'static FieldSpec>,
    metallic: Option<&'static FieldSpec>,
    roughness: Option<&'static FieldSpec>,
    emissive: Option<&'static FieldSpec>,
}

impl MaterialFieldSpecs {
    fn lookup() -> Self {
        Self {
            shader: lookup_field_spec(edit_field_id::MATERIAL_SHADER),
            shader_ref: lookup_field_spec(edit_field_id::MATERIAL_SHADER_REF),
            dynamic_params: lookup_field_spec(edit_field_id::MATERIAL_DYNAMIC_PARAMS),
            metallic: lookup_field_spec(edit_field_id::MATERIAL_METALLIC),
            roughness: lookup_field_spec(edit_field_id::MATERIAL_ROUGHNESS),
            emissive: lookup_field_spec(edit_field_id::MATERIAL_EMISSIVE_RGBA),
        }
    }
}
