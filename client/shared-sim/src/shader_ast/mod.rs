//! Pure-Rust typed Shader IR, deterministic DAG extraction, cycle quarantine,
//! resource budget validation, and normalized `ShaderParamSchema` (s-1047).
//!
//! Guarantees:
//! - `#![forbid(unsafe_code)]`, zero external parser/runtime crates.
//! - Deterministic `ShaderGraph` extraction from `ShaderRoot` + direct child `ShaderNode` Slots
//!   (`1 node = 1 child Slot`, reusing existing `NODE_NAME`).
//! - Kahn topological sort with explicit cycle quarantine, static port type checking,
//!   hard resource ceilings (`MAX_SHADER_NODES` / `MAX_SHADER_PARAMS` / `MAX_SHADER_TEX_SLOTS` /
//!   `MAX_SHADER_SAMPLES`), and canonical name-sorted [`ShaderParamSchema`].
//!
//! Non-guarantees:
//! - Declarative Shader text DSL parser/formatter (see s-1048).
//! - WGSL code generation or async GPU PSO build (see s-1049).
//! - 3D spatial node editor rendering / wiring UI (see s-1052).

#![forbid(unsafe_code)]

mod budget;
mod graph;
mod schema;
mod typecheck;
mod types;

#[cfg(test)]
mod budget_schema_tests;
#[cfg(test)]
mod tests;

pub use budget::{
    ShaderValidationError, MAX_SHADER_NAME_BYTES, MAX_SHADER_NODES, MAX_SHADER_PARAMS,
    MAX_SHADER_SAMPLES, MAX_SHADER_TEX_SLOTS,
};
pub use graph::{extract_all_shader_graphs, ShaderGraph, ShaderGraphNode, ShaderGraphRoot};
pub use schema::{is_valid_shader_ident, ShaderParamDecl, ShaderParamSchema, ShaderTextureDecl};
pub use types::{ShaderOp, ShaderValueType, SHADER_NODE_CONST_MAX, SHADER_NODE_CONST_MIN};
