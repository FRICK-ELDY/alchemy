//! Static typechecking, cycle rejection, budget enforcement, and canonical lowering
//! for Shader text DSL (s-1048).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Rejects type mismatches, undefined/duplicate symbols, cycles, and resource budget overflows
//!   fail-closed with 1-based source spans.
//!
//! Non-guarantees:
//! - WGSL code generation (see s-1049) or `SceneStore` diff-apply (see s-1051).

#![forbid(unsafe_code)]

mod blocks;
mod builtins;
mod canonical;
mod expr;
mod lower;

pub(super) use lower::lower_program;
