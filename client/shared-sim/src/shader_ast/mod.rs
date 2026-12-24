//! Pure-Rust typed Shader IR, deterministic DAG extraction, cycle quarantine,
//! resource budget validation, normalized `ShaderParamSchema` (s-1047), and
//! declarative Shader text DSL parser/typechecker/formatter + lilToon/PBS templates (s-1048).
//!
//! Guarantees:
//! - `#![forbid(unsafe_code)]`, zero external parser/runtime crates.
//! - Deterministic `ShaderGraph` extraction from `ShaderRoot` + direct child `ShaderNode` Slots
//!   (`1 node = 1 child Slot`, reusing existing `NODE_NAME`).
//! - Kahn topological sort with explicit cycle quarantine, static port type checking,
//!   hard resource ceilings (`MAX_SHADER_NODES` / `MAX_SHADER_PARAMS` / `MAX_SHADER_TEX_SLOTS` /
//!   `MAX_SHADER_SAMPLES`), and canonical name-sorted [`ShaderParamSchema`].
//! - Declarative Shader text DSL (`param` / `tex` / `let` / `surface { ... }`) with fail-closed
//!   1-based `(line, col)` diagnostics, 100% deterministic round-trip formatting
//!   (`parse_shader_dsl(&format_shader_dsl(&graph)) == Ok(graph)`), and validated built-in
//!   lilToon / PBS templates.
//!
//! Non-guarantees:
//! - WGSL code generation or async GPU PSO build (see s-1049).
//! - `SceneStore` bidirectional diff-apply or client text editor UI (see s-1051).
//! - 3D spatial node editor rendering / wiring UI (see s-1052).

#![forbid(unsafe_code)]

mod budget;
pub mod dsl;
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
pub use dsl::{
    builtin_liltoon_dsl, builtin_pbs_dsl, format_shader_dsl, parse_shader_dsl, ShaderDslError,
    ShaderDslErrorKind, ShaderDslSpan, MAX_SHADER_DSL_BYTES, MAX_SHADER_DSL_EXPR_DEPTH,
};
pub use graph::{extract_all_shader_graphs, ShaderGraph, ShaderGraphNode, ShaderGraphRoot};
pub use schema::{is_valid_shader_ident, ShaderParamDecl, ShaderParamSchema, ShaderTextureDecl};
pub use types::{ShaderOp, ShaderValueType, SHADER_NODE_CONST_MAX, SHADER_NODE_CONST_MIN};
