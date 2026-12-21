//! Discrete Impulse lane evaluation (triggers, bounded BFS propagation, Ring 1 rate-limited sinks · s-910).
//!
//! Guarantees:
//! - Zero heap allocation on steady 60Hz ticks (reuses `CompiledFormulaProgram::impulse_queue`
//!   and caller-owned Ring 1 scratch buffers).
//! - Deterministic trigger edge detection (`OnButtonPress`, `OnTimer`, `OnGrabStart`,
//!   `OnGrabEnd`, `OnPulse`) with baseline initialization on first tick (no spurious startup fire).
//! - Strictly bounded by [`MAX_IMPULSE_STEPS_PER_TICK`] and [`MAX_LOGIC_EFFECTS_PER_TICK`].
//! - `SetVar` updates `StateVar` in-place (type-checked & finite-checked) so chained downstream
//!   Impulse sinks observe the updated value while Dataflow lane saw pre-Impulse state.
//!
//! Non-guarantees:
//! - Continuous Dataflow lane evaluation or Ring 2 volatile overrides (see [`super::formula_eval`]).

use std::collections::BTreeMap;

use alchemy_protocol::edit_field_id;

use super::super::ast::{FormulaOp, FormulaValue};
use super::effects::{
    Ring1DiscreteEffect, MAX_IMPULSE_STEPS_PER_TICK, MAX_LOGIC_EFFECTS_PER_TICK,
    MAX_RING1_WRITES_PER_SEC_PER_COMPONENT,
};
use super::formula_eval::{read_port, FormulaEvalContext};
use super::formula_ir::{CompiledFormulaProgram, NO_NODE};
use super::formula_registry::build_component_prop_write;
use crate::scene_store::{ComponentKind, EntityId, PropValue, SceneStore};

/// Execute one tick of the discrete Impulse lane on `prog`.
pub(super) fn eval_impulse_lane(
    prog: &mut CompiledFormulaProgram,
    ctx: &mut FormulaEvalContext<'_>,
) {
    prog.impulse_queue.clear();

    // Step 1: evaluate deterministic trigger edges and seed preallocated impulse queue.
    let trig_len = prog.impulse_triggers.len();
    for t in 0..trig_len {
        let idx = prog.impulse_triggers[t] as usize;
        if !prog.enabled[idx] {
            continue;
        }
        let fired = match prog.ops[idx] {
            FormulaOp::OnButtonPress => eval_trigger_button(prog, idx, ctx.store),
            FormulaOp::OnTimer => eval_trigger_timer(prog, idx, ctx.dt),
            FormulaOp::OnGrabStart => eval_trigger_grab(prog, idx, ctx.grabbed_entities, true),
            FormulaOp::OnGrabEnd => eval_trigger_grab(prog, idx, ctx.grabbed_entities, false),
            FormulaOp::OnPulse => eval_trigger_pulse(prog, idx, ctx.store),
            _ => false,
        };
        if fired {
            enqueue_impulse_children(prog, idx);
        }
    }

    // Step 2: BFS impulse propagation strictly bounded by MAX_IMPULSE_STEPS_PER_TICK.
    let mut head = 0usize;
    let mut steps = 0usize;
    while head < prog.impulse_queue.len() && steps < MAX_IMPULSE_STEPS_PER_TICK {
        let idx = prog.impulse_queue[head] as usize;
        head += 1;
        steps += 1;

        if !prog.enabled[idx] {
            continue;
        }

        let executed = match prog.ops[idx] {
            FormulaOp::SetVar => eval_impulse_set_var(prog, idx),
            FormulaOp::SetField => eval_impulse_set_field(prog, idx, ctx),
            FormulaOp::SetNodeActive => eval_impulse_set_node_active(prog, idx, ctx),
            _ => false,
        };

        if executed {
            enqueue_impulse_children(prog, idx);
        }
    }
}

fn enqueue_impulse_children(prog: &mut CompiledFormulaProgram, src_idx: usize) {
    let start = prog.impulse_adj_offsets[src_idx] as usize;
    let end = prog.impulse_adj_offsets[src_idx + 1] as usize;
    for pos in start..end {
        if prog.impulse_queue.len() >= MAX_IMPULSE_STEPS_PER_TICK {
            break;
        }
        let dst = prog.impulse_adj_targets[pos];
        if dst != NO_NODE {
            prog.impulse_queue.push(dst);
        }
    }
}

fn eval_trigger_button(prog: &mut CompiledFormulaProgram, idx: usize, store: &SceneStore) -> bool {
    let src_cid = prog.in_a_comp[idx];
    let curr = if src_cid != 0 {
        store.component(src_cid).and_then(|c| {
            if c.attached && c.enabled && store.is_live(c.owner) && c.kind == ComponentKind::Button
            {
                match c.property(edit_field_id::UI_BUTTON_PULSE) {
                    Some(PropValue::U32(p)) => Some(*p),
                    None => Some(0),
                    _ => None,
                }
            } else {
                None
            }
        })
    } else {
        None
    };

    if !prog.initialized[idx] {
        prog.prev_button_pulse[idx] = curr;
        prog.initialized[idx] = true;
        return false;
    }

    match (prog.prev_button_pulse[idx], curr) {
        (Some(prev), Some(now)) => {
            prog.prev_button_pulse[idx] = Some(now);
            now != prev
        }
        (_, next) => {
            prog.prev_button_pulse[idx] = next;
            false
        }
    }
}

fn eval_trigger_timer(prog: &mut CompiledFormulaProgram, idx: usize, dt: f32) -> bool {
    let in_a = prog.in_a_idx[idx];
    let period_raw = if in_a != NO_NODE {
        match read_port(prog, in_a) {
            Some(FormulaValue::F32(p)) => p,
            _ => return false,
        }
    } else {
        match prog.const_values[idx] {
            FormulaValue::F32(p) => p,
            _ => return false,
        }
    };
    if !period_raw.is_finite() {
        return false;
    }
    let period = period_raw.max(0.1);
    if !prog.initialized[idx] {
        prog.timer_accum_sec[idx] = 0.0;
        prog.initialized[idx] = true;
    }
    prog.timer_accum_sec[idx] += dt;
    if prog.timer_accum_sec[idx] >= period {
        prog.timer_accum_sec[idx] %= period;
        true
    } else {
        false
    }
}

fn eval_trigger_grab(
    prog: &mut CompiledFormulaProgram,
    idx: usize,
    grabbed_entities: &[EntityId],
    rising_edge: bool,
) -> bool {
    let target_e = prog.source_entities[idx];
    if target_e == 0 {
        return false;
    }
    let curr = grabbed_entities.contains(&target_e);
    if !prog.initialized[idx] {
        prog.prev_grabbed[idx] = curr;
        prog.initialized[idx] = true;
        return false;
    }
    let prev = prog.prev_grabbed[idx];
    prog.prev_grabbed[idx] = curr;
    if rising_edge {
        !prev && curr
    } else {
        prev && !curr
    }
}

fn eval_trigger_pulse(prog: &mut CompiledFormulaProgram, idx: usize, store: &SceneStore) -> bool {
    let cid = prog.component_ids[idx];
    let curr = store
        .component(cid)
        .and_then(
            |c| match c.property(edit_field_id::FORMULA_NODE_CONST_U32) {
                Some(PropValue::U32(p)) => Some(*p),
                None => Some(0),
                _ => None,
            },
        )
        .unwrap_or(0);
    if !prog.initialized[idx] {
        prog.prev_pulse[idx] = curr;
        prog.initialized[idx] = true;
        return false;
    }
    let prev = prog.prev_pulse[idx];
    prog.prev_pulse[idx] = curr;
    curr != prev
}

fn eval_impulse_set_var(prog: &mut CompiledFormulaProgram, idx: usize) -> bool {
    let sv_u32 = prog.feedback_state_var_idx[idx];
    if sv_u32 == NO_NODE {
        return false;
    }
    let sv_idx = sv_u32 as usize;
    if !prog.enabled[sv_idx] {
        return false;
    }
    let Some(val) = read_port(prog, prog.in_a_idx[idx]) else {
        return false;
    };
    if !val.is_finite() || val.value_type() != prog.value_types[sv_idx] {
        return false;
    }
    prog.state_var_values[sv_idx] = val;
    prog.initialized[sv_idx] = true;
    // Refresh cached value so downstream Impulse sinks chained after SetVar read updated state.
    prog.values[sv_idx] = Some(val);
    true
}

fn eval_impulse_set_field(
    prog: &CompiledFormulaProgram,
    idx: usize,
    ctx: &mut FormulaEvalContext<'_>,
) -> bool {
    if ctx.ring1_out.len() + ctx.ring2_out.len() >= MAX_LOGIC_EFFECTS_PER_TICK {
        return false;
    }
    let Some(val) = read_port(prog, prog.in_a_idx[idx]) else {
        return false;
    };
    let Some(write) = build_component_prop_write(
        ctx.store,
        prog.target_components[idx],
        prog.target_field_ids[idx],
        prog.field_channels[idx],
        val,
    ) else {
        return false;
    };
    push_ring1_rate_limited(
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
    )
}

fn eval_impulse_set_node_active(
    prog: &CompiledFormulaProgram,
    idx: usize,
    ctx: &mut FormulaEvalContext<'_>,
) -> bool {
    if ctx.ring1_out.len() + ctx.ring2_out.len() >= MAX_LOGIC_EFFECTS_PER_TICK {
        return false;
    }
    let target_e = prog.target_entities[idx];
    if target_e == 0
        || !ctx.store.is_live(target_e)
        || ctx.store.effective_context_radial_owner(target_e).is_err()
        || ctx.store.effective_edit_scope_owner(target_e).is_err()
    {
        return false;
    }
    let Some(FormulaValue::Bool(active)) = read_port(prog, prog.in_a_idx[idx]) else {
        return false;
    };
    push_ring1_rate_limited(
        ctx.ring1_rate_budget,
        ctx.ring1_out,
        ctx.ring1_sources_out,
        prog.root_entities[idx],
        ctx.now_sec,
        Ring1DiscreteEffect::SetNodeActive {
            entity_id: target_e,
            active,
        },
    )
}

/// Push a Ring 1 discrete effect if the per-(source, target) 1-second rate budget allows it.
pub(super) fn push_ring1_rate_limited(
    budget: &mut BTreeMap<(EntityId, u8, u64), (f64, u32)>,
    out: &mut Vec<Ring1DiscreteEffect>,
    sources_out: &mut Vec<EntityId>,
    source_entity_id: EntityId,
    now: f64,
    eff: Ring1DiscreteEffect,
) -> bool {
    let (kind_tag, target_id) = eff.rate_limit_key();
    let key = (source_entity_id, kind_tag, target_id);
    let entry = budget.entry(key).or_insert((now, 0));
    let allowed = if now - entry.0 >= 1.0 {
        *entry = (now, 1);
        true
    } else if entry.1 < MAX_RING1_WRITES_PER_SEC_PER_COMPONENT {
        entry.1 += 1;
        true
    } else {
        false
    };
    if allowed {
        out.push(eff);
        sources_out.push(source_entity_id);
    }
    allowed
}
