//! Resonite-style reference grab payloads and fail-closed validation (`EntityRef` / `ComponentRef` · s-905).
//!
//! Guarantees:
//! - Strict type matching (`Entity` -> `EntityRef`, `Component` -> `ComponentRef`; no implicit
//!   component-to-parent-entity coercion).
//! - Fail-closed re-validation against [`SceneStore`] and [`lookup_field_spec`] for live status,
//!   `attached`, `enabled` (when role-constrained), `ComponentRole`, `read_only`, and Canvas-driven
//!   `BoxCollider` lock.
//!
//! Non-guarantees:
//! - Network synchronization of held grab tokens (strictly client-local volatile state).
//! - Drop-on-release reference application (application fires exclusively on Primary interact).

use alchemy_shared_sim::{
    lookup_field_spec, ComponentKind, ComponentSpec, FieldValueKind, PropValue, SceneStore,
};

use super::super::super::binding::{
    decode_hierarchy_binding, decode_inspector_binding, InspectorSection, COMP_FIELD_SUB_PRIMARY,
    COMP_HEADER_COLLAPSE,
};
use super::super::super::frame_view::FrameViewPair;
use super::model::{InspectorAction, SpatialLensState};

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
                FieldValueKind::ComponentRef { accepts },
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
        if self.read_only || binding == 0 {
            return None;
        }
        let eid = self.selected_entity_id?;
        if eid == 0 || !frame.scene.is_live(eid) {
            return None;
        }
        let dec = decode_inspector_binding(binding)?;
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
}
