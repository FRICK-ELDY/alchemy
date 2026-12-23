//! Declarative Formula text DSL lexer, parser, typechecker, and canonical formatter (s-911).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Pure Rust (`#![forbid(unsafe_code)]`, zero external parser crates).
//! - Fail-closed parsing, static typechecking, and deterministic canonical formatting
//!   (`parse_formula_dsl(&format_formula_dsl(&ast)) == Ok(ast)`).
//!
//! Non-guarantees:
//! - `SceneStore` diff-apply (see s-912), WGSL shaders, loops/custom functions, or comment preservation.

#![forbid(unsafe_code)]

mod error;
mod fields;
mod formatter;
mod formatter_impulse;
mod lexer;
mod parse;
mod parser;
mod syntax;
mod typecheck;

pub use error::{
    FormulaDslError, FormulaDslErrorKind, FormulaDslSpan, MAX_FORMULA_DSL_BLOCK_DEPTH,
    MAX_FORMULA_DSL_EXPR_DEPTH,
};
pub use formatter::format_formula_dsl;
pub use parse::parse_formula_dsl;
pub(crate) use parser::is_reserved_identifier;
