//! Reference-bind state and role-constrained target resolution (`EntityRef` / `ComponentRef` · S15 / s-770).
//!
//! Guarantees: fail-closed role validation against [`lookup_field_spec`] for both `[Pick]` buttons
//! and 3D laser / Hierarchy clicks.
//! Non-guarantees: UI layout or network proposal signing.

use alchemy_shared_sim::{lookup_field_spec, ComponentKind, ComponentRole, PropValue};

use super::super::super::frame_view::FrameViewPair;
use super::model::{InspectorAction, SpatialLensState};

/// Target kind for a pending reference bind in Spatial Lens (S15 / s-770).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefBindTarget {
    /// Binding an `EntityRef` field.
    Entity,
    /// Binding a `ComponentRef` field; `accepts = Some(role)` filters candidates to `role`.
    Component { accepts: Option<ComponentRole> },
}

/// Active laser / Hierarchy / Component-row reference bind request (S15 / s-770).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefBindPending {
    pub owner_entity_id: u32,
    pub component_id: u64,
    pub field_id: u32,
    pub target: RefBindTarget,
}

impl RefBindPending {
    /// True when binding a `ComponentRef` field (as opposed to `EntityRef`).
    #[inline]
    pub const fn is_component_ref(self) -> bool {
        matches!(self.target, RefBindTarget::Component { .. })
    }

    /// Resolve the single-source-of-truth accepted [`ComponentRole`] filter from
    /// [`lookup_field_spec`], failing closed if `self.target` disagrees with the field spec.
    #[inline]
    pub fn validated_component_accepts(self) -> Option<Option<ComponentRole>> {
        let RefBindTarget::Component { accepts } = self.target else {
            return None;
        };
        let spec_accepts =
            lookup_field_spec(self.field_id).and_then(|s| s.kind.component_ref_accepts())?;
        (accepts == spec_accepts).then_some(spec_accepts)
    }

    /// True iff a live entity's component record `(kind, attached, enabled)` is eligible for
    /// `[Pick]` or 3D-pick binding under this pending request (S15 / s-770).
    ///
    /// - Role-constrained `ComponentRef { accepts: Some(role) }` (e.g. `MeshRenderer.Mesh` /
    ///   `Material`): requires `attached && enabled && kind.role() == role` to stay aligned with
    ///   [`alchemy_shared_sim::resolve_component_ref_by_role`].
    /// - Unconstrained `ComponentRef { accepts: None }` (e.g. `Logic.SOURCE/TARGET_COMPONENT`):
    ///   requires `attached`, intentionally allowing `enabled == false` targets so S15 gimmicks
    ///   can bind an initially-OFF `Light` and toggle it on via pulse.
    #[inline]
    pub fn accepts_component_candidate(
        self,
        kind: ComponentKind,
        attached: bool,
        enabled: bool,
    ) -> bool {
        if !attached {
            return false;
        }
        let Some(accepts) = self.validated_component_accepts() else {
            return false;
        };
        match accepts {
            Some(role) => enabled && kind.role() == role,
            None => true,
        }
    }
}

/// Choose the most appropriate live component on `target_entity_id` when binding a
/// `ComponentRef` field via a 3D laser pick or Hierarchy row click (S15 / s-770).
///
/// - Role-constrained `ComponentRef { accepts: Some(role) }`: fail-closed on both role and
///   `enabled` (mirrors [`alchemy_shared_sim::resolve_component_ref_by_role`]).
/// - Unconstrained `ComponentRef { accepts: None }` (Logic): preserves S15 preference order,
///   preferring enabled components first and allowing initially-disabled targets (e.g. an OFF
///   `Light` driven by a `Logic` toggle).
pub(super) fn resolve_preferred_component_ref_for_field(
    scene: &alchemy_shared_sim::SceneStore,
    target_entity_id: u32,
    field_id: u32,
) -> Option<u64> {
    if !scene.is_live(target_entity_id) {
        return None;
    }
    let accepts = lookup_field_spec(field_id).and_then(|s| s.kind.component_ref_accepts())?;
    if let Some(required_role) = accepts {
        // Role-constrained field (e.g. MeshRenderer.Mesh / Material): delegate to shared-sim SSoT
        // for deterministic minimum ComponentId selection among live enabled matching-role comps.
        return alchemy_shared_sim::entity_first_enabled_component_by_role(
            scene,
            target_entity_id,
            Some(required_role),
        );
    }
    // Unconstrained ComponentRef (e.g. Logic SOURCE/TARGET_COMPONENT): enabled-first S15 order,
    // allowing disabled targets (e.g. initially-OFF Light toggled by Logic).
    let preferred: &[ComponentKind] = match field_id {
        alchemy_protocol::edit_field_id::LOGIC_SOURCE_COMPONENT => &[ComponentKind::Logic],
        alchemy_protocol::edit_field_id::LOGIC_TARGET_COMPONENT => &[
            ComponentKind::Light,
            ComponentKind::Material,
            ComponentKind::Logic,
        ],
        _ => &[],
    };
    for &wanted in preferred {
        if let Some(comp) = scene
            .entity_components(target_entity_id)
            .find(|c| c.attached && c.enabled && c.kind == wanted)
        {
            return Some(comp.id);
        }
    }
    for &wanted in preferred {
        if let Some(comp) = scene
            .entity_components(target_entity_id)
            .find(|c| c.attached && c.kind == wanted)
        {
            return Some(comp.id);
        }
    }
    scene
        .entity_components(target_entity_id)
        .find(|c| c.attached && c.enabled)
        .or_else(|| {
            scene
                .entity_components(target_entity_id)
                .find(|c| c.attached)
        })
        .map(|c| c.id)
}

impl SpatialLensState {
    /// True while waiting for a 3D laser pick, Hierarchy click, or Component `[Pick]` to bind a reference (S15).
    #[inline]
    pub fn is_ref_bind_pending(&self) -> bool {
        self.ref_bind_pending.is_some()
    }

    /// Cancel an active reference bind request; returns true if one was active (S15).
    #[inline]
    pub fn cancel_ref_bind(&mut self) -> bool {
        self.ref_bind_pending.take().is_some()
    }

    /// Complete a pending `EntityRef` / `ComponentRef` bind against `target_entity_id` (3D laser or Hierarchy · S15).
    ///
    /// If binding a `ComponentRef` and `target_entity_id` has no live component attached,
    /// keeps the bind mode pending and returns `None` so the user can point at another target.
    pub fn try_complete_world_ref_bind(
        &mut self,
        target_entity_id: u32,
        frame: &FrameViewPair,
    ) -> Option<InspectorAction> {
        let pending = self.ref_bind_pending?;
        if target_entity_id == 0 || !frame.scene.is_live(target_entity_id) {
            return None;
        }
        if pending.is_component_ref() {
            pending.validated_component_accepts()?;
            let cid = resolve_preferred_component_ref_for_field(
                &frame.scene,
                target_entity_id,
                pending.field_id,
            )?;
            let target_comp = frame.scene.component(cid)?;
            if !pending.accepts_component_candidate(
                target_comp.kind,
                target_comp.attached,
                target_comp.enabled,
            ) {
                return None;
            }
            self.ref_bind_pending = None;
            Some(InspectorAction::SetComponentField {
                entity_id: pending.owner_entity_id,
                component_id: pending.component_id,
                field_id: pending.field_id,
                value: PropValue::ComponentRef(cid),
            })
        } else {
            self.ref_bind_pending = None;
            Some(InspectorAction::SetComponentField {
                entity_id: pending.owner_entity_id,
                component_id: pending.component_id,
                field_id: pending.field_id,
                value: PropValue::EntityRef(target_entity_id),
            })
        }
    }
}
