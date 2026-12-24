//! Runtime state snapshot export/import, reset, Formula IR compilation, and active trigger
//! target collection for [`DualAstKernel`].

use super::super::ast::{FormulaGraph, FormulaOp, LogicGraph};
use super::effects::{
    DualAstRuntimeState, MAX_DELAY_DURATION_SEC, MAX_PENDING_DELAYS_PER_NODE,
    MAX_TRIGGER_ENTITIES_PER_TICK,
};
use super::engine::DualAstKernel;
use crate::scene_store::{EntityId, SceneStore};

impl DualAstKernel {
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

    /// Ensure the compiled Formula SoA IR matches `store`'s current `logic_mutation_rev` (s-1112).
    pub(super) fn ensure_formula_compiled(&mut self, store: &SceneStore) {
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
    }

    /// Collect distinct non-zero `source_entity` IDs referenced by enabled `OnContact*` and
    /// `OnGaze*` triggers into caller-owned scratch buffers (zero-alloc steady path · s-1112).
    pub fn collect_active_trigger_targets(
        &mut self,
        store: &SceneStore,
        contact_out: &mut Vec<EntityId>,
        gaze_out: &mut Vec<EntityId>,
    ) {
        contact_out.clear();
        gaze_out.clear();
        self.ensure_formula_compiled(store);
        for &idx_u32 in &self.compiled_formula.impulse_triggers {
            let idx = idx_u32 as usize;
            if !self.compiled_formula.enabled[idx] {
                continue;
            }
            let target = self.compiled_formula.source_entities[idx];
            if target == 0 {
                continue;
            }
            match self.compiled_formula.ops[idx] {
                FormulaOp::OnContactEnter | FormulaOp::OnContactExit => {
                    if contact_out.len() < MAX_TRIGGER_ENTITIES_PER_TICK
                        && !contact_out.contains(&target)
                    {
                        contact_out.push(target);
                    }
                }
                FormulaOp::OnGazeEnter | FormulaOp::OnGazeExit => {
                    if gaze_out.len() < MAX_TRIGGER_ENTITIES_PER_TICK && !gaze_out.contains(&target)
                    {
                        gaze_out.push(target);
                    }
                }
                _ => {}
            }
        }
    }
}
