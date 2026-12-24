//! Pure wire/property encoding helpers for `ShaderRoot` and `ShaderNode` diff apply (s-1051).
//!
//! Guarantees:
//! - Canonicalizes `-0.0` to `+0.0` and rejects non-finite or out-of-range float constants
//!   and invalid parameter ranges (`min > max` or `step < 0`) fail-closed.
//! - Uses `scene_store::lookup_field_spec` as the single SSoT for `EditSetField` wire encoding.
//! - Respects exact absent-property defaults (`SHADER_NODE_OP = Const`,
//!   `SHADER_NODE_PARAM_RANGE = [0.0, 1.0, 0.0, 0.0]`) to avoid spurious delta ops.
//!
//! Non-guarantees:
//! - Host-side authorization, SoftLease checks, or CAS hash generation.

#![forbid(unsafe_code)]

use alchemy_protocol::{edit_field_id, PrefabSpawnProp};

use super::super::graph::ShaderGraphNode;
use super::super::types::{ShaderOp, SHADER_NODE_CONST_MAX, SHADER_NODE_CONST_MIN};
use super::error::ShaderDiffError;
use crate::scene_store::{
    lookup_field_spec, prop_value_to_spawn_proto, ComponentId, ComponentRecord, PropValue,
};

/// Canonical default value for `SHADER_NODE_PARAM_RANGE` when absent in sparse storage.
pub(super) const DEFAULT_SHADER_PARAM_RANGE: [f32; 4] = [0.0, 1.0, 0.0, 0.0];

#[inline]
pub(super) fn norm_f32(v: f32) -> f32 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

#[inline]
fn norm_f32x4(v: [f32; 4]) -> [f32; 4] {
    [
        norm_f32(v[0]),
        norm_f32(v[1]),
        norm_f32(v[2]),
        norm_f32(v[3]),
    ]
}

#[inline]
fn f32x4_bits_eq(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter()
        .zip(b.iter())
        .all(|(x, y)| norm_f32(*x).to_bits() == norm_f32(*y).to_bits())
}

/// Validate and canonicalize `SHADER_NODE_CONST_F32X4` payload.
pub(super) fn validate_const_f32x4(v: [f32; 4]) -> Result<[f32; 4], ShaderDiffError> {
    let norm = norm_f32x4(v);
    if !norm
        .iter()
        .all(|x| x.is_finite() && (SHADER_NODE_CONST_MIN..=SHADER_NODE_CONST_MAX).contains(x))
    {
        return Err(ShaderDiffError::InvalidPayload {
            detail: "constant float out of finite range".to_owned(),
        });
    }
    Ok(norm)
}

/// Validate and canonicalize `SHADER_NODE_PARAM_RANGE` payload (`min <= max`, `step >= 0`).
pub(super) fn validate_param_range(v: [f32; 4]) -> Result<[f32; 4], ShaderDiffError> {
    let norm = norm_f32x4(v);
    if !norm
        .iter()
        .all(|x| x.is_finite() && (SHADER_NODE_CONST_MIN..=SHADER_NODE_CONST_MAX).contains(x))
        || norm[0] > norm[1]
        || norm[2] < 0.0
    {
        return Err(ShaderDiffError::InvalidPayload {
            detail: "param range out of valid bounds (min <= max, step >= 0)".to_owned(),
        });
    }
    Ok(norm)
}

/// Encode a single `(field_id, PropValue)` into wire `EditSetField::value` bytes.
pub(super) fn encode_set_field_bytes(
    field_id: u32,
    value: &PropValue,
) -> Result<Vec<u8>, ShaderDiffError> {
    let spec = lookup_field_spec(field_id).ok_or_else(|| ShaderDiffError::InvalidPayload {
        detail: format!("unknown field_id {field_id}"),
    })?;
    if !(spec.validate)(value) {
        return Err(ShaderDiffError::InvalidPayload {
            detail: format!("value failed validation for field_id {field_id}"),
        });
    }
    spec.encode(value)
        .ok_or_else(|| ShaderDiffError::InvalidPayload {
            detail: format!("failed to encode field_id {field_id}"),
        })
}

/// True when `op` carries a user-visible DSL identifier (`param` / `tex` / `let`).
/// `SurfaceOut` (`surface { ... }`) is anonymous in DSL.
#[inline]
pub(super) fn is_named_shader_op(op: ShaderOp) -> bool {
    op != ShaderOp::SurfaceOut
}

/// Build `PrefabSpawnProp` entries for a newly spawned `ShaderNode` component.
///
/// Only internal `local_component_id` references (`inputs_local`) are written here (so
/// `EditSpawnPrefab` remaps them atomically); external `Texture2D` references (`texture_ref`)
/// and references to pre-existing `ShaderNode`s are left unset here and populated in Phase B
/// because host `prepare_spawn_prefab` applies `ExternalRefPolicy::Clear`.
pub(super) fn build_spawn_shader_node_props(
    node: &ShaderGraphNode,
    inputs_local: [ComponentId; 4],
) -> Result<Vec<PrefabSpawnProp>, ShaderDiffError> {
    let const_f32x4 = validate_const_f32x4(node.const_f32x4)?;
    let param_range = validate_param_range(node.param_range)?;

    let mut props = Vec::with_capacity(10);
    let mut push = |k: u32, v: PropValue| {
        props.push(prop_value_to_spawn_proto(k, &v));
    };

    push(
        edit_field_id::SHADER_NODE_OP,
        PropValue::U32(node.op as u32),
    );
    push(
        edit_field_id::SHADER_NODE_VALUE_TYPE,
        PropValue::U32(node.value_type as u32),
    );

    const INPUT_FIELD_IDS: [u32; 4] = [
        edit_field_id::SHADER_NODE_IN_A,
        edit_field_id::SHADER_NODE_IN_B,
        edit_field_id::SHADER_NODE_IN_C,
        edit_field_id::SHADER_NODE_IN_D,
    ];
    for (field_id, local_cid) in INPUT_FIELD_IDS.into_iter().zip(inputs_local) {
        if local_cid != 0 {
            push(field_id, PropValue::ComponentRef(local_cid));
        }
    }

    if !f32x4_bits_eq(const_f32x4, [0.0; 4]) {
        push(
            edit_field_id::SHADER_NODE_CONST_F32X4,
            PropValue::F32x4(const_f32x4),
        );
    }
    if !f32x4_bits_eq(param_range, DEFAULT_SHADER_PARAM_RANGE) {
        push(
            edit_field_id::SHADER_NODE_PARAM_RANGE,
            PropValue::F32x4(param_range),
        );
    }
    if node.param_u32 != 0 {
        push(
            edit_field_id::SHADER_NODE_PARAM_U32,
            PropValue::U32(node.param_u32),
        );
    }

    Ok(props)
}

/// Compare an existing `ComponentRecord` field against a desired `PropValue`, treating absent
/// sparse properties as their exact schema default value.
pub(super) fn existing_field_matches(
    comp: &ComponentRecord,
    field_id: u32,
    desired: &PropValue,
) -> bool {
    let cur = comp.property(field_id);
    match (cur, desired) {
        (Some(PropValue::U32(a)), PropValue::U32(b)) => a == b,
        (None, PropValue::U32(b)) => {
            let default_u32 = if field_id == edit_field_id::SHADER_NODE_OP {
                ShaderOp::default() as u32
            } else {
                0
            };
            *b == default_u32
        }
        (Some(PropValue::ComponentRef(a)), PropValue::ComponentRef(b)) => a == b,
        (None, PropValue::ComponentRef(b)) => *b == 0,
        (Some(PropValue::F32x4(a)), PropValue::F32x4(b)) => f32x4_bits_eq(*a, *b),
        (None, PropValue::F32x4(b)) => {
            let default_arr = if field_id == edit_field_id::SHADER_NODE_PARAM_RANGE {
                DEFAULT_SHADER_PARAM_RANGE
            } else {
                [0.0; 4]
            };
            f32x4_bits_eq(default_arr, *b)
        }
        _ => false,
    }
}
