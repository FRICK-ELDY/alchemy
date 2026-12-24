//! 16-byte aligned WGSL uniform layout builder for Dual-AST shader parameters (s-1049).
//!
//! Guarantees:
//! - Deterministic `ShaderUniformLayout` derived from name-sorted [`ShaderParamSchema`].
//! - Every `vec4<f32>` (`Color` / `Vec4`) field is 16-byte aligned; every `f32` (`Float`) field
//!   is 4-byte aligned; explicit `_pad_*` padding ensures WGSL `var<uniform>` offsets match
//!   CPU byte offsets verbatim (`total_size >= 16`, `total_size % 16 == 0`).
//! - Non-finite defaults fail closed to `0.0` in [`ShaderUniformLayout::pack_default_bytes`].
//!
//! Non-guarantees:
//! - GPU uniform buffer / bind group uploads (see `client/app/src/scene/gpu/dual_ast_pipeline.rs`).

#![forbid(unsafe_code)]

use std::fmt::Write;

use super::super::dynamic_params::{pack_dual_ast_uniform_bytes, MaterialDynamicParams};
use super::super::schema::ShaderParamSchema;
use super::super::types::ShaderValueType;

/// One 16-byte-layout-verified field inside `struct DualAstParams` (s-1049).
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderUniformField {
    /// Canonical parameter identifier from [`ShaderParamSchema`].
    pub name: String,
    /// WGSL struct member name (`p_<name>`, guaranteed free of WGSL keyword collisions).
    pub wgsl_member: String,
    /// Parameter value type (`Float`, `Color`, or `Vec4`).
    pub value_type: ShaderValueType,
    /// Byte offset from the start of `DualAstParams` (4-byte aligned for `Float`, 16-byte for `Color`/`Vec4`).
    pub byte_offset: u32,
    /// Field byte size (`4` for `Float`, `16` for `Color`/`Vec4`).
    pub byte_size: u32,
    /// Sanitized default value (`Float` uses `[0]`, `Color`/`Vec4` use `[0..4]`).
    pub default_value: [f32; 4],
}

/// Deterministic 16-byte aligned GPU uniform buffer layout for a Dual-AST shader (s-1049).
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderUniformLayout {
    /// Fields ordered canonically by parameter name ascending.
    pub fields: Vec<ShaderUniformField>,
    /// Total uniform struct size in bytes (`>= 16`, always a multiple of 16).
    pub total_size: u32,
}

impl ShaderUniformLayout {
    /// Build a 16-byte-aligned uniform layout from a validated [`ShaderParamSchema`].
    #[must_use]
    pub fn from_schema(schema: &ShaderParamSchema) -> Self {
        let mut fields = Vec::with_capacity(schema.params.len());
        let mut offset: u32 = 0;

        for param in &schema.params {
            let (align, size) = match param.value_type {
                ShaderValueType::Float => (4u32, 4u32),
                ShaderValueType::Color | ShaderValueType::Vec4 => (16u32, 16u32),
                // Schema only admits Float / Color / Vec4; fail closed to 16B slot if ever violated.
                _ => (16u32, 16u32),
            };
            offset = align_up(offset, align);
            let default_value = [
                finite_or_zero(param.default_value[0]),
                finite_or_zero(param.default_value[1]),
                finite_or_zero(param.default_value[2]),
                finite_or_zero(param.default_value[3]),
            ];
            fields.push(ShaderUniformField {
                name: param.name.clone(),
                wgsl_member: format!("p_{}", param.name),
                value_type: param.value_type,
                byte_offset: offset,
                byte_size: size,
                default_value,
            });
            offset += size;
        }

        let total_size = if offset == 0 {
            16
        } else {
            align_up(offset, 16)
        };
        Self { fields, total_size }
    }

    /// Look up a uniform field by canonical parameter name.
    #[must_use]
    pub fn find_field(&self, name: &str) -> Option<&ShaderUniformField> {
        self.fields
            .binary_search_by(|f| f.name.as_str().cmp(name))
            .ok()
            .map(|idx| &self.fields[idx])
    }

    /// Pack all parameter default values into a little-endian GPU uniform byte buffer of
    /// length [`Self::total_size`].
    #[must_use]
    pub fn pack_default_bytes(&self) -> Vec<u8> {
        let mut buf = vec![0u8; self.total_size as usize];
        for field in &self.fields {
            let start = field.byte_offset as usize;
            match field.value_type {
                ShaderValueType::Float => {
                    let bytes = finite_or_zero(field.default_value[0]).to_le_bytes();
                    buf[start..start + 4].copy_from_slice(&bytes);
                }
                ShaderValueType::Color | ShaderValueType::Vec4 => {
                    for (lane, &val) in field.default_value.iter().enumerate() {
                        let bytes = finite_or_zero(val).to_le_bytes();
                        let dst = start + lane * 4;
                        buf[dst..dst + 4].copy_from_slice(&bytes);
                    }
                }
                _ => {}
            }
        }
        buf
    }

    /// Pack parameter values into a little-endian GPU uniform byte buffer of length
    /// [`Self::total_size`], applying matching finite entries from `overrides` and falling
    /// back to defaults for missing/mismatched keys (unknown keys ignored fail-closed · s-1050).
    #[must_use]
    pub fn pack_with_overrides(&self, overrides: &MaterialDynamicParams) -> Vec<u8> {
        pack_dual_ast_uniform_bytes(self, overrides)
    }

    /// Emit the WGSL `struct DualAstParams { ... }` declaration with explicit 4-byte padding
    /// members so WGSL uniform offsets match [`Self::fields`] byte-for-byte.
    pub(crate) fn write_wgsl_struct(&self, out: &mut String) {
        out.push_str("struct DualAstParams {\n");
        if self.fields.is_empty() {
            out.push_str("    _reserved: vec4<f32>,\n}\n\n");
            return;
        }
        let mut cursor: u32 = 0;
        let mut pad_idx: u32 = 0;
        for field in &self.fields {
            while cursor < field.byte_offset {
                let _ = writeln!(out, "    _pad_{pad_idx}: f32,");
                cursor += 4;
                pad_idx += 1;
            }
            let wgsl_ty = match field.value_type {
                ShaderValueType::Float => "f32",
                ShaderValueType::Color | ShaderValueType::Vec4 => "vec4<f32>",
                _ => "vec4<f32>",
            };
            let _ = writeln!(out, "    {}: {wgsl_ty},", field.wgsl_member);
            cursor += field.byte_size;
        }
        while cursor < self.total_size {
            let _ = writeln!(out, "    _pad_{pad_idx}: f32,");
            cursor += 4;
            pad_idx += 1;
        }
        out.push_str("}\n\n");
    }
}

#[inline]
const fn align_up(offset: u32, align: u32) -> u32 {
    let rem = offset % align;
    if rem == 0 {
        offset
    } else {
        offset + (align - rem)
    }
}

#[inline]
fn finite_or_zero(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}
