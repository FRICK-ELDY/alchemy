//! Pure wire/property encoding helpers for `FormulaRoot` and `FormulaNode` diff apply (s-912).
//!
//! Guarantees:
//! - Canonicalizes `-0.0` to `+0.0` and rejects non-finite or out-of-range float constants fail-closed.
//! - Uses `scene_store::lookup_field_spec` as the single SSoT for `EditSetField` wire encoding.
//!
//! Non-guarantees:
//! - Host-side authorization, SoftLease checks, or CAS hash generation.

#![forbid(unsafe_code)]

use alchemy_protocol::{edit_field_id, PrefabSpawnProp};

use super::super::ast::{FormulaGraphNode, FormulaOp, FormulaValue};
use super::error::FormulaDiffError;
use crate::scene_store::{
    lookup_field_spec, prop_value_to_spawn_proto, ComponentId, ComponentRecord, PropValue,
    FORMULA_NODE_CONST_MAX, FORMULA_NODE_CONST_MIN, FORMULA_NODE_FIELD_ID_MAX,
};

#[inline]
pub(super) fn norm_f32(v: f32) -> f32 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

/// Convert [`FormulaValue`] into wire `(FORMULA_NODE_CONST_F32X4, FORMULA_NODE_CONST_U32)` payloads.
pub(super) fn const_payload_from_value(
    val: FormulaValue,
) -> Result<([f32; 4], u32), FormulaDiffError> {
    let (f32x4, u32_val) = match val {
        FormulaValue::Bool(b) => ([0.0; 4], u32::from(b)),
        FormulaValue::I32(i) => ([0.0; 4], i as u32),
        FormulaValue::F32(f) => ([norm_f32(f), 0.0, 0.0, 0.0], 0),
        FormulaValue::Vec3([x, y, z]) => ([norm_f32(x), norm_f32(y), norm_f32(z), 0.0], 0),
        FormulaValue::Quat([x, y, z, w]) => {
            ([norm_f32(x), norm_f32(y), norm_f32(z), norm_f32(w)], 0)
        }
        FormulaValue::EntityRef(_) | FormulaValue::ComponentRef(_) => ([0.0; 4], 0),
    };
    if !f32x4
        .iter()
        .all(|v| v.is_finite() && (FORMULA_NODE_CONST_MIN..=FORMULA_NODE_CONST_MAX).contains(v))
    {
        return Err(FormulaDiffError::InvalidPayload {
            detail: "constant float out of finite range".to_owned(),
        });
    }
    Ok((f32x4, u32_val))
}

/// Encode a single `(field_id, PropValue)` into wire `EditSetField::value` bytes.
pub(super) fn encode_set_field_bytes(
    field_id: u32,
    value: &PropValue,
) -> Result<Vec<u8>, FormulaDiffError> {
    let spec = lookup_field_spec(field_id).ok_or_else(|| FormulaDiffError::InvalidPayload {
        detail: format!("unknown field_id {field_id}"),
    })?;
    if !(spec.validate)(value) {
        return Err(FormulaDiffError::InvalidPayload {
            detail: format!("value failed validation for field_id {field_id}"),
        });
    }
    spec.encode(value)
        .ok_or_else(|| FormulaDiffError::InvalidPayload {
            detail: format!("failed to encode field_id {field_id}"),
        })
}

/// Validate `source_field_id` / `target_field_id` bounds before emitting wire ops.
pub(super) fn validate_node_field_ids(node: &FormulaGraphNode) -> Result<(), FormulaDiffError> {
    if node.source_field_id > FORMULA_NODE_FIELD_ID_MAX
        || node.target_field_id > FORMULA_NODE_FIELD_ID_MAX
    {
        return Err(FormulaDiffError::InvalidPayload {
            detail: format!(
                "field_id exceeds max {FORMULA_NODE_FIELD_ID_MAX} (source={}, target={})",
                node.source_field_id, node.target_field_id
            ),
        });
    }
    Ok(())
}

/// True when `in_a` carries an external scene `ComponentId` rather than an internal `FormulaNode`.
#[inline]
pub(super) fn in_a_is_external_component(op: FormulaOp) -> bool {
    matches!(op, FormulaOp::ReadComponentField | FormulaOp::OnButtonPress)
}

/// True when `target_component` carries an internal `FormulaNode` (`StateVar`) rather than an
/// external scene component.
#[inline]
pub(super) fn target_component_is_internal_node(op: FormulaOp) -> bool {
    matches!(op, FormulaOp::SetVar)
}

/// True when `node.op` is a named Dataflow node (`bind` / `var` / `let`) whose `NODE_NAME` is
/// preserved by `format_formula_dsl`.
#[inline]
pub(super) fn is_named_dataflow_op(op: FormulaOp) -> bool {
    !matches!(
        op,
        FormulaOp::DriveField | FormulaOp::DriveTransformDelta | FormulaOp::Display
    ) && !op.is_impulse_trigger()
        && !op.is_impulse_sink()
        && !op.is_impulse_flow_control()
}

/// Build `PrefabSpawnProp` entries for a newly spawned `FormulaNode` component.
///
/// Only internal `local_component_id` references are written here (so `EditSpawnPrefab` remaps
/// them atomically); external or existing-node references are set to `0` here and populated in
/// Phase B because host `prepare_spawn_prefab` applies `ExternalRefPolicy::Clear`.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_spawn_formula_node_props(
    node: &FormulaGraphNode,
    in_a_local: ComponentId,
    in_b_local: ComponentId,
    in_c_local: ComponentId,
    impulse_in_local: ComponentId,
    target_component_local: ComponentId,
) -> Result<Vec<PrefabSpawnProp>, FormulaDiffError> {
    validate_node_field_ids(node)?;
    let (const_f32x4, const_u32) = const_payload_from_value(node.const_value)?;
    let mut props = Vec::with_capacity(14);
    let mut push = |k: u32, v: PropValue| {
        props.push(prop_value_to_spawn_proto(k, &v));
    };

    push(
        edit_field_id::FORMULA_NODE_OP,
        PropValue::U32(node.op as u32),
    );
    push(
        edit_field_id::FORMULA_NODE_VALUE_TYPE,
        PropValue::U32(node.value_type as u32),
    );
    if in_a_local != 0 {
        push(
            edit_field_id::FORMULA_NODE_IN_A,
            PropValue::ComponentRef(in_a_local),
        );
    }
    if in_b_local != 0 {
        push(
            edit_field_id::FORMULA_NODE_IN_B,
            PropValue::ComponentRef(in_b_local),
        );
    }
    if in_c_local != 0 {
        push(
            edit_field_id::FORMULA_NODE_IN_C,
            PropValue::ComponentRef(in_c_local),
        );
    }
    if impulse_in_local != 0 {
        push(
            edit_field_id::FORMULA_NODE_IMPULSE_IN,
            PropValue::ComponentRef(impulse_in_local),
        );
    }
    if node.impulse_in_slot != 0 {
        push(
            edit_field_id::FORMULA_NODE_IMPULSE_IN_SLOT,
            PropValue::U32(u32::from(node.impulse_in_slot)),
        );
    }
    if node.source_field_id != 0 {
        push(
            edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID,
            PropValue::U32(node.source_field_id),
        );
    }
    if target_component_local != 0 {
        push(
            edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
            PropValue::ComponentRef(target_component_local),
        );
    }
    if node.target_field_id != 0 {
        push(
            edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
            PropValue::U32(node.target_field_id),
        );
    }
    if node.field_channel as u32 != 0 {
        push(
            edit_field_id::FORMULA_NODE_FIELD_CHANNEL,
            PropValue::U32(node.field_channel as u32),
        );
    }
    if const_f32x4 != [0.0; 4] {
        push(
            edit_field_id::FORMULA_NODE_CONST_F32X4,
            PropValue::F32x4(const_f32x4),
        );
    }
    if const_u32 != 0 {
        push(
            edit_field_id::FORMULA_NODE_CONST_U32,
            PropValue::U32(const_u32),
        );
    }
    Ok(props)
}

/// Compare an existing `ComponentRecord` field against a desired `PropValue`, treating absent
/// sparse properties as their canonical default value.
pub(super) fn existing_field_matches(
    comp: &ComponentRecord,
    field_id: u32,
    desired: &PropValue,
) -> bool {
    let cur = comp.property(field_id);
    match (cur, desired) {
        (Some(PropValue::U32(a)), PropValue::U32(b)) => a == b,
        (None, PropValue::U32(b)) => *b == 0,
        (Some(PropValue::ComponentRef(a)), PropValue::ComponentRef(b)) => a == b,
        (None, PropValue::ComponentRef(b)) => *b == 0,
        (Some(PropValue::EntityRef(a)), PropValue::EntityRef(b)) => a == b,
        (None, PropValue::EntityRef(b)) => *b == 0,
        (Some(PropValue::F32x4(a)), PropValue::F32x4(b)) => a
            .iter()
            .zip(b.iter())
            .all(|(x, y)| norm_f32(*x).to_bits() == norm_f32(*y).to_bits()),
        (None, PropValue::F32x4(b)) => b.iter().all(|y| norm_f32(*y).to_bits() == 0.0f32.to_bits()),
        _ => false,
    }
}
