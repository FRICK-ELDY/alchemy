//! `ShaderRoot` asset component specification (`Assets / Shaders`, s-1041).
//!
//! Guarantees:
//! - Declares [`SHADER_ROOT_COMPONENT_SPEC`] (`ComponentKind::ShaderRoot = 36`,
//!   `ComponentRole::Shader = 11`, band `3600..=3699`: `Mode`, `Unpacked`, `SchemaVer`).
//! - `arena_summary_bit = None` so `ShaderRoot` never interferes with draw, physics, or Grab.
//! - Rejects unknown `SHADER_ROOT_MODE` and `SHADER_ROOT_SCHEMA_VERSION` fail-closed at wire
//!   validation.
//!
//! Non-guarantees:
//! - `ShaderNode` child slots, Shader IR, WGSL codegen, or async PSO build (s-1047..s-1049).
//! - 3D spatial Unpack rendering (s-1052).

use alchemy_protocol::{edit_field_id, shader_mode};

use super::super::super::super::PropValue;
use super::super::super::catalog::ComponentKind;
use super::super::super::roles::ComponentRole;
use super::super::super::spec::{
    decode_bool_prop, decode_u32_prop, encode_bool_prop, encode_u32_prop, validate_any_bool,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};

/// Current supported `ShaderRoot` schema version (v1 · s-1041).
pub const SHADER_ROOT_SCHEMA_VERSION_V1: u32 = 1;

/// Default wire value for [`edit_field_id::SHADER_ROOT_MODE`] (`PBS`).
pub const SHADER_ROOT_DEFAULT_MODE: u32 = shader_mode::PBS;

/// Inspector labels for [`edit_field_id::SHADER_ROOT_MODE`].
pub static SHADER_ROOT_MODE_LABELS: &[&str] = &["PBS", "lilToon", "DualAST"];

/// Pipeline routing mode of a [`ComponentKind::ShaderRoot`] asset (s-1041).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShaderMode {
    /// Standard Cook-Torrance PBS pipeline.
    #[default]
    Pbs = shader_mode::PBS,
    /// Standard Toon (lilToon core) pipeline.
    LilToon = shader_mode::LIL_TOON,
    /// Dual-AST custom shader graph (routes to safe fallback until s-1049 PSO build).
    DualAst = shader_mode::DUAL_AST,
}

impl ShaderMode {
    /// Parse from wire `u32` discriminant (unknown values fail closed to `None`).
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            shader_mode::PBS => Some(Self::Pbs),
            shader_mode::LIL_TOON => Some(Self::LilToon),
            shader_mode::DUAL_AST => Some(Self::DualAst),
            _ => None,
        }
    }

    /// Convert to wire `u32` discriminant.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

fn validate_shader_mode(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(raw) if shader_mode::is_valid(*raw))
}

fn validate_shader_schema_version(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(ver) if *ver == SHADER_ROOT_SCHEMA_VERSION_V1)
}

/// Sparse field specifications for [`ComponentKind::ShaderRoot`] (`3600..=3602`).
pub static SHADER_ROOT_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::SHADER_ROOT_MODE,
        label: "Mode",
        kind: FieldValueKind::U32Enum {
            labels: SHADER_ROOT_MODE_LABELS,
        },
        default_value: || PropValue::U32(SHADER_ROOT_DEFAULT_MODE),
        validate: validate_shader_mode,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SHADER_ROOT_UNPACKED,
        label: "Unpacked",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(false),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
        label: "Schema Ver",
        kind: FieldValueKind::U32Range {
            min: SHADER_ROOT_SCHEMA_VERSION_V1,
            max: SHADER_ROOT_SCHEMA_VERSION_V1,
        },
        default_value: || PropValue::U32(SHADER_ROOT_SCHEMA_VERSION_V1),
        validate: validate_shader_schema_version,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::ShaderRoot`].
pub static SHADER_ROOT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::ShaderRoot,
    title: "ShaderRoot",
    role: ComponentRole::Shader,
    category: ComponentCategory::Assets,
    category_path: &["Assets", "Shaders"],
    arena_summary_bit: None,
    fields: SHADER_ROOT_FIELD_SPECS,
};
