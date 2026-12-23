//! Extended math and vector Dataflow evaluators for `CompiledFormulaProgram` (s-1056).
//!
//! Guarantees:
//! - Pure stack-only computation with zero heap allocations on steady 60Hz ticks.
//! - Fail-closed (`None`) on non-finite inputs/outputs (`NaN` / `±inf`), division or modulo by
//!   zero, negative `Sqrt`, degenerate `Smoothstep` (`edge0 >= edge1`), integer overflow
//!   (`i32::MIN.checked_abs()`, `i32::MIN.checked_rem(-1)`), and near-zero `Normalize`.
//!
//! Non-guarantees:
//! - Core arithmetic, comparison, or time inputs (see [`super::formula_eval`]).

use super::super::ast::{FormulaOp, FormulaValue};
use super::formula_eval::read_port;
use super::formula_ir::CompiledFormulaProgram;

/// Threshold for squared vector length below which [`FormulaOp::Normalize`] fails closed
/// (matches `eval_make_quat` axis-length guard).
const MIN_NORMALIZE_LEN_SQ: f32 = 1e-12;

#[inline]
fn vec3_finite(v: [f32; 3]) -> bool {
    v[0].is_finite() && v[1].is_finite() && v[2].is_finite()
}

/// Evaluate extended math (`Sin`..`Smoothstep`) and vector (`Dot`..`Distance`) ops.
pub(super) fn eval_math_or_vector_op(
    prog: &CompiledFormulaProgram,
    idx: usize,
) -> Option<FormulaValue> {
    match prog.ops[idx] {
        FormulaOp::Sin => {
            let FormulaValue::F32(x) = read_port(prog, prog.in_a_idx[idx])? else {
                return None;
            };
            x.is_finite().then(|| FormulaValue::try_f32(x.sin()))?
        }
        FormulaOp::Cos => {
            let FormulaValue::F32(x) = read_port(prog, prog.in_a_idx[idx])? else {
                return None;
            };
            x.is_finite().then(|| FormulaValue::try_f32(x.cos()))?
        }
        FormulaOp::Abs => match read_port(prog, prog.in_a_idx[idx])? {
            FormulaValue::F32(x) => x.is_finite().then(|| FormulaValue::try_f32(x.abs()))?,
            FormulaValue::I32(x) => x.checked_abs().map(FormulaValue::I32),
            FormulaValue::Vec3(v) => vec3_finite(v)
                .then(|| FormulaValue::try_vec3([v[0].abs(), v[1].abs(), v[2].abs()]))?,
            _ => None,
        },
        FormulaOp::Min => eval_min_max(prog, idx, true),
        FormulaOp::Max => eval_min_max(prog, idx, false),
        FormulaOp::Pow => {
            let (FormulaValue::F32(base), FormulaValue::F32(exp)) = (
                read_port(prog, prog.in_a_idx[idx])?,
                read_port(prog, prog.in_b_idx[idx])?,
            ) else {
                return None;
            };
            if !base.is_finite() || !exp.is_finite() {
                return None;
            }
            FormulaValue::try_f32(base.powf(exp))
        }
        FormulaOp::Sqrt => {
            let FormulaValue::F32(x) = read_port(prog, prog.in_a_idx[idx])? else {
                return None;
            };
            if !x.is_finite() || x < 0.0 {
                return None;
            }
            FormulaValue::try_f32(x.sqrt())
        }
        FormulaOp::Mod => match (
            read_port(prog, prog.in_a_idx[idx])?,
            read_port(prog, prog.in_b_idx[idx])?,
        ) {
            (FormulaValue::F32(a), FormulaValue::F32(b)) => {
                if !a.is_finite() || !b.is_finite() || b == 0.0 {
                    return None;
                }
                FormulaValue::try_f32(a % b)
            }
            (FormulaValue::I32(a), FormulaValue::I32(b)) => {
                if b == 0 {
                    return None;
                }
                a.checked_rem(b).map(FormulaValue::I32)
            }
            _ => None,
        },
        FormulaOp::Floor => {
            let FormulaValue::F32(x) = read_port(prog, prog.in_a_idx[idx])? else {
                return None;
            };
            x.is_finite().then(|| FormulaValue::try_f32(x.floor()))?
        }
        FormulaOp::Ceil => {
            let FormulaValue::F32(x) = read_port(prog, prog.in_a_idx[idx])? else {
                return None;
            };
            x.is_finite().then(|| FormulaValue::try_f32(x.ceil()))?
        }
        FormulaOp::Smoothstep => {
            let (FormulaValue::F32(edge0), FormulaValue::F32(edge1), FormulaValue::F32(x)) = (
                read_port(prog, prog.in_a_idx[idx])?,
                read_port(prog, prog.in_b_idx[idx])?,
                read_port(prog, prog.in_c_idx[idx])?,
            ) else {
                return None;
            };
            if !edge0.is_finite() || !edge1.is_finite() || !x.is_finite() || edge0 >= edge1 {
                return None;
            }
            let span = edge1 - edge0;
            if !span.is_finite() || span <= 0.0 {
                return None;
            }
            let t = ((x - edge0) / span).clamp(0.0, 1.0);
            FormulaValue::try_f32(t * t * (3.0 - 2.0 * t))
        }
        FormulaOp::Dot => {
            let (FormulaValue::Vec3(a), FormulaValue::Vec3(b)) = (
                read_port(prog, prog.in_a_idx[idx])?,
                read_port(prog, prog.in_b_idx[idx])?,
            ) else {
                return None;
            };
            if !vec3_finite(a) || !vec3_finite(b) {
                return None;
            }
            FormulaValue::try_f32(a[0] * b[0] + a[1] * b[1] + a[2] * b[2])
        }
        FormulaOp::Cross => {
            let (FormulaValue::Vec3(a), FormulaValue::Vec3(b)) = (
                read_port(prog, prog.in_a_idx[idx])?,
                read_port(prog, prog.in_b_idx[idx])?,
            ) else {
                return None;
            };
            if !vec3_finite(a) || !vec3_finite(b) {
                return None;
            }
            FormulaValue::try_vec3([
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ])
        }
        FormulaOp::Length => {
            let FormulaValue::Vec3(v) = read_port(prog, prog.in_a_idx[idx])? else {
                return None;
            };
            if !vec3_finite(v) {
                return None;
            }
            let len_sq = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
            if !len_sq.is_finite() {
                return None;
            }
            FormulaValue::try_f32(len_sq.sqrt())
        }
        FormulaOp::Normalize => {
            let FormulaValue::Vec3(v) = read_port(prog, prog.in_a_idx[idx])? else {
                return None;
            };
            if !vec3_finite(v) {
                return None;
            }
            let len_sq = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
            if !len_sq.is_finite() || len_sq <= MIN_NORMALIZE_LEN_SQ {
                return None;
            }
            let inv_len = len_sq.sqrt().recip();
            FormulaValue::try_vec3([v[0] * inv_len, v[1] * inv_len, v[2] * inv_len])
        }
        FormulaOp::Distance => {
            let (FormulaValue::Vec3(a), FormulaValue::Vec3(b)) = (
                read_port(prog, prog.in_a_idx[idx])?,
                read_port(prog, prog.in_b_idx[idx])?,
            ) else {
                return None;
            };
            if !vec3_finite(a) || !vec3_finite(b) {
                return None;
            }
            let dx = a[0] - b[0];
            let dy = a[1] - b[1];
            let dz = a[2] - b[2];
            let dist_sq = dx * dx + dy * dy + dz * dz;
            if !dist_sq.is_finite() {
                return None;
            }
            FormulaValue::try_f32(dist_sq.sqrt())
        }
        _ => None,
    }
}

fn eval_min_max(prog: &CompiledFormulaProgram, idx: usize, is_min: bool) -> Option<FormulaValue> {
    match (
        read_port(prog, prog.in_a_idx[idx])?,
        read_port(prog, prog.in_b_idx[idx])?,
    ) {
        (FormulaValue::F32(a), FormulaValue::F32(b)) => {
            if !a.is_finite() || !b.is_finite() {
                return None;
            }
            FormulaValue::try_f32(if is_min { a.min(b) } else { a.max(b) })
        }
        (FormulaValue::I32(a), FormulaValue::I32(b)) => {
            Some(FormulaValue::I32(if is_min { a.min(b) } else { a.max(b) }))
        }
        (FormulaValue::Vec3(a), FormulaValue::Vec3(b)) => {
            if !vec3_finite(a) || !vec3_finite(b) {
                return None;
            }
            let out = if is_min {
                [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])]
            } else {
                [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])]
            };
            FormulaValue::try_vec3(out)
        }
        _ => None,
    }
}
