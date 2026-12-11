//! Material GPU uniform contracts (R1-2 PBS; R1-3 Toon extends this module).
//!
//! # Guarantees
//! - `MaterialPbsUniform` (48 bytes) and `MaterialToonUniform` (112 bytes) are `#[repr(C)]`,
//!   multiples of the 16-byte WGSL uniform stride, and match `shader.wgsl` / `shader_toon.wgsl`
//!   layouts verbatim.
//! - `sanitized()` clamps non-finite / out-of-range inputs so GGX roughness (`>= MIN_ROUGHNESS`),
//!   Toon shade blur (`>= MIN_SHADE_BLUR`), outline width (`0..=MAX_OUTLINE_WIDTH`),
//!   `base_color_factor` (`[0, 1]`), and `emissive_factor` (`[0, MAX_EMISSIVE]`) stay finite
//!   and free of division by zero or tone-map overflow.
//! - Parameter updates go through `MaterialPbsGpu::upload()` / `MaterialToonGpu::upload()`
//!   (`queue.write_buffer` only; no pipeline/PSO rebuild).
//!
//! # Non-guarantees
//! - Does not manage texture atlases, glTF metallic-roughness texture sampling, or CRDT
//!   persistence (handled by later slices / R1-4).

#![forbid(unsafe_code)]

use bytemuck::{Pod, Zeroable};

/// Minimum roughness clamped on CPU and GPU so GGX `alpha = roughness^2` never divides by zero.
pub const MIN_ROUGHNESS: f32 = 0.04;

/// Maximum emissive radiance per channel so HDR tone mapping never overflows to `Inf / Inf = NaN`.
pub const MAX_EMISSIVE: f32 = 1000.0;

/// Minimum Toon shadow transition blur width so `smoothstep` edge never degenerates.
pub const MIN_SHADE_BLUR: f32 = 0.001;

/// Maximum world-space outline extrusion width in meters.
pub const MAX_OUTLINE_WIDTH: f32 = 0.25;

/// Standard PBS (Cook-Torrance GGX + Lambert) material parameters (`@group(1) @binding(2)`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct MaterialPbsUniform {
    /// Linear RGB base color multiplier + alpha.
    pub base_color_factor: [f32; 4],
    /// Linear RGB emissive radiance + unused `w`.
    pub emissive_factor: [f32; 4],
    /// `x` = metallic (`0..=1`), `y` = roughness (`MIN_ROUGHNESS..=1`),
    /// `z` = ambient occlusion (`0..=1`), `w` = normal scale (`>= 0`).
    pub pbr_params: [f32; 4],
}

impl Default for MaterialPbsUniform {
    fn default() -> Self {
        Self {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            emissive_factor: [0.0, 0.0, 0.0, 0.0],
            // Non-metallic, medium roughness, full AO, unit normal scale.
            pbr_params: [0.0, 0.5, 1.0, 1.0],
        }
    }
}

impl MaterialPbsUniform {
    /// Sanitize all fields so GPU PBR evaluation is finite and free of division by zero.
    pub fn sanitized(mut self) -> Self {
        for c in &mut self.base_color_factor[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, 1.0)
            } else {
                1.0
            };
        }
        self.base_color_factor[3] = if self.base_color_factor[3].is_finite() {
            self.base_color_factor[3].clamp(0.0, 1.0)
        } else {
            1.0
        };

        for c in &mut self.emissive_factor[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, MAX_EMISSIVE)
            } else {
                0.0
            };
        }
        self.emissive_factor[3] = 0.0;

        let metallic = self.pbr_params[0];
        self.pbr_params[0] = if metallic.is_finite() {
            metallic.clamp(0.0, 1.0)
        } else {
            0.0
        };

        let roughness = self.pbr_params[1];
        self.pbr_params[1] = if roughness.is_finite() {
            roughness.clamp(MIN_ROUGHNESS, 1.0)
        } else {
            0.5
        };

        let ao = self.pbr_params[2];
        self.pbr_params[2] = if ao.is_finite() {
            ao.clamp(0.0, 1.0)
        } else {
            1.0
        };

        let normal_scale = self.pbr_params[3];
        self.pbr_params[3] = if normal_scale.is_finite() {
            normal_scale.max(0.0)
        } else {
            1.0
        };

        self
    }
}

/// GPU uniform buffer holding `MaterialPbsUniform` (updated without PSO rebuild).
#[allow(dead_code)] // Superseded by MaterialTableGpu in S18; kept for standalone buffer callers.
pub struct MaterialPbsGpu {
    pub buffer: wgpu::Buffer,
}

#[allow(dead_code)]
impl MaterialPbsGpu {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, initial: MaterialPbsUniform) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("material-pbs-uniform"),
            size: std::mem::size_of::<MaterialPbsUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let gpu = Self { buffer };
        gpu.upload(queue, initial);
        gpu
    }

    /// Upload sanitized PBS parameters to the GPU without rebuilding any pipeline.
    pub fn upload(&self, queue: &wgpu::Queue, params: MaterialPbsUniform) {
        let sanitized = params.sanitized();
        queue.write_buffer(&self.buffer, 0, bytemuck::bytes_of(&sanitized));
    }
}

/// Standard Toon (lilToon core) material parameters (`@group(1) @binding(2)` in `shader_toon.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct MaterialToonUniform {
    /// Linear RGB base color multiplier + alpha.
    pub base_color_factor: [f32; 4],
    /// `xyz` = 1st shade tint (Linear RGB), `w` = shade strength (`0..=1`).
    pub shade_color: [f32; 4],
    /// `xyz` = Fresnel rim color (Linear RGB), `w` = rim power (`0.5..=32.0`).
    pub rim_color: [f32; 4],
    /// `xyz` = Linear RGB emissive radiance, `w` = unused (`0.0`).
    pub emissive_factor: [f32; 4],
    /// `xyz` = outline color (Linear RGB), `w` = outline extrusion width in meters (`0..=MAX_OUTLINE_WIDTH`).
    pub outline_color: [f32; 4],
    /// `x` = shade border (`-1..=1`), `y` = shade blur (`MIN_SHADE_BLUR..=1`),
    /// `z` = rim intensity (`0..=4`), `w` = MatCap intensity (`0..=2`).
    pub toon_params: [f32; 4],
    /// `xyz` = MatCap tint (Linear RGB), `w` = unused (`0.0`).
    pub matcap_color: [f32; 4],
}

impl Default for MaterialToonUniform {
    fn default() -> Self {
        Self {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            shade_color: [0.65, 0.62, 0.72, 1.0],
            rim_color: [1.0, 1.0, 1.0, 4.0],
            emissive_factor: [0.0, 0.0, 0.0, 0.0],
            outline_color: [0.08, 0.06, 0.09, 0.005],
            toon_params: [0.0, 0.08, 0.35, 0.0],
            matcap_color: [1.0, 1.0, 1.0, 0.0],
        }
    }
}

impl MaterialToonUniform {
    /// Sanitize all fields so GPU Toon shading and outline extrusion stay finite and bounded.
    pub fn sanitized(mut self) -> Self {
        for c in &mut self.base_color_factor[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, 1.0)
            } else {
                1.0
            };
        }
        self.base_color_factor[3] = if self.base_color_factor[3].is_finite() {
            self.base_color_factor[3].clamp(0.0, 1.0)
        } else {
            1.0
        };

        for c in &mut self.shade_color[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, 1.0)
            } else {
                0.65
            };
        }
        self.shade_color[3] = if self.shade_color[3].is_finite() {
            self.shade_color[3].clamp(0.0, 1.0)
        } else {
            1.0
        };

        for c in &mut self.rim_color[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, 1.0)
            } else {
                1.0
            };
        }
        self.rim_color[3] = if self.rim_color[3].is_finite() {
            self.rim_color[3].clamp(0.5, 32.0)
        } else {
            4.0
        };

        for c in &mut self.emissive_factor[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, MAX_EMISSIVE)
            } else {
                0.0
            };
        }
        self.emissive_factor[3] = 0.0;

        for c in &mut self.outline_color[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, 1.0)
            } else {
                0.08
            };
        }
        self.outline_color[3] = if self.outline_color[3].is_finite() {
            self.outline_color[3].clamp(0.0, MAX_OUTLINE_WIDTH)
        } else {
            0.0
        };

        self.toon_params[0] = if self.toon_params[0].is_finite() {
            self.toon_params[0].clamp(-1.0, 1.0)
        } else {
            0.0
        };
        self.toon_params[1] = if self.toon_params[1].is_finite() {
            self.toon_params[1].clamp(MIN_SHADE_BLUR, 1.0)
        } else {
            0.08
        };
        self.toon_params[2] = if self.toon_params[2].is_finite() {
            self.toon_params[2].clamp(0.0, 4.0)
        } else {
            0.0
        };
        self.toon_params[3] = if self.toon_params[3].is_finite() {
            self.toon_params[3].clamp(0.0, 2.0)
        } else {
            0.0
        };

        for c in &mut self.matcap_color[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, 1.0)
            } else {
                1.0
            };
        }
        self.matcap_color[3] = 0.0;

        self
    }
}

/// GPU uniform buffer holding `MaterialToonUniform` (updated without PSO rebuild).
pub struct MaterialToonGpu {
    pub buffer: wgpu::Buffer,
}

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
    #[allow(dead_code)] // Consumed by R1-4 Inspector/Material sync.
    pub fn upload(&self, queue: &wgpu::Queue, params: MaterialToonUniform) {
        let sanitized = params.sanitized();
        queue.write_buffer(&self.buffer, 0, bytemuck::bytes_of(&sanitized));
    }
}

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

/// Snapshot key used to skip material table rebuild & GPU upload when nothing changed (S18).
///
/// Tracks `(scene_ptr, mutation_rev)` for the frozen `Arc<SceneStore>` snapshot alongside
/// `pending_rev` and the active scalar draft. Because `SceneStoreSnapshot` holds the live
/// `Arc<SceneStore>` across steady frames, pointer equality + `mutation_rev` detects both
/// in-place mutations and full snapshot replacements without hashing the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MaterialSyncKey {
    scene_ptr: usize,
    mutation_rev: u64,
    pending_rev: u64,
    draft_entity: u32,
    draft_comp: u64,
    draft_field: u32,
    draft_value_bits: u32,
    volatile_rev: u64,
}

impl MaterialSyncKey {
    fn from_inputs(
        scene: &alchemy_shared_sim::SceneStore,
        pending: Option<&crate::pending_edits::PendingEditOverlay>,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
        volatile_rev: u64,
    ) -> Self {
        let (draft_entity, draft_comp, draft_field, draft_value_bits) = match draft {
            Some(crate::spatial_lens::frame_view::InspectorDraft::Scalar {
                entity_id,
                component_id: Some(cid),
                field_id,
                current_value,
                ..
            }) => (*entity_id, *cid, *field_id, current_value.to_bits()),
            _ => (0, 0, 0, 0),
        };
        Self {
            scene_ptr: scene as *const _ as usize,
            mutation_rev: scene.mutation_rev(),
            pending_rev: pending.map_or(0, |p| p.revision()),
            draft_entity,
            draft_comp,
            draft_field,
            draft_value_bits,
            volatile_rev,
        }
    }
}

/// CPU-side per-entity material table (PBS + Toon, deterministic last-wins per entity · S18).
///
/// Guarantees:
/// - Slot 0 of both `pbs_slots` and `toon_slots` is always the sanitized default material.
/// - When multiple enabled `Material` components are attached to the same live entity,
///   the one with the largest [`alchemy_shared_sim::ComponentId`] wins deterministically.
/// - [`Self::sync_from_scene`] returns `false` and performs zero work when the scene
///   generation, pending overlay revision, and active draft are unchanged.
pub struct MaterialTableCpu {
    last_key: Option<MaterialSyncKey>,
    pbs_slots: Vec<MaterialPbsUniform>,
    toon_slots: Vec<MaterialToonUniform>,
    entity_slots: std::collections::HashMap<u32, EntityMaterialSlot>,
    /// Reusable scratch buffers to avoid allocations during drag-scrub rebuilds (S18).
    scratch_winning: std::collections::HashMap<u32, u64>,
    scratch_owners: Vec<u32>,
    rebuild_count: u64,
}

impl Default for MaterialTableCpu {
    fn default() -> Self {
        Self {
            last_key: None,
            pbs_slots: vec![MaterialPbsUniform::default()],
            toon_slots: vec![MaterialToonUniform::default()],
            entity_slots: std::collections::HashMap::new(),
            scratch_winning: std::collections::HashMap::new(),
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

    #[inline]
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn rebuild_count(&self) -> u64 {
        self.rebuild_count
    }

    /// Rebuild slots from `scene` (+ optional uncommitted `pending` / `draft` overlay)
    /// only when inputs changed. Returns `true` if a GPU upload is required.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn sync_from_scene(
        &mut self,
        scene: &alchemy_shared_sim::SceneStore,
        pending: Option<&crate::pending_edits::PendingEditOverlay>,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
    ) -> bool {
        self.sync_from_scene_with_overrides(scene, pending, draft, None)
    }

    /// Rebuild slots from `scene`, applying optional Dual-AST Ring 2 volatile emissive
    /// overrides keyed by `ComponentId` without mutating Ring 1 `scene_rev` (S24).
    pub fn sync_from_scene_with_overrides(
        &mut self,
        scene: &alchemy_shared_sim::SceneStore,
        pending: Option<&crate::pending_edits::PendingEditOverlay>,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
        emissive_overrides: Option<(u64, &std::collections::HashMap<u64, [f32; 3]>)>,
    ) -> bool {
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{lookup_field_spec, ComponentKind, PropValue};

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
        self.entity_slots.clear();

        let empty_pending = crate::pending_edits::PendingEditOverlay::default();
        let pending_ref = pending.unwrap_or(&empty_pending);

        let spec_shader = lookup_field_spec(edit_field_id::MATERIAL_SHADER);
        let spec_metallic = lookup_field_spec(edit_field_id::MATERIAL_METALLIC);
        let spec_roughness = lookup_field_spec(edit_field_id::MATERIAL_ROUGHNESS);
        let spec_emissive = lookup_field_spec(edit_field_id::MATERIAL_EMISSIVE_RGBA);

        // `components_of_kind(Material)` yields attached components in ascending ComponentId order.
        // Pick the last enabled component per live entity deterministically (reusing scratch buffers).
        self.scratch_winning.clear();
        for comp in scene.components_of_kind(ComponentKind::Material) {
            if !comp.enabled || !scene.is_live(comp.owner) {
                continue;
            }
            self.scratch_winning.insert(comp.owner, comp.id);
        }

        // Sort owners ascending so slot assignment is deterministic across runs/peers.
        self.scratch_owners.clear();
        self.scratch_owners
            .extend(self.scratch_winning.keys().copied());
        self.scratch_owners.sort_unstable();

        for i in 0..self.scratch_owners.len() {
            let owner = self.scratch_owners[i];
            let cid = self.scratch_winning[&owner];
            let shader_kind = match spec_shader.map(|spec| {
                crate::spatial_lens::frame_view::resolve_component_field(
                    scene,
                    pending_ref,
                    draft,
                    owner,
                    cid,
                    spec,
                )
            }) {
                Some(PropValue::U32(s)) => s,
                _ => 0,
            };
            let metallic = match spec_metallic.map(|spec| {
                crate::spatial_lens::frame_view::resolve_component_field(
                    scene,
                    pending_ref,
                    draft,
                    owner,
                    cid,
                    spec,
                )
            }) {
                Some(PropValue::F32(m)) => m,
                _ => 0.0,
            };
            let roughness = match spec_roughness.map(|spec| {
                crate::spatial_lens::frame_view::resolve_component_field(
                    scene,
                    pending_ref,
                    draft,
                    owner,
                    cid,
                    spec,
                )
            }) {
                Some(PropValue::F32(r)) => r,
                _ => 0.5,
            };
            let emissive_rgba = match spec_emissive.map(|spec| {
                crate::spatial_lens::frame_view::resolve_component_field(
                    scene,
                    pending_ref,
                    draft,
                    owner,
                    cid,
                    spec,
                )
            }) {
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
                if let Some(ov) = map.get(&cid) {
                    if ov.iter().all(|v| v.is_finite()) {
                        emissive_factor = [ov[0].max(0.0), ov[1].max(0.0), ov[2].max(0.0), 0.0];
                    }
                }
            }
            let base_color_factor = scene.node_color_rgba(owner).unwrap_or([1.0, 1.0, 1.0, 1.0]);

            if shader_kind == 1 {
                if self.toon_slots.len() < MAX_MATERIAL_SLOTS {
                    let slot = self.toon_slots.len() as u32;
                    let toon = MaterialToonUniform {
                        base_color_factor,
                        emissive_factor,
                        ..Default::default()
                    }
                    .sanitized();
                    self.toon_slots.push(toon);
                    self.entity_slots
                        .insert(owner, EntityMaterialSlot::Toon(slot));
                } else {
                    self.entity_slots.insert(owner, EntityMaterialSlot::Toon(0));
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
                    .insert(owner, EntityMaterialSlot::Pbs(slot));
            } else {
                self.entity_slots.insert(owner, EntityMaterialSlot::Pbs(0));
            }
        }

        true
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
    #[allow(dead_code)]
    pub fn upload_if_dirty(
        &mut self,
        queue: &wgpu::Queue,
        scene: &alchemy_shared_sim::SceneStore,
        pending: Option<&crate::pending_edits::PendingEditOverlay>,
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
        pending: Option<&crate::pending_edits::PendingEditOverlay>,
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

    /// Return `(is_toon, dynamic_offset_bytes)` for `entity_id`.
    #[inline]
    pub fn resolve_entity_offset(&self, entity_id: u32) -> (bool, u32) {
        match self.cpu.resolve_entity(entity_id) {
            EntityMaterialSlot::Pbs(slot) => (false, slot * self.stride),
            EntityMaterialSlot::Toon(slot) => (true, slot * self.stride),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_pbs_uniform_matches_wgsl_alignment_and_size() {
        assert_eq!(std::mem::size_of::<MaterialPbsUniform>(), 48);
        assert_eq!(std::mem::size_of::<MaterialPbsUniform>() % 16, 0);
        assert_eq!(
            std::mem::offset_of!(MaterialPbsUniform, base_color_factor),
            0
        );
        assert_eq!(
            std::mem::offset_of!(MaterialPbsUniform, emissive_factor),
            16
        );
        assert_eq!(std::mem::offset_of!(MaterialPbsUniform, pbr_params), 32);
    }

    #[test]
    fn material_pbs_sanitizes_zero_roughness_and_non_finite() {
        let dirty = MaterialPbsUniform {
            base_color_factor: [-1.0, f32::NAN, 5.0, 2.5],
            emissive_factor: [-0.5, f32::NEG_INFINITY, 1e20, 99.0],
            pbr_params: [1.5, 0.0, -0.2, f32::NAN],
        };
        let clean = dirty.sanitized();

        assert_eq!(clean.base_color_factor, [0.0, 1.0, 1.0, 1.0]);
        assert_eq!(clean.emissive_factor, [0.0, 0.0, MAX_EMISSIVE, 0.0]);
        assert_eq!(clean.pbr_params[0], 1.0); // metallic clamped to 1.0
        assert_eq!(clean.pbr_params[1], MIN_ROUGHNESS); // roughness >= 0.04
        assert_eq!(clean.pbr_params[2], 0.0); // ao clamped to 0.0
        assert_eq!(clean.pbr_params[3], 1.0); // NaN normal_scale → 1.0

        // Non-finite roughness / metallic fall back safely.
        let nan_pbr = MaterialPbsUniform {
            pbr_params: [f32::NAN, f32::INFINITY, f32::NAN, -1.0],
            ..Default::default()
        }
        .sanitized();
        assert_eq!(nan_pbr.pbr_params, [0.0, 0.5, 1.0, 0.0]);
    }

    #[test]
    fn material_toon_uniform_matches_wgsl_alignment_and_size() {
        assert_eq!(std::mem::size_of::<MaterialToonUniform>(), 112);
        assert_eq!(std::mem::size_of::<MaterialToonUniform>() % 16, 0);
        assert_eq!(
            std::mem::offset_of!(MaterialToonUniform, base_color_factor),
            0
        );
        assert_eq!(std::mem::offset_of!(MaterialToonUniform, shade_color), 16);
        assert_eq!(std::mem::offset_of!(MaterialToonUniform, rim_color), 32);
        assert_eq!(
            std::mem::offset_of!(MaterialToonUniform, emissive_factor),
            48
        );
        assert_eq!(std::mem::offset_of!(MaterialToonUniform, outline_color), 64);
        assert_eq!(std::mem::offset_of!(MaterialToonUniform, toon_params), 80);
        assert_eq!(std::mem::offset_of!(MaterialToonUniform, matcap_color), 96);
    }

    #[test]
    fn material_toon_sanitizes_boundaries_and_non_finite() {
        let dirty = MaterialToonUniform {
            base_color_factor: [-1.0, f32::NAN, 3.0, 2.0],
            shade_color: [2.0, -0.5, f32::INFINITY, -1.0],
            rim_color: [-0.2, 5.0, f32::NAN, 0.0],
            emissive_factor: [-1.0, 1e12, f32::NAN, 42.0],
            outline_color: [2.0, -1.0, f32::NEG_INFINITY, 10.0],
            toon_params: [-5.0, 0.0, 99.0, -1.0],
            matcap_color: [f32::NAN, 2.0, -1.0, 7.0],
        };
        let clean = dirty.sanitized();

        assert_eq!(clean.base_color_factor, [0.0, 1.0, 1.0, 1.0]);
        assert_eq!(clean.shade_color, [1.0, 0.0, 0.65, 0.0]);
        assert_eq!(clean.rim_color, [0.0, 1.0, 1.0, 0.5]);
        assert_eq!(clean.emissive_factor, [0.0, MAX_EMISSIVE, 0.0, 0.0]);
        assert_eq!(clean.outline_color, [1.0, 0.0, 0.08, MAX_OUTLINE_WIDTH]);
        assert_eq!(clean.toon_params, [-1.0, MIN_SHADE_BLUR, 4.0, 0.0]);
        assert_eq!(clean.matcap_color, [1.0, 1.0, 0.0, 0.0]);

        // Non-finite fallbacks for all w / toon_params channels.
        let nan_toon = MaterialToonUniform {
            base_color_factor: [1.0, 1.0, 1.0, f32::NAN],
            shade_color: [0.5, 0.5, 0.5, f32::INFINITY],
            rim_color: [1.0, 1.0, 1.0, f32::NAN],
            outline_color: [0.1, 0.1, 0.1, f32::NEG_INFINITY],
            toon_params: [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN],
            ..Default::default()
        }
        .sanitized();
        assert_eq!(nan_toon.base_color_factor[3], 1.0);
        assert_eq!(nan_toon.shade_color[3], 1.0);
        assert_eq!(nan_toon.rim_color[3], 4.0);
        assert_eq!(nan_toon.outline_color[3], 0.0);
        assert_eq!(nan_toon.toon_params, [0.0, 0.08, 0.0, 0.0]);
    }

    #[test]
    fn s18_per_entity_pbs_metal_and_toon_emissive_coexist_independently() {
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

        let mut store = SceneStore::new();
        assert!(store.seed_node(10, None));
        assert!(store.seed_node(20, None));
        assert!(store.seed_node(30, None)); // no material -> default PBS slot 0

        // Entity 10: PBS metallic sphere (high metallic, low roughness).
        store.apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(1, 1),
            component_id: 100,
            owner: 10,
            kind: ComponentKind::Material,
        });
        store.apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(2, 1),
            component_id: 100,
            prop_key: edit_field_id::MATERIAL_SHADER,
            value: PropValue::U32(0),
        });
        store.apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(3, 1),
            component_id: 100,
            prop_key: edit_field_id::MATERIAL_METALLIC,
            value: PropValue::F32(0.95),
        });
        store.apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(4, 1),
            component_id: 100,
            prop_key: edit_field_id::MATERIAL_ROUGHNESS,
            value: PropValue::F32(0.08),
        });

        // Entity 20: Toon emissive box (shader=1, high emissive).
        store.apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(5, 1),
            component_id: 200,
            owner: 20,
            kind: ComponentKind::Material,
        });
        store.apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(6, 1),
            component_id: 200,
            prop_key: edit_field_id::MATERIAL_SHADER,
            value: PropValue::U32(1),
        });
        store.apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(7, 1),
            component_id: 200,
            prop_key: edit_field_id::MATERIAL_EMISSIVE_RGBA,
            value: PropValue::F32x4([0.2, 0.8, 1.0, 3.0]),
        });

        let mut table = MaterialTableCpu::default();
        assert!(table.sync_from_scene(&store, None, None));

        let EntityMaterialSlot::Pbs(pbs_slot) = table.resolve_entity(10) else {
            panic!("entity 10 must resolve to PBS");
        };
        assert_ne!(pbs_slot, 0);
        let pbs = table.pbs_slots()[pbs_slot as usize];
        assert!((pbs.pbr_params[0] - 0.95).abs() < 1e-5);
        assert!((pbs.pbr_params[1] - 0.08).abs() < 1e-5);

        let EntityMaterialSlot::Toon(toon_slot) = table.resolve_entity(20) else {
            panic!("entity 20 must resolve to Toon");
        };
        assert_ne!(toon_slot, 0);
        let toon = table.toon_slots()[toon_slot as usize];
        assert!((toon.emissive_factor[0] - 0.6).abs() < 1e-5);
        assert!((toon.emissive_factor[1] - 2.4).abs() < 1e-5);
        assert!((toon.emissive_factor[2] - 3.0).abs() < 1e-5);

        // Unassigned entity uses default PBS slot 0.
        assert_eq!(table.resolve_entity(30), EntityMaterialSlot::Pbs(0));
    }

    #[test]
    fn s18_unchanged_scene_generation_skips_material_rebuild() {
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

        let mut store = SceneStore::new();
        assert!(store.seed_node(1, None));
        store.apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(1, 1),
            component_id: 10,
            owner: 1,
            kind: ComponentKind::Material,
        });

        let mut table = MaterialTableCpu::default();
        assert!(table.sync_from_scene(&store, None, None));
        assert_eq!(table.rebuild_count(), 1);

        // Repeated calls with unchanged scene must skip rebuild & GPU upload.
        for _ in 0..10 {
            assert!(!table.sync_from_scene(&store, None, None));
        }
        assert_eq!(table.rebuild_count(), 1);
    }

    #[test]
    fn s18_draft_and_pending_preview_apply_and_rollback_on_reject() {
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

        let mut store = SceneStore::new();
        assert!(store.seed_node(1, None));
        store.apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(1, 1),
            component_id: 10,
            owner: 1,
            kind: ComponentKind::Material,
        });
        store.apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(2, 1),
            component_id: 10,
            prop_key: edit_field_id::MATERIAL_METALLIC,
            value: PropValue::F32(0.1),
        });

        let mut table = MaterialTableCpu::default();
        let mut pending = crate::pending_edits::PendingEditOverlay::default();
        pending.push(
            99,
            crate::pending_edits::PendingEditOp::SetComponentField {
                entity_id: 1,
                component_id: 10,
                field_id: edit_field_id::MATERIAL_METALLIC,
                value: PropValue::F32(0.85),
            },
        );

        // Pending edit reflects immediately.
        assert!(table.sync_from_scene(&store, Some(&pending), None));
        let EntityMaterialSlot::Pbs(slot) = table.resolve_entity(1) else {
            panic!("expected PBS");
        };
        assert!((table.pbs_slots()[slot as usize].pbr_params[0] - 0.85).abs() < 1e-5);

        // Reject removes pending entry -> automatically reverts to committed 0.1.
        assert!(pending.remove(99));
        assert!(table.sync_from_scene(&store, Some(&pending), None));
        let EntityMaterialSlot::Pbs(slot2) = table.resolve_entity(1) else {
            panic!("expected PBS");
        };
        assert!((table.pbs_slots()[slot2 as usize].pbr_params[0] - 0.1).abs() < 1e-5);
    }

    #[test]
    fn s24_volatile_emissive_override_applies_without_mutating_scene() {
        use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};
        use std::collections::HashMap;

        let mut store = SceneStore::new();
        assert!(store.seed_node(1, None));
        store.apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(1, 1),
            component_id: 10,
            owner: 1,
            kind: ComponentKind::Material,
        });
        let rev_before = store.mutation_rev();

        let mut table = MaterialTableCpu::default();
        let mut overrides = HashMap::new();
        overrides.insert(10u64, [2.0, 0.5, 0.25]);
        assert!(table.sync_from_scene_with_overrides(&store, None, None, Some((1, &overrides))));
        let EntityMaterialSlot::Pbs(slot) = table.resolve_entity(1) else {
            panic!("expected PBS");
        };
        let em = table.pbs_slots()[slot as usize].emissive_factor;
        assert!((em[0] - 2.0).abs() < 1e-5);
        assert!((em[1] - 0.5).abs() < 1e-5);
        assert!((em[2] - 0.25).abs() < 1e-5);
        assert_eq!(store.mutation_rev(), rev_before);
    }
}
