//! Type-based color palette, lane styling, warning colors, and port metadata for
//! 3D spatial `FormulaNode` and `ShaderNode` cards and wires (s-913, s-1052).
//!
//! Guarantees:
//! - Every [`FormulaValueType`] variant (7 types), every [`ShaderValueType`] variant (7 types),
//!   and the Impulse lane map to distinct, high-contrast RGBA8 colors.
//! - Warning states (schema/enum quarantine, cycle quarantine, type mismatch, missing ref)
//!   produce deterministic highlight border/badge colors.
//!
//! Non-guarantees:
//! - User-customizable color themes or colorblind palette switching.

#![forbid(unsafe_code)]

use alchemy_shared_sim::dual_ast::{
    op_data_input_count, op_has_data_out, op_has_impulse_in, op_has_impulse_out,
    op_impulse_output_count, FormulaOp, FormulaValueType,
};
use alchemy_shared_sim::shader_ast::{
    op_has_shader_data_out, op_shader_input_count, ShaderOp, ShaderValueType,
};

/// Pack `[r, g, b, a]` bytes into little-endian RGBA8 `u32` (matches WGSL `unpack_rgba`).
#[inline]
pub const fn rgba8(r: u8, g: u8, b: u8, a: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16) | ((a as u32) << 24)
}

/// Graph domain of an extracted spatial node, wire, or pick hit (s-1052).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DualNodeDomain {
    Formula,
    Shader,
}

/// Unified typed value across Formula and Shader spatial node editors (s-1052).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DualValueType {
    Formula(FormulaValueType),
    Shader(ShaderValueType),
}

impl DualValueType {
    /// Canonical display string for MSDF card labels.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Formula(vt) => vt.as_str(),
            Self::Shader(vt) => vt.as_str(),
        }
    }

    /// Deterministic hash discriminant for dirty signatures.
    #[inline]
    pub const fn sig_tag(self) -> u64 {
        match self {
            Self::Formula(vt) => vt as u64,
            Self::Shader(vt) => 0x100 | (vt as u64),
        }
    }
}

/// Wire and port lane classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WireLane {
    /// Continuous Dataflow / Shader value edge (solid ribbon).
    Dataflow,
    /// Discrete Impulse trigger/sink edge (accent dashed ribbon).
    Impulse,
    /// Separated `SetVar -> StateVar` Impulse feedback edge (accent dashed ribbon).
    Feedback,
}

/// Bitflags describing visual warning conditions on an extracted spatial node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NodeWarningFlags(u8);

impl NodeWarningFlags {
    pub const NONE: Self = Self(0);
    /// Node is quarantined in `cycle_nodes` (pure Dataflow or Shader cycle).
    pub const CYCLE: Self = Self(1 << 0);
    /// Node references a non-existent or dead `ComponentId` / `EntityId`.
    pub const MISSING_REF: Self = Self(1 << 1);
    /// Node or its owning Root was quarantined (schema mismatch, unknown enum, non-finite const).
    pub const QUARANTINED: Self = Self(1 << 2);
    /// Node has a static port type mismatch or missing required typed input (s-1052).
    pub const TYPE_MISMATCH: Self = Self(1 << 3);

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline]
    pub const fn bits(self) -> u8 {
        self.0
    }
}

/// Card background fill (deep slate translucent).
pub const CARD_BG_RGBA: u32 = rgba8(24, 28, 38, 232);
/// Default card border when no warning is present.
pub const CARD_BORDER_NORMAL_RGBA: u32 = rgba8(92, 108, 134, 255);
/// Primary label text color.
pub const LABEL_TEXT_RGBA: u32 = rgba8(238, 242, 248, 255);
/// Secondary / type subtitle text color.
pub const LABEL_SUB_RGBA: u32 = rgba8(178, 190, 208, 255);

/// Impulse lane primary color (vivid amber-gold, distinct from all 7 Dataflow types).
pub const IMPULSE_COLOR_RGBA: u32 = rgba8(255, 196, 48, 255);
/// Impulse lane highlight / dash accent color.
pub const IMPULSE_ACCENT_RGBA: u32 = rgba8(255, 242, 180, 255);
/// Feedback (`SetVar -> StateVar`) accent color (warm coral-gold).
pub const FEEDBACK_COLOR_RGBA: u32 = rgba8(255, 140, 66, 255);

/// Warning colors by severity (Quarantined > Cycle > TypeMismatch > MissingRef).
pub const WARN_QUARANTINED_RGBA: u32 = rgba8(255, 56, 96, 255);
pub const WARN_CYCLE_RGBA: u32 = rgba8(255, 92, 51, 255);
pub const WARN_TYPE_MISMATCH_RGBA: u32 = rgba8(236, 72, 180, 255);
pub const WARN_MISSING_REF_RGBA: u32 = rgba8(255, 204, 51, 255);

/// Distinct RGBA8 color for each of the 7 [`FormulaValueType`] variants.
#[inline]
pub const fn value_type_color_rgba(ty: FormulaValueType) -> u32 {
    match ty {
        FormulaValueType::Bool => rgba8(224, 82, 99, 255), // crimson red
        FormulaValueType::I32 => rgba8(56, 196, 152, 255), // emerald teal
        FormulaValueType::F32 => rgba8(72, 168, 255, 255), // sky blue
        FormulaValueType::Vec3 => rgba8(116, 214, 72, 255), // lime green
        FormulaValueType::Quat => rgba8(186, 112, 255, 255), // violet purple
        FormulaValueType::EntityRef => rgba8(245, 130, 48, 255), // tangerine orange
        FormulaValueType::ComponentRef => rgba8(64, 216, 232, 255), // bright cyan
    }
}

/// Distinct RGBA8 color for each of the 7 [`ShaderValueType`] variants (s-1052).
#[inline]
pub const fn shader_value_type_color_rgba(ty: ShaderValueType) -> u32 {
    match ty {
        ShaderValueType::Float => rgba8(72, 168, 255, 255), // sky blue
        ShaderValueType::Vec2 => rgba8(56, 206, 178, 255),  // aqua mint
        ShaderValueType::Vec3 => rgba8(116, 214, 72, 255),  // lime green
        ShaderValueType::Vec4 => rgba8(186, 112, 255, 255), // violet purple
        ShaderValueType::Color => rgba8(245, 112, 168, 255), // rose pink
        ShaderValueType::Texture2D => rgba8(245, 148, 48, 255), // tangerine orange
        ShaderValueType::SurfaceOutput => rgba8(242, 212, 72, 255), // warm gold
    }
}

/// Distinct RGBA8 color for a unified [`DualValueType`].
#[inline]
pub const fn dual_value_type_color_rgba(ty: DualValueType) -> u32 {
    match ty {
        DualValueType::Formula(v) => value_type_color_rgba(v),
        DualValueType::Shader(v) => shader_value_type_color_rgba(v),
    }
}

#[inline]
const fn lighten_rgba(base: u32) -> u32 {
    let r = ((base & 0xff) as u16 + 255) / 2;
    let g = (((base >> 8) & 0xff) as u16 + 255) / 2;
    let b = (((base >> 16) & 0xff) as u16 + 255) / 2;
    rgba8(r as u8, g as u8, b as u8, 255)
}

/// Accent (highlight edge) RGBA8 color for a Dataflow wire of the given [`DualValueType`].
#[inline]
pub const fn dual_value_type_accent_rgba(ty: DualValueType) -> u32 {
    lighten_rgba(dual_value_type_color_rgba(ty))
}

/// Choose border/badge color for a node's warning state (`None` when clean).
#[inline]
pub const fn warning_color_rgba(flags: NodeWarningFlags) -> Option<u32> {
    if flags.contains(NodeWarningFlags::QUARANTINED) {
        Some(WARN_QUARANTINED_RGBA)
    } else if flags.contains(NodeWarningFlags::CYCLE) {
        Some(WARN_CYCLE_RGBA)
    } else if flags.contains(NodeWarningFlags::TYPE_MISMATCH) {
        Some(WARN_TYPE_MISMATCH_RGBA)
    } else if flags.contains(NodeWarningFlags::MISSING_REF) {
        Some(WARN_MISSING_REF_RGBA)
    } else {
        None
    }
}

/// Short ASCII warning tag rendered on the card badge (`None` when clean).
#[inline]
pub const fn warning_badge_label(flags: NodeWarningFlags) -> Option<&'static str> {
    if flags.contains(NodeWarningFlags::QUARANTINED) {
        Some("!SCHEMA")
    } else if flags.contains(NodeWarningFlags::CYCLE) {
        Some("!CYCLE")
    } else if flags.contains(NodeWarningFlags::TYPE_MISMATCH) {
        Some("!TYPE")
    } else if flags.contains(NodeWarningFlags::MISSING_REF) {
        Some("!REF")
    } else {
        None
    }
}

/// Port descriptor for one spatial node (`FormulaOp` or `ShaderOp`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpPortLayout {
    /// Number of Dataflow / Shader input ports displayed on the left (`0..=4`).
    pub data_inputs: u8,
    /// Whether an Impulse input port is displayed on the top-left.
    pub has_impulse_in: bool,
    /// Whether a Dataflow / Shader output port is displayed on the right.
    pub has_data_out: bool,
    /// Whether an Impulse output port is displayed on the top-right.
    pub has_impulse_out: bool,
    /// Number of Impulse output ports on the right (`0..=2`; `If`/`Sequence` have 2).
    pub impulse_outputs: u8,
}

/// Determine visible input/output ports for a [`FormulaOp`].
#[inline]
pub const fn op_port_layout(op: FormulaOp) -> OpPortLayout {
    OpPortLayout {
        data_inputs: op_data_input_count(op),
        has_impulse_in: op_has_impulse_in(op),
        has_data_out: op_has_data_out(op),
        has_impulse_out: op_has_impulse_out(op),
        impulse_outputs: op_impulse_output_count(op),
    }
}

/// Determine visible input/output ports for a [`ShaderOp`] (s-1052).
#[inline]
pub const fn shader_op_port_layout(op: ShaderOp) -> OpPortLayout {
    OpPortLayout {
        data_inputs: op_shader_input_count(op),
        has_impulse_in: false,
        has_data_out: op_has_shader_data_out(op),
        has_impulse_out: false,
        impulse_outputs: 0,
    }
}
