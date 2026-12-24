//! Ring 1 / Ring 2 effect outputs, runtime node state snapshots, and tick budget constants.

use std::collections::BTreeMap;

use super::super::ast::FormulaValue;
use crate::scene_store::{ComponentId, EntityId, PropValue};

/// Hard ceiling on node evaluations per tick.
pub const MAX_LOGIC_OPS_PER_TICK: usize = 4096;
/// Hard ceiling on discrete Impulse propagation steps per tick (s-910).
pub const MAX_IMPULSE_STEPS_PER_TICK: usize = 256;
/// Hard ceiling on pending `Delay` timers retained per `Delay` node (s-1057).
pub const MAX_PENDING_DELAYS_PER_NODE: usize =
    alchemy_protocol::decode_limits::MAX_PENDING_DELAYS_PER_NODE;
/// Hard ceiling on pending `Delay` timers retained across all `Delay` nodes (s-1057).
pub const MAX_PENDING_DELAYS_TOTAL: usize = 256;
/// Upper bound on a single `Delay` duration in seconds (s-1057).
pub const MAX_DELAY_DURATION_SEC: f32 = 3600.0;
/// Hard ceiling on emitted [`LogicEffect`] records per tick.
pub const MAX_LOGIC_EFFECTS_PER_TICK: usize = 256;
/// Hard ceiling on entity IDs supplied per trigger input slice (grabbed / contacted / gazed · s-1112).
pub const MAX_TRIGGER_ENTITIES_PER_TICK: usize = 256;
/// Host-side rate limit for Ring 1 discrete writes per target component per second (S20).
pub const MAX_RING1_WRITES_PER_SEC_PER_COMPONENT: u32 = 4;

/// Borrowed per-tick entity trigger sets supplied by the authoritative host (zero-alloc · s-1112).
#[derive(Clone, Copy, Debug, Default)]
pub struct FormulaTriggerInputs<'a> {
    pub grabbed_entities: &'a [EntityId],
    pub contacted_entities: &'a [EntityId],
    pub gazed_entities: &'a [EntityId],
}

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
    pub(super) fn rate_limit_key(&self) -> (u8, u64) {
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

/// Split Ring 1 / Ring 2 output returned by [`super::DualAstKernel::step_split`] (S20 / s-940).
#[derive(Clone, Copy, Debug)]
pub struct DualAstStepOutput<'a> {
    pub ring1: &'a [Ring1DiscreteEffect],
    /// Parallel SoA source entity IDs (`ring1_sources.len() == ring1.len()`):
    /// `FormulaRoot` owner entity ID for Formula effects, or `Logic` owner entity ID for legacy effects.
    pub ring1_sources: &'a [EntityId],
    pub ring2: &'a [VolatileRing2Effect],
}

/// Pure data effect emitted by [`super::DualAstKernel::step`] for authoritative host application.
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
    /// Last observed `UI_BUTTON_PULSE` counter from a connected live `Button`.
    pub prev_button_pulse: Option<u32>,
    /// Accumulated timer seconds for `LogicNodeKind::Timer`.
    pub timer_accum_sec: f32,
    /// True after first initialization from `SceneStore`.
    pub initialized: bool,
    /// Last output value for which target effects were emitted (deduplicates unchanged ticks).
    pub last_applied_output: Option<f32>,
}

/// Per-FormulaNode deterministic typed runtime & edge-detection state (exportable for handover · s-910).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FormulaNodeRuntimeState {
    /// Current typed value (used by `StateVar` and cached node output diagnostics).
    pub value: Option<FormulaValue>,
    /// Last observed `FORMULA_NODE_CONST_U32` counter for `OnPulse` rising-edge detection.
    pub prev_pulse: u32,
    /// Last observed `UI_BUTTON_PULSE` counter for `OnButtonPress` rising-edge detection.
    pub prev_button_pulse: Option<u32>,
    /// Last observed grab state for `OnGrabStart` / `OnGrabEnd` edge detection.
    pub prev_grabbed: bool,
    /// Last observed physical contact state for `OnContactEnter` / `OnContactExit` edge detection (s-1112).
    pub prev_contact: bool,
    /// Last observed participant head-gaze state for `OnGazeEnter` / `OnGazeExit` edge detection (s-1112).
    pub prev_gaze: bool,
    /// Accumulated timer seconds for `OnTimer`.
    pub timer_accum_sec: f32,
    /// True after first initialization from `SceneStore`.
    pub initialized: bool,
    /// Last applied Dataflow sink value (deduplicates unchanged Ring 1 writes).
    pub last_applied_value: Option<FormulaValue>,
    /// Fixed-capacity pending `Delay` countdowns in seconds remaining (`0..pending_delay_len` · s-1057).
    pub pending_delays: [f32; MAX_PENDING_DELAYS_PER_NODE],
    /// Number of active entries in [`Self::pending_delays`] (`<= MAX_PENDING_DELAYS_PER_NODE`).
    pub pending_delay_len: u8,
}

/// Deterministic snapshot of all live [`super::DualAstKernel`] node states.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DualAstRuntimeState {
    pub states: BTreeMap<ComponentId, NodeRuntimeState>,
    pub formula_states: BTreeMap<ComponentId, FormulaNodeRuntimeState>,
}
