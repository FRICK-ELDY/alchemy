//! Dual-AST node schema, operator enums, limits, and DSL parse error types.

use crate::scene_store::{ComponentId, EntityId};

/// Hard ceiling on Logic nodes evaluated in one room tick (DoS budget).
pub const MAX_LOGIC_NODES_PER_TICK: usize = 1024;
/// Hard ceiling on canonical DSL bytes accepted by [`super::parse_dsl_text`].
pub const MAX_DSL_TEXT_BYTES: usize = 256 * 1024;

/// Reactive Logic node category (`edit_field_id::LOGIC_KIND`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LogicNodeKind {
    #[default]
    Switch = 0,
    Timer = 1,
    Variable = 2,
    Branch = 3,
    Driver = 4,
    /// Linear interpolation: clamps upstream `t ∈ [0, 1]` and outputs `value_a + (value_b - value_a) * t` (S28).
    MathLerp = 5,
    /// Addition: outputs `upstream + value_a` (or `value_a + value_b` when no upstream · S28).
    MathAdd = 6,
    /// Multiplication: outputs `upstream * value_a` (or `value_a * value_b` when no upstream · S28).
    MathMul = 7,
}

impl LogicNodeKind {
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Switch),
            1 => Some(Self::Timer),
            2 => Some(Self::Variable),
            3 => Some(Self::Branch),
            4 => Some(Self::Driver),
            5 => Some(Self::MathLerp),
            6 => Some(Self::MathAdd),
            7 => Some(Self::MathMul),
            _ => None,
        }
    }

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Switch => "Switch",
            Self::Timer => "Timer",
            Self::Variable => "Variable",
            Self::Branch => "Branch",
            Self::Driver => "Driver",
            Self::MathLerp => "MathLerp",
            Self::MathAdd => "MathAdd",
            Self::MathMul => "MathMul",
        }
    }

    pub fn parse_str(s: &str) -> Option<Self> {
        match s {
            "Switch" => Some(Self::Switch),
            "Timer" => Some(Self::Timer),
            "Variable" => Some(Self::Variable),
            "Branch" => Some(Self::Branch),
            "Driver" => Some(Self::Driver),
            "MathLerp" => Some(Self::MathLerp),
            "MathAdd" => Some(Self::MathAdd),
            "MathMul" => Some(Self::MathMul),
            _ => None,
        }
    }
}

/// Output action performed when a Logic node drives a target (`edit_field_id::LOGIC_TARGET_OP`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LogicTargetOp {
    #[default]
    ToggleLight = 0,
    SetLightIntensity = 1,
    SetEmissive = 2,
    MoveDoorY = 3,
    RotateDoorYaw = 4,
    SetNodeActive = 5,
    ToggleVariable = 6,
    /// Generic registry-validated F32 component field write (`target_component`, field id = `value_b as u32` · S28).
    SetComponentFieldF32 = 7,
}

impl LogicTargetOp {
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::ToggleLight),
            1 => Some(Self::SetLightIntensity),
            2 => Some(Self::SetEmissive),
            3 => Some(Self::MoveDoorY),
            4 => Some(Self::RotateDoorYaw),
            5 => Some(Self::SetNodeActive),
            6 => Some(Self::ToggleVariable),
            7 => Some(Self::SetComponentFieldF32),
            _ => None,
        }
    }

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ToggleLight => "ToggleLight",
            Self::SetLightIntensity => "SetLightIntensity",
            Self::SetEmissive => "SetEmissive",
            Self::MoveDoorY => "MoveDoorY",
            Self::RotateDoorYaw => "RotateDoorYaw",
            Self::SetNodeActive => "SetNodeActive",
            Self::ToggleVariable => "ToggleVariable",
            Self::SetComponentFieldF32 => "SetComponentFieldF32",
        }
    }

    pub fn parse_str(s: &str) -> Option<Self> {
        match s {
            "ToggleLight" => Some(Self::ToggleLight),
            "SetLightIntensity" => Some(Self::SetLightIntensity),
            "SetEmissive" => Some(Self::SetEmissive),
            "MoveDoorY" => Some(Self::MoveDoorY),
            "RotateDoorYaw" => Some(Self::RotateDoorYaw),
            "SetNodeActive" => Some(Self::SetNodeActive),
            "ToggleVariable" => Some(Self::ToggleVariable),
            "SetComponentFieldF32" => Some(Self::SetComponentFieldF32),
            _ => None,
        }
    }
}

/// Branch comparison predicate (`edit_field_id::LOGIC_COMPARE_OP`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LogicCompareOp {
    #[default]
    Truthy = 0,
    Equal = 1,
    Greater = 2,
    Less = 3,
    Not = 4,
}

impl LogicCompareOp {
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Truthy),
            1 => Some(Self::Equal),
            2 => Some(Self::Greater),
            3 => Some(Self::Less),
            4 => Some(Self::Not),
            _ => None,
        }
    }

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Truthy => "Truthy",
            Self::Equal => "Equal",
            Self::Greater => "Greater",
            Self::Less => "Less",
            Self::Not => "Not",
        }
    }

    pub fn parse_str(s: &str) -> Option<Self> {
        match s {
            "Truthy" => Some(Self::Truthy),
            "Equal" => Some(Self::Equal),
            "Greater" => Some(Self::Greater),
            "Less" => Some(Self::Less),
            "Not" => Some(Self::Not),
            _ => None,
        }
    }

    #[inline]
    pub fn eval(self, lhs: f32, rhs: f32) -> bool {
        if !lhs.is_finite() || !rhs.is_finite() {
            return false;
        }
        match self {
            Self::Truthy => lhs > 0.5,
            Self::Equal => (lhs - rhs).abs() < 1e-3,
            Self::Greater => lhs > rhs,
            Self::Less => lhs < rhs,
            Self::Not => lhs <= 0.5,
        }
    }
}

/// One node in the Dual-AST [`super::LogicGraph`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogicGraphNode {
    pub component_id: ComponentId,
    pub owner_entity_id: EntityId,
    pub enabled: bool,
    pub kind: LogicNodeKind,
    pub source_entity: EntityId,
    pub source_component: ComponentId,
    pub target_entity: EntityId,
    pub target_component: ComponentId,
    pub target_op: LogicTargetOp,
    pub compare_op: LogicCompareOp,
    pub value_a: f32,
    pub value_b: f32,
    pub pulse: u32,
    /// Optional monotonic pulse counter observed from a live attached `Button`
    /// referenced by `source_component`. Kept separate from `pulse` so disabling,
    /// detaching, or re-attaching the button never causes spurious Switch toggles.
    pub source_button_pulse: Option<u32>,
    /// Optional scalar value observed from a live attached `Checkbox` (`Checked` -> `0.0`/`1.0`)
    /// or `Slider` (`Value` clamped to `[min, max]`) referenced by `source_component` (s-868).
    pub source_ui_value: Option<f32>,
}

/// Error returned when parsing canonical Dual-AST text DSL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DslParseError {
    InputTooLarge,
    TooManyNodes,
    MalformedLine(usize),
    InvalidField(usize, &'static str),
    DuplicateComponentId(usize, ComponentId),
}
