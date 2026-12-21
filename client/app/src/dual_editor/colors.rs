//! Type-based color palette, lane styling, warning colors, and port metadata for
//! 3D spatial `FormulaNode` cards and wires (s-913).
//!
//! Guarantees:
//! - Every [`FormulaValueType`] variant (7 types) and Impulse lane maps to a distinct,
//!   high-contrast RGBA8 color.
//! - Warning states (cycle quarantine, missing target/source ref, schema/enum quarantine)
//!   produce deterministic highlight border/badge colors.
//!
//! Non-guarantees:
//! - User-customizable color themes or colorblind palette switching.

#![forbid(unsafe_code)]

use alchemy_shared_sim::dual_ast::{FormulaOp, FormulaValueType};

/// Pack `[r, g, b, a]` bytes into little-endian RGBA8 `u32` (matches WGSL `unpack_rgba`).
#[inline]
pub const fn rgba8(r: u8, g: u8, b: u8, a: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16) | ((a as u32) << 24)
}

/// Wire and port lane classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WireLane {
    /// Continuous Dataflow value edge (solid ribbon).
    Dataflow,
    /// Discrete Impulse trigger/sink edge (accent dashed ribbon).
    Impulse,
    /// Separated `SetVar -> StateVar` Impulse feedback edge (accent dashed ribbon).
    Feedback,
}

/// Bitflags describing visual warning conditions on an extracted `FormulaNode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NodeWarningFlags(u8);

impl NodeWarningFlags {
    pub const NONE: Self = Self(0);
    /// Node is quarantined in `FormulaGraph::cycle_nodes` (pure Dataflow cycle).
    pub const CYCLE: Self = Self(1 << 0);
    /// Node references a non-existent or dead `ComponentId` / `EntityId`.
    pub const MISSING_REF: Self = Self(1 << 1);
    /// Node or its owning `FormulaRoot` was quarantined (schema mismatch, unknown enum, non-finite const).
    pub const QUARANTINED: Self = Self(1 << 2);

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

/// Warning colors by severity (Quarantined > Cycle > MissingRef).
pub const WARN_QUARANTINED_RGBA: u32 = rgba8(255, 56, 96, 255);
pub const WARN_CYCLE_RGBA: u32 = rgba8(255, 92, 51, 255);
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

/// Accent (highlight edge) RGBA8 color for a Dataflow wire of the given type.
#[inline]
pub const fn value_type_accent_rgba(ty: FormulaValueType) -> u32 {
    let base = value_type_color_rgba(ty);
    let r = ((base & 0xff) as u16 + 255) / 2;
    let g = (((base >> 8) & 0xff) as u16 + 255) / 2;
    let b = (((base >> 16) & 0xff) as u16 + 255) / 2;
    rgba8(r as u8, g as u8, b as u8, 255)
}

/// Choose border/badge color for a node's warning state (`None` when clean).
#[inline]
pub const fn warning_color_rgba(flags: NodeWarningFlags) -> Option<u32> {
    if flags.contains(NodeWarningFlags::QUARANTINED) {
        Some(WARN_QUARANTINED_RGBA)
    } else if flags.contains(NodeWarningFlags::CYCLE) {
        Some(WARN_CYCLE_RGBA)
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
    } else if flags.contains(NodeWarningFlags::MISSING_REF) {
        Some("!REF")
    } else {
        None
    }
}

/// Port descriptor for one [`FormulaOp`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpPortLayout {
    /// Number of Dataflow input ports displayed on the left (`0..=3` for `in_a..=in_c`).
    pub data_inputs: u8,
    /// Whether an Impulse input port is displayed on the top-left.
    pub has_impulse_in: bool,
    /// Whether a Dataflow output port is displayed on the right.
    pub has_data_out: bool,
    /// Whether an Impulse output port is displayed on the top-right.
    pub has_impulse_out: bool,
}

/// Determine visible input/output ports for a [`FormulaOp`].
#[inline]
pub const fn op_port_layout(op: FormulaOp) -> OpPortLayout {
    match op {
        FormulaOp::Const | FormulaOp::ReadComponentField => OpPortLayout {
            data_inputs: 0,
            has_impulse_in: false,
            has_data_out: true,
            has_impulse_out: false,
        },
        FormulaOp::StateVar => OpPortLayout {
            data_inputs: 0,
            has_impulse_in: true,
            has_data_out: true,
            has_impulse_out: false,
        },
        FormulaOp::Neg | FormulaOp::Not | FormulaOp::ExtractChannel => OpPortLayout {
            data_inputs: 1,
            has_impulse_in: false,
            has_data_out: true,
            has_impulse_out: false,
        },
        FormulaOp::Add
        | FormulaOp::Sub
        | FormulaOp::Mul
        | FormulaOp::Div
        | FormulaOp::Eq
        | FormulaOp::Ne
        | FormulaOp::Lt
        | FormulaOp::Le
        | FormulaOp::Gt
        | FormulaOp::Ge
        | FormulaOp::And
        | FormulaOp::Or => OpPortLayout {
            data_inputs: 2,
            has_impulse_in: false,
            has_data_out: true,
            has_impulse_out: false,
        },
        FormulaOp::Lerp
        | FormulaOp::Clamp
        | FormulaOp::Select
        | FormulaOp::MakeVec3
        | FormulaOp::MakeQuat => OpPortLayout {
            data_inputs: 3,
            has_impulse_in: false,
            has_data_out: true,
            has_impulse_out: false,
        },
        FormulaOp::OnButtonPress
        | FormulaOp::OnTimer
        | FormulaOp::OnGrabStart
        | FormulaOp::OnGrabEnd
        | FormulaOp::OnPulse => OpPortLayout {
            data_inputs: 0,
            has_impulse_in: false,
            has_data_out: false,
            has_impulse_out: true,
        },
        FormulaOp::SetVar | FormulaOp::SetField | FormulaOp::SetNodeActive => OpPortLayout {
            data_inputs: 1,
            has_impulse_in: true,
            has_data_out: false,
            has_impulse_out: true,
        },
        FormulaOp::DriveField => OpPortLayout {
            data_inputs: 1,
            has_impulse_in: false,
            has_data_out: false,
            has_impulse_out: false,
        },
        FormulaOp::DriveTransformDelta => OpPortLayout {
            data_inputs: 2,
            has_impulse_in: false,
            has_data_out: false,
            has_impulse_out: false,
        },
    }
}
