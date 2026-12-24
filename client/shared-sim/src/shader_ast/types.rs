//! Typed Shader IR value types and operation kinds (s-1047).
//!
//! Guarantees:
//! - [`ShaderValueType`] and [`ShaderOp`] label slices align 1:1 with `#[repr(u32)]` wire
//!   discriminants for declarative [`crate::scene_store::FieldSpec`] wiring.
//! - Unknown wire discriminants (`from_u32`) fail closed (`None`).
//!
//! Non-guarantees:
//! - Static port type compatibility checks (see [`super::typecheck`]).
//! - Shader text DSL parsing/formatting (see s-1048) or WGSL code generation (see s-1049).

#![forbid(unsafe_code)]

/// Lower bound for each component of `SHADER_NODE_CONST_F32X4` and `SHADER_NODE_PARAM_RANGE`.
pub const SHADER_NODE_CONST_MIN: f32 = -1_000_000.0;

/// Upper bound for each component of `SHADER_NODE_CONST_F32X4` and `SHADER_NODE_PARAM_RANGE`.
pub const SHADER_NODE_CONST_MAX: f32 = 1_000_000.0;

/// Typed value carried across `ShaderNode` ports (`edit_field_id::SHADER_NODE_VALUE_TYPE`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShaderValueType {
    /// 32-bit scalar float.
    #[default]
    Float = 0,
    /// 2-component float vector (e.g. UV coordinates).
    Vec2 = 1,
    /// 3-component float vector (e.g. world normal, view dir, world pos).
    Vec3 = 2,
    /// 4-component float vector.
    Vec4 = 3,
    /// Linear RGBA color (`vec4<f32>` in WGSL, semantically distinct from arbitrary `Vec4`).
    Color = 4,
    /// Bound 2D texture handle (`texture_2d<f32>` + sampler pair).
    Texture2D = 5,
    /// Terminal surface output bundle (`albedo`, `emission`, `alpha`, `normal`).
    SurfaceOutput = 6,
}

impl ShaderValueType {
    /// UI / registry labels aligned 1:1 with discriminants `0..=6`.
    pub const LABELS: &'static [&'static str] = &[
        "Float",
        "Vec2",
        "Vec3",
        "Vec4",
        "Color",
        "Texture2D",
        "SurfaceOutput",
    ];

    /// Parse from wire `u32` discriminant (unknown fails closed to `None`).
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Float),
            1 => Some(Self::Vec2),
            2 => Some(Self::Vec3),
            3 => Some(Self::Vec4),
            4 => Some(Self::Color),
            5 => Some(Self::Texture2D),
            6 => Some(Self::SurfaceOutput),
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
            "Float" | "float" | "f32" => Some(Self::Float),
            "Vec2" | "vec2" => Some(Self::Vec2),
            "Vec3" | "vec3" => Some(Self::Vec3),
            "Vec4" | "vec4" => Some(Self::Vec4),
            "Color" | "color" => Some(Self::Color),
            "Texture2D" | "tex2d" | "texture2d" => Some(Self::Texture2D),
            "SurfaceOutput" | "surface" => Some(Self::SurfaceOutput),
            _ => None,
        }
    }

    /// True when this type supports component-wise numeric arithmetic (`Float..=Color`).
    #[inline]
    pub const fn is_arithmetic(self) -> bool {
        matches!(
            self,
            Self::Float | Self::Vec2 | Self::Vec3 | Self::Vec4 | Self::Color
        )
    }

    /// True when this type is a multi-component vector (`Vec2` / `Vec3` / `Vec4`).
    #[inline]
    pub const fn is_vector(self) -> bool {
        matches!(self, Self::Vec2 | Self::Vec3 | Self::Vec4)
    }

    /// Number of scalar lanes for `ExtractChannel` (`None` for non-channel types).
    #[inline]
    pub const fn channel_count(self) -> Option<u32> {
        match self {
            Self::Vec2 => Some(2),
            Self::Vec3 => Some(3),
            Self::Vec4 | Self::Color => Some(4),
            Self::Float | Self::Texture2D | Self::SurfaceOutput => None,
        }
    }
}

/// Operation kind for a `ShaderNode` (`edit_field_id::SHADER_NODE_OP`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShaderOp {
    // --- Parameter declarations ---
    /// Exposed scalar float material parameter (`-> Float`).
    ParamFloat = 0,
    /// Exposed RGBA color material parameter (`-> Color`).
    ParamColor = 1,
    /// Exposed `vec4<f32>` material parameter (`-> Vec4`).
    ParamVec4 = 2,
    /// Exposed 2D texture slot parameter (`-> Texture2D`).
    ParamTexture = 3,

    // --- Constant ---
    /// Typed numeric/color constant (`-> Float | Vec2 | Vec3 | Vec4 | Color`).
    #[default]
    Const = 4,

    // --- Built-in fragment inputs ---
    /// Primary UV coordinate (`-> Vec2`).
    Uv0 = 5,
    /// Interpolated world-space surface normal (`-> Vec3`).
    WorldNormal = 6,
    /// Normalized world-space view direction (`-> Vec3`).
    ViewDir = 7,
    /// World-space fragment position (`-> Vec3`).
    WorldPos = 8,

    // --- Component-wise arithmetic & math ---
    Add = 9,
    Sub = 10,
    Mul = 11,
    Div = 12,
    Neg = 13,
    Abs = 14,
    Sin = 15,
    Cos = 16,
    Sqrt = 17,
    Floor = 18,
    Ceil = 19,
    Fract = 20,
    Saturate = 21,
    OneMinus = 22,
    Min = 23,
    Max = 24,
    Pow = 25,
    Step = 26,
    Lerp = 27,
    Clamp = 28,
    Smoothstep = 29,

    // --- Vector operations ---
    Dot = 30,
    Cross = 31,
    Length = 32,
    Normalize = 33,
    Reflect = 34,
    MakeVec2 = 35,
    MakeVec3 = 36,
    MakeVec4 = 37,
    /// Extract channel `param_u32` (`0..lane_count`) from `Vec2 | Vec3 | Vec4 | Color` -> `Float`.
    ExtractChannel = 38,

    // --- Texture sampling ---
    /// Sample `in_a: Texture2D` at `in_b: Vec2` (optional; defaults to `Uv0`) -> `Color`.
    SampleTex2D = 39,

    // --- Standard lilToon / PBS blocks ---
    /// Standard Toon shading ramp `(base: Color, shadow: Color, border: Float, blur: Float) -> Color`.
    ToonRamp = 40,
    /// Standard rim light block `(color: Color, power: Float, strength: Float, border: Float) -> Color`.
    RimLight = 41,
    /// Standard MatCap block `(tex: Texture2D, tint: Color, strength: Float, mask_opt: Float) -> Color`.
    MatCap = 42,
    /// Standard PBS lighting block `(base: Color, metallic: Float, roughness: Float, normal_opt: Vec3) -> Color`.
    PbrLighting = 43,

    // --- Terminal surface output ---
    /// Terminal shader output `(albedo: Color, emission_opt: Color, alpha_opt: Float, normal_opt: Vec3) -> SurfaceOutput`.
    SurfaceOut = 44,
}

impl ShaderOp {
    /// UI / registry labels aligned 1:1 with discriminants `0..=44`.
    pub const LABELS: &'static [&'static str] = &[
        "ParamFloat",
        "ParamColor",
        "ParamVec4",
        "ParamTexture",
        "Const",
        "Uv0",
        "WorldNormal",
        "ViewDir",
        "WorldPos",
        "Add",
        "Sub",
        "Mul",
        "Div",
        "Neg",
        "Abs",
        "Sin",
        "Cos",
        "Sqrt",
        "Floor",
        "Ceil",
        "Fract",
        "Saturate",
        "OneMinus",
        "Min",
        "Max",
        "Pow",
        "Step",
        "Lerp",
        "Clamp",
        "Smoothstep",
        "Dot",
        "Cross",
        "Length",
        "Normalize",
        "Reflect",
        "MakeVec2",
        "MakeVec3",
        "MakeVec4",
        "ExtractChannel",
        "SampleTex2D",
        "ToonRamp",
        "RimLight",
        "MatCap",
        "PbrLighting",
        "SurfaceOut",
    ];

    /// Parse from wire `u32` discriminant (unknown fails closed to `None`).
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::ParamFloat),
            1 => Some(Self::ParamColor),
            2 => Some(Self::ParamVec4),
            3 => Some(Self::ParamTexture),
            4 => Some(Self::Const),
            5 => Some(Self::Uv0),
            6 => Some(Self::WorldNormal),
            7 => Some(Self::ViewDir),
            8 => Some(Self::WorldPos),
            9 => Some(Self::Add),
            10 => Some(Self::Sub),
            11 => Some(Self::Mul),
            12 => Some(Self::Div),
            13 => Some(Self::Neg),
            14 => Some(Self::Abs),
            15 => Some(Self::Sin),
            16 => Some(Self::Cos),
            17 => Some(Self::Sqrt),
            18 => Some(Self::Floor),
            19 => Some(Self::Ceil),
            20 => Some(Self::Fract),
            21 => Some(Self::Saturate),
            22 => Some(Self::OneMinus),
            23 => Some(Self::Min),
            24 => Some(Self::Max),
            25 => Some(Self::Pow),
            26 => Some(Self::Step),
            27 => Some(Self::Lerp),
            28 => Some(Self::Clamp),
            29 => Some(Self::Smoothstep),
            30 => Some(Self::Dot),
            31 => Some(Self::Cross),
            32 => Some(Self::Length),
            33 => Some(Self::Normalize),
            34 => Some(Self::Reflect),
            35 => Some(Self::MakeVec2),
            36 => Some(Self::MakeVec3),
            37 => Some(Self::MakeVec4),
            38 => Some(Self::ExtractChannel),
            39 => Some(Self::SampleTex2D),
            40 => Some(Self::ToonRamp),
            41 => Some(Self::RimLight),
            42 => Some(Self::MatCap),
            43 => Some(Self::PbrLighting),
            44 => Some(Self::SurfaceOut),
            _ => None,
        }
    }

    /// Stable canonical name for DSL / diagnostics.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        Self::LABELS[self as usize]
    }

    /// True when this op declares an exposed non-texture material parameter.
    #[inline]
    pub const fn is_value_param(self) -> bool {
        matches!(self, Self::ParamFloat | Self::ParamColor | Self::ParamVec4)
    }

    /// True when this op declares an exposed 2D texture parameter slot.
    #[inline]
    pub const fn is_texture_param(self) -> bool {
        matches!(self, Self::ParamTexture)
    }

    /// Number of texture sample instructions consumed by this node (`SampleTex2D` and `MatCap` = 1).
    #[inline]
    pub const fn texture_sample_cost(self) -> usize {
        match self {
            Self::SampleTex2D | Self::MatCap => 1,
            _ => 0,
        }
    }

    /// Maximum number of active input ports (`0..=4`) inspected for this operation.
    #[inline]
    pub const fn input_arity(self) -> usize {
        match self {
            Self::ParamFloat
            | Self::ParamColor
            | Self::ParamVec4
            | Self::ParamTexture
            | Self::Const
            | Self::Uv0
            | Self::WorldNormal
            | Self::ViewDir
            | Self::WorldPos => 0,

            Self::Neg
            | Self::Abs
            | Self::Sin
            | Self::Cos
            | Self::Sqrt
            | Self::Floor
            | Self::Ceil
            | Self::Fract
            | Self::Saturate
            | Self::OneMinus
            | Self::Length
            | Self::Normalize
            | Self::ExtractChannel => 1,

            Self::Add
            | Self::Sub
            | Self::Mul
            | Self::Div
            | Self::Min
            | Self::Max
            | Self::Pow
            | Self::Step
            | Self::Dot
            | Self::Cross
            | Self::Reflect
            | Self::MakeVec2
            | Self::SampleTex2D => 2,

            Self::Lerp | Self::Clamp | Self::Smoothstep | Self::MakeVec3 => 3,

            Self::MakeVec4
            | Self::ToonRamp
            | Self::RimLight
            | Self::MatCap
            | Self::PbrLighting
            | Self::SurfaceOut => 4,
        }
    }

    /// True when `value_type` is a valid declared output type for this op.
    #[inline]
    pub const fn accepts_output_type(self, vt: ShaderValueType) -> bool {
        match self {
            Self::ParamFloat | Self::Dot | Self::Length | Self::ExtractChannel => {
                matches!(vt, ShaderValueType::Float)
            }
            Self::ParamColor
            | Self::SampleTex2D
            | Self::ToonRamp
            | Self::RimLight
            | Self::MatCap
            | Self::PbrLighting => matches!(vt, ShaderValueType::Color),
            Self::ParamVec4 => matches!(vt, ShaderValueType::Vec4),
            Self::ParamTexture => matches!(vt, ShaderValueType::Texture2D),
            Self::Uv0 | Self::MakeVec2 => matches!(vt, ShaderValueType::Vec2),
            Self::WorldNormal
            | Self::ViewDir
            | Self::WorldPos
            | Self::Cross
            | Self::Reflect
            | Self::MakeVec3 => matches!(vt, ShaderValueType::Vec3),
            Self::MakeVec4 => matches!(vt, ShaderValueType::Vec4 | ShaderValueType::Color),
            Self::Normalize => vt.is_vector(),
            Self::SurfaceOut => matches!(vt, ShaderValueType::SurfaceOutput),
            Self::Const
            | Self::Add
            | Self::Sub
            | Self::Mul
            | Self::Div
            | Self::Neg
            | Self::Abs
            | Self::Sin
            | Self::Cos
            | Self::Sqrt
            | Self::Floor
            | Self::Ceil
            | Self::Fract
            | Self::Saturate
            | Self::OneMinus
            | Self::Min
            | Self::Max
            | Self::Pow
            | Self::Step
            | Self::Lerp
            | Self::Clamp
            | Self::Smoothstep => vt.is_arithmetic(),
        }
    }
}
