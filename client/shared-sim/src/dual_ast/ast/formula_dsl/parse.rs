//! Top-level entry point [`parse_formula_dsl`] combining lexer, parser, and typechecker (s-911).
//!
//! Guarantees:
//! - Fails closed on the first lexical, syntactic, type, cycle, or DoS-budget violation.
//!
//! Non-guarantees:
//! - `SceneStore` diff-apply (see s-912) or partial error recovery.

#![forbid(unsafe_code)]

use super::super::formula_graph::FormulaGraph;
use super::error::FormulaDslError;
use super::{lexer, parser, typecheck};

/// Parse and statically typecheck declarative Formula text DSL into a canonical [`FormulaGraph`].
///
/// # Errors
///
/// Returns a structured [`FormulaDslError`] (with 1-based `line:col` span) fail-closed on byte-limit
/// overflow, forbidden control characters, syntax errors, nesting depth overflow, unknown types or
/// fields, type mismatches, undefined/duplicate symbols, Dataflow dependency cycles, or node-budget
/// overflow.
pub fn parse_formula_dsl(text: &str) -> Result<FormulaGraph, FormulaDslError> {
    let tokens = lexer::tokenize(text)?;
    let parsed = parser::parse_program(&tokens)?;
    typecheck::lower_program(&parsed)
}
