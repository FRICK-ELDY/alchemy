//! Generic fail-closed component registry read/write and channel extraction/partial-drive (s-910).
//!
//! Guarantees:
//! - Reads live component properties directly from [`SceneStore`] with zero heap allocation on
//!   steady ticks (no graph recompile on external component updates).
//! - Supports `Bool`, `U32Enum`, `U32Range`, `F32Range`, `F32Positive`, `F32x3`, `F32x4`,
//!   `ColorRgba`, `EntityRef`, `ComponentRef`, and `TriggerPulse` reads; writes support all
//!   mutable value kinds (`Bool` / `U32Enum` / `U32Range` / `F32Range` / `F32Positive` /
//!   `F32x3` / `F32x4` / `ColorRgba`) verified via `known_field_id`, `ComponentSpec`, and
//!   `(spec.validate)`.
//! - Rejects self/cross-logic rewrites (`ComponentRole::Logic`, covering `Logic`, `FormulaRoot`,
//!   and `FormulaNode`) fail-closed.
//! - Supports [`FormulaFieldChannel`] single-channel extraction and partial-channel drive
//!   preserving all untouched channels (e.g. driving `LIGHT_COLOR_RGBA.w` preserves RGB).
//!
//! Non-guarantees:
//! - Ring 1 rate-limiting or Ring 2 volatile routing (see [`super::formula_eval`]).

use alchemy_protocol::{edit_field_id, known_field_id};

use super::super::ast::{FormulaFieldChannel, FormulaValue, FormulaValueType};
use super::effects::{Ring1DiscreteEffect, VolatileRing2Effect, MAX_LOGIC_EFFECTS_PER_TICK};
use super::formula_eval::{read_port, FormulaEvalContext};
use super::formula_impulse::push_ring1_rate_limited;
use super::formula_ir::{CompiledFormulaProgram, NO_NODE};
use crate::scene_store::{
    ComponentId, ComponentKind, ComponentRole, ComponentSpec, FieldValueKind, PropValue,
    SceneStore, LOGIC_SCALAR_MAX,
};

/// Maximum yaw delta magnitude for `DriveTransformDelta` (`±2π` rad).
const MAX_DELTA_YAW_RAD: f32 = std::f32::consts::TAU;

/// Read a typed [`FormulaValue`] directly from a live component's sparse property in `store`
/// (zero heap allocation). Returns `None` fail-closed on unknown field, missing/detached/dead
/// component, non-finite float, unsupported channel, or type mismatch against `expected_type`.
pub(super) fn read_component_field(
    store: &SceneStore,
    component_id: ComponentId,
    field_id: u32,
    channel: FormulaFieldChannel,
    expected_type: FormulaValueType,
) -> Option<FormulaValue> {
    if component_id == 0 || !known_field_id(field_id) {
        return None;
    }
    let comp = store.component(component_id)?;
    if !comp.attached || !comp.enabled || !store.is_live(comp.owner) {
        return None;
    }
    let spec = ComponentSpec::lookup(comp.kind).field(field_id)?;
    let val = match comp.property(field_id) {
        Some(prop) => prop_to_formula_value(prop, spec.kind, channel)?,
        None => {
            // Avoid allocating Bytes defaults for string/URI fields that cannot map to FormulaValue.
            if matches!(
                spec.kind,
                FieldValueKind::Utf8Name
                    | FieldValueKind::Utf8Text
                    | FieldValueKind::AssetUri
                    | FieldValueKind::Blake3Hex
            ) {
                return None;
            }
            let def = spec.default_prop();
            prop_to_formula_value(&def, spec.kind, channel)?
        }
    };
    if val.value_type() != expected_type || !val.is_finite() {
        return None;
    }
    Some(val)
}

fn prop_to_formula_value(
    prop: &PropValue,
    kind: FieldValueKind,
    channel: FormulaFieldChannel,
) -> Option<FormulaValue> {
    match (kind, prop, channel) {
        (FieldValueKind::Bool, PropValue::Bool(b), FormulaFieldChannel::Whole) => {
            Some(FormulaValue::Bool(*b))
        }
        (
            FieldValueKind::U32Enum { .. }
            | FieldValueKind::U32Range { .. }
            | FieldValueKind::U32Flags
            | FieldValueKind::TriggerPulse,
            PropValue::U32(u),
            FormulaFieldChannel::Whole,
        ) => i32::try_from(*u).ok().map(FormulaValue::I32),
        (
            FieldValueKind::F32Range { .. } | FieldValueKind::F32Positive,
            PropValue::F32(f),
            FormulaFieldChannel::Whole,
        ) => FormulaValue::try_f32(*f),
        (FieldValueKind::F32x3, PropValue::F32x3(a), FormulaFieldChannel::Whole) => {
            FormulaValue::try_vec3(*a)
        }
        (FieldValueKind::F32x3, PropValue::F32x3(a), FormulaFieldChannel::X) => {
            FormulaValue::try_f32(a[0])
        }
        (FieldValueKind::F32x3, PropValue::F32x3(a), FormulaFieldChannel::Y) => {
            FormulaValue::try_f32(a[1])
        }
        (FieldValueKind::F32x3, PropValue::F32x3(a), FormulaFieldChannel::Z) => {
            FormulaValue::try_f32(a[2])
        }
        (
            FieldValueKind::F32x4 { .. } | FieldValueKind::ColorRgba,
            PropValue::F32x4(a),
            FormulaFieldChannel::Whole,
        ) => FormulaValue::try_quat(*a),
        (
            FieldValueKind::F32x4 { .. } | FieldValueKind::ColorRgba,
            PropValue::F32x4(a),
            FormulaFieldChannel::X,
        ) => FormulaValue::try_f32(a[0]),
        (
            FieldValueKind::F32x4 { .. } | FieldValueKind::ColorRgba,
            PropValue::F32x4(a),
            FormulaFieldChannel::Y,
        ) => FormulaValue::try_f32(a[1]),
        (
            FieldValueKind::F32x4 { .. } | FieldValueKind::ColorRgba,
            PropValue::F32x4(a),
            FormulaFieldChannel::Z,
        ) => FormulaValue::try_f32(a[2]),
        (
            FieldValueKind::F32x4 { .. } | FieldValueKind::ColorRgba,
            PropValue::F32x4(a),
            FormulaFieldChannel::W,
        ) => FormulaValue::try_f32(a[3]),
        (FieldValueKind::EntityRef, PropValue::EntityRef(id), FormulaFieldChannel::Whole) => {
            Some(FormulaValue::EntityRef(*id))
        }
        (
            FieldValueKind::ComponentRef { .. },
            PropValue::ComponentRef(id),
            FormulaFieldChannel::Whole,
        ) => Some(FormulaValue::ComponentRef(*id)),
        _ => None,
    }
}

/// Validated target component property write ready for Ring 1 / Ring 2 dispatch.
pub(super) struct ValidatedPropWrite {
    pub component_id: ComponentId,
    pub component_kind: ComponentKind,
    pub field_id: u32,
    pub value: PropValue,
}

/// Validate a typed [`FormulaValue`] write against `known_field_id`, [`ComponentSpec`],
/// non-Logic target role (self-rewrite quarantine), [`FormulaFieldChannel`] partial-drive,
/// and `(spec.validate)` fail-closed.
pub(super) fn build_component_prop_write(
    store: &SceneStore,
    target_component: ComponentId,
    target_field_id: u32,
    channel: FormulaFieldChannel,
    value: FormulaValue,
) -> Option<ValidatedPropWrite> {
    if target_component == 0
        || !known_field_id(target_field_id)
        || target_field_id == edit_field_id::FLAGS
        || target_field_id == edit_field_id::EDIT_SCOPE_OWNER_SUB
        || target_field_id == edit_field_id::AVATAR_OWNER_SUB
        || !value.is_finite()
    {
        return None;
    }
    let comp = store.component(target_component)?;
    if !comp.attached
        || !comp.enabled
        || !store.is_live(comp.owner)
        || comp.kind.role() == ComponentRole::Logic
        || comp.kind.role() == ComponentRole::Avatar
        || comp.kind == ComponentKind::ContextRadialRoot
        || store.effective_context_radial_owner(comp.owner).is_err()
        || store.effective_edit_scope_owner(comp.owner).is_err()
    {
        return None;
    }
    let spec = ComponentSpec::lookup(comp.kind).field(target_field_id)?;
    let prop = match (spec.kind, channel, value) {
        (FieldValueKind::Bool, FormulaFieldChannel::Whole, FormulaValue::Bool(b)) => {
            PropValue::Bool(b)
        }
        (
            FieldValueKind::U32Enum { .. } | FieldValueKind::U32Range { .. },
            FormulaFieldChannel::Whole,
            FormulaValue::I32(i),
        ) => {
            let u = u32::try_from(i).ok()?;
            PropValue::U32(u)
        }
        (
            FieldValueKind::F32Range { .. } | FieldValueKind::F32Positive,
            FormulaFieldChannel::Whole,
            FormulaValue::F32(f),
        ) => PropValue::F32(f),
        (FieldValueKind::F32x3, FormulaFieldChannel::Whole, FormulaValue::Vec3(v)) => {
            PropValue::F32x3(v)
        }
        (
            FieldValueKind::F32x3,
            FormulaFieldChannel::X | FormulaFieldChannel::Y | FormulaFieldChannel::Z,
            FormulaValue::F32(f),
        ) => {
            let mut arr = current_f32x3(comp, spec)?;
            match channel {
                FormulaFieldChannel::X => arr[0] = f,
                FormulaFieldChannel::Y => arr[1] = f,
                FormulaFieldChannel::Z => arr[2] = f,
                _ => return None,
            }
            PropValue::F32x3(arr)
        }
        (
            FieldValueKind::F32x4 { .. } | FieldValueKind::ColorRgba,
            FormulaFieldChannel::Whole,
            FormulaValue::Quat(q),
        ) => PropValue::F32x4(q),
        (FieldValueKind::ColorRgba, FormulaFieldChannel::Whole, FormulaValue::Vec3(rgb)) => {
            let mut arr = current_f32x4(comp, spec)?;
            arr[0] = rgb[0];
            arr[1] = rgb[1];
            arr[2] = rgb[2];
            PropValue::F32x4(arr)
        }
        (
            FieldValueKind::F32x4 { .. } | FieldValueKind::ColorRgba,
            FormulaFieldChannel::X
            | FormulaFieldChannel::Y
            | FormulaFieldChannel::Z
            | FormulaFieldChannel::W,
            FormulaValue::F32(f),
        ) => {
            let mut arr = current_f32x4(comp, spec)?;
            match channel {
                FormulaFieldChannel::X => arr[0] = f,
                FormulaFieldChannel::Y => arr[1] = f,
                FormulaFieldChannel::Z => arr[2] = f,
                FormulaFieldChannel::W => arr[3] = f,
                FormulaFieldChannel::Whole => return None,
            }
            PropValue::F32x4(arr)
        }
        _ => return None,
    };

    if !(spec.validate)(&prop) {
        return None;
    }

    Some(ValidatedPropWrite {
        component_id: comp.id,
        component_kind: comp.kind,
        field_id: target_field_id,
        value: prop,
    })
}

fn current_f32x3(
    comp: &crate::scene_store::ComponentRecord,
    spec: &crate::scene_store::FieldSpec,
) -> Option<[f32; 3]> {
    match comp.property(spec.field_id) {
        Some(PropValue::F32x3(a)) => Some(*a),
        None => match spec.default_prop() {
            PropValue::F32x3(a) => Some(a),
            _ => None,
        },
        _ => None,
    }
}

fn current_f32x4(
    comp: &crate::scene_store::ComponentRecord,
    spec: &crate::scene_store::FieldSpec,
) -> Option<[f32; 4]> {
    match comp.property(spec.field_id) {
        Some(PropValue::F32x4(a)) => Some(*a),
        None => match spec.default_prop() {
            PropValue::F32x4(a) => Some(a),
            _ => None,
        },
        _ => None,
    }
}

/// Evaluate a continuous Dataflow `DriveField` sink, routing Light/Emissive overrides to Ring 2
/// and all other generic validated writes to Ring 1 with deduplication & rate-limiting.
pub(super) fn eval_drive_field(
    prog: &mut CompiledFormulaProgram,
    idx: usize,
    ctx: &mut FormulaEvalContext<'_>,
) {
    if ctx.ring1_out.len() + ctx.ring2_out.len() >= MAX_LOGIC_EFFECTS_PER_TICK {
        return;
    }
    let Some(val) = read_port(prog, prog.in_a_idx[idx]) else {
        return;
    };
    let Some(write) = build_component_prop_write(
        ctx.store,
        prog.target_components[idx],
        prog.target_field_ids[idx],
        prog.field_channels[idx],
        val,
    ) else {
        return;
    };

    // Ring 2 volatile continuous overrides (no SceneStore mutation / no scene_rev bump).
    if write.component_kind == ComponentKind::Light
        && write.field_id == edit_field_id::LIGHT_COLOR_RGBA
        && prog.field_channels[idx] == FormulaFieldChannel::W
    {
        if let PropValue::F32x4(rgba) = write.value {
            ctx.ring2_out
                .push(VolatileRing2Effect::SetLightIntensityOverride {
                    component_id: write.component_id,
                    intensity: rgba[3].clamp(0.0, LOGIC_SCALAR_MAX),
                });
            prog.last_applied_value[idx] = Some(val);
            return;
        }
    }
    if write.component_kind == ComponentKind::Material
        && write.field_id == edit_field_id::MATERIAL_EMISSIVE_RGBA
        && prog.field_channels[idx] == FormulaFieldChannel::Whole
    {
        if let PropValue::F32x4(rgba) = write.value {
            ctx.ring2_out
                .push(VolatileRing2Effect::SetMaterialEmissiveOverride {
                    component_id: write.component_id,
                    emissive_rgb: [
                        rgba[0].clamp(0.0, LOGIC_SCALAR_MAX),
                        rgba[1].clamp(0.0, LOGIC_SCALAR_MAX),
                        rgba[2].clamp(0.0, LOGIC_SCALAR_MAX),
                    ],
                });
            prog.last_applied_value[idx] = Some(val);
            return;
        }
    }

    // All other generic component field drives go to Ring 1 with deduplication & rate-limiting.
    if prog.last_applied_value[idx].is_some_and(|prev| values_approx_eq(prev, val)) {
        return;
    }
    let pushed = push_ring1_rate_limited(
        ctx.ring1_rate_budget,
        ctx.ring1_out,
        ctx.ring1_sources_out,
        prog.root_entities[idx],
        ctx.now_sec,
        Ring1DiscreteEffect::SetComponentProp {
            component_id: write.component_id,
            field_id: write.field_id,
            value: write.value,
        },
    );
    if pushed {
        prog.last_applied_value[idx] = Some(val);
    }
}

/// Evaluate a continuous Dataflow `DriveTransformDelta` sink (Ring 2 volatile override).
/// Any wired input port whose upstream evaluation failed suppresses the effect fail-closed.
pub(super) fn eval_drive_transform_delta(
    prog: &mut CompiledFormulaProgram,
    idx: usize,
    ctx: &mut FormulaEvalContext<'_>,
) {
    if ctx.ring1_out.len() + ctx.ring2_out.len() >= MAX_LOGIC_EFFECTS_PER_TICK {
        return;
    }
    let target_e = prog.target_entities[idx];
    if target_e == 0 || !ctx.store.is_live(target_e) {
        return;
    }
    let in_a = prog.in_a_idx[idx];
    let delta_pos_y = if in_a != NO_NODE {
        match read_port(prog, in_a) {
            Some(FormulaValue::F32(y)) if y.is_finite() => Some(y.clamp(-50.0, 50.0)),
            Some(FormulaValue::Vec3(v)) if v[1].is_finite() => Some(v[1].clamp(-50.0, 50.0)),
            _ => return,
        }
    } else {
        None
    };
    let in_b = prog.in_b_idx[idx];
    let delta_yaw_rad = if in_b != NO_NODE {
        match read_port(prog, in_b) {
            Some(FormulaValue::F32(yaw)) if yaw.is_finite() => {
                Some(yaw.clamp(-MAX_DELTA_YAW_RAD, MAX_DELTA_YAW_RAD))
            }
            _ => return,
        }
    } else {
        None
    };
    if delta_pos_y.is_none() && delta_yaw_rad.is_none() {
        return;
    }
    ctx.ring2_out
        .push(VolatileRing2Effect::SetEntityTransformDelta {
            entity_id: target_e,
            delta_pos_y,
            delta_yaw_rad,
        });
}

fn values_approx_eq(a: FormulaValue, b: FormulaValue) -> bool {
    match (a, b) {
        (FormulaValue::F32(x), FormulaValue::F32(y)) => (x - y).abs() <= 1e-4,
        (FormulaValue::Vec3(x), FormulaValue::Vec3(y)) => {
            (x[0] - y[0]).abs() <= 1e-4
                && (x[1] - y[1]).abs() <= 1e-4
                && (x[2] - y[2]).abs() <= 1e-4
        }
        (FormulaValue::Quat(x), FormulaValue::Quat(y)) => {
            (x[0] - y[0]).abs() <= 1e-4
                && (x[1] - y[1]).abs() <= 1e-4
                && (x[2] - y[2]).abs() <= 1e-4
                && (x[3] - y[3]).abs() <= 1e-4
        }
        _ => a == b,
    }
}
