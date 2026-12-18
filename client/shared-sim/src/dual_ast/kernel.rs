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

use alchemy_protocol::{edit_field_id, known_field_id};

use super::ast::{LogicGraph, LogicGraphNode, LogicNodeKind, LogicTargetOp};
use crate::scene_store::{
    ComponentId, ComponentKind, EntityId, FieldValueKind, PropValue, SceneStore,
    ALL_COMPONENT_SPECS, LOGIC_SCALAR_MAX, LOGIC_VALUE_B_MAX,
};

/// Hard ceiling on node evaluations per tick.
pub const MAX_LOGIC_OPS_PER_TICK: usize = 4096;
/// Hard ceiling on emitted [`LogicEffect`] records per tick.
pub const MAX_LOGIC_EFFECTS_PER_TICK: usize = 256;
/// Host-side rate limit for Ring 1 discrete writes per target component per second (S20).
pub const MAX_RING1_WRITES_PER_SEC_PER_COMPONENT: u32 = 4;
/// Maximum finite delta time clamped into a single kernel step (seconds).
const MAX_STEP_DT_SEC: f32 = 0.25;

/// Ring 1 discrete state-transition effect (rate-limited; mutates `SceneStore` / CRDT · S20).
#[derive(Clone, Debug, PartialEq)]
pub enum Ring1DiscreteEffect {
    /// Toggle a target component's enabled state (e.g. discrete Light switch ON/OFF).
    SetComponentEnabled {
        component_id: ComponentId,
        enabled: bool,
    },
    /// Drive a target component's sparse property on discrete transitions.
    SetComponentProp {
        component_id: ComponentId,
        field_id: u32,
        value: PropValue,
    },
    /// Toggle a target entity's `NODE_ACTIVE` property.
    SetNodeActive { entity_id: EntityId, active: bool },
}

impl Ring1DiscreteEffect {
    /// Convert to legacy [`LogicEffect`] for existing host Ring 1 appliers.
    #[inline]
    pub fn to_logic_effect(&self) -> LogicEffect {
        match self {
            Self::SetComponentEnabled {
                component_id,
                enabled,
            } => LogicEffect::SetComponentEnabled {
                component_id: *component_id,
                enabled: *enabled,
            },
            Self::SetComponentProp {
                component_id,
                field_id,
                value,
            } => LogicEffect::SetComponentProp {
                component_id: *component_id,
                field_id: *field_id,
                value: value.clone(),
            },
            Self::SetNodeActive { entity_id, active } => LogicEffect::SetNodeActive {
                entity_id: *entity_id,
                active: *active,
            },
        }
    }

    #[inline]
    fn rate_limit_key(&self) -> (u8, u64) {
        match self {
            Self::SetComponentEnabled { component_id, .. }
            | Self::SetComponentProp { component_id, .. } => (0, *component_id),
            Self::SetNodeActive { entity_id, .. } => (1, u64::from(*entity_id)),
        }
    }
}

/// Ring 2 volatile continuous override (never mutates `SceneStore`, `scene_rev`, or CRDT · S20).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VolatileRing2Effect {
    /// Drive a target entity's relative transform offset from its rest pose (e.g. doors).
    SetEntityTransformDelta {
        entity_id: EntityId,
        delta_pos_y: Option<f32>,
        delta_yaw_rad: Option<f32>,
    },
    /// Volatile light intensity override for continuous / pulsing Timer-driven lights.
    SetLightIntensityOverride {
        component_id: ComponentId,
        intensity: f32,
    },
    /// Volatile material emissive override for continuous / pulsing Timer-driven materials.
    SetMaterialEmissiveOverride {
        component_id: ComponentId,
        emissive_rgb: [f32; 3],
    },
}

/// Split Ring 1 / Ring 2 output returned by [`DualAstKernel::step_split`] (S20).
#[derive(Clone, Copy, Debug)]
pub struct DualAstStepOutput<'a> {
    pub ring1: &'a [Ring1DiscreteEffect],
    pub ring2: &'a [VolatileRing2Effect],
}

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
    /// Last observed `UI_BUTTON_PULSE` counter from a connected live `UiButton`.
    pub prev_button_pulse: Option<u32>,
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
    effect_sources_scratch: Vec<LogicNodeKind>,
    ring1_scratch: Vec<Ring1DiscreteEffect>,
    ring2_scratch: Vec<VolatileRing2Effect>,
    pending_var_toggles_scratch: Vec<ComponentId>,
    /// Per-target Ring 1 rate-limit window `((kind_tag, target_id) -> (window_start_sec, count))` (S20).
    ring1_rate_budget: BTreeMap<(u8, u64), (f64, u32)>,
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
        self.ring1_rate_budget.clear();
        self.sim_time_sec = 0.0;
    }

    /// Clear cached graph + runtime states (e.g. room reset).
    pub fn reset(&mut self) {
        self.states.clear();
        self.cached_graph = LogicGraph::default();
        self.graph_ready = false;
        self.effects_scratch.clear();
        self.effect_sources_scratch.clear();
        self.ring1_scratch.clear();
        self.ring2_scratch.clear();
        self.pending_var_toggles_scratch.clear();
        self.ring1_rate_budget.clear();
        self.sim_time_sec = 0.0;
    }

    /// Advance all reactive Logic nodes by `dt_sec` and emit type-separated Ring 1 discrete
    /// effects (rate-limited) and Ring 2 volatile continuous overrides (S20).
    ///
    /// Continuous Timer-driven visual/transform outputs are routed strictly to Ring 2 so
    /// `SceneStore::mutation_rev`, `scene_rev`, and CRDT logs remain untouched at 60Hz.
    pub fn step_split(&mut self, store: &SceneStore, dt_sec: f32) -> DualAstStepOutput<'_> {
        self.ring1_scratch.clear();
        self.ring2_scratch.clear();
        let dt = if dt_sec.is_finite() && dt_sec > 0.0 {
            dt_sec.min(MAX_STEP_DT_SEC)
        } else {
            0.0
        };
        self.sim_time_sec += f64::from(dt);

        // Run existing deterministic graph evaluation into `effects_scratch`.
        let _ = self.step(store, dt_sec);

        let now = self.sim_time_sec;
        // Purge expired rate-limit windows so long-running sessions stay bounded.
        self.ring1_rate_budget
            .retain(|_, (window_start, _)| now - *window_start < 1.0);

        for (eff, &src_kind) in self
            .effects_scratch
            .iter()
            .zip(self.effect_sources_scratch.iter())
        {
            match eff {
                LogicEffect::SetEntityTransformDelta {
                    entity_id,
                    delta_pos_y,
                    delta_yaw_rad,
                } => {
                    self.ring2_scratch
                        .push(VolatileRing2Effect::SetEntityTransformDelta {
                            entity_id: *entity_id,
                            delta_pos_y: *delta_pos_y,
                            delta_yaw_rad: *delta_yaw_rad,
                        });
                }
                LogicEffect::SetComponentProp {
                    component_id,
                    field_id,
                    value,
                } if src_kind == LogicNodeKind::Timer
                    && *field_id == edit_field_id::LIGHT_COLOR_RGBA =>
                {
                    if let PropValue::F32x4(rgba) = value {
                        self.ring2_scratch
                            .push(VolatileRing2Effect::SetLightIntensityOverride {
                                component_id: *component_id,
                                intensity: rgba[3],
                            });
                    }
                }
                LogicEffect::SetComponentProp {
                    component_id,
                    field_id,
                    value,
                } if src_kind == LogicNodeKind::Timer
                    && *field_id == edit_field_id::MATERIAL_EMISSIVE_RGBA =>
                {
                    if let PropValue::F32x4(rgba) = value {
                        self.ring2_scratch
                            .push(VolatileRing2Effect::SetMaterialEmissiveOverride {
                                component_id: *component_id,
                                emissive_rgb: [rgba[0], rgba[1], rgba[2]],
                            });
                    }
                }
                LogicEffect::SetComponentEnabled {
                    component_id,
                    enabled,
                } => Self::push_ring1_if_allowed(
                    &mut self.ring1_rate_budget,
                    &mut self.ring1_scratch,
                    now,
                    Ring1DiscreteEffect::SetComponentEnabled {
                        component_id: *component_id,
                        enabled: *enabled,
                    },
                ),
                LogicEffect::SetComponentProp {
                    component_id,
                    field_id,
                    value,
                } => Self::push_ring1_if_allowed(
                    &mut self.ring1_rate_budget,
                    &mut self.ring1_scratch,
                    now,
                    Ring1DiscreteEffect::SetComponentProp {
                        component_id: *component_id,
                        field_id: *field_id,
                        value: value.clone(),
                    },
                ),
                LogicEffect::SetNodeActive { entity_id, active } => Self::push_ring1_if_allowed(
                    &mut self.ring1_rate_budget,
                    &mut self.ring1_scratch,
                    now,
                    Ring1DiscreteEffect::SetNodeActive {
                        entity_id: *entity_id,
                        active: *active,
                    },
                ),
            }
        }

        DualAstStepOutput {
            ring1: &self.ring1_scratch,
            ring2: &self.ring2_scratch,
        }
    }

    fn push_ring1_if_allowed(
        budget: &mut BTreeMap<(u8, u64), (f64, u32)>,
        out: &mut Vec<Ring1DiscreteEffect>,
        now: f64,
        eff: Ring1DiscreteEffect,
    ) {
        let key = eff.rate_limit_key();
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
                                // Attaching, detaching, enabling, or disabling a UiButton resyncs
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
                    self.pending_var_toggles_scratch.push(node.target_component);
                } else {
                    let before = self.effects_scratch.len();
                    emit_target_effects(store, &node, cur_out, &mut self.effects_scratch);
                    for _ in before..self.effects_scratch.len() {
                        self.effect_sources_scratch.push(node.kind);
                    }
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
            let intensity = if active {
                node.value_b.clamp(0.0, LOGIC_SCALAR_MAX)
            } else {
                0.0
            };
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
            let level = if active {
                node.value_b.clamp(0.0, LOGIC_SCALAR_MAX)
            } else {
                0.0
            };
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
        LogicTargetOp::SetComponentFieldF32 => {
            // Target field ID is encoded in `value_b` as an exact non-negative integer within
            // `0..=LOGIC_VALUE_B_MAX` (covers component `k * 100` bands such as `1700..=1799`
            // while remaining exact in `f32`; s-789).
            // Fail closed on:
            // - non-Driver source node (prevents `value_b` operand/field-id collision with Math/Branch)
            // - missing/detached/dead target or `ComponentKind::Logic` target (prevents self/cross-logic
            //   rewrites bypassing `LogicGraph` cycle detection)
            // - non-integer / out-of-range / unknown protocol field id, unregistered field on that
            //   ComponentKind, non-F32 field (e.g. `U32Enum`), or domain validation failure (S28 / s-789).
            if node.kind != LogicNodeKind::Driver
                || node.target_component == 0
                || !output.is_finite()
                || !node.value_b.is_finite()
                || node.value_b < 0.0
                || node.value_b > LOGIC_VALUE_B_MAX
                || node.value_b.fract() != 0.0
            {
                return;
            }
            let field_id = node.value_b as u32;
            if !known_field_id(field_id) {
                return;
            }
            let Some(comp) = store.component(node.target_component) else {
                return;
            };
            if !comp.attached || !store.is_live(comp.owner) || comp.kind == ComponentKind::Logic {
                return;
            }
            let Some(spec) = ALL_COMPONENT_SPECS
                .iter()
                .find(|c| c.kind == comp.kind)
                .and_then(|c| c.field(field_id))
            else {
                return;
            };
            if !matches!(
                spec.kind,
                FieldValueKind::F32Range { .. } | FieldValueKind::F32Positive
            ) {
                return;
            }
            let prop = PropValue::F32(output);
            if !(spec.validate)(&prop) {
                return;
            }
            out.push(LogicEffect::SetComponentProp {
                component_id: comp.id,
                field_id,
                value: prop,
            });
        }
    }
}
