//! Exact `u32` horizontal scrub helpers for `FieldValueKind::U32Range` fields (s-909).
//!
//! Guarantees: preserves full 32-bit integer precision above `2^24` (avoiding `f32` mantissa loss),
//! rejects `min >= max` or non-finite deltas fail-closed, and validates every emitted `PropValue`.
//! Non-guarantees: layout or pointer hit-testing (owned by `spatial_lens::extract`).

use alchemy_client_core::pending_edits::PendingEditOverlay;
use alchemy_shared_sim::{ComponentId, EntityId, FieldSpec, PropValue};

use super::model::InspectorAction;
use crate::spatial_lens::frame_view::{resolve_component_field, FrameViewPair, InspectorDraft};

/// Compute the next exact [`InspectorDraft::U32Scalar`] for a `U32Range` horizontal drag.
/// Returns `None` fail-closed when `min >= max`, `du_px` is non-finite, or field validation fails.
#[allow(clippy::too_many_arguments)]
pub(super) fn next_u32_range_draft(
    current_draft: Option<&InspectorDraft>,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    entity_id: EntityId,
    component_id: ComponentId,
    spec: &FieldSpec,
    sub_slot: u8,
    binding: u32,
    start_u: f32,
    du_px: f32,
    min: u32,
    max: u32,
) -> Option<InspectorDraft> {
    if min >= max || !du_px.is_finite() {
        return None;
    }
    let base_u32 = match current_draft {
        Some(InspectorDraft::U32Scalar {
            entity_id: d_eid,
            component_id: d_cid,
            field_id: d_fid,
            base_value,
            ..
        }) if *d_eid == entity_id && *d_cid == component_id && *d_fid == spec.field_id => {
            *base_value
        }
        _ => match resolve_component_field(
            &frame.scene,
            pending,
            None,
            entity_id,
            component_id,
            spec,
        ) {
            PropValue::U32(v) => v,
            _ => return None,
        },
    };
    let delta = f64::from(du_px)
        .round()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i64;
    let next = i64::from(base_u32)
        .saturating_add(delta)
        .clamp(i64::from(min), i64::from(max)) as u32;
    if !(spec.validate)(&PropValue::U32(next)) {
        return None;
    }
    Some(InspectorDraft::U32Scalar {
        entity_id,
        component_id,
        field_id: spec.field_id,
        sub_slot,
        binding,
        start_u,
        base_value: base_u32,
        current_value: next,
    })
}

/// Validate `value` against the registered [`FieldSpec`] before emitting `SetComponentField`.
pub(super) fn validated_component_field(
    entity_id: EntityId,
    component_id: ComponentId,
    field_id: u32,
    value: PropValue,
) -> Option<InspectorAction> {
    let valid =
        alchemy_shared_sim::lookup_field_spec(field_id).is_some_and(|spec| (spec.validate)(&value));
    valid.then_some(InspectorAction::SetComponentField {
        entity_id,
        component_id,
        field_id,
        value,
    })
}
