//! Scrub, commit, and `s-905` Texture2D reference binding helpers for dynamic Dual-AST
//! shader parameters on `Material` components (s-1050).
//!
//! Guarantees:
//! - Finite range-clamped horizontal scrub drafts (`InspectorDraft::DynamicShaderParam`) that
//!   never mutate `SceneStore` until release.
//! - Deterministic `ADPM` v1 packing on release / texture bind / clear, emitting standard
//!   `InspectorAction::SetComponentField { field_id: MATERIAL_DYNAMIC_PARAMS, .. }`.
//! - Fail-closed `ComponentRole::Texture` validation on `s-905` reference grab application.

#![forbid(unsafe_code)]

use alchemy_client_core::pending_edits::PendingEditOverlay;
use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    resolve_effective_param_value, ComponentKind, ComponentRole, DynamicParamValue, FieldValueKind,
    MaterialDynamicParams, PropValue, ShaderParamDecl, ShaderValueType,
};

use super::super::super::binding::{
    DecodedInspectorBinding, COMP_FIELD_SUB_CLEAR, COMP_FIELD_SUB_PRIMARY,
    DYNAMIC_SHADER_TEX_FIELD_BASE,
};
use super::super::super::frame_view::{FrameViewPair, InspectorDraft};
use super::super::inspector_fields::dynamic_shader_params::{
    resolve_material_dynamic_params, resolve_material_shader_schema,
};
use super::model::InspectorAction;
use super::ref_bind::{GrabbedRefPayload, HeldRefGrab};

/// Read the current scalar lane for a `DynamicShaderParam` value binding.
pub(super) fn dynamic_param_scalar_value(
    eid: u32,
    dec: DecodedInspectorBinding,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    draft: Option<&InspectorDraft>,
) -> Option<f32> {
    if dec.field_idx >= DYNAMIC_SHADER_TEX_FIELD_BASE {
        return None;
    }
    let comp = frame
        .scene
        .entity_components(eid)
        .nth(dec.comp_slot as usize)?;
    if comp.kind != ComponentKind::Material {
        return None;
    }
    let schema = resolve_material_shader_schema(&frame.scene, pending, draft, eid, comp.id)?;
    let decl = schema.params.get(dec.field_idx as usize)?;
    let lane = usize::from(dec.sub_slot);
    let max_lanes = match decl.value_type {
        ShaderValueType::Float => 1,
        ShaderValueType::Color | ShaderValueType::Vec4 => 4,
        _ => return None,
    };
    if lane >= max_lanes {
        return None;
    }
    let overrides = resolve_material_dynamic_params(&frame.scene, pending, draft, eid, comp.id);
    let vals = resolve_effective_param_value(decl, &overrides);
    vals.get(lane).copied()
}

/// Build the next [`InspectorDraft::DynamicShaderParam`] during horizontal drag scrub.
#[allow(clippy::too_many_arguments)]
pub(super) fn next_dynamic_param_draft(
    current_draft: Option<&InspectorDraft>,
    eid: u32,
    dec: DecodedInspectorBinding,
    binding: u32,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    base_value: f32,
    start_u: f32,
    du_px: f32,
) -> Option<InspectorDraft> {
    if dec.field_idx >= DYNAMIC_SHADER_TEX_FIELD_BASE {
        return None;
    }
    let comp = frame
        .scene
        .entity_components(eid)
        .nth(dec.comp_slot as usize)?;
    if comp.kind != ComponentKind::Material {
        return None;
    }
    let schema = resolve_material_shader_schema(&frame.scene, pending, None, eid, comp.id)?;
    let decl = schema.params.get(dec.field_idx as usize)?;
    let lane = usize::from(dec.sub_slot);
    let max_lanes = match decl.value_type {
        ShaderValueType::Float => 1,
        ShaderValueType::Color | ShaderValueType::Vec4 => 4,
        _ => return None,
    };
    if lane >= max_lanes {
        return None;
    }

    let (mut base_vec, base_params) = match current_draft {
        Some(InspectorDraft::DynamicShaderParam {
            entity_id: d_eid,
            component_id: d_cid,
            param_name,
            sub_slot: d_sub,
            base_value: d_base,
            base_params,
            ..
        }) if *d_eid == eid
            && *d_cid == comp.id
            && param_name == &decl.name
            && *d_sub == dec.sub_slot =>
        {
            (*d_base, base_params.clone())
        }
        _ => {
            let overrides =
                resolve_material_dynamic_params(&frame.scene, pending, None, eid, comp.id);
            let vals = resolve_effective_param_value(decl, &overrides);
            (vals, overrides)
        }
    };
    base_vec[lane] = base_value;

    let (min_v, max_v, step) = scrub_bounds_and_step(decl);
    let candidate = (base_value + du_px * step).clamp(min_v, max_v);
    if !candidate.is_finite() {
        return None;
    }
    let mut next_vec = base_vec;
    next_vec[lane] = candidate;

    Some(InspectorDraft::DynamicShaderParam {
        entity_id: eid,
        component_id: comp.id,
        param_name: decl.name.clone(),
        value_type: decl.value_type,
        sub_slot: dec.sub_slot,
        binding,
        start_u,
        base_value: base_vec,
        current_value: next_vec,
        base_params,
    })
}

/// Finish a `DynamicShaderParam` draft from the enum wrapper (keeps `scalar_scrub.rs` compact).
pub(super) fn finish_dynamic_param_draft_enum(draft: InspectorDraft) -> Option<InspectorAction> {
    let InspectorDraft::DynamicShaderParam {
        entity_id,
        component_id,
        param_name,
        value_type,
        base_value,
        current_value,
        base_params,
        ..
    } = draft
    else {
        return None;
    };
    finish_dynamic_param_draft(
        entity_id,
        component_id,
        param_name,
        value_type,
        base_value,
        current_value,
        base_params,
    )
}

/// Convert a finished [`InspectorDraft::DynamicShaderParam`] into a `SetComponentField` action
/// when the value actually changed.
pub(super) fn finish_dynamic_param_draft(
    entity_id: u32,
    component_id: u64,
    param_name: String,
    value_type: ShaderValueType,
    base_value: [f32; 4],
    current_value: [f32; 4],
    mut base_params: MaterialDynamicParams,
) -> Option<InspectorAction> {
    let changed = current_value
        .iter()
        .zip(base_value)
        .any(|(a, b)| (a - b).abs() > 1e-6);
    if !changed {
        return None;
    }
    let dyn_val = match value_type {
        ShaderValueType::Float => DynamicParamValue::Float(current_value[0]),
        ShaderValueType::Color => DynamicParamValue::Color(current_value),
        ShaderValueType::Vec4 => DynamicParamValue::Vec4(current_value),
        _ => return None,
    };
    base_params.set(param_name, dyn_val).ok()?;
    let encoded = base_params.encode().ok()?;
    Some(InspectorAction::SetComponentField {
        entity_id,
        component_id,
        field_id: edit_field_id::MATERIAL_DYNAMIC_PARAMS,
        value: PropValue::Bytes(encoded),
    })
}

/// Handle primary/clear clicks on dynamic `Texture2D` rows (including `s-905` held ref apply).
pub(super) fn handle_dynamic_tex_click(
    eid: u32,
    dec: DecodedInspectorBinding,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    held_ref: Option<HeldRefGrab>,
    read_only: bool,
) -> (bool, Option<InspectorAction>) {
    if dec.field_idx < DYNAMIC_SHADER_TEX_FIELD_BASE {
        return (false, None);
    }
    if read_only {
        return (true, None);
    }
    let tex_idx = (dec.field_idx - DYNAMIC_SHADER_TEX_FIELD_BASE) as usize;
    let Some(comp) = frame
        .scene
        .entity_components(eid)
        .nth(dec.comp_slot as usize)
    else {
        return (false, None);
    };
    if comp.kind != ComponentKind::Material || !comp.attached {
        return (false, None);
    }
    let Some(schema) = resolve_material_shader_schema(&frame.scene, pending, None, eid, comp.id)
    else {
        return (false, None);
    };
    let Some(decl) = schema.textures.get(tex_idx) else {
        return (false, None);
    };

    match dec.sub_slot {
        COMP_FIELD_SUB_CLEAR => {
            let mut overrides =
                resolve_material_dynamic_params(&frame.scene, pending, None, eid, comp.id);
            if decl.default_texture_ref == 0 {
                overrides.remove(&decl.name);
            } else if overrides
                .set(decl.name.clone(), DynamicParamValue::TextureRef(0))
                .is_err()
            {
                return (true, None);
            }
            let Ok(encoded) = overrides.encode() else {
                return (true, None);
            };
            (
                true,
                Some(InspectorAction::SetComponentField {
                    entity_id: eid,
                    component_id: comp.id,
                    field_id: edit_field_id::MATERIAL_DYNAMIC_PARAMS,
                    value: PropValue::Bytes(encoded),
                }),
            )
        }
        COMP_FIELD_SUB_PRIMARY => {
            let Some(held) = held_ref else {
                return (true, None);
            };
            let action =
                apply_held_ref_to_dynamic_tex(eid, comp.id, &decl.name, held, frame, pending);
            (true, action)
        }
        _ => (false, None),
    }
}

/// Fail-closed `s-905` reference grab application onto a dynamic `Texture2D` parameter slot.
pub(super) fn apply_held_ref_to_dynamic_tex(
    eid: u32,
    material_cid: u64,
    tex_param_name: &str,
    held: HeldRefGrab,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
) -> Option<InspectorAction> {
    let tex_kind = FieldValueKind::ComponentRef {
        accepts: Some(ComponentRole::Texture),
    };
    if !held.payload.accepts_field(&frame.scene, tex_kind) {
        return None;
    }
    let GrabbedRefPayload::Component { component_id, .. } = held.payload else {
        return None;
    };
    let mut overrides =
        resolve_material_dynamic_params(&frame.scene, pending, None, eid, material_cid);
    overrides
        .set(tex_param_name, DynamicParamValue::TextureRef(component_id))
        .ok()?;
    let encoded = overrides.encode().ok()?;
    Some(InspectorAction::SetComponentField {
        entity_id: eid,
        component_id: material_cid,
        field_id: edit_field_id::MATERIAL_DYNAMIC_PARAMS,
        value: PropValue::Bytes(encoded),
    })
}

fn scrub_bounds_and_step(decl: &ShaderParamDecl) -> (f32, f32, f32) {
    let r = decl.range;
    let has_valid_range = r[0].is_finite() && r[1].is_finite() && r[0] < r[1];
    let (min_v, max_v) = if has_valid_range {
        (r[0], r[1])
    } else {
        match decl.value_type {
            ShaderValueType::Color => (0.0, 1.0),
            _ => (-10_000.0, 10_000.0),
        }
    };
    let span = (max_v - min_v).abs();
    let step = if r[2].is_finite() && r[2] > 0.0 {
        r[2]
    } else if span <= 2.0 {
        0.005
    } else if span <= 20.0 {
        0.05
    } else {
        0.5
    };
    (min_v, max_v, step)
}
