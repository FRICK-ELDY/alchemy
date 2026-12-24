//! Dataflow & Impulse 2-lane SoA evaluation for compiled Formula programs (s-910).
//!
//! Guarantees:
//! - Zero heap allocation on steady 60Hz ticks (operates strictly on preallocated SoA slices
//!   inside [`CompiledFormulaProgram`] and caller-owned Ring 1 / Ring 2 scratch buffers).
//! - Dataflow lane runs first over Kahn topological order (`dataflow_topo_order`) within
//!   [`MAX_LOGIC_OPS_PER_TICK`]; `StateVar` reads observe pre-Impulse values so feedback
//!   toggle circuits (`door_open = !door_open`) are deterministic.
//! - Impulse lane runs second within [`MAX_IMPULSE_STEPS_PER_TICK`]; `SetVar` updates
//!   `StateVar` for downstream chained Impulse sinks and subsequent ticks.
//! - Fail-closed on port type mismatch, division by zero, `NaN`/`inf`, self-rewrite into
//!   `ComponentRole::Logic`, unknown `field_id`, or out-of-range values (suppresses only the
//!   failing node/effect without panicking or halting other graphs).
//! - Separates Ring 2 volatile continuous overrides (`SetEntityTransformDelta`,
//!   `LightIntensity`, `MaterialEmissive`) from Ring 1 rate-limited discrete writes.
//!
//! Non-guarantees:
//! - Graph compilation (see [`super::formula_ir`]) or legacy `ComponentKind::Logic` evaluation
//!   (see [`super::engine`]).

use std::collections::BTreeMap;

use super::super::ast::{FormulaFieldChannel, FormulaGraph, FormulaOp, FormulaValue};
use super::effects::{Ring1DiscreteEffect, VolatileRing2Effect, MAX_LOGIC_OPS_PER_TICK};
use super::formula_impulse::eval_impulse_lane;
use super::formula_ir::{CompiledFormulaProgram, NO_NODE, UNRESOLVED_NODE};
use super::formula_math::eval_math_or_vector_op;
use super::formula_registry::{eval_drive_field, eval_drive_transform_delta, read_component_field};
use crate::scene_store::{ComponentId, EntityId, SceneStore};

/// Mutable Ring 1 / Ring 2 output sinks shared with [`super::DualAstKernel`].
pub(super) struct FormulaEvalContext<'a> {
    pub store: &'a SceneStore,
    pub dt: f32,
    pub now_sec: f64,
    pub grabbed_entities: &'a [EntityId],
    pub contacted_entities: &'a [EntityId],
    pub gazed_entities: &'a [EntityId],
    pub ring1_rate_budget: &'a mut BTreeMap<(EntityId, u8, u64), (f64, u32)>,
    pub ring1_out: &'a mut Vec<Ring1DiscreteEffect>,
    pub ring1_sources_out: &'a mut Vec<EntityId>,
    pub ring2_out: &'a mut Vec<VolatileRing2Effect>,
    pub ops_budget: usize,
}

/// Evaluate one 60Hz tick of `prog`: Dataflow lane first, then Impulse lane.
pub(super) fn eval_formula_program(
    prog: &mut CompiledFormulaProgram,
    ctx: &mut FormulaEvalContext<'_>,
) {
    if prog.is_empty() {
        return;
    }

    // Clear per-tick evaluated output slots without deallocating.
    prog.values.fill(None);

    eval_dataflow_lane(prog, ctx);
    eval_impulse_lane(prog, ctx);
}

fn eval_dataflow_lane(prog: &mut CompiledFormulaProgram, ctx: &mut FormulaEvalContext<'_>) {
    let topo_len = prog.dataflow_topo_order.len();
    for step in 0..topo_len {
        if step >= ctx.ops_budget {
            break;
        }
        let idx = prog.dataflow_topo_order[step] as usize;
        if !prog.enabled[idx] {
            continue;
        }

        let op = prog.ops[idx];
        if op.is_impulse_trigger() || op.is_impulse_sink() || op.is_impulse_flow_control() {
            continue;
        }

        match op {
            FormulaOp::DriveField => {
                eval_drive_field(prog, idx, ctx);
            }
            FormulaOp::DriveTransformDelta => {
                eval_drive_transform_delta(prog, idx, ctx);
            }
            FormulaOp::Display => {
                // Pure read-only observer: caches upstream typed value without any Ring 1/Ring 2 writes (s-1057).
                prog.values[idx] = read_port(prog, prog.in_a_idx[idx]).filter(|v| v.is_finite());
            }
            _ => {
                let evaluated = eval_dataflow_value(prog, idx, ctx.store, ctx.now_sec, ctx.dt);
                prog.values[idx] =
                    evaluated.filter(|v| v.is_finite() && v.value_type() == prog.value_types[idx]);
            }
        }
    }
}

#[inline]
pub(super) fn read_port(prog: &CompiledFormulaProgram, port_idx: u32) -> Option<FormulaValue> {
    if port_idx == NO_NODE {
        return None;
    }
    prog.values.get(port_idx as usize).copied().flatten()
}

fn eval_dataflow_value(
    prog: &mut CompiledFormulaProgram,
    idx: usize,
    store: &SceneStore,
    now_sec: f64,
    dt: f32,
) -> Option<FormulaValue> {
    match prog.ops[idx] {
        FormulaOp::Const => {
            let v = prog.const_values[idx];
            v.is_finite().then_some(v)
        }
        FormulaOp::StateVar => {
            if !prog.initialized[idx] {
                prog.state_var_values[idx] = prog.const_values[idx];
                prog.initialized[idx] = true;
            }
            let v = prog.state_var_values[idx];
            v.is_finite().then_some(v)
        }
        FormulaOp::ReadComponentField => read_component_field(
            store,
            prog.in_a_comp[idx],
            prog.source_field_ids[idx],
            prog.field_channels[idx],
            prog.value_types[idx],
        ),
        FormulaOp::Add => eval_binary_arith(prog, idx, ArithOp::Add),
        FormulaOp::Sub => eval_binary_arith(prog, idx, ArithOp::Sub),
        FormulaOp::Mul => eval_binary_arith(prog, idx, ArithOp::Mul),
        FormulaOp::Div => eval_binary_arith(prog, idx, ArithOp::Div),
        FormulaOp::Neg => match read_port(prog, prog.in_a_idx[idx])? {
            FormulaValue::F32(a) => FormulaValue::try_f32(-a),
            FormulaValue::I32(a) => a.checked_neg().map(FormulaValue::I32),
            FormulaValue::Vec3(a) => FormulaValue::try_vec3([-a[0], -a[1], -a[2]]),
            _ => None,
        },
        FormulaOp::Lerp => {
            let a = read_port(prog, prog.in_a_idx[idx])?;
            let b = read_port(prog, prog.in_b_idx[idx])?;
            let FormulaValue::F32(t_raw) = read_port(prog, prog.in_c_idx[idx])? else {
                return None;
            };
            if !t_raw.is_finite() {
                return None;
            }
            let t = t_raw.clamp(0.0, 1.0);
            match (a, b) {
                (FormulaValue::F32(x), FormulaValue::F32(y)) => {
                    FormulaValue::try_f32(x + (y - x) * t)
                }
                (FormulaValue::Vec3(x), FormulaValue::Vec3(y)) => FormulaValue::try_vec3([
                    x[0] + (y[0] - x[0]) * t,
                    x[1] + (y[1] - x[1]) * t,
                    x[2] + (y[2] - x[2]) * t,
                ]),
                _ => None,
            }
        }
        FormulaOp::Clamp => {
            let x = read_port(prog, prog.in_a_idx[idx])?;
            let lo = read_port(prog, prog.in_b_idx[idx])?;
            let hi = read_port(prog, prog.in_c_idx[idx])?;
            match (x, lo, hi) {
                (FormulaValue::F32(v), FormulaValue::F32(min), FormulaValue::F32(max))
                    if min <= max =>
                {
                    FormulaValue::try_f32(v.clamp(min, max))
                }
                (FormulaValue::I32(v), FormulaValue::I32(min), FormulaValue::I32(max))
                    if min <= max =>
                {
                    Some(FormulaValue::I32(v.clamp(min, max)))
                }
                _ => None,
            }
        }
        FormulaOp::Select => {
            let FormulaValue::Bool(cond) = read_port(prog, prog.in_a_idx[idx])? else {
                return None;
            };
            let then_v = read_port(prog, prog.in_b_idx[idx])?;
            let else_v = read_port(prog, prog.in_c_idx[idx])?;
            if then_v.value_type() != else_v.value_type() {
                return None;
            }
            Some(if cond { then_v } else { else_v })
        }
        FormulaOp::Eq | FormulaOp::Ne => {
            let a = read_port(prog, prog.in_a_idx[idx])?;
            let b = read_port(prog, prog.in_b_idx[idx])?;
            if a.value_type() != b.value_type() {
                return None;
            }
            let eq = a == b;
            Some(FormulaValue::Bool(if prog.ops[idx] == FormulaOp::Eq {
                eq
            } else {
                !eq
            }))
        }
        FormulaOp::Lt | FormulaOp::Le | FormulaOp::Gt | FormulaOp::Ge => {
            let a = read_port(prog, prog.in_a_idx[idx])?;
            let b = read_port(prog, prog.in_b_idx[idx])?;
            let res = match (a, b, prog.ops[idx]) {
                (FormulaValue::F32(x), FormulaValue::F32(y), FormulaOp::Lt) => x < y,
                (FormulaValue::F32(x), FormulaValue::F32(y), FormulaOp::Le) => x <= y,
                (FormulaValue::F32(x), FormulaValue::F32(y), FormulaOp::Gt) => x > y,
                (FormulaValue::F32(x), FormulaValue::F32(y), FormulaOp::Ge) => x >= y,
                (FormulaValue::I32(x), FormulaValue::I32(y), FormulaOp::Lt) => x < y,
                (FormulaValue::I32(x), FormulaValue::I32(y), FormulaOp::Le) => x <= y,
                (FormulaValue::I32(x), FormulaValue::I32(y), FormulaOp::Gt) => x > y,
                (FormulaValue::I32(x), FormulaValue::I32(y), FormulaOp::Ge) => x >= y,
                _ => return None,
            };
            Some(FormulaValue::Bool(res))
        }
        FormulaOp::And => match (
            read_port(prog, prog.in_a_idx[idx])?,
            read_port(prog, prog.in_b_idx[idx])?,
        ) {
            (FormulaValue::Bool(a), FormulaValue::Bool(b)) => Some(FormulaValue::Bool(a && b)),
            _ => None,
        },
        FormulaOp::Or => match (
            read_port(prog, prog.in_a_idx[idx])?,
            read_port(prog, prog.in_b_idx[idx])?,
        ) {
            (FormulaValue::Bool(a), FormulaValue::Bool(b)) => Some(FormulaValue::Bool(a || b)),
            _ => None,
        },
        FormulaOp::Not => match read_port(prog, prog.in_a_idx[idx])? {
            FormulaValue::Bool(a) => Some(FormulaValue::Bool(!a)),
            _ => None,
        },
        FormulaOp::MakeVec3 => match (
            read_port(prog, prog.in_a_idx[idx])?,
            read_port(prog, prog.in_b_idx[idx])?,
            read_port(prog, prog.in_c_idx[idx])?,
        ) {
            (FormulaValue::F32(x), FormulaValue::F32(y), FormulaValue::F32(z)) => {
                FormulaValue::try_vec3([x, y, z])
            }
            _ => None,
        },
        FormulaOp::MakeQuat => eval_make_quat(prog, idx),
        FormulaOp::ExtractChannel => {
            let src = read_port(prog, prog.in_a_idx[idx])?;
            match (src, prog.field_channels[idx]) {
                (FormulaValue::Vec3(a), FormulaFieldChannel::X) => FormulaValue::try_f32(a[0]),
                (FormulaValue::Vec3(a), FormulaFieldChannel::Y) => FormulaValue::try_f32(a[1]),
                (FormulaValue::Vec3(a), FormulaFieldChannel::Z) => FormulaValue::try_f32(a[2]),
                (FormulaValue::Quat(q), FormulaFieldChannel::X) => FormulaValue::try_f32(q[0]),
                (FormulaValue::Quat(q), FormulaFieldChannel::Y) => FormulaValue::try_f32(q[1]),
                (FormulaValue::Quat(q), FormulaFieldChannel::Z) => FormulaValue::try_f32(q[2]),
                (FormulaValue::Quat(q), FormulaFieldChannel::W) => FormulaValue::try_f32(q[3]),
                _ => None,
            }
        }
        FormulaOp::ElapsedTime => {
            if !now_sec.is_finite() || now_sec < 0.0 {
                return None;
            }
            FormulaValue::try_f32(now_sec as f32)
        }
        FormulaOp::DeltaTime => {
            if !dt.is_finite() || dt < 0.0 {
                return None;
            }
            FormulaValue::try_f32(dt)
        }
        FormulaOp::Sin
        | FormulaOp::Cos
        | FormulaOp::Abs
        | FormulaOp::Min
        | FormulaOp::Max
        | FormulaOp::Pow
        | FormulaOp::Sqrt
        | FormulaOp::Mod
        | FormulaOp::Floor
        | FormulaOp::Ceil
        | FormulaOp::Smoothstep
        | FormulaOp::Dot
        | FormulaOp::Cross
        | FormulaOp::Length
        | FormulaOp::Normalize
        | FormulaOp::Distance => eval_math_or_vector_op(prog, idx),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum ArithOp {
    Add,
    Sub,
    Mul,
    Div,
}

fn eval_binary_arith(
    prog: &CompiledFormulaProgram,
    idx: usize,
    op: ArithOp,
) -> Option<FormulaValue> {
    let a = read_port(prog, prog.in_a_idx[idx])?;
    let b = read_port(prog, prog.in_b_idx[idx])?;
    match (a, b) {
        (FormulaValue::F32(x), FormulaValue::F32(y)) => {
            let r = match op {
                ArithOp::Add => x + y,
                ArithOp::Sub => x - y,
                ArithOp::Mul => x * y,
                ArithOp::Div => {
                    if y == 0.0 {
                        return None;
                    }
                    x / y
                }
            };
            FormulaValue::try_f32(r)
        }
        (FormulaValue::I32(x), FormulaValue::I32(y)) => match op {
            ArithOp::Add => x.checked_add(y).map(FormulaValue::I32),
            ArithOp::Sub => x.checked_sub(y).map(FormulaValue::I32),
            ArithOp::Mul => x.checked_mul(y).map(FormulaValue::I32),
            ArithOp::Div => {
                if y == 0 {
                    return None;
                }
                x.checked_div(y).map(FormulaValue::I32)
            }
        },
        (FormulaValue::Vec3(x), FormulaValue::Vec3(y)) => {
            let mut out = [0.0f32; 3];
            for c in 0..3 {
                out[c] = match op {
                    ArithOp::Add => x[c] + y[c],
                    ArithOp::Sub => x[c] - y[c],
                    ArithOp::Mul => x[c] * y[c],
                    ArithOp::Div => {
                        if y[c] == 0.0 {
                            return None;
                        }
                        x[c] / y[c]
                    }
                };
            }
            FormulaValue::try_vec3(out)
        }
        _ => None,
    }
}

fn eval_make_quat(prog: &CompiledFormulaProgram, idx: usize) -> Option<FormulaValue> {
    let a = read_port(prog, prog.in_a_idx[idx])?;
    let b = read_port(prog, prog.in_b_idx[idx])?;
    match (a, b, prog.in_c_idx[idx]) {
        // Axis-angle: `in_a = Vec3(axis)`, `in_b = F32(angle_rad)`, `in_c` unconnected.
        (FormulaValue::Vec3(axis), FormulaValue::F32(angle), NO_NODE) => {
            let len_sq = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
            if !len_sq.is_finite() || len_sq <= 1e-12 {
                return None;
            }
            let inv_len = len_sq.sqrt().recip();
            let (s, c) = (angle * 0.5).sin_cos();
            FormulaValue::try_quat([
                axis[0] * inv_len * s,
                axis[1] * inv_len * s,
                axis[2] * inv_len * s,
                c,
            ])
        }
        // Euler XYZ (radians): `in_a = rx`, `in_b = ry`, `in_c = rz`.
        (FormulaValue::F32(rx), FormulaValue::F32(ry), c_idx)
            if c_idx != NO_NODE && c_idx != UNRESOLVED_NODE =>
        {
            let FormulaValue::F32(rz) = read_port(prog, c_idx)? else {
                return None;
            };
            let (sx, cx) = (rx * 0.5).sin_cos();
            let (sy, cy) = (ry * 0.5).sin_cos();
            let (sz, cz) = (rz * 0.5).sin_cos();
            let q = [
                sx * cy * cz + cx * sy * sz,
                cx * sy * cz - sx * cy * sz,
                cx * cy * sz + sx * sy * cz,
                cx * cy * cz - sx * sy * sz,
            ];
            let norm = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
            if !norm.is_finite() || norm <= 1e-12 {
                return None;
            }
            FormulaValue::try_quat([q[0] / norm, q[1] / norm, q[2] / norm, q[3] / norm])
        }
        _ => None,
    }
}

/// Pure read-only Dataflow evaluation returning current typed values for every `Display` node
/// in `graph` without emitting Ring 1 / Ring 2 effects or mutating `store` (s-1057).
///
/// Returns an empty map immediately when `graph` contains no `FormulaOp::Display` nodes.
pub fn eval_formula_display_values(
    store: &SceneStore,
    graph: &FormulaGraph,
    now_sec: f64,
    dt: f32,
) -> BTreeMap<ComponentId, FormulaValue> {
    if !graph.nodes.iter().any(|n| n.op == FormulaOp::Display) {
        return BTreeMap::new();
    }
    let mut prog = CompiledFormulaProgram::default();
    let empty_prior = BTreeMap::new();
    prog.compile(graph, &empty_prior);
    prog.values.fill(None);

    let topo_len = prog.dataflow_topo_order.len();
    for step in 0..topo_len {
        if step >= MAX_LOGIC_OPS_PER_TICK {
            break;
        }
        let idx = prog.dataflow_topo_order[step] as usize;
        if !prog.enabled[idx] {
            continue;
        }
        let op = prog.ops[idx];
        if op.is_impulse_trigger()
            || op.is_impulse_sink()
            || op.is_impulse_flow_control()
            || matches!(op, FormulaOp::DriveField | FormulaOp::DriveTransformDelta)
        {
            continue;
        }
        if op == FormulaOp::Display {
            prog.values[idx] = read_port(&prog, prog.in_a_idx[idx]).filter(|v| v.is_finite());
        } else {
            let evaluated = eval_dataflow_value(&mut prog, idx, store, now_sec, dt);
            prog.values[idx] =
                evaluated.filter(|v| v.is_finite() && v.value_type() == prog.value_types[idx]);
        }
    }

    let mut out = BTreeMap::new();
    for i in 0..prog.component_ids.len() {
        if prog.ops[i] == FormulaOp::Display {
            if let Some(val) = prog.values[i] {
                out.insert(prog.component_ids[i], val);
            }
        }
    }
    out
}
