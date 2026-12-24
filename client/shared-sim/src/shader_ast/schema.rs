//! Deterministic normalized parameter metadata table (`ShaderParamSchema` · s-1047).
//!
//! Guarantees:
//! - Extracts all exposed `ParamFloat` / `ParamColor` / `ParamVec4` and `ParamTexture` nodes
//!   from a `ShaderRoot` graph into a canonically sorted [`ShaderParamSchema`].
//! - Ordering depends solely on parameter identifier (`name` ascending), guaranteeing identical
//!   schema output regardless of child Slot insertion order or `ComponentId` allocation.
//! - Rejects empty / non-identifier names, duplicate names (across both value and texture params),
//!   and budget violations (`MAX_SHADER_PARAMS` / `MAX_SHADER_TEX_SLOTS`) fail-closed.
//!
//! Non-guarantees:
//! - GPU 16-byte uniform buffer byte-offset packing (see s-1049 `wgsl_emit`).
//! - Material-side per-instance dynamic parameter overrides (see s-1050).

#![forbid(unsafe_code)]

use std::collections::BTreeSet;

use crate::scene_store::ComponentId;

use super::budget::{
    ShaderValidationError, MAX_SHADER_NAME_BYTES, MAX_SHADER_PARAMS, MAX_SHADER_TEX_SLOTS,
};
use super::graph::ShaderGraphNode;
use super::types::{ShaderOp, ShaderValueType};

/// One normalized non-texture material parameter declared by a `ShaderRoot` graph.
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderParamDecl {
    /// Canonical identifier read from the child Slot's `NODE_NAME`.
    pub name: String,
    /// Declaring `ShaderNode` `ComponentId`.
    pub node_id: ComponentId,
    /// Declared value type (`Float`, `Color`, or `Vec4`).
    pub value_type: ShaderValueType,
    /// Default value (`Float` uses `[0]`, `Color` / `Vec4` use `[0..4]`).
    pub default_value: [f32; 4],
    /// UI range hint `[min, max, step, flags]`.
    pub range: [f32; 4],
}

/// One normalized 2D texture parameter slot declared by a `ShaderRoot` graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderTextureDecl {
    /// Canonical identifier read from the child Slot's `NODE_NAME`.
    pub name: String,
    /// Declaring `ShaderNode` `ComponentId`.
    pub node_id: ComponentId,
    /// Deterministic 0-based texture binding slot (`0..MAX_SHADER_TEX_SLOTS`).
    pub tex_slot: u32,
    /// Optional default `Texture2D` `ComponentId` (`0` = unset).
    pub default_texture_ref: ComponentId,
}

/// Deterministic normalized metadata table of all parameters exposed by one `ShaderRoot`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShaderParamSchema {
    /// Value parameters sorted lexicographically by `name` ascending.
    pub params: Vec<ShaderParamDecl>,
    /// Texture parameters sorted lexicographically by `name` ascending, with dense `tex_slot`.
    pub textures: Vec<ShaderTextureDecl>,
}

impl ShaderParamSchema {
    /// True when the schema declares no value parameters and no texture slots.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.params.is_empty() && self.textures.is_empty()
    }

    /// Look up a value parameter declaration by canonical identifier.
    pub fn find_param(&self, name: &str) -> Option<&ShaderParamDecl> {
        self.params
            .binary_search_by(|p| p.name.as_str().cmp(name))
            .ok()
            .map(|idx| &self.params[idx])
    }

    /// Look up a texture parameter declaration by canonical identifier.
    pub fn find_texture(&self, name: &str) -> Option<&ShaderTextureDecl> {
        self.textures
            .binary_search_by(|t| t.name.as_str().cmp(name))
            .ok()
            .map(|idx| &self.textures[idx])
    }
}

/// Validate a shader parameter / node identifier (`[A-Za-z_][A-Za-z0-9_]*`, `1..=64` bytes).
pub fn is_valid_shader_ident(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_SHADER_NAME_BYTES {
        return false;
    }
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Build a canonical [`ShaderParamSchema`] from extracted `ShaderGraphNode`s (fail-closed).
pub(crate) fn build_param_schema(
    nodes: &[ShaderGraphNode],
    errors: &mut Vec<ShaderValidationError>,
) -> ShaderParamSchema {
    let mut params: Vec<ShaderParamDecl> = Vec::new();
    let mut textures: Vec<ShaderTextureDecl> = Vec::new();
    let mut seen_names: BTreeSet<String> = BTreeSet::new();

    for node in nodes {
        if !node.enabled {
            continue;
        }
        if node.op.is_value_param() {
            if !is_valid_shader_ident(&node.name) {
                errors.push(ShaderValidationError::InvalidParamName {
                    node_id: node.component_id,
                    name: node.name.clone(),
                });
                continue;
            }
            if !seen_names.insert(node.name.clone()) {
                errors.push(ShaderValidationError::DuplicateParamName {
                    node_id: node.component_id,
                    name: node.name.clone(),
                });
                continue;
            }
            let expected_vt = match node.op {
                ShaderOp::ParamFloat => ShaderValueType::Float,
                ShaderOp::ParamColor => ShaderValueType::Color,
                ShaderOp::ParamVec4 => ShaderValueType::Vec4,
                _ => continue,
            };
            if node.value_type != expected_vt {
                // Output type mismatch is also reported by `validate_node_types`.
                continue;
            }
            params.push(ShaderParamDecl {
                name: node.name.clone(),
                node_id: node.component_id,
                value_type: node.value_type,
                default_value: node.const_f32x4,
                range: node.param_range,
            });
        } else if node.op.is_texture_param() {
            if !is_valid_shader_ident(&node.name) {
                errors.push(ShaderValidationError::InvalidParamName {
                    node_id: node.component_id,
                    name: node.name.clone(),
                });
                continue;
            }
            if !seen_names.insert(node.name.clone()) {
                errors.push(ShaderValidationError::DuplicateParamName {
                    node_id: node.component_id,
                    name: node.name.clone(),
                });
                continue;
            }
            if node.value_type != ShaderValueType::Texture2D {
                continue;
            }
            textures.push(ShaderTextureDecl {
                name: node.name.clone(),
                node_id: node.component_id,
                tex_slot: 0,
                default_texture_ref: node.texture_ref,
            });
        }
    }

    params.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    textures.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    for (slot, tex) in textures.iter_mut().enumerate() {
        tex.tex_slot = slot as u32;
    }

    if params.len() > MAX_SHADER_PARAMS {
        errors.push(ShaderValidationError::ParamBudgetExceeded {
            count: params.len(),
            max: MAX_SHADER_PARAMS,
        });
    }
    if textures.len() > MAX_SHADER_TEX_SLOTS {
        errors.push(ShaderValidationError::TexSlotBudgetExceeded {
            count: textures.len(),
            max: MAX_SHADER_TEX_SLOTS,
        });
    }

    ShaderParamSchema { params, textures }
}
