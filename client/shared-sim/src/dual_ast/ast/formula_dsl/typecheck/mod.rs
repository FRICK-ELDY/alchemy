//! Static typechecker, Dataflow cycle detector, and canonical `FormulaGraph` lowerer (s-911).
//!
//! Guarantees:
//! - Non-leaf wiring module only (declarations/drive in [`lower`], Impulse blocks in [`impulse`],
//!   expressions in [`expr`], canonical ordering & ID assignment in [`canonical`]).
//!
//! Non-guarantees:
//! - `SceneStore` diff-apply (see s-912) or live component existence checks (see s-910).

#![forbid(unsafe_code)]

mod builtins;
mod canonical;
mod expr;
mod impulse;
mod lower;

pub(super) use lower::lower_program;
