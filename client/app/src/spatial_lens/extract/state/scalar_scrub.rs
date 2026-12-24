//! Horizontal scalar scrub draft updates and commit actions for Component Float / Rot / Scale fields.
//!
//! Guarantees: finite clamped scalar draft updates without mutating `SceneStore`, and
//! delta-filtered `InspectorAction` emission on drag release.
//! Non-guarantees: 2D POS scrub handling (handled in `controller::tick`).

use alchemy_client_core::pending_edits::PendingEditOverlay;
use alchemy_shared_sim::{ComponentSpec, FieldValueKind, PropValue};

use super::super::super::binding::{
    decode_inspector_binding, InspectorSection, SLOT_ATTR_ROT, SLOT_ATTR_SCALE,
};
use super::super::super::frame_view::{resolve_component_field, FrameViewPair, InspectorDraft};
use super::super::layout::row_id_for_entity;
use super::model::{euler_deg_to_quat, quat_to_euler_deg, InspectorAction, SpatialLensState};
use crate::sync::epoch_view::EpochViewState;

impl SpatialLensState {
    /// Read current scalar value for a ComponentField Float or SlotAttr Rot/Scale binding (S7 / S13).
    pub fn scalar_value_for_binding(
        &self,
        binding: u32,
        frame: &FrameViewPair,
        pending: &PendingEditOverlay,
        epoch: &EpochViewState,
    ) -> Option<f32> {
        let eid = self.selected_entity_id?;
        let dec = decode_inspector_binding(binding)?;
        if dec.section == InspectorSection::SlotAttr {
            let row_id = row_id_for_entity(epoch, eid)?;
            let curr = epoch.snapshots.load_curr();
            let xf = curr.world_transforms.get(row_id as usize)?;
            return match dec.field_idx {
                SLOT_ATTR_ROT => {
                    let deg = quat_to_euler_deg(xf.rotation);
                    deg.get(dec.sub_slot as usize).map(|&v| v as f32)
                }
                SLOT_ATTR_SCALE => xf.scale.get(dec.sub_slot as usize).copied(),
                _ => None,
            };
        }
        if dec.section == InspectorSection::DynamicShaderParam {
            return super::dynamic_param_scrub::dynamic_param_scalar_value(
                eid,
                dec,
                frame,
                pending,
                self.draft.as_ref(),
            );
        }
        if dec.section != InspectorSection::ComponentField {
            return None;
        }
        let comp = frame
            .scene
            .entity_components(eid)
            .nth(dec.comp_slot as usize)?;
        let spec = ComponentSpec::lookup(comp.kind)
            .fields
            .get(dec.field_idx as usize)?;
        if alchemy_shared_sim::is_box_collider_field_driven(&frame.scene, comp.id, spec.field_id) {
            return None;
        }
        match spec.kind {
            FieldValueKind::F32Range { .. } | FieldValueKind::F32Positive => {
                match resolve_component_field(
                    &frame.scene,
                    pending,
                    self.draft.as_ref(),
                    eid,
                    comp.id,
                    spec,
                ) {
                    PropValue::F32(v) => Some(v),
                    _ => None,
                }
            }
            FieldValueKind::U32Range { .. } => match resolve_component_field(
                &frame.scene,
                pending,
                self.draft.as_ref(),
                eid,
                comp.id,
                spec,
            ) {
                PropValue::U32(v) => Some(v as f32),
                _ => None,
            },
            FieldValueKind::F32x3 => {
                let axis = usize::from(dec.sub_slot);
                if axis >= 3 {
                    return None;
                }
                match resolve_component_field(
                    &frame.scene,
                    pending,
                    self.draft.as_ref(),
                    eid,
                    comp.id,
                    spec,
                ) {
                    PropValue::F32x3(v) => v.get(axis).copied(),
                    _ => None,
                }
            }
            FieldValueKind::F32x4 { .. } => {
                let axis = usize::from(dec.sub_slot);
                if axis >= 4 {
                    return None;
                }
                match resolve_component_field(
                    &frame.scene,
                    pending,
                    self.draft.as_ref(),
                    eid,
                    comp.id,
                    spec,
                ) {
                    PropValue::F32x4(v) => v.get(axis).copied(),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Apply horizontal drag delta (px) to a ComponentField Float/F32x4 or SlotAttr Rot/Scale draft (S7 / S13 / S866).
    ///
    /// For `FieldValueKind::F32x4`, `base_vec` is resolved via `resolve_component_field`
    /// (`Pending > Published > Default`) so in-flight pending edits on other axes are preserved.
    /// Out-of-range or validator-rejected candidates fail closed (`false`) without overwriting
    /// any previously valid draft (if no valid draft exists yet, release commits nothing).
    pub fn apply_scalar_drag_for_binding(
        &mut self,
        binding: u32,
        frame: &FrameViewPair,
        pending: &PendingEditOverlay,
        base_value: f32,
        start_u: f32,
        du_px: f32,
    ) -> bool {
        if !base_value.is_finite() || !du_px.is_finite() {
            return false;
        }
        let Some(eid) = self.selected_entity_id else {
            return false;
        };
        let Some(dec) = decode_inspector_binding(binding) else {
            return false;
        };
        if dec.section == InspectorSection::SlotAttr {
            let (field_id, step, min_v, max_v) = match (dec.field_idx, dec.sub_slot) {
                (SLOT_ATTR_ROT, 0..=2) => (
                    alchemy_protocol::edit_field_id::ROT_QUAT,
                    0.5_f32,
                    -360.0_f32,
                    360.0_f32,
                ),
                (SLOT_ATTR_SCALE, 0) => (
                    alchemy_protocol::edit_field_id::SCALE_X,
                    0.01_f32,
                    0.01_f32,
                    100.0_f32,
                ),
                (SLOT_ATTR_SCALE, 1) => (
                    alchemy_protocol::edit_field_id::SCALE_Y,
                    0.01_f32,
                    0.01_f32,
                    100.0_f32,
                ),
                (SLOT_ATTR_SCALE, 2) => (
                    alchemy_protocol::edit_field_id::SCALE_Z,
                    0.01_f32,
                    0.01_f32,
                    100.0_f32,
                ),
                _ => return false,
            };
            let clamped = (base_value + du_px * step).clamp(min_v, max_v);
            self.draft = Some(InspectorDraft::Scalar {
                entity_id: eid,
                component_id: None,
                field_id,
                sub_slot: dec.sub_slot,
                binding,
                start_u,
                base_value,
                current_value: clamped,
            });
            return true;
        }
        if dec.section == InspectorSection::DynamicShaderParam {
            let Some(draft) = super::dynamic_param_scrub::next_dynamic_param_draft(
                self.draft.as_ref(),
                eid,
                dec,
                binding,
                frame,
                pending,
                base_value,
                start_u,
                du_px,
            ) else {
                return false;
            };
            self.draft = Some(draft);
            return true;
        }
        if dec.section != InspectorSection::ComponentField {
            return false;
        }
        let Some(comp) = frame
            .scene
            .entity_components(eid)
            .nth(dec.comp_slot as usize)
        else {
            return false;
        };
        let Some(spec) = ComponentSpec::lookup(comp.kind)
            .fields
            .get(dec.field_idx as usize)
        else {
            return false;
        };
        if alchemy_shared_sim::is_box_collider_field_driven(&frame.scene, comp.id, spec.field_id) {
            return false;
        }
        let (step, min_v, max_v) = match spec.kind {
            FieldValueKind::F32Range { min, max } => (0.005_f32, min, max),
            FieldValueKind::F32Positive => (0.1_f32, 0.5_f32, 100.0_f32),
            FieldValueKind::U32Range { min, max } => {
                let Some(draft) = super::u32_scrub::next_u32_range_draft(
                    self.draft.as_ref(),
                    frame,
                    pending,
                    eid,
                    comp.id,
                    spec,
                    dec.sub_slot,
                    binding,
                    start_u,
                    du_px,
                    min,
                    max,
                ) else {
                    return false;
                };
                self.draft = Some(draft);
                return true;
            }
            FieldValueKind::F32x3 => {
                let axis = usize::from(dec.sub_slot);
                if axis >= 3 {
                    return false;
                }
                let mut base_vec = match self.draft {
                    Some(InspectorDraft::F32x3Element {
                        entity_id: d_eid,
                        component_id: d_cid,
                        field_id: d_fid,
                        sub_slot: d_sub,
                        base_vec,
                        ..
                    }) if d_eid == eid
                        && d_cid == comp.id
                        && d_fid == spec.field_id
                        && d_sub == dec.sub_slot =>
                    {
                        base_vec
                    }
                    _ => match resolve_component_field(
                        &frame.scene,
                        pending,
                        None,
                        eid,
                        comp.id,
                        spec,
                    ) {
                        PropValue::F32x3(arr) => arr,
                        _ => return false,
                    },
                };
                base_vec[axis] = base_value;
                let candidate = base_value + du_px * 0.01_f32;
                if !candidate.is_finite() {
                    return false;
                }
                let mut next_vec = base_vec;
                next_vec[axis] = candidate;
                if !(spec.validate)(&PropValue::F32x3(next_vec)) {
                    return false;
                }
                self.draft = Some(InspectorDraft::F32x3Element {
                    entity_id: eid,
                    component_id: comp.id,
                    field_id: spec.field_id,
                    sub_slot: dec.sub_slot,
                    binding,
                    start_u,
                    base_vec,
                    current_vec: next_vec,
                });
                return true;
            }
            FieldValueKind::F32x4 { min, max, .. } => {
                let axis = usize::from(dec.sub_slot);
                if axis >= 4 {
                    return false;
                }
                let mut base_vec = match self.draft {
                    Some(InspectorDraft::F32x4Element {
                        entity_id: d_eid,
                        component_id: d_cid,
                        field_id: d_fid,
                        sub_slot: d_sub,
                        base_vec,
                        ..
                    }) if d_eid == eid
                        && d_cid == comp.id
                        && d_fid == spec.field_id
                        && d_sub == dec.sub_slot =>
                    {
                        base_vec
                    }
                    _ => match resolve_component_field(
                        &frame.scene,
                        pending,
                        None,
                        eid,
                        comp.id,
                        spec,
                    ) {
                        PropValue::F32x4(arr) => arr,
                        _ => return false,
                    },
                };
                base_vec[axis] = base_value;
                let step = if (max - min) <= 2.0 {
                    0.005_f32
                } else {
                    0.5_f32
                };
                let candidate = base_value + du_px * step;
                if !candidate.is_finite() || candidate < min || candidate > max {
                    return false;
                }
                let mut next_vec = base_vec;
                next_vec[axis] = candidate;
                if !(spec.validate)(&PropValue::F32x4(next_vec)) {
                    return false;
                }
                self.draft = Some(InspectorDraft::F32x4Element {
                    entity_id: eid,
                    component_id: comp.id,
                    field_id: spec.field_id,
                    sub_slot: dec.sub_slot,
                    binding,
                    start_u,
                    base_vec,
                    current_vec: next_vec,
                });
                return true;
            }
            _ => return false,
        };
        let clamped = (base_value + du_px * step).clamp(min_v, max_v);
        self.draft = Some(InspectorDraft::Scalar {
            entity_id: eid,
            component_id: Some(comp.id),
            field_id: spec.field_id,
            sub_slot: dec.sub_slot,
            binding,
            start_u,
            base_value,
            current_value: clamped,
        });
        true
    }

    /// Commit an active component or Transform Rot/Scale scalar draft on mouse release (S7 / S13).
    pub fn finish_scalar_drag(&mut self, epoch: &EpochViewState) -> Option<InspectorAction> {
        self.scalar_scrub = None;
        let draft = self.draft.take()?;
        match draft {
            InspectorDraft::F32x3Element {
                entity_id,
                component_id,
                field_id,
                base_vec,
                current_vec,
                ..
            } if current_vec
                .iter()
                .zip(base_vec)
                .any(|(a, b)| (a - b).abs() > 1e-6) =>
            {
                super::u32_scrub::validated_component_field(
                    entity_id,
                    component_id,
                    field_id,
                    PropValue::F32x3(current_vec),
                )
            }
            InspectorDraft::F32x4Element {
                entity_id,
                component_id,
                field_id,
                base_vec,
                current_vec,
                ..
            } if current_vec
                .iter()
                .zip(base_vec)
                .any(|(a, b)| (a - b).abs() > 1e-6) =>
            {
                super::u32_scrub::validated_component_field(
                    entity_id,
                    component_id,
                    field_id,
                    PropValue::F32x4(current_vec),
                )
            }
            InspectorDraft::U32Scalar {
                entity_id,
                component_id,
                field_id,
                base_value,
                current_value,
                ..
            } if current_value != base_value => super::u32_scrub::validated_component_field(
                entity_id,
                component_id,
                field_id,
                PropValue::U32(current_value),
            ),
            InspectorDraft::Scalar {
                entity_id,
                component_id: Some(component_id),
                field_id,
                base_value,
                current_value,
                ..
            } if (current_value - base_value).abs() > 1e-6 => {
                Some(InspectorAction::SetComponentField {
                    entity_id,
                    component_id,
                    field_id,
                    value: PropValue::F32(current_value),
                })
            }
            InspectorDraft::Scalar {
                entity_id,
                component_id: None,
                field_id,
                sub_slot,
                base_value,
                current_value,
                ..
            } if (current_value - base_value).abs() > 1e-6 => {
                if field_id == alchemy_protocol::edit_field_id::ROT_QUAT {
                    let row_id = row_id_for_entity(epoch, entity_id)?;
                    let curr = epoch.snapshots.load_curr();
                    let xf = curr.world_transforms.get(row_id as usize)?;
                    let before_quat = [
                        xf.rotation[0] as f64,
                        xf.rotation[1] as f64,
                        xf.rotation[2] as f64,
                        xf.rotation[3] as f64,
                    ];
                    let mut deg = quat_to_euler_deg(xf.rotation);
                    if let Some(slot) = deg.get_mut(sub_slot as usize) {
                        *slot = current_value as f64;
                    }
                    let after_quat = euler_deg_to_quat(deg);
                    Some(InspectorAction::SetNodeRotation {
                        entity_id,
                        before_quat,
                        after_quat,
                    })
                } else if alchemy_protocol::is_scale_field_id(field_id) {
                    Some(InspectorAction::SetNodeScaleAxis {
                        entity_id,
                        field_id,
                        before: base_value as f64,
                        after: current_value as f64,
                    })
                } else {
                    None
                }
            }
            InspectorDraft::DynamicShaderParam { .. } => {
                super::dynamic_param_scrub::finish_dynamic_param_draft_enum(draft)
            }
            _ => None,
        }
    }
}
