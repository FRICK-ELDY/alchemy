//! `DualAstKernel` evaluation loop, Ring 1 rate-limiting, and runtime snapshot handover.

use std::collections::BTreeMap;

use super::super::ast::{FormulaGraph, LogicGraph, LogicNodeKind, LogicTargetOp};
use super::effects::{
    DualAstRuntimeState, DualAstStepOutput, FormulaNodeRuntimeState, LogicEffect, NodeRuntimeState,
    Ring1DiscreteEffect, VolatileRing2Effect, MAX_DELAY_DURATION_SEC, MAX_LOGIC_OPS_PER_TICK,
    MAX_PENDING_DELAYS_PER_NODE,
};
use super::emit::{emit_target_effects, has_target, route_legacy_split_effects};
use super::formula_eval::{eval_formula_program, FormulaEvalContext};
use super::formula_ir::CompiledFormulaProgram;
use crate::scene_store::{ComponentId, EntityId, SceneStore};

/// Maximum finite delta time clamped into a single kernel step (seconds).
const MAX_STEP_DT_SEC: f32 = 0.25;

/// Deterministic sandboxed Dual-AST evaluation engine (host-authoritative).
#[derive(Debug, Default)]
pub struct DualAstKernel {
    states: BTreeMap<ComponentId, NodeRuntimeState>,
    cached_graph: LogicGraph,
    cached_sig: (u64, usize),
    graph_ready: bool,
    cached_formula_graph: FormulaGraph,
    compiled_formula: CompiledFormulaProgram,
    pending_formula_states: BTreeMap<ComponentId, FormulaNodeRuntimeState>,
    formula_cached_sig: (u64, usize),
    formula_graph_ready: bool,
    effects_scratch: Vec<LogicEffect>,
    effect_sources_scratch: Vec<(LogicNodeKind, EntityId)>,
    ring1_scratch: Vec<Ring1DiscreteEffect>,
    ring1_sources_scratch: Vec<EntityId>,
    ring2_scratch: Vec<VolatileRing2Effect>,
    pending_var_toggles_scratch: Vec<ComponentId>,
    /// Per-(source, target) Ring 1 rate-limit window `((source_eid, kind_tag, target_id) -> (window_start_sec, count))` (S20 / s-940).
    ring1_rate_budget: BTreeMap<(EntityId, u8, u64), (f64, u32)>,
    sim_time_sec: f64,
}

impl DualAstKernel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Borrow the most recently extracted [`LogicGraph`] (for inspection / DSL export).
    #[inline]
    pub fn graph(&self) -> &LogicGraph {
        &self.cached_graph
    }

    /// Borrow the most recently extracted [`FormulaGraph`] (s-910).
    #[inline]
    pub fn formula_graph(&self) -> &FormulaGraph {
        &self.cached_formula_graph
    }

    /// Inspect a single node's current runtime state (tests & diagnostics).
    #[inline]
    pub fn node_state(&self, component_id: ComponentId) -> Option<NodeRuntimeState> {
        self.states.get(&component_id).copied()
    }

    /// Inspect a single `FormulaNode`'s current runtime state (tests & diagnostics · s-910).
    #[inline]
    pub fn formula_node_state(&self, component_id: ComponentId) -> Option<FormulaNodeRuntimeState> {
        if self.formula_graph_ready {
            self.compiled_formula.node_state(component_id)
        } else {
            self.pending_formula_states.get(&component_id).copied()
        }
    }

    /// Export deterministic runtime state for host handover (`SimState`).
    pub fn export_runtime_state(&self) -> DualAstRuntimeState {
        let formula_states = if self.formula_graph_ready {
            self.compiled_formula.export_states()
        } else {
            self.pending_formula_states.clone()
        };
        DualAstRuntimeState {
            states: self.states.clone(),
            formula_states,
        }
    }

    /// Restore runtime state after host handover, sanitizing non-finite floats fail-closed.
    pub fn import_runtime_state(&mut self, mut snapshot: DualAstRuntimeState) {
        for st in snapshot.states.values_mut() {
            if !st.output.is_finite() {
                st.output = 0.0;
            }
            if !st.timer_accum_sec.is_finite() || st.timer_accum_sec < 0.0 {
                st.timer_accum_sec = 0.0;
            }
            st.last_applied_output = st.last_applied_output.filter(|v| v.is_finite());
        }
        for st in snapshot.formula_states.values_mut() {
            st.value = st.value.filter(|v| v.is_finite());
            if !st.timer_accum_sec.is_finite() || st.timer_accum_sec < 0.0 {
                st.timer_accum_sec = 0.0;
            }
            st.last_applied_value = st.last_applied_value.filter(|v| v.is_finite());
            let raw_len = usize::from(st.pending_delay_len).min(MAX_PENDING_DELAYS_PER_NODE);
            let mut clean = [0.0f32; MAX_PENDING_DELAYS_PER_NODE];
            let mut clean_len = 0usize;
            for &rem in &st.pending_delays[..raw_len] {
                if rem.is_finite() && (0.0..=MAX_DELAY_DURATION_SEC).contains(&rem) {
                    clean[clean_len] = rem;
                    clean_len += 1;
                }
            }
            st.pending_delays = clean;
            st.pending_delay_len = clean_len as u8;
        }
        self.states = snapshot.states;
        self.pending_formula_states = snapshot.formula_states;
        self.compiled_formula.clear();
        self.graph_ready = false;
        self.formula_graph_ready = false;
        self.ring1_rate_budget.clear();
        self.sim_time_sec = 0.0;
    }

    /// Clear cached graph + runtime states (e.g. room reset).
    pub fn reset(&mut self) {
        self.states.clear();
        self.cached_graph = LogicGraph::default();
        self.graph_ready = false;
        self.cached_formula_graph = FormulaGraph::default();
        self.compiled_formula.clear();
        self.pending_formula_states.clear();
        self.formula_graph_ready = false;
        self.effects_scratch.clear();
        self.effect_sources_scratch.clear();
        self.ring1_scratch.clear();
        self.ring1_sources_scratch.clear();
        self.ring2_scratch.clear();
        self.pending_var_toggles_scratch.clear();
        self.ring1_rate_budget.clear();
        self.sim_time_sec = 0.0;
    }

    /// Advance all reactive Logic and Formula nodes by `dt_sec` and emit type-separated Ring 1
    /// discrete effects (rate-limited) and Ring 2 volatile continuous overrides (S20 / s-910).
    pub fn step_split(&mut self, store: &SceneStore, dt_sec: f32) -> DualAstStepOutput<'_> {
        self.step_split_with_grabbed(store, dt_sec, &[])
    }

    /// Same as [`Self::step_split`] with currently grabbed entity IDs supplied for `OnGrabStart`
    /// / `OnGrabEnd` Impulse triggers (zero-alloc steady path · s-910).
    pub fn step_split_with_grabbed(
        &mut self,
        store: &SceneStore,
        dt_sec: f32,
        grabbed_entities: &[EntityId],
    ) -> DualAstStepOutput<'_> {
        self.ring1_scratch.clear();
        self.ring1_sources_scratch.clear();
        self.ring2_scratch.clear();
        let dt = if dt_sec.is_finite() && dt_sec > 0.0 {
            dt_sec.min(MAX_STEP_DT_SEC)
        } else {
            0.0
        };
        self.sim_time_sec += f64::from(dt);

        // Run existing deterministic `ComponentKind::Logic` evaluation into `effects_scratch`.
        let _ = self.step(store, dt_sec);

        let now = self.sim_time_sec;
        // Purge expired rate-limit windows so long-running sessions stay bounded.
        self.ring1_rate_budget
            .retain(|_, (window_start, _)| now - *window_start < 1.0);

        route_legacy_split_effects(
            &self.effects_scratch,
            &self.effect_sources_scratch,
            &mut self.ring1_rate_budget,
            &mut self.ring1_scratch,
            &mut self.ring1_sources_scratch,
            &mut self.ring2_scratch,
            now,
        );

        // s-910: compile FormulaGraph only on `logic_mutation_rev` changes; steady ticks are zero-alloc.
        let sig = (store.logic_mutation_rev(), store.len());
        if !self.formula_graph_ready || self.formula_cached_sig != sig {
            let prior = if self.formula_graph_ready {
                self.compiled_formula.export_states()
            } else {
                std::mem::take(&mut self.pending_formula_states)
            };
            self.cached_formula_graph = FormulaGraph::from_scene_store(store);
            self.compiled_formula
                .compile(&self.cached_formula_graph, &prior);
            self.formula_cached_sig = sig;
            self.formula_graph_ready = true;
        }

        if !self.compiled_formula.is_empty() {
            let legacy_ops = self
                .cached_graph
                .topo_order
                .len()
                .min(MAX_LOGIC_OPS_PER_TICK);
            let mut ctx = FormulaEvalContext {
                store,
                dt,
                now_sec: now,
                grabbed_entities,
                ring1_rate_budget: &mut self.ring1_rate_budget,
                ring1_out: &mut self.ring1_scratch,
                ring1_sources_out: &mut self.ring1_sources_scratch,
                ring2_out: &mut self.ring2_scratch,
                ops_budget: MAX_LOGIC_OPS_PER_TICK.saturating_sub(legacy_ops),
            };
            eval_formula_program(&mut self.compiled_formula, &mut ctx);
        }

        DualAstStepOutput {
            ring1: &self.ring1_scratch,
            ring1_sources: &self.ring1_sources_scratch,
            ring2: &self.ring2_scratch,
        }
    }

    /// Advance all reactive Logic nodes by `dt_sec` and return emitted [`LogicEffect`]s.
    ///
    /// Steady ticks with unchanged Logic graph reuse internal scratch buffers with zero
    /// heap allocations.
    pub fn step(&mut self, store: &SceneStore, dt_sec: f32) -> &[LogicEffect] {
        self.effects_scratch.clear();
        self.effect_sources_scratch.clear();
        self.pending_var_toggles_scratch.clear();
        let dt = if dt_sec.is_finite() && dt_sec > 0.0 {
            dt_sec.min(MAX_STEP_DT_SEC)
        } else {
            0.0
        };

        let sig = (store.logic_mutation_rev(), store.len());
        if !self.graph_ready || self.cached_sig != sig {
            self.cached_graph = LogicGraph::from_scene_store(store);
            self.cached_sig = sig;
            self.graph_ready = true;
            // Prune runtime state for removed/trashed Logic components.
            self.states
                .retain(|cid, _| self.cached_graph.find_node(*cid).is_some());
        }

        if self.cached_graph.topo_order.is_empty() {
            return &self.effects_scratch;
        }

        for (ops_executed, &node_idx) in self.cached_graph.topo_order.iter().enumerate() {
            if ops_executed >= MAX_LOGIC_OPS_PER_TICK {
                break;
            }

            let node = self.cached_graph.nodes[node_idx];
            if !node.enabled {
                continue;
            }

            // Read upstream output (live Logic component, or Checkbox/Slider UIX source) before mutating self.
            let upstream_val = if node.source_component != 0 {
                self.states
                    .get(&node.source_component)
                    .map(|s| s.output)
                    .or(node.source_ui_value)
            } else {
                None
            };

            let state = self.states.entry(node.component_id).or_default();
            let mut should_emit_target = false;

            match node.kind {
                LogicNodeKind::Switch => {
                    if !state.initialized {
                        state.output = if node.value_a > 0.5 { 1.0 } else { 0.0 };
                        state.prev_pulse = node.pulse;
                        state.prev_button_pulse = node.source_button_pulse;
                        state.initialized = true;
                        // Record initial state without mutating unrelated world defaults until pressed.
                        state.last_applied_output = Some(state.output);
                    } else {
                        let logic_pulsed = node.pulse != state.prev_pulse;
                        if logic_pulsed {
                            state.prev_pulse = node.pulse;
                        }
                        let button_pulsed =
                            match (state.prev_button_pulse, node.source_button_pulse) {
                                (Some(prev), Some(curr)) => {
                                    state.prev_button_pulse = Some(curr);
                                    curr != prev
                                }
                                // Attaching, detaching, enabling, or disabling a Button resyncs
                                // the baseline without triggering a spurious toggle.
                                (_, next) => {
                                    state.prev_button_pulse = next;
                                    false
                                }
                            };
                        if logic_pulsed || button_pulsed {
                            state.output = if state.output > 0.5 { 0.0 } else { 1.0 };
                            should_emit_target = true;
                        }
                    }
                }
                LogicNodeKind::Timer => {
                    let period = node.value_a.max(0.1);
                    if !state.initialized {
                        state.output = 0.0;
                        state.timer_accum_sec = 0.0;
                        state.initialized = true;
                        state.last_applied_output = Some(state.output);
                    }
                    state.timer_accum_sec += dt;
                    if state.timer_accum_sec >= period {
                        state.timer_accum_sec %= period;
                        state.output = if state.output > 0.5 { 0.0 } else { 1.0 };
                        should_emit_target = true;
                    }
                }
                LogicNodeKind::Variable => {
                    if !state.initialized {
                        state.output = node.value_a;
                        state.initialized = true;
                    }
                    if let Some(up) = upstream_val {
                        state.output = up;
                    }
                    // Consume all ToggleVariable pulses directed at this Variable on this tick.
                    let mut toggle_count = 0usize;
                    self.pending_var_toggles_scratch.retain(|&cid| {
                        if cid == node.component_id {
                            toggle_count += 1;
                            false
                        } else {
                            true
                        }
                    });
                    if toggle_count % 2 == 1 {
                        state.output = if state.output > 0.5 { 0.0 } else { 1.0 };
                    }
                }
                LogicNodeKind::Branch => {
                    let lhs = upstream_val.unwrap_or(node.value_a);
                    let cond = node.compare_op.eval(lhs, node.value_b);
                    let out = if cond { 1.0 } else { 0.0 };
                    let changed = !state.initialized
                        || state
                            .last_applied_output
                            .is_none_or(|prev| (prev - out).abs() > 1e-4);
                    state.output = out;
                    state.initialized = true;
                    if changed && has_target(&node) {
                        should_emit_target = true;
                    }
                }
                LogicNodeKind::Driver => {
                    let out = upstream_val.unwrap_or(node.value_a);
                    let changed = !state.initialized
                        || state
                            .last_applied_output
                            .is_none_or(|prev| (prev - out).abs() > 1e-4);
                    state.output = out;
                    state.initialized = true;
                    if changed && has_target(&node) {
                        should_emit_target = true;
                    }
                }
                LogicNodeKind::MathLerp => {
                    let t_raw = upstream_val.unwrap_or(0.0);
                    let raw = if t_raw.is_finite() {
                        let t = t_raw.clamp(0.0, 1.0);
                        node.value_a + (node.value_b - node.value_a) * t
                    } else {
                        f32::NAN
                    };
                    if raw.is_finite() {
                        let changed = !state.initialized
                            || state
                                .last_applied_output
                                .is_none_or(|prev| (prev - raw).abs() > 1e-4);
                        state.output = raw;
                        state.initialized = true;
                        if changed && has_target(&node) {
                            should_emit_target = true;
                        }
                    } else {
                        state.initialized = true;
                    }
                }
                LogicNodeKind::MathAdd => {
                    let raw = match upstream_val {
                        Some(up) => up + node.value_a,
                        None => node.value_a + node.value_b,
                    };
                    if raw.is_finite() {
                        let changed = !state.initialized
                            || state
                                .last_applied_output
                                .is_none_or(|prev| (prev - raw).abs() > 1e-4);
                        state.output = raw;
                        state.initialized = true;
                        if changed && has_target(&node) {
                            should_emit_target = true;
                        }
                    } else {
                        state.initialized = true;
                    }
                }
                LogicNodeKind::MathMul => {
                    let raw = match upstream_val {
                        Some(up) => up * node.value_a,
                        None => node.value_a * node.value_b,
                    };
                    if raw.is_finite() {
                        let changed = !state.initialized
                            || state
                                .last_applied_output
                                .is_none_or(|prev| (prev - raw).abs() > 1e-4);
                        state.output = raw;
                        state.initialized = true;
                        if changed && has_target(&node) {
                            should_emit_target = true;
                        }
                    } else {
                        state.initialized = true;
                    }
                }
            }

            let cur_out = state.output;
            if should_emit_target && has_target(&node) {
                state.last_applied_output = Some(cur_out);
                if node.target_op == LogicTargetOp::ToggleVariable && node.target_component != 0 {
                    if legacy_toggle_variable_allowed(
                        store,
                        node.owner_entity_id,
                        node.target_component,
                    ) {
                        self.pending_var_toggles_scratch.push(node.target_component);
                    }
                } else {
                    let before = self.effects_scratch.len();
                    emit_target_effects(store, &node, cur_out, &mut self.effects_scratch);
                    for _ in before..self.effects_scratch.len() {
                        self.effect_sources_scratch
                            .push((node.kind, node.owner_entity_id));
                    }
                }
            }
        }

        &self.effects_scratch
    }
}

/// Fail-closed boundary check for legacy `LogicTargetOp::ToggleVariable` (s-940).
///
/// Restricts `ToggleVariable` to the same owner entity so a lower-privilege `Logic` node on one
/// entity cannot flip another entity's `Variable` as a confused-deputy trigger.
#[inline]
fn legacy_toggle_variable_allowed(
    store: &SceneStore,
    src_owner: EntityId,
    target_var_cid: ComponentId,
) -> bool {
    store
        .component(target_var_cid)
        .is_some_and(|comp| comp.attached && comp.owner == src_owner && store.is_live(comp.owner))
}
