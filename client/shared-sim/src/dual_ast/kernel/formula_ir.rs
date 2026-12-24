//! Flat SoA compiled IR ([`CompiledFormulaProgram`]) for zero-allocation 60Hz Formula evaluation (s-910).
//!
//! Guarantees:
//! - Compiled from [`FormulaGraph`] only when `SceneStore::logic_mutation_rev` changes;
//!   steady 60Hz ticks iterate dense SoA slices with zero heap allocations.
//! - Preserves per-node runtime state (`StateVar`, `OnButtonPress`, `OnTimer`, `OnGrabStart`/
//!   `OnGrabEnd`, `OnContactEnter`/`OnContactExit`, `OnGazeEnter`/`OnGazeExit`, `OnPulse`,
//!   `last_applied_value`) across graph recompiles and handover import/export.
//! - Precomputes CSR Impulse adjacency (`impulse_adj_offsets` / `impulse_adj_targets`) and
//!   reusable `impulse_queue` scratch so Impulse propagation performs zero allocations.
//!
//! Non-guarantees:
//! - Actual Dataflow/Impulse evaluation semantics (see [`super::formula_eval`]).

use std::collections::BTreeMap;

use super::super::ast::{
    FormulaFieldChannel, FormulaGraph, FormulaOp, FormulaValue, FormulaValueType,
};
use super::effects::{
    FormulaNodeRuntimeState, MAX_DELAY_DURATION_SEC, MAX_IMPULSE_STEPS_PER_TICK,
    MAX_PENDING_DELAYS_PER_NODE, MAX_PENDING_DELAYS_TOTAL,
};
use crate::scene_store::{ComponentId, EntityId};

/// Sentinel index for unconnected Formula ports (`cid == 0`) in SoA index arrays.
pub(super) const NO_NODE: u32 = u32::MAX;

/// Sentinel index for wired Formula ports (`cid != 0`) whose upstream node is missing,
/// detached, quarantined, or under a disabled `FormulaRoot` (must fail closed).
pub(super) const UNRESOLVED_NODE: u32 = u32::MAX - 1;

/// Flat Structure-of-Arrays compiled Formula program reused across steady 60Hz ticks.
#[derive(Debug, Default)]
pub(super) struct CompiledFormulaProgram {
    // --- Immutable-per-compile SoA node metadata ---
    pub component_ids: Vec<ComponentId>,
    pub root_entities: Vec<EntityId>,
    pub enabled: Vec<bool>,
    pub ops: Vec<FormulaOp>,
    pub value_types: Vec<FormulaValueType>,
    pub in_a_idx: Vec<u32>,
    pub in_b_idx: Vec<u32>,
    pub in_c_idx: Vec<u32>,
    pub in_a_comp: Vec<ComponentId>,
    pub source_entities: Vec<EntityId>,
    pub source_field_ids: Vec<u32>,
    pub target_entities: Vec<EntityId>,
    pub target_components: Vec<ComponentId>,
    pub target_field_ids: Vec<u32>,
    pub field_channels: Vec<FormulaFieldChannel>,
    pub const_values: Vec<FormulaValue>,
    pub feedback_state_var_idx: Vec<u32>,

    // --- Execution schedules & CSR Impulse adjacency ---
    pub dataflow_topo_order: Vec<u32>,
    pub impulse_triggers: Vec<u32>,
    pub delay_nodes: Vec<u32>,
    pub impulse_adj_offsets: Vec<u32>,
    pub impulse_adj_targets: Vec<u32>,
    /// Parallel SoA array to `impulse_adj_targets`: upstream output slot (`0=Primary/True`, `1=Alt/False` · s-1057).
    pub impulse_adj_slots: Vec<u8>,

    // --- Mutable per-tick SoA runtime state (zero-alloc steady path) ---
    pub values: Vec<Option<FormulaValue>>,
    pub state_var_values: Vec<FormulaValue>,
    pub prev_pulse: Vec<u32>,
    pub prev_button_pulse: Vec<Option<u32>>,
    pub prev_grabbed: Vec<bool>,
    pub prev_contact: Vec<bool>,
    pub prev_gaze: Vec<bool>,
    pub timer_accum_sec: Vec<f32>,
    pub initialized: Vec<bool>,
    pub last_applied_value: Vec<Option<FormulaValue>>,
    pub pending_delays: Vec<[f32; MAX_PENDING_DELAYS_PER_NODE]>,
    pub pending_delay_len: Vec<u8>,
    pub total_pending_delays: usize,

    // --- Preallocated Impulse traversal scratch ---
    pub impulse_queue: Vec<u32>,
    /// Preallocated scratch storing per-delay-node matured counts for 2-pass Delay advance (s-1057).
    pub delay_matured_scratch: Vec<u8>,
}

impl CompiledFormulaProgram {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.component_ids.is_empty()
    }

    pub fn clear(&mut self) {
        self.component_ids.clear();
        self.root_entities.clear();
        self.enabled.clear();
        self.ops.clear();
        self.value_types.clear();
        self.in_a_idx.clear();
        self.in_b_idx.clear();
        self.in_c_idx.clear();
        self.in_a_comp.clear();
        self.source_entities.clear();
        self.source_field_ids.clear();
        self.target_entities.clear();
        self.target_components.clear();
        self.target_field_ids.clear();
        self.field_channels.clear();
        self.const_values.clear();
        self.feedback_state_var_idx.clear();
        self.dataflow_topo_order.clear();
        self.impulse_triggers.clear();
        self.delay_nodes.clear();
        self.impulse_adj_offsets.clear();
        self.impulse_adj_targets.clear();
        self.impulse_adj_slots.clear();
        self.values.clear();
        self.state_var_values.clear();
        self.prev_pulse.clear();
        self.prev_button_pulse.clear();
        self.prev_grabbed.clear();
        self.prev_contact.clear();
        self.prev_gaze.clear();
        self.timer_accum_sec.clear();
        self.initialized.clear();
        self.last_applied_value.clear();
        self.pending_delays.clear();
        self.pending_delay_len.clear();
        self.total_pending_delays = 0;
        self.impulse_queue.clear();
        self.delay_matured_scratch.clear();
    }

    /// Compile `graph` into dense SoA arrays, carrying forward runtime state from `prior_states`.
    pub fn compile(
        &mut self,
        graph: &FormulaGraph,
        prior_states: &BTreeMap<ComponentId, FormulaNodeRuntimeState>,
    ) {
        self.clear();
        let n = graph.nodes.len();
        if n == 0 {
            return;
        }

        // `graph.nodes` is sorted by `component_id` ascending, so binary search gives dense index.
        // Distinguish `cid == 0` (`NO_NODE`: unconnected) from `cid != 0` missing in `graph.nodes`
        // or belonging to a different `FormulaRoot` (`UNRESOLVED_NODE`) so cross-root wiring
        // cannot inject state/impulses into another root's privilege domain (s-940).
        let resolve_idx = |cid: ComponentId, owner_root: EntityId| -> u32 {
            if cid == 0 {
                return NO_NODE;
            }
            graph
                .nodes
                .binary_search_by_key(&cid, |node| node.component_id)
                .ok()
                .filter(|&idx| graph.nodes[idx].root_entity_id == owner_root)
                .and_then(|idx| u32::try_from(idx).ok())
                .unwrap_or(UNRESOLVED_NODE)
        };

        self.component_ids.reserve(n);
        self.root_entities.reserve(n);
        self.enabled.reserve(n);
        self.ops.reserve(n);
        self.value_types.reserve(n);
        self.in_a_idx.reserve(n);
        self.in_b_idx.reserve(n);
        self.in_c_idx.reserve(n);
        self.in_a_comp.reserve(n);
        self.source_entities.reserve(n);
        self.source_field_ids.reserve(n);
        self.target_entities.reserve(n);
        self.target_components.reserve(n);
        self.target_field_ids.reserve(n);
        self.field_channels.reserve(n);
        self.const_values.reserve(n);
        self.feedback_state_var_idx.resize(n, NO_NODE);

        self.values.reserve(n);
        self.state_var_values.reserve(n);
        self.prev_pulse.reserve(n);
        self.prev_button_pulse.reserve(n);
        self.prev_grabbed.reserve(n);
        self.prev_contact.reserve(n);
        self.prev_gaze.reserve(n);
        self.timer_accum_sec.reserve(n);
        self.initialized.reserve(n);
        self.last_applied_value.reserve(n);
        self.pending_delays.reserve(n);
        self.pending_delay_len.reserve(n);

        // Build Impulse adjacency: `impulse_in` -> node index (deterministic order by node index).
        let mut adj_counts = vec![0u32; n];
        let mut impulse_sources: Vec<(u32, u8)> = Vec::with_capacity(n);

        for (idx, node) in graph.nodes.iter().enumerate() {
            self.component_ids.push(node.component_id);
            self.root_entities.push(node.root_entity_id);
            self.enabled.push(node.enabled);
            self.ops.push(node.op);
            self.value_types.push(node.value_type);
            let root = node.root_entity_id;
            self.in_a_idx.push(resolve_idx(node.in_a, root));
            self.in_b_idx.push(resolve_idx(node.in_b, root));
            self.in_c_idx.push(resolve_idx(node.in_c, root));
            self.in_a_comp.push(node.in_a);
            self.source_entities.push(node.source_entity);
            self.source_field_ids.push(node.source_field_id);
            self.target_entities.push(node.target_entity);
            self.target_components.push(node.target_component);
            self.target_field_ids.push(node.target_field_id);
            self.field_channels.push(node.field_channel);
            self.const_values.push(node.const_value);

            let imp_src = resolve_idx(node.impulse_in, root);
            impulse_sources.push((imp_src, node.impulse_in_slot));
            if (imp_src as usize) < n {
                let s = imp_src as usize;
                adj_counts[s] = adj_counts[s].saturating_add(1);
            }

            if node.op.is_impulse_trigger() {
                if let Ok(u) = u32::try_from(idx) {
                    self.impulse_triggers.push(u);
                }
            }
            if node.op == FormulaOp::Delay {
                if let Ok(u) = u32::try_from(idx) {
                    self.delay_nodes.push(u);
                }
            }

            let prior = prior_states.get(&node.component_id).copied();
            if let Some(st) = prior {
                let restored_val = st
                    .value
                    .filter(|v| v.is_finite() && v.value_type() == node.value_type);
                self.values.push(restored_val);
                self.state_var_values
                    .push(restored_val.unwrap_or(node.const_value));
                self.prev_pulse.push(st.prev_pulse);
                self.prev_button_pulse.push(st.prev_button_pulse);
                self.prev_grabbed.push(st.prev_grabbed);
                self.prev_contact.push(st.prev_contact);
                self.prev_gaze.push(st.prev_gaze);
                let accum = if st.timer_accum_sec.is_finite() && st.timer_accum_sec >= 0.0 {
                    st.timer_accum_sec
                } else {
                    0.0
                };
                self.timer_accum_sec.push(accum);
                self.initialized.push(st.initialized);
                self.last_applied_value
                    .push(st.last_applied_value.filter(|v| v.is_finite()));
                let mut delays = [0.0f32; MAX_PENDING_DELAYS_PER_NODE];
                let mut dlen = 0usize;
                if node.op == FormulaOp::Delay {
                    let src_len =
                        usize::from(st.pending_delay_len).min(MAX_PENDING_DELAYS_PER_NODE);
                    for &rem in &st.pending_delays[..src_len] {
                        if rem.is_finite()
                            && (0.0..=MAX_DELAY_DURATION_SEC).contains(&rem)
                            && self.total_pending_delays < MAX_PENDING_DELAYS_TOTAL
                        {
                            delays[dlen] = rem;
                            dlen += 1;
                            self.total_pending_delays += 1;
                        }
                    }
                }
                self.pending_delays.push(delays);
                self.pending_delay_len.push(dlen as u8);
            } else {
                self.values.push(None);
                self.state_var_values.push(node.const_value);
                self.prev_pulse.push(0);
                self.prev_button_pulse.push(None);
                self.prev_grabbed.push(false);
                self.prev_contact.push(false);
                self.prev_gaze.push(false);
                self.timer_accum_sec.push(0.0);
                self.initialized.push(false);
                self.last_applied_value.push(None);
                self.pending_delays.push([0.0; MAX_PENDING_DELAYS_PER_NODE]);
                self.pending_delay_len.push(0);
            }
        }

        for edge in &graph.feedback_edges {
            if edge.writer_idx < n && edge.state_var_idx < n {
                if let Ok(sv) = u32::try_from(edge.state_var_idx) {
                    self.feedback_state_var_idx[edge.writer_idx] = sv;
                }
            }
        }

        self.dataflow_topo_order
            .reserve(graph.dataflow_topo_order.len());
        for &idx in &graph.dataflow_topo_order {
            if let Ok(u) = u32::try_from(idx) {
                self.dataflow_topo_order.push(u);
            }
        }

        // Prefix-sum into CSR adjacency arrays.
        self.impulse_adj_offsets.resize(n + 1, 0);
        let mut total_edges: u32 = 0;
        for (i, &count) in adj_counts.iter().enumerate() {
            self.impulse_adj_offsets[i] = total_edges;
            total_edges = total_edges.saturating_add(count);
        }
        self.impulse_adj_offsets[n] = total_edges;

        self.impulse_adj_targets
            .resize(total_edges as usize, NO_NODE);
        self.impulse_adj_slots.resize(total_edges as usize, 0);
        let mut cursor = self.impulse_adj_offsets[..n].to_vec();
        for (dst_idx, &(src_u32, slot)) in impulse_sources.iter().enumerate() {
            if (src_u32 as usize) >= n {
                continue;
            }
            let src = src_u32 as usize;
            let pos = cursor[src] as usize;
            if pos < self.impulse_adj_targets.len() {
                if let Ok(dst) = u32::try_from(dst_idx) {
                    self.impulse_adj_targets[pos] = dst;
                    self.impulse_adj_slots[pos] = slot;
                }
                cursor[src] += 1;
            }
        }

        // Preallocate impulse propagation scratch once at compile time (zero steady alloc).
        self.impulse_queue.reserve(MAX_IMPULSE_STEPS_PER_TICK * 2);
        self.delay_matured_scratch.resize(self.delay_nodes.len(), 0);
    }

    /// Snapshot current SoA runtime state for handover export or recompile preservation.
    pub fn export_states(&self) -> BTreeMap<ComponentId, FormulaNodeRuntimeState> {
        let mut out = BTreeMap::new();
        for i in 0..self.component_ids.len() {
            let cid = self.component_ids[i];
            let val = if self.ops[i] == FormulaOp::StateVar {
                Some(self.state_var_values[i])
            } else {
                self.values[i]
            };
            out.insert(
                cid,
                FormulaNodeRuntimeState {
                    value: val,
                    prev_pulse: self.prev_pulse[i],
                    prev_button_pulse: self.prev_button_pulse[i],
                    prev_grabbed: self.prev_grabbed[i],
                    prev_contact: self.prev_contact[i],
                    prev_gaze: self.prev_gaze[i],
                    timer_accum_sec: self.timer_accum_sec[i],
                    initialized: self.initialized[i],
                    last_applied_value: self.last_applied_value[i],
                    pending_delays: self.pending_delays[i],
                    pending_delay_len: self.pending_delay_len[i],
                },
            );
        }
        out
    }

    /// Look up one node's current runtime state by `component_id` (diagnostics & tests).
    pub fn node_state(&self, component_id: ComponentId) -> Option<FormulaNodeRuntimeState> {
        let i = self.component_ids.binary_search(&component_id).ok()?;
        let val = if self.ops[i] == FormulaOp::StateVar {
            Some(self.state_var_values[i])
        } else {
            self.values[i]
        };
        Some(FormulaNodeRuntimeState {
            value: val,
            prev_pulse: self.prev_pulse[i],
            prev_button_pulse: self.prev_button_pulse[i],
            prev_grabbed: self.prev_grabbed[i],
            prev_contact: self.prev_contact[i],
            prev_gaze: self.prev_gaze[i],
            timer_accum_sec: self.timer_accum_sec[i],
            initialized: self.initialized[i],
            last_applied_value: self.last_applied_value[i],
            pending_delays: self.pending_delays[i],
            pending_delay_len: self.pending_delay_len[i],
        })
    }
}
