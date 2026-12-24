//! Top-level entry point [`parse_shader_dsl`] combining lexer, parser, and typechecker (s-1048).
//!
//! Guarantees:
//! - Fails closed on the first lexical, syntactic, type, cycle, or resource-budget violation.
//! - Guarantees the returned [`ShaderGraph`] satisfies `graph.is_valid()`.
//!
//! Non-guarantees:
//! - `SceneStore` diff-apply (see s-1051) or WGSL code generation (see s-1049).

#![forbid(unsafe_code)]

use super::super::graph::ShaderGraph;
use super::error::ShaderDslError;
use super::{lexer, parser, typecheck};

/// Parse and statically typecheck declarative Shader text DSL into a canonical [`ShaderGraph`].
///
/// # Errors
///
/// Returns a structured [`ShaderDslError`] (with 1-based `line:col` span) fail-closed on
/// input byte-limit overflow, forbidden control characters, syntax errors, nesting depth
/// overflow, unknown types/functions, type mismatches, undefined/duplicate symbols,
/// dependency cycles, or node/param/texture/sample budget overflow.
pub fn parse_shader_dsl(text: &str) -> Result<ShaderGraph, ShaderDslError> {
    let tokens = lexer::tokenize(text)?;
    let parsed = parser::parse_program(&tokens)?;
    typecheck::lower_program(&parsed)
}
