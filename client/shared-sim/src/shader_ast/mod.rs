//! Pure-Rust typed Shader IR, deterministic DAG extraction, cycle quarantine,
//! resource budget validation, normalized `ShaderParamSchema` (s-1047),
//! declarative Shader text DSL parser/typechecker/formatter + lilToon/PBS templates (s-1048),
//! and deterministic WGSL codegen + 16-byte uniform layout packer (s-1049).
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
//! - Pure-Rust WGSL codegen (`wgsl_emit::emit_wgsl`) producing deterministic `vs_main`/`fs_main`,
//!   16-byte aligned `@group(1)` [`ShaderUniformLayout`] with explicit padding, NaN/Inf-safe
//!   math helpers, and uniform-control-flow texture sampling placed before `discard`.
//! - Bidirectional Shader text DSL ⇄ `ShaderRoot` child-Slot AST Diff Apply planner (`diff`,
//!   s-1051) preserving existing node `EntityId`/`ComponentId`/3D transforms via Phase A
//!   `EditSpawnPrefab` + Phase B S13 `apply_batch` (`<= MAX_EDIT_BATCH_OPS`, fail-closed).
//!
//! Non-guarantees:
//! - Async GPU PSO build / caching (see `client/app/src/material/async_pso.rs`).
//! - Client Spatial Lens text editor UI (see `client/app/src/spatial_lens/shader_text/`).
//! - 3D spatial node editor rendering / wiring UI (see s-1052).

#![forbid(unsafe_code)]

mod budget;
pub mod connect;
pub mod diff;
pub mod dsl;
mod dynamic_params;
mod graph;
mod schema;
mod typecheck;
mod types;
pub mod wgsl_emit;

#[cfg(test)]
mod budget_schema_tests;
#[cfg(test)]
mod dynamic_params_tests;
#[cfg(test)]
mod tests;

pub use budget::{
    ShaderValidationError, MAX_SHADER_NAME_BYTES, MAX_SHADER_NODES, MAX_SHADER_PARAMS,
    MAX_SHADER_SAMPLES, MAX_SHADER_TEX_SLOTS,
};
pub use connect::{
    can_bind_shader_external_ref, can_connect_shader_port, can_disconnect_shader_port,
    default_shader_const_f32x4, infer_shader_input_value_type, op_has_shader_data_out,
    op_shader_input_count, plan_shader_pull_input_const, plan_shader_texture_ref_spawn,
    shader_input_field_id, would_create_shader_cycle, ShaderConnectPlan, ShaderConnectReject,
    ShaderExternalRef, ShaderExternalRefPlan, ShaderExternalRefReject, ShaderInputPort,
    ShaderOutputPort, ShaderPullSpawnPlan, ShaderPullSpawnReject, ShaderTextureRefSpawnSpec,
};
pub use diff::{
    extract_shader_root_graph, format_shader_root_dsl, plan_shader_create_new_root,
    plan_shader_diff_for_existing_root, plan_shader_text_diff, ShaderDiffError, ShaderDiffPlan,
};
pub use dsl::{
    builtin_liltoon_dsl, builtin_pbs_dsl, format_shader_dsl, parse_shader_dsl, ShaderDslError,
    ShaderDslErrorKind, ShaderDslSpan, MAX_SHADER_DSL_BYTES, MAX_SHADER_DSL_EXPR_DEPTH,
};
pub use dynamic_params::{
    pack_dual_ast_uniform_bytes, resolve_dual_ast_texture_refs, resolve_effective_param_value,
    resolve_effective_texture_ref, DynamicParamValue, DynamicParamsError, MaterialDynamicParams,
};
pub use graph::{extract_all_shader_graphs, ShaderGraph, ShaderGraphNode, ShaderGraphRoot};
pub use schema::{is_valid_shader_ident, ShaderParamDecl, ShaderParamSchema, ShaderTextureDecl};
pub use types::{ShaderOp, ShaderValueType, SHADER_NODE_CONST_MAX, SHADER_NODE_CONST_MIN};
pub use wgsl_emit::{
    emit_wgsl, EmittedWgsl, ShaderUniformField, ShaderUniformLayout, WgslEmitError,
};
