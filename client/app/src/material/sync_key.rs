//! Dirty-check snapshot key for [`super::cpu::MaterialTableCpu`] (S18).
//!
//! Guarantees: detects SceneStore snapshot swaps, in-place `mutation_rev` advances,
//! `PendingEditOverlay` revisions, active `InspectorDraft` scrub values, and Ring 2
//! volatile emissive override revisions without hashing the store.

/// Snapshot key used to skip material table rebuild & GPU upload when nothing changed (S18).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MaterialSyncKey {
    scene_ptr: usize,
    mutation_rev: u64,
    pending_rev: u64,
    draft_entity: u32,
    draft_comp: u64,
    draft_field: u32,
    draft_sub_hash: u64,
    draft_value_bits: [u32; 4],
    volatile_rev: u64,
}

#[inline]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

impl MaterialSyncKey {
    pub(super) fn from_inputs(
        scene: &alchemy_shared_sim::SceneStore,
        pending: Option<&alchemy_client_core::pending_edits::PendingEditOverlay>,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
        volatile_rev: u64,
    ) -> Self {
        use crate::spatial_lens::frame_view::InspectorDraft;
        let (draft_entity, draft_comp, draft_field, draft_sub_hash, draft_value_bits) = match draft
        {
            Some(InspectorDraft::Scalar {
                entity_id,
                component_id: Some(cid),
                field_id,
                current_value,
                ..
            }) => (
                *entity_id,
                *cid,
                *field_id,
                0,
                [current_value.to_bits(), 0, 0, 0],
            ),
            Some(InspectorDraft::U32Scalar {
                entity_id,
                component_id,
                field_id,
                current_value,
                ..
            }) => (
                *entity_id,
                *component_id,
                *field_id,
                0,
                [*current_value, 0, 0, 0],
            ),
            Some(InspectorDraft::F32x4Element {
                entity_id,
                component_id,
                field_id,
                current_vec,
                ..
            }) => (
                *entity_id,
                *component_id,
                *field_id,
                0,
                [
                    current_vec[0].to_bits(),
                    current_vec[1].to_bits(),
                    current_vec[2].to_bits(),
                    current_vec[3].to_bits(),
                ],
            ),
            Some(InspectorDraft::DynamicShaderParam {
                entity_id,
                component_id,
                param_name,
                current_value,
                ..
            }) => (
                *entity_id,
                *component_id,
                alchemy_protocol::edit_field_id::MATERIAL_DYNAMIC_PARAMS,
                fnv1a_64(param_name.as_bytes()),
                [
                    current_value[0].to_bits(),
                    current_value[1].to_bits(),
                    current_value[2].to_bits(),
                    current_value[3].to_bits(),
                ],
            ),
            _ => (0, 0, 0, 0, [0; 4]),
        };
        Self {
            scene_ptr: scene as *const _ as usize,
            mutation_rev: scene.mutation_rev(),
            pending_rev: pending.map_or(0, |p| p.revision()),
            draft_entity,
            draft_comp,
            draft_field,
            draft_sub_hash,
            draft_value_bits,
            volatile_rev,
        }
    }
}

/// Static `(RenderMode, CullMode)` pipeline selector for Toon draws (s-1046).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ToonPipelineVariant {
    pub render_mode: alchemy_shared_sim::LilToonRenderMode,
    pub cull_mode: alchemy_shared_sim::LilToonCullMode,
}

impl ToonPipelineVariant {
    /// Legacy `Material` (`MATERIAL_SHADER = 1`) default preserving double-sided opaque rendering.
    #[inline]
    #[must_use]
    pub const fn legacy_default() -> Self {
        Self {
            render_mode: alchemy_shared_sim::LilToonRenderMode::Opaque,
            cull_mode: alchemy_shared_sim::LilToonCullMode::Off,
        }
    }
}
