//! Recursive-descent parser with strict expression nesting depth guard for Formula DSL (s-911).
//!
//! Guarantees:
//! - Non-leaf wiring module only (declarations/drive in [`items`], `on` blocks in [`impulse`],
//!   expressions in [`expr`]).
//! - Enforces [`MAX_FORMULA_DSL_EXPR_DEPTH`] on all recursive expression paths.
//!
//! Non-guarantees:
//! - Typechecking or cycle detection (see [`super::typecheck`]).

#![forbid(unsafe_code)]

mod expr;
mod impulse;
mod items;

pub(crate) use items::is_reserved_identifier;
pub(super) use items::parse_program;
