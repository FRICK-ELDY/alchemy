//! Discrete Impulse lane evaluation (triggers, bounded LIFO DFS propagation, Ring 1 rate-limited sinks · s-910 / s-1057).
//!
//! Guarantees:
//! - Zero heap allocation on steady 60Hz ticks (reuses `CompiledFormulaProgram::impulse_queue`
//!   and caller-owned Ring 1 scratch buffers).
//! - Deterministic trigger edge detection (`OnButtonPress`, `OnTimer`, `OnGrabStart`,
//!   `OnGrabEnd`, `OnPulse`, `OnContactEnter`, `OnContactExit`, `OnGazeEnter`, `OnGazeExit`)
//!   with baseline initialization on first tick (no spurious startup fire).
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
    Ring1DiscreteEffect, MAX_DELAY_DURATION_SEC, MAX_IMPULSE_STEPS_PER_TICK,
    MAX_LOGIC_EFFECTS_PER_TICK, MAX_PENDING_DELAYS_PER_NODE, MAX_PENDING_DELAYS_TOTAL,
    MAX_RING1_WRITES_PER_SEC_PER_COMPONENT, MAX_TRIGGER_ENTITIES_PER_TICK,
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
    let mut steps = 0usize;

    // Step 1a (2-pass): advance ALL existing pending `Delay` timers first so a newly-enqueued
    // downstream `Delay` in a `Delay A -> Delay B` chain is never decremented in the same tick
    // regardless of `component_id` ordering (s-1057).
    let delay_len = prog.delay_nodes.len();
    for d in 0..delay_len {
        let idx = prog.delay_nodes[d] as usize;
        prog.delay_matured_scratch[d] = if prog.enabled[idx] {
            advance_delay_queue(prog, idx, ctx.dt)
        } else {
            0
        };
    }
    for d in 0..delay_len {
        let matured = prog.delay_matured_scratch[d];
        if matured == 0 {
            continue;
        }
        let idx = prog.delay_nodes[d] as usize;
        for _ in 0..matured {
            if steps >= MAX_IMPULSE_STEPS_PER_TICK {
                break;
            }
            prog.impulse_queue.clear();
            push_impulse_children_for_slot(prog, idx, 0);
            drain_impulse_stack(prog, ctx, &mut steps);
        }
    }

    // Step 1b: evaluate deterministic trigger edges and dispatch each within step budget.
    let trig_len = prog.impulse_triggers.len();
    for t in 0..trig_len {
        let idx = prog.impulse_triggers[t] as usize;
        if !prog.enabled[idx] {
            continue;
        }
        let fired = match prog.ops[idx] {
            FormulaOp::OnButtonPress => eval_trigger_button(prog, idx, ctx.store),
            FormulaOp::OnTimer => eval_trigger_timer(prog, idx, ctx.dt),
            FormulaOp::OnGrabStart
            | FormulaOp::OnGrabEnd
            | FormulaOp::OnContactEnter
            | FormulaOp::OnContactExit
            | FormulaOp::OnGazeEnter
            | FormulaOp::OnGazeExit => {
                let (active, kind, rising) = match prog.ops[idx] {
                    FormulaOp::OnGrabStart => (ctx.grabbed_entities, EntityEdgeKind::Grab, true),
                    FormulaOp::OnGrabEnd => (ctx.grabbed_entities, EntityEdgeKind::Grab, false),
                    FormulaOp::OnContactEnter => {
                        (ctx.contacted_entities, EntityEdgeKind::Contact, true)
                    }
                    FormulaOp::OnContactExit => {
                        (ctx.contacted_entities, EntityEdgeKind::Contact, false)
                    }
                    FormulaOp::OnGazeEnter => (ctx.gazed_entities, EntityEdgeKind::Gaze, true),
                    _ => (ctx.gazed_entities, EntityEdgeKind::Gaze, false),
                };
                eval_trigger_entity_edge(prog, idx, ctx.store, active, kind, rising)
            }
            FormulaOp::OnPulse => eval_trigger_pulse(prog, idx, ctx.store),
            _ => false,
        };
        if fired && steps < MAX_IMPULSE_STEPS_PER_TICK {
            prog.impulse_queue.clear();
            push_impulse_children_for_slot(prog, idx, 0);
            drain_impulse_stack(prog, ctx, &mut steps);
        }
    }
}

/// LIFO DFS impulse propagation strictly bounded by [`MAX_IMPULSE_STEPS_PER_TICK`].
///
/// Using a LIFO stack with reverse child pushing guarantees that `Sequence` completes the
/// entire slot-0 sub-chain before starting slot-1, while preserving ascending `component_id`
/// order among siblings.
fn drain_impulse_stack(
    prog: &mut CompiledFormulaProgram,
    ctx: &mut FormulaEvalContext<'_>,
    steps: &mut usize,
) {
    while *steps < MAX_IMPULSE_STEPS_PER_TICK {
        let Some(idx_u32) = prog.impulse_queue.pop() else {
            break;
        };
        *steps += 1;
        let idx = idx_u32 as usize;

        if !prog.enabled[idx] {
            continue;
        }

        match prog.ops[idx] {
            FormulaOp::SetVar => {
                if eval_impulse_set_var(prog, idx) {
                    push_impulse_children_for_slot(prog, idx, 0);
                }
            }
            FormulaOp::SetField => {
                if eval_impulse_set_field(prog, idx, ctx) {
                    push_impulse_children_for_slot(prog, idx, 0);
                }
            }
            FormulaOp::SetNodeActive => {
                if eval_impulse_set_node_active(prog, idx, ctx) {
                    push_impulse_children_for_slot(prog, idx, 0);
                }
            }
            FormulaOp::If => {
                if let Some(FormulaValue::Bool(cond)) = read_port(prog, prog.in_a_idx[idx]) {
                    let slot = u8::from(!cond);
                    push_impulse_children_for_slot(prog, idx, slot);
                }
            }
            FormulaOp::Sequence => {
                // Push slot 1 first so LIFO pops and finishes slot 0's entire sub-chain first.
                push_impulse_children_for_slot(prog, idx, 1);
                push_impulse_children_for_slot(prog, idx, 0);
            }
            FormulaOp::Delay => {
                eval_impulse_delay_enqueue(prog, idx);
            }
            _ => {}
        }
    }
}

/// Push all Impulse children wired to `src_idx`'s `slot` onto the LIFO stack in reverse order
/// so they pop in ascending `component_id` order without reallocating `impulse_queue`.
fn push_impulse_children_for_slot(prog: &mut CompiledFormulaProgram, src_idx: usize, slot: u8) {
    let start = prog.impulse_adj_offsets[src_idx] as usize;
    let end = prog.impulse_adj_offsets[src_idx + 1] as usize;
    let cap = prog.impulse_queue.capacity();
    for pos in (start..end).rev() {
        if prog.impulse_queue.len() >= cap {
            break;
        }
        if prog.impulse_adj_slots[pos] != slot {
            continue;
        }
        let dst = prog.impulse_adj_targets[pos];
        if dst != NO_NODE {
            prog.impulse_queue.push(dst);
        }
    }
}

/// Decrement pending `Delay` timers by `dt`, compact remaining entries in-place (zero alloc),
/// and return how many matured this tick.
fn advance_delay_queue(prog: &mut CompiledFormulaProgram, idx: usize, dt: f32) -> u8 {
    let len = usize::from(prog.pending_delay_len[idx]).min(MAX_PENDING_DELAYS_PER_NODE);
    if len == 0 {
        return 0;
    }
    let mut write = 0usize;
    let mut matured = 0u8;
    for read in 0..len {
        let rem = prog.pending_delays[idx][read] - dt;
        if !rem.is_finite() {
            // Fail-closed: drop corrupted non-finite timer without firing.
            prog.total_pending_delays = prog.total_pending_delays.saturating_sub(1);
        } else if rem <= 0.0 {
            matured += 1;
            prog.total_pending_delays = prog.total_pending_delays.saturating_sub(1);
        } else {
            prog.pending_delays[idx][write] = rem;
            write += 1;
        }
    }
    prog.pending_delays[idx][write..len].fill(0.0);
    prog.pending_delay_len[idx] = write as u8;
    matured
}

/// Enqueue a new `Delay` countdown on `idx`; fail-closed on non-finite, negative, out-of-range,
/// or full per-node / global delay queues (zero alloc).
fn eval_impulse_delay_enqueue(prog: &mut CompiledFormulaProgram, idx: usize) {
    let in_a = prog.in_a_idx[idx];
    let delay_sec = if in_a != NO_NODE {
        match read_port(prog, in_a) {
            Some(FormulaValue::F32(sec)) => sec,
            _ => return,
        }
    } else {
        match prog.const_values[idx] {
            FormulaValue::F32(sec) => sec,
            _ => return,
        }
    };
    if !delay_sec.is_finite() || delay_sec < 0.0 || delay_sec > MAX_DELAY_DURATION_SEC {
        return;
    }
    let len = usize::from(prog.pending_delay_len[idx]);
    if len >= MAX_PENDING_DELAYS_PER_NODE || prog.total_pending_delays >= MAX_PENDING_DELAYS_TOTAL {
        return;
    }
    prog.pending_delays[idx][len] = delay_sec;
    prog.pending_delay_len[idx] = (len + 1) as u8;
    prog.total_pending_delays += 1;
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

#[derive(Clone, Copy)]
enum EntityEdgeKind {
    Grab,
    Contact,
    Gaze,
}

fn eval_trigger_entity_edge(
    prog: &mut CompiledFormulaProgram,
    idx: usize,
    store: &SceneStore,
    active_entities: &[EntityId],
    kind: EntityEdgeKind,
    rising_edge: bool,
) -> bool {
    let target_e = prog.source_entities[idx];
    if target_e == 0 {
        return false;
    }
    let prev_slot = match kind {
        EntityEdgeKind::Grab => &mut prog.prev_grabbed[idx],
        EntityEdgeKind::Contact => &mut prog.prev_contact[idx],
        EntityEdgeKind::Gaze => &mut prog.prev_gaze[idx],
    };
    if !store.is_live(target_e) {
        *prev_slot = false;
        return false;
    }
    let bounded = &active_entities[..active_entities.len().min(MAX_TRIGGER_ENTITIES_PER_TICK)];
    let curr = bounded.contains(&target_e);
    if !prog.initialized[idx] {
        *prev_slot = curr;
        prog.initialized[idx] = true;
        return false;
    }
    let prev = *prev_slot;
    *prev_slot = curr;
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
