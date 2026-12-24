//! Recursive-descent parser for Shader text DSL with expression depth guard (s-1048).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Deterministic grammar covering `param`, `tex`, `let`, and `surface { ... }` items.
//!
//! Non-guarantees:
//! - Static typechecking, cycle checking, or budget enforcement (see [`super::typecheck`]).

#![forbid(unsafe_code)]

mod core;
mod expr;
mod items;

use core::{normalize_f32, Parser};

pub(crate) use core::is_reserved_identifier;
pub(super) use core::parse_program;
