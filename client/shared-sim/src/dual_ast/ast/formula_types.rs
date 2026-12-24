//! Typed Formula value, value-type, field-channel, and operation enums for Dual-AST (s-909).
//!
//! Guarantees:
//! - [`FormulaValue`] is `Copy` with zero heap allocation and explicit `is_finite()` checks.
//! - Unknown wire discriminants (`from_u32`) and non-finite float payloads fail closed (`None`).
//! - Label slices align 1:1 with `#[repr(u32)]` discriminants for declarative [`FieldSpec`] wiring.
//!
//! Non-guarantees:
//! - Runtime Dataflow/Impulse evaluation (see s-910) or text DSL parsing (see s-911).

#![forbid(unsafe_code)]

use crate::scene_store::{ComponentId, EntityId};

/// Supported `FORMULA_ROOT_SCHEMA_VERSION` value (v1 · s-909).
pub const FORMULA_ROOT_SCHEMA_VERSION_V1: u32 = 1;

/// Logical value type carried across typed `FormulaNode` ports (`edit_field_id::FORMULA_NODE_VALUE_TYPE`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FormulaValueType {
    Bool = 0,
    I32 = 1,
    #[default]
    F32 = 2,
    Vec3 = 3,
    Quat = 4,
    EntityRef = 5,
    ComponentRef = 6,
}

impl FormulaValueType {
    /// UI / registry labels aligned 1:1 with discriminants `0..=6`.
    pub const LABELS: &'static [&'static str] = &[
        "Bool",
        "I32",
        "F32",
        "Vec3",
        "Quat",
        "EntityRef",
        "ComponentRef",
    ];

    /// Parse from wire `u32` discriminant (unknown fails closed to `None`).
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Bool),
            1 => Some(Self::I32),
            2 => Some(Self::F32),
            3 => Some(Self::Vec3),
            4 => Some(Self::Quat),
            5 => Some(Self::EntityRef),
            6 => Some(Self::ComponentRef),
            _ => None,
        }
    }

    /// Stable canonical name for DSL / diagnostics.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        Self::LABELS[self as usize]
    }

    /// Parse from canonical name (unknown fails closed to `None`).
    pub fn parse_str(s: &str) -> Option<Self> {
        match s {
            "Bool" | "bool" => Some(Self::Bool),
            "I32" | "i32" => Some(Self::I32),
            "F32" | "f32" => Some(Self::F32),
            "Vec3" | "vec3" => Some(Self::Vec3),
            "Quat" | "quat" => Some(Self::Quat),
            "EntityRef" | "entity" => Some(Self::EntityRef),
            "ComponentRef" | "comp" => Some(Self::ComponentRef),
            _ => None,
        }
    }
}

/// Zero-allocation `Copy` runtime/constant value carried on typed Formula ports (s-909).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FormulaValue {
    Bool(bool),
    I32(i32),
    F32(f32),
    Vec3([f32; 3]),
    Quat([f32; 4]),
    EntityRef(EntityId),
    ComponentRef(ComponentId),
}

impl Default for FormulaValue {
    #[inline]
    fn default() -> Self {
        Self::F32(0.0)
    }
}

impl FormulaValue {
    /// Return the [`FormulaValueType`] corresponding to this value variant.
    #[inline]
    pub const fn value_type(self) -> FormulaValueType {
        match self {
            Self::Bool(_) => FormulaValueType::Bool,
            Self::I32(_) => FormulaValueType::I32,
            Self::F32(_) => FormulaValueType::F32,
            Self::Vec3(_) => FormulaValueType::Vec3,
            Self::Quat(_) => FormulaValueType::Quat,
            Self::EntityRef(_) => FormulaValueType::EntityRef,
            Self::ComponentRef(_) => FormulaValueType::ComponentRef,
        }
    }

    /// True iff all floating-point components are finite (non-float variants are always finite).
    #[inline]
    pub fn is_finite(self) -> bool {
        match self {
            Self::F32(v) => v.is_finite(),
            Self::Vec3(a) => a.iter().all(|v| v.is_finite()),
            Self::Quat(q) => q.iter().all(|v| v.is_finite()),
            Self::Bool(_) | Self::I32(_) | Self::EntityRef(_) | Self::ComponentRef(_) => true,
        }
    }

    /// Construct an `F32` value, rejecting `NaN` / `±inf` fail-closed.
    #[inline]
    pub fn try_f32(v: f32) -> Option<Self> {
        v.is_finite().then_some(Self::F32(v))
    }

    /// Construct a `Vec3` value, rejecting any non-finite component fail-closed.
    #[inline]
    pub fn try_vec3(v: [f32; 3]) -> Option<Self> {
        v.iter().all(|x| x.is_finite()).then_some(Self::Vec3(v))
    }

    /// Construct a `Quat` value, rejecting any non-finite component fail-closed.
    #[inline]
    pub fn try_quat(q: [f32; 4]) -> Option<Self> {
        q.iter().all(|x| x.is_finite()).then_some(Self::Quat(q))
    }

    /// Decode a typed constant from `FORMULA_NODE_CONST_F32X4` + `FORMULA_NODE_CONST_U32`.
    ///
    /// Rejects non-finite float components fail-closed (`None`).
    #[inline]
    pub fn from_const_payload(
        value_type: FormulaValueType,
        f32x4: [f32; 4],
        u32_val: u32,
        entity_ref: EntityId,
        component_ref: ComponentId,
    ) -> Option<Self> {
        if !f32x4.iter().all(|v| v.is_finite()) {
            return None;
        }
        match value_type {
            FormulaValueType::Bool => Some(Self::Bool(u32_val != 0)),
            FormulaValueType::I32 => Some(Self::I32(u32_val as i32)),
            FormulaValueType::F32 => Some(Self::F32(f32x4[0])),
            FormulaValueType::Vec3 => Some(Self::Vec3([f32x4[0], f32x4[1], f32x4[2]])),
            FormulaValueType::Quat => Some(Self::Quat(f32x4)),
            FormulaValueType::EntityRef => Some(Self::EntityRef(entity_ref)),
            FormulaValueType::ComponentRef => Some(Self::ComponentRef(component_ref)),
        }
    }
}

/// Component field channel selector (`edit_field_id::FORMULA_NODE_FIELD_CHANNEL`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FormulaFieldChannel {
    #[default]
    Whole = 0,
    X = 1,
    Y = 2,
    Z = 3,
    W = 4,
}

impl FormulaFieldChannel {
    /// UI / registry labels aligned 1:1 with discriminants `0..=4`.
    pub const LABELS: &'static [&'static str] = &["Whole", "X/R", "Y/G", "Z/B", "W/A"];

    /// Parse from wire `u32` discriminant (unknown fails closed to `None`).
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Whole),
            1 => Some(Self::X),
            2 => Some(Self::Y),
            3 => Some(Self::Z),
            4 => Some(Self::W),
            _ => None,
        }
    }

    /// Stable canonical name for DSL / diagnostics.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        Self::LABELS[self as usize]
    }
}

/// Operation kind for a `FormulaNode` (`edit_field_id::FORMULA_NODE_OP`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FormulaOp {
    // --- Constants, state & external reads ---
    #[default]
    Const = 0,
    /// Persistent state variable: Dataflow reads current value; `SetVar` writes on Impulse.
    StateVar = 1,
    /// Generic registry read from `in_a` (`ComponentRef`) + `source_field_id` + `field_channel`.
    ReadComponentField = 2,

    // --- Arithmetic & math ---
    Add = 3,
    Sub = 4,
    Mul = 5,
    Div = 6,
    Neg = 7,
    Lerp = 8,
    Clamp = 9,
    Select = 10,

    // --- Comparison & boolean logic ---
    Eq = 11,
    Ne = 12,
    Lt = 13,
    Le = 14,
    Gt = 15,
    Ge = 16,
    And = 17,
    Or = 18,
    Not = 19,

    // --- Vector / quaternion / channel ---
    MakeVec3 = 20,
    MakeQuat = 21,
    ExtractChannel = 22,

    // --- Impulse triggers ---
    OnButtonPress = 23,
    OnTimer = 24,
    OnGrabStart = 25,
    OnGrabEnd = 26,
    OnPulse = 27,

    // --- Impulse & Dataflow sinks ---
    /// Impulse sink writing `in_a` into the `StateVar` referenced by `target_component`.
    SetVar = 28,
    /// Continuous Dataflow sink driving `target_component` / `target_field_id` (Ring 2 / Ring 1).
    DriveField = 29,
    /// Discrete Impulse sink writing `target_component` / `target_field_id` (Ring 1 rate-limited).
    SetField = 30,
    /// Discrete Impulse sink toggling `NODE_ACTIVE` on `target_entity` (Ring 1).
    SetNodeActive = 31,
    /// Continuous Dataflow sink emitting volatile transform delta on `target_entity` (Ring 2).
    DriveTransformDelta = 32,

    // --- Extended math (s-1056) ---
    Sin = 33,
    Cos = 34,
    Abs = 35,
    Min = 36,
    Max = 37,
    Pow = 38,
    Sqrt = 39,
    Mod = 40,
    Floor = 41,
    Ceil = 42,
    Smoothstep = 43,

    // --- Extended vector (s-1056) ---
    Dot = 44,
    Cross = 45,
    Length = 46,
    Normalize = 47,
    Distance = 48,

    // --- Time inputs (s-1056) ---
    ElapsedTime = 49,
    DeltaTime = 50,

    // --- Flow control & observation (s-1057) ---
    /// Impulse conditional branch: `in_a: Bool` selects output slot `0` (True) or `1` (False).
    If = 51,
    /// Deterministic sequential Impulse dispatch: fires output slot `0` chain, then slot `1` chain.
    Sequence = 52,
    /// Fixed-capacity delayed Impulse dispatch: fires output slot `0` after `in_a: F32` seconds.
    Delay = 53,
    /// Pure read-only Dataflow value observer rendered on 3D node card MSDF labels (zero Ring 1 writes).
    Display = 54,

    // --- Contact & gaze Impulse triggers (s-1112) ---
    /// Fires on rising edge (`!prev && curr`) when `source_entity` enters physical contact.
    OnContactEnter = 55,
    /// Fires on falling edge (`prev && !curr`) when `source_entity` exits physical contact.
    OnContactExit = 56,
    /// Fires on rising edge (`!prev && curr`) when a participant's head gaze ray enters `source_entity` OBB.
    OnGazeEnter = 57,
    /// Fires on falling edge (`prev && !curr`) when a participant's head gaze ray exits `source_entity` OBB.
    OnGazeExit = 58,
}

impl FormulaOp {
    /// UI / registry labels aligned 1:1 with discriminants `0..=58`.
    pub const LABELS: &'static [&'static str] = &[
        "Const",
        "StateVar",
        "ReadComponentField",
        "Add",
        "Sub",
        "Mul",
        "Div",
        "Neg",
        "Lerp",
        "Clamp",
        "Select",
        "Eq",
        "Ne",
        "Lt",
        "Le",
        "Gt",
        "Ge",
        "And",
        "Or",
        "Not",
        "MakeVec3",
        "MakeQuat",
        "ExtractChannel",
        "OnButtonPress",
        "OnTimer",
        "OnGrabStart",
        "OnGrabEnd",
        "OnPulse",
        "SetVar",
        "DriveField",
        "SetField",
        "SetNodeActive",
        "DriveTransformDelta",
        "Sin",
        "Cos",
        "Abs",
        "Min",
        "Max",
        "Pow",
        "Sqrt",
        "Mod",
        "Floor",
        "Ceil",
        "Smoothstep",
        "Dot",
        "Cross",
        "Length",
        "Normalize",
        "Distance",
        "ElapsedTime",
        "DeltaTime",
        "If",
        "Sequence",
        "Delay",
        "Display",
        "OnContactEnter",
        "OnContactExit",
        "OnGazeEnter",
        "OnGazeExit",
    ];

    /// Parse from wire `u32` discriminant (unknown fails closed to `None`).
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Const),
            1 => Some(Self::StateVar),
            2 => Some(Self::ReadComponentField),
            3 => Some(Self::Add),
            4 => Some(Self::Sub),
            5 => Some(Self::Mul),
            6 => Some(Self::Div),
            7 => Some(Self::Neg),
            8 => Some(Self::Lerp),
            9 => Some(Self::Clamp),
            10 => Some(Self::Select),
            11 => Some(Self::Eq),
            12 => Some(Self::Ne),
            13 => Some(Self::Lt),
            14 => Some(Self::Le),
            15 => Some(Self::Gt),
            16 => Some(Self::Ge),
            17 => Some(Self::And),
            18 => Some(Self::Or),
            19 => Some(Self::Not),
            20 => Some(Self::MakeVec3),
            21 => Some(Self::MakeQuat),
            22 => Some(Self::ExtractChannel),
            23 => Some(Self::OnButtonPress),
            24 => Some(Self::OnTimer),
            25 => Some(Self::OnGrabStart),
            26 => Some(Self::OnGrabEnd),
            27 => Some(Self::OnPulse),
            28 => Some(Self::SetVar),
            29 => Some(Self::DriveField),
            30 => Some(Self::SetField),
            31 => Some(Self::SetNodeActive),
            32 => Some(Self::DriveTransformDelta),
            33 => Some(Self::Sin),
            34 => Some(Self::Cos),
            35 => Some(Self::Abs),
            36 => Some(Self::Min),
            37 => Some(Self::Max),
            38 => Some(Self::Pow),
            39 => Some(Self::Sqrt),
            40 => Some(Self::Mod),
            41 => Some(Self::Floor),
            42 => Some(Self::Ceil),
            43 => Some(Self::Smoothstep),
            44 => Some(Self::Dot),
            45 => Some(Self::Cross),
            46 => Some(Self::Length),
            47 => Some(Self::Normalize),
            48 => Some(Self::Distance),
            49 => Some(Self::ElapsedTime),
            50 => Some(Self::DeltaTime),
            51 => Some(Self::If),
            52 => Some(Self::Sequence),
            53 => Some(Self::Delay),
            54 => Some(Self::Display),
            55 => Some(Self::OnContactEnter),
            56 => Some(Self::OnContactExit),
            57 => Some(Self::OnGazeEnter),
            58 => Some(Self::OnGazeExit),
            _ => None,
        }
    }

    /// Stable canonical name for DSL / diagnostics.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        Self::LABELS[self as usize]
    }

    /// True when this op originates discrete Impulse events.
    #[inline]
    pub const fn is_impulse_trigger(self) -> bool {
        matches!(
            self,
            Self::OnButtonPress
                | Self::OnTimer
                | Self::OnGrabStart
                | Self::OnGrabEnd
                | Self::OnPulse
                | Self::OnContactEnter
                | Self::OnContactExit
                | Self::OnGazeEnter
                | Self::OnGazeExit
        )
    }

    /// True when this op executes side effects on an incoming Impulse edge.
    #[inline]
    pub const fn is_impulse_sink(self) -> bool {
        matches!(self, Self::SetVar | Self::SetField | Self::SetNodeActive)
    }

    /// True when this op controls Impulse routing/timing (`If` / `Sequence` / `Delay` · s-1057).
    #[inline]
    pub const fn is_impulse_flow_control(self) -> bool {
        matches!(self, Self::If | Self::Sequence | Self::Delay)
    }

    /// True when this op accepts an incoming Impulse edge (`impulse_in` · s-1057).
    #[inline]
    pub const fn accepts_impulse_in(self) -> bool {
        self.is_impulse_sink() || self.is_impulse_flow_control()
    }

    /// Number of discrete Impulse output slots exposed by this op (`0`, `1`, or `2` · s-1057).
    #[inline]
    pub const fn impulse_output_count(self) -> u8 {
        match self {
            Self::If | Self::Sequence => 2,
            _ if self.is_impulse_trigger()
                || self.is_impulse_sink()
                || self.is_impulse_flow_control() =>
            {
                1
            }
            _ => 0,
        }
    }

    /// True when this op writes back to a `StateVar` via an Impulse feedback edge
    /// (excluded from pure Dataflow Kahn cycle detection so toggle circuits work).
    #[inline]
    pub const fn is_feedback_writer(self) -> bool {
        matches!(self, Self::SetVar)
    }
}
