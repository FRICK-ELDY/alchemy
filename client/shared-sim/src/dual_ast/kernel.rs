//! Deterministic sandboxed Dual-AST reactive logic kernel (S15).
//!
//! Guarantees:
//! - Pure Rust, `#![forbid(unsafe_code)]`, zero network / GPU / I/O dependencies.
//! - Bounded execution budget per tick ([`MAX_LOGIC_OPS_PER_TICK`], [`MAX_LOGIC_EFFECTS_PER_TICK`]).
//! - Rebuilds [`LogicGraph`] only when `SceneStore` mutates (`max_lamport` / `len` / `component_count`);
//!   steady ticks reuse `effects_scratch` with zero heap allocations when idle.
//! - Emits pure [`LogicEffect`] outputs so Ring 1 (`SceneStore`) and Ring 2 (`SimArena`/`PhysicsWorld`)
//!   boundaries stay strictly separated; host applies effects authoritatively.
//! - Serializable runtime snapshot ([`DualAstRuntimeState`]) for future 0-second host handover.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use alchemy_protocol::edit_field_id;

use super::ast::{LogicGraph, LogicGraphNode, LogicNodeKind, LogicTargetOp};
use crate::scene_store::{ComponentId, ComponentKind, EntityId, PropValue, SceneStore};

/// Hard ceiling on node evaluations per tick.
pub const MAX_LOGIC_OPS_PER_TICK: usize = 4096;
/// Hard ceiling on emitted [`LogicEffect`] records per tick.
pub const MAX_LOGIC_EFFECTS_PER_TICK: usize = 256;
/// Maximum finite delta time clamped into a single kernel step (seconds).
const MAX_STEP_DT_SEC: f32 = 0.25;

/// Pure data effect emitted by [`DualAstKernel::step`] for authoritative host application.
#[derive(Clone, Debug, PartialEq)]
pub enum LogicEffect {
    /// Toggle a target component's enabled state (Ring 1; e.g. Light ON/OFF).
    SetComponentEnabled {
        component_id: ComponentId,
        enabled: bool,
    },
    /// Drive a target component's sparse property (Ring 1; e.g. Light intensity, Material emissive).
    SetComponentProp {
        component_id: ComponentId,
        field_id: u32,
        value: PropValue,
    },
    /// Toggle a target entity's `NODE_ACTIVE` property (Ring 1).
    SetNodeActive { entity_id: EntityId, active: bool },
    /// Drive a target entity's relative transform offset from its rest pose (Ring 2; e.g. doors).
    ///
    /// `None` axes are left untouched so `MoveDoorY` and `RotateDoorYaw` can compose on one entity.
    SetEntityTransformDelta {
        entity_id: EntityId,
        delta_pos_y: Option<f32>,
        delta_yaw_rad: Option<f32>,
    },
}

/// Per-Logic-component deterministic runtime state (exportable for host handover).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NodeRuntimeState {
    /// Current logical scalar output (`0.0` = false/off, `1.0` = true/on, or numeric value).
    pub output: f32,
    /// Last observed `LOGIC_PULSE` counter for rising-edge Switch detection.
    pub prev_pulse: u32,
    /// Accumulated timer seconds for `LogicNodeKind::Timer`.
    pub timer_accum_sec: f32,
    /// True after first initialization from `SceneStore`.
    pub initialized: bool,
    /// Last output value for which target effects were emitted (deduplicates unchanged ticks).
    pub last_applied_output: Option<f32>,
}

/// Deterministic snapshot of all live [`DualAstKernel`] node states.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DualAstRuntimeState {
    pub states: BTreeMap<ComponentId, NodeRuntimeState>,
}

/// Deterministic sandboxed Dual-AST evaluation engine (host-authoritative).
#[derive(Debug, Default)]
pub struct DualAstKernel {
    states: BTreeMap<ComponentId, NodeRuntimeState>,
    cached_graph: LogicGraph,
    cached_sig: (u64, usize),
    graph_ready: bool,
    effects_scratch: Vec<LogicEffect>,
    pending_var_toggles_scratch: Vec<ComponentId>,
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

    /// Inspect a single node's current runtime state (tests & diagnostics).
    #[inline]
    pub fn node_state(&self, component_id: ComponentId) -> Option<NodeRuntimeState> {
        self.states.get(&component_id).copied()
    }

    /// Export deterministic runtime state for host handover (`SimState`).
    pub fn export_runtime_state(&self) -> DualAstRuntimeState {
        DualAstRuntimeState {
            states: self.states.clone(),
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
        self.states = snapshot.states;
        self.graph_ready = false;
    }

    /// Clear cached graph + runtime states (e.g. room reset).
    pub fn reset(&mut self) {
        self.states.clear();
        self.cached_graph = LogicGraph::default();
        self.graph_ready = false;
        self.effects_scratch.clear();
        self.pending_var_toggles_scratch.clear();
    }

    /// Advance all reactive Logic nodes by `dt_sec` and return emitted [`LogicEffect`]s.
    ///
    /// Steady ticks with unchanged Logic graph reuse internal scratch buffers with zero
    /// heap allocations.
    pub fn step(&mut self, store: &SceneStore, dt_sec: f32) -> &[LogicEffect] {
        self.effects_scratch.clear();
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

            // Read upstream output (if connected to a live Logic component) before mutating self.
            let upstream_val = if node.source_component != 0 {
                self.states.get(&node.source_component).map(|s| s.output)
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
                        state.initialized = true;
                        // Record initial state without mutating unrelated world defaults until pressed.
                        state.last_applied_output = Some(state.output);
                    } else if node.pulse != state.prev_pulse {
                        state.prev_pulse = node.pulse;
                        state.output = if state.output > 0.5 { 0.0 } else { 1.0 };
                        should_emit_target = true;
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
            }

            let cur_out = state.output;
            if should_emit_target && has_target(&node) {
                state.last_applied_output = Some(cur_out);
                if node.target_op == LogicTargetOp::ToggleVariable && node.target_component != 0 {
                    self.pending_var_toggles_scratch.push(node.target_component);
                } else {
                    emit_target_effects(store, &node, cur_out, &mut self.effects_scratch);
                }
            }
        }

        &self.effects_scratch
    }
}

#[inline]
fn has_target(node: &LogicGraphNode) -> bool {
    node.target_component != 0 || node.target_entity != 0
}

fn emit_target_effects(
    store: &SceneStore,
    node: &LogicGraphNode,
    output: f32,
    out: &mut Vec<LogicEffect>,
) {
    if out.len() >= MAX_LOGIC_EFFECTS_PER_TICK {
        return;
    }
    let active = output > 0.5;
    match node.target_op {
        LogicTargetOp::ToggleLight => {
            if node.target_component != 0 {
                if let Some(comp) = store.component(node.target_component) {
                    if comp.attached
                        && store.is_live(comp.owner)
                        && comp.kind == ComponentKind::Light
                    {
                        out.push(LogicEffect::SetComponentEnabled {
                            component_id: comp.id,
                            enabled: active,
                        });
                    }
                }
            } else if node.target_entity != 0 && store.is_live(node.target_entity) {
                for comp in store.entity_components(node.target_entity) {
                    if out.len() >= MAX_LOGIC_EFFECTS_PER_TICK {
                        break;
                    }
                    if comp.kind == ComponentKind::Light {
                        out.push(LogicEffect::SetComponentEnabled {
                            component_id: comp.id,
                            enabled: active,
                        });
                    }
                }
            }
        }
        LogicTargetOp::SetLightIntensity => {
            let intensity = if active { node.value_b.max(0.0) } else { 0.0 };
            let push_light = |comp: &crate::scene_store::ComponentRecord,
                              effects: &mut Vec<LogicEffect>| {
                if effects.len() >= MAX_LOGIC_EFFECTS_PER_TICK || comp.kind != ComponentKind::Light
                {
                    return;
                }
                let mut rgba = match comp.property(edit_field_id::LIGHT_COLOR_RGBA) {
                    Some(PropValue::F32x4(c)) => *c,
                    _ => [1.0, 1.0, 1.0, 1.0],
                };
                rgba[3] = intensity;
                effects.push(LogicEffect::SetComponentProp {
                    component_id: comp.id,
                    field_id: edit_field_id::LIGHT_COLOR_RGBA,
                    value: PropValue::F32x4(rgba),
                });
            };
            if node.target_component != 0 {
                if let Some(comp) = store.component(node.target_component) {
                    if comp.attached && store.is_live(comp.owner) {
                        push_light(comp, out);
                    }
                }
            } else if node.target_entity != 0 && store.is_live(node.target_entity) {
                for comp in store.entity_components(node.target_entity) {
                    push_light(comp, out);
                }
            }
        }
        LogicTargetOp::SetEmissive => {
            let level = if active { node.value_b.max(0.0) } else { 0.0 };
            let push_mat = |comp: &crate::scene_store::ComponentRecord,
                            effects: &mut Vec<LogicEffect>| {
                if effects.len() >= MAX_LOGIC_EFFECTS_PER_TICK
                    || comp.kind != ComponentKind::Material
                {
                    return;
                }
                effects.push(LogicEffect::SetComponentProp {
                    component_id: comp.id,
                    field_id: edit_field_id::MATERIAL_EMISSIVE_RGBA,
                    value: PropValue::F32x4([level, level, level, 0.0]),
                });
            };
            if node.target_component != 0 {
                if let Some(comp) = store.component(node.target_component) {
                    if comp.attached && store.is_live(comp.owner) {
                        push_mat(comp, out);
                    }
                }
            } else if node.target_entity != 0 && store.is_live(node.target_entity) {
                for comp in store.entity_components(node.target_entity) {
                    push_mat(comp, out);
                }
            }
        }
        LogicTargetOp::MoveDoorY => {
            let target_e = if node.target_entity != 0 {
                node.target_entity
            } else {
                node.owner_entity_id
            };
            if target_e != 0 && store.is_live(target_e) {
                let dy = if active {
                    node.value_b.clamp(-50.0, 50.0)
                } else {
                    0.0
                };
                out.push(LogicEffect::SetEntityTransformDelta {
                    entity_id: target_e,
                    delta_pos_y: Some(dy),
                    delta_yaw_rad: None,
                });
            }
        }
        LogicTargetOp::RotateDoorYaw => {
            let target_e = if node.target_entity != 0 {
                node.target_entity
            } else {
                node.owner_entity_id
            };
            if target_e != 0 && store.is_live(target_e) {
                let yaw = if active {
                    node.value_b.clamp(-360.0, 360.0).to_radians()
                } else {
                    0.0
                };
                out.push(LogicEffect::SetEntityTransformDelta {
                    entity_id: target_e,
                    delta_pos_y: None,
                    delta_yaw_rad: Some(yaw),
                });
            }
        }
        LogicTargetOp::SetNodeActive => {
            if node.target_entity != 0 && store.is_live(node.target_entity) {
                out.push(LogicEffect::SetNodeActive {
                    entity_id: node.target_entity,
                    active,
                });
            }
        }
        LogicTargetOp::ToggleVariable => {}
    }
}
