//! Resonite-style reference grab payloads, fail-closed validation, and Hierarchy drop-Reparent
//! (`EntityRef` / `ComponentRef` · s-905 / s-906).
//!
//! Guarantees:
//! - Strict type matching (`Entity` -> `EntityRef`, `Component` -> `ComponentRef`; no implicit
//!   component-to-parent-entity coercion).
//! - Fail-closed re-validation against [`SceneStore`] and [`lookup_field_spec`] for live status,
//!   `attached`, `enabled` (when role-constrained), `ComponentRole`, `read_only`, and Canvas-driven
//!   `BoxCollider` lock.
//! - Drop-on-release Hierarchy Reparent (`GrabbedRefPayload::Entity` only) rejects self,
//!   descendants (visited-guarded ancestor walk), current parent (no-op), non-live source/target,
//!   and `read_only` panels fail-closed.
//!
//! Non-guarantees:
//! - Network synchronization of held grab tokens (strictly client-local volatile state).
//! - Drop-on-release reference application (application fires exclusively on Primary interact).
//! - Sibling ordering or Component drag-and-drop relocation.

use alchemy_shared_sim::{
    lookup_field_spec, ComponentKind, ComponentSpec, FieldValueKind, PropValue, SceneStore,
};

use super::super::super::binding::{
    decode_hierarchy_binding, decode_inspector_binding, InspectorSection, COMP_FIELD_SUB_PRIMARY,
    COMP_HEADER_COLLAPSE,
};
use super::super::super::frame_view::FrameViewPair;
use super::super::bindings::INSPECT_ACTION_REPARENT_ROOT;
use super::model::{InspectorAction, SpatialLensState};

/// Maximum ancestor hops inspected during drop-Reparent cycle checks (matches `SceneStore` bound).
const MAX_REPARENT_HOPS: usize = 64;

/// Payload carried by a locally grabbed Inspector reference token (s-905).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrabbedRefPayload {
    /// Grabbed from a Hierarchy entity row (`EntityRef`).
    Entity { entity_id: u32 },
    /// Grabbed from a Component card header (`ComponentRef`).
    Component {
        owner_entity_id: u32,
        component_id: u64,
        kind: ComponentKind,
    },
}

/// Controller-scoped local volatile reference grab state (panel-crossing · s-905).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldRefGrab {
    pub payload: GrabbedRefPayload,
    /// Shared `SceneInspector` Slot entity ID where the grab originated (`None` for local panel).
    pub source_slot_entity_id: Option<u32>,
}

impl GrabbedRefPayload {
    /// True iff `self` is strictly compatible with `field_kind` on the current `scene` (fail-closed).
    ///
    /// - `FieldValueKind::EntityRef`: requires `Self::Entity` with a live non-zero `entity_id`.
    /// - `FieldValueKind::ComponentRef { accepts: Some(role) }`: requires `Self::Component` that is
    ///   live, `attached`, `enabled`, and matches `role`.
    /// - `FieldValueKind::ComponentRef { accepts: None }`: requires `Self::Component` that is live
    ///   and `attached` (allowing `enabled == false` targets such as initially-OFF Lights for Logic).
    #[inline]
    pub fn accepts_field(self, scene: &SceneStore, field_kind: FieldValueKind) -> bool {
        match (self, field_kind) {
            (Self::Entity { entity_id }, FieldValueKind::EntityRef) => {
                entity_id != 0 && scene.is_live(entity_id)
            }
            (
                Self::Component {
                    owner_entity_id,
                    component_id,
                    kind,
                },
                FieldValueKind::ComponentRef { accepts }
                | FieldValueKind::ComponentRefList { accepts, .. },
            ) => {
                if owner_entity_id == 0 || component_id == 0 || !scene.is_live(owner_entity_id) {
                    return false;
                }
                let Some(comp) = scene.component(component_id) else {
                    return false;
                };
                if !comp.attached || comp.owner != owner_entity_id || comp.kind != kind {
                    return false;
                }
                match accepts {
                    Some(role) => comp.enabled && comp.kind.role() == role,
                    None => true,
                }
            }
            _ => false,
        }
    }

    /// Validate `self` against the single-source-of-truth [`lookup_field_spec`] for `field_id`
    /// and convert to a [`PropValue`] on success.
    #[inline]
    pub fn validate_for_field_id(self, scene: &SceneStore, field_id: u32) -> Option<PropValue> {
        let spec = lookup_field_spec(field_id)?;
        if !self.accepts_field(scene, spec.kind) {
            return None;
        }
        Some(match self {
            Self::Entity { entity_id } => PropValue::EntityRef(entity_id),
            Self::Component { component_id, .. } => PropValue::ComponentRef(component_id),
        })
    }

    /// True iff dropping `self` onto `new_parent_entity_id` (`0` = Root) is a valid, non-cyclic,
    /// non-noop Hierarchy Reparent on `scene` (fail-closed · s-906).
    ///
    /// Rejects:
    /// - `Self::Component` (only `Self::Entity` can be reparented via Hierarchy drop).
    /// - Non-live source (`child_id == 0 || !scene.is_live(child_id)`).
    /// - Non-live target (`new_parent_entity_id != 0 && !scene.is_live(new_parent_entity_id)`).
    /// - Self-parenting (`child_id == new_parent_entity_id`).
    /// - Descendant target (cycle, checked via visited-guarded ancestor walk bounded by
    ///   [`MAX_REPARENT_HOPS`]; corrupt cycles or overly deep chains also fail closed).
    /// - No-op drop onto the entity's current parent (including root child onto `* Root`).
    pub fn can_reparent_to(self, scene: &SceneStore, new_parent_entity_id: u32) -> bool {
        let Self::Entity {
            entity_id: child_id,
        } = self
        else {
            return false;
        };
        if child_id == 0 || !scene.is_live(child_id) {
            return false;
        }
        if new_parent_entity_id != 0 {
            if !scene.is_live(new_parent_entity_id) || child_id == new_parent_entity_id {
                return false;
            }
            let mut visited = [0u32; MAX_REPARENT_HOPS];
            let mut visited_len = 0usize;
            let mut cur = new_parent_entity_id;
            loop {
                if cur == child_id {
                    return false;
                }
                if visited[..visited_len].contains(&cur) || visited_len >= MAX_REPARENT_HOPS {
                    return false;
                }
                visited[visited_len] = cur;
                visited_len += 1;
                match scene.parent(cur) {
                    Some(parent) if parent != 0 => cur = parent,
                    _ => break,
                }
            }
        }
        let current_parent = scene.parent(child_id).unwrap_or(0);
        current_parent != new_parent_entity_id
    }
}

impl SpatialLensState {
    /// Resolve a grabbable reference (`Entity` or `Component`) from `binding` on this panel (s-905).
    ///
    /// Returns `Some` only for Hierarchy entity rows and Component card header bars when this panel
    /// is interactive (`!read_only`) and the target is live/attached. Returns `None` for panel
    /// margins, collapse chevrons, buttons, or fields so normal world/panel Grab still runs.
    pub fn resolve_grabbable_ref(
        &mut self,
        binding: u32,
        frame: &FrameViewPair,
    ) -> Option<GrabbedRefPayload> {
        if self.read_only || binding == 0 {
            return None;
        }
        if let Some(vis_idx) = decode_hierarchy_binding(binding) {
            let row = self
                .ensure_hierarchy_cache(frame)
                .get(vis_idx as usize)
                .copied()?;
            if row.entity_id != 0 && frame.scene.is_live(row.entity_id) {
                return Some(GrabbedRefPayload::Entity {
                    entity_id: row.entity_id,
                });
            }
            return None;
        }
        let dec = decode_inspector_binding(binding)?;
        if dec.section == InspectorSection::ComponentHeader && dec.sub_slot == COMP_HEADER_COLLAPSE
        {
            let eid = self.selected_entity_id?;
            if eid == 0 || !frame.scene.is_live(eid) {
                return None;
            }
            let comp = frame
                .scene
                .entity_components(eid)
                .nth(dec.comp_slot as usize)?;
            if !comp.attached || comp.id == 0 {
                return None;
            }
            return Some(GrabbedRefPayload::Component {
                owner_entity_id: eid,
                component_id: comp.id,
                kind: comp.kind,
            });
        }
        None
    }

    /// Try to apply `held` to a reference field at `binding` on this panel (Primary interact · s-905).
    ///
    /// Fail-closed on `read_only`, non-live owner/target, detached component, role mismatch,
    /// disabled component when role-constrained, type mismatch, or Canvas-driven Driven lock.
    pub fn try_apply_held_ref_at_binding(
        &self,
        binding: u32,
        held: HeldRefGrab,
        frame: &FrameViewPair,
    ) -> Option<InspectorAction> {
        let empty = alchemy_client_core::pending_edits::PendingEditOverlay::default();
        self.try_apply_held_ref_at_binding_with_pending(binding, held, frame, &empty)
    }

    /// Variant of [`Self::try_apply_held_ref_at_binding`] that threads the live
    /// `PendingEditOverlay` so dynamic shader parameters resolve under the full 4-tier overlay
    /// without clobbering uncommitted sibling parameter edits (s-1050).
    pub fn try_apply_held_ref_at_binding_with_pending(
        &self,
        binding: u32,
        held: HeldRefGrab,
        frame: &FrameViewPair,
        pending: &alchemy_client_core::pending_edits::PendingEditOverlay,
    ) -> Option<InspectorAction> {
        if self.read_only || binding == 0 {
            return None;
        }
        let eid = self.selected_entity_id?;
        if eid == 0 || !frame.scene.is_live(eid) {
            return None;
        }
        let dec = decode_inspector_binding(binding)?;
        if dec.section == InspectorSection::DynamicShaderParam {
            if dec.sub_slot != COMP_FIELD_SUB_PRIMARY
                || dec.field_idx < super::super::super::binding::DYNAMIC_SHADER_TEX_FIELD_BASE
            {
                return None;
            }
            let tex_idx = (dec.field_idx
                - super::super::super::binding::DYNAMIC_SHADER_TEX_FIELD_BASE)
                as usize;
            let comp = frame
                .scene
                .entity_components(eid)
                .nth(dec.comp_slot as usize)?;
            if !comp.attached || comp.kind != ComponentKind::Material {
                return None;
            }
            let schema = super::super::inspector_fields::dynamic_shader_params::resolve_material_shader_schema(
                &frame.scene,
                pending,
                None,
                eid,
                comp.id,
            )?;
            let decl = schema.textures.get(tex_idx)?;
            return super::dynamic_param_scrub::apply_held_ref_to_dynamic_tex(
                eid, comp.id, &decl.name, held, frame, pending,
            );
        }
        if dec.section == InspectorSection::MeshMaterialSlot {
            if dec.sub_slot != COMP_FIELD_SUB_PRIMARY {
                return None;
            }
            let slot_idx = dec.field_idx as usize;
            if slot_idx >= alchemy_protocol::MAX_MESH_MATERIAL_SLOTS {
                return None;
            }
            let comp = frame
                .scene
                .entity_components(eid)
                .nth(dec.comp_slot as usize)?;
            if !comp.attached || comp.kind != ComponentKind::MeshRenderer {
                return None;
            }
            if !held.payload.accepts_field(
                &frame.scene,
                FieldValueKind::ComponentRef {
                    accepts: Some(alchemy_shared_sim::ComponentRole::Material),
                },
            ) {
                return None;
            }
            let GrabbedRefPayload::Component {
                component_id: target_cid,
                ..
            } = held.payload
            else {
                return None;
            };
            let mut slots =
                super::super::inspector_fields::mesh_material_slots::resolve_mesh_material_slots(
                    &frame.scene,
                    pending,
                    self.draft.as_ref(),
                    eid,
                    comp.id,
                );
            if slots.len() <= slot_idx {
                slots.resize(slot_idx + 1, 0);
            }
            slots[slot_idx] = target_cid;
            let value =
                super::super::inspector_fields::mesh_material_slots::encode_mesh_material_slots_value(
                    &slots,
                )?;
            return Some(InspectorAction::SetComponentField {
                entity_id: eid,
                component_id: comp.id,
                field_id: alchemy_protocol::edit_field_id::MESH_RENDERER_MATERIALS,
                value,
            });
        }
        if dec.section != InspectorSection::ComponentField || dec.sub_slot != COMP_FIELD_SUB_PRIMARY
        {
            return None;
        }
        let comp = frame
            .scene
            .entity_components(eid)
            .nth(dec.comp_slot as usize)?;
        if !comp.attached {
            return None;
        }
        let spec = ComponentSpec::lookup(comp.kind)
            .fields
            .get(dec.field_idx as usize)?;
        if !matches!(
            spec.kind,
            FieldValueKind::EntityRef | FieldValueKind::ComponentRef { .. }
        ) {
            return None;
        }
        if alchemy_shared_sim::is_box_collider_field_driven(&frame.scene, comp.id, spec.field_id) {
            return None;
        }
        if !held.payload.accepts_field(&frame.scene, spec.kind) {
            return None;
        }
        let value = held
            .payload
            .validate_for_field_id(&frame.scene, spec.field_id)?;
        Some(InspectorAction::SetComponentField {
            entity_id: eid,
            component_id: comp.id,
            field_id: spec.field_id,
            value,
        })
    }

    /// Try to emit `InspectorAction::ReparentNode` when releasing `held` over a Hierarchy entity
    /// row or `* Root` (`INSPECT_ACTION_REPARENT_ROOT`) on this panel (s-906).
    ///
    /// Fail-closed on `read_only`, `Component` payloads, non-Hierarchy bindings (such as reference
    /// fields or margins), self/descendant cycles, current-parent no-ops, and non-live entities.
    pub fn try_drop_reparent_at_binding(
        &mut self,
        binding: u32,
        held: HeldRefGrab,
        frame: &FrameViewPair,
    ) -> Option<InspectorAction> {
        if self.read_only || binding == 0 {
            return None;
        }
        let GrabbedRefPayload::Entity {
            entity_id: child_id,
        } = held.payload
        else {
            return None;
        };
        let new_parent_entity_id = if binding == INSPECT_ACTION_REPARENT_ROOT {
            0
        } else {
            let vis_idx = decode_hierarchy_binding(binding)?;
            self.ensure_hierarchy_cache(frame)
                .get(vis_idx as usize)?
                .entity_id
        };
        if !held
            .payload
            .can_reparent_to(&frame.scene, new_parent_entity_id)
        {
            return None;
        }
        Some(InspectorAction::ReparentNode {
            child_entity_id: child_id,
            new_parent_entity_id,
        })
    }
}
