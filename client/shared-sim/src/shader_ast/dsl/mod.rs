//! Declarative Shader text DSL lexer, parser, static typechecker, canonical formatter,
//! and built-in lilToon / PBS templates (s-1048).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Pure Rust (`#![forbid(unsafe_code)]`, zero external parser crates).
//! - Fail-closed parsing, static typechecking, resource budget checks, and 100% deterministic
//!   round-trip formatting (`parse_shader_dsl(&format_shader_dsl(&graph)) == Ok(graph)`).
//! - Provides validated built-in templates [`builtin_liltoon_dsl`] and [`builtin_pbs_dsl`].
//!
//! Non-guarantees:
//! - `SceneStore` bidirectional diff-apply or client text editor UI (see s-1051).
//! - WGSL code generation or async GPU PSO build (see s-1049).
//! - Preservation of comments, arbitrary whitespace, or custom expression grouping.

#![forbid(unsafe_code)]

mod builtin_templates;
mod error;
mod formatter;
mod lexer;
mod parse;
mod parser;
mod syntax;
mod typecheck;

#[cfg(test)]
mod error_tests;
#[cfg(test)]
mod tests;

pub use builtin_templates::{builtin_liltoon_dsl, builtin_pbs_dsl};
pub use error::{
    ShaderDslError, ShaderDslErrorKind, ShaderDslSpan, MAX_SHADER_DSL_BYTES,
    MAX_SHADER_DSL_EXPR_DEPTH,
};
pub use formatter::format_shader_dsl;
pub use parse::parse_shader_dsl;
pub(crate) use parser::is_reserved_identifier;
