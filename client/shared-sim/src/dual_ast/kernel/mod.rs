//! Deterministic sandboxed Dual-AST reactive logic & Formula kernel (S15 / s-910).
//!
//! Guarantees:
//! - Pure Rust, `#![forbid(unsafe_code)]`, zero network / GPU / I/O dependencies.
//! - Bounded execution budget per tick: shared [`MAX_LOGIC_OPS_PER_TICK`] across legacy `LogicGraph`
//!   and `FormulaGraph` Dataflow evaluation, [`MAX_IMPULSE_STEPS_PER_TICK`] for Formula Impulse
//!   propagation, and [`MAX_LOGIC_EFFECTS_PER_TICK`] for combined Ring 1 / Ring 2 outputs.
//! - Rebuilds [`super::ast::LogicGraph`] and compiles [`super::ast::FormulaGraph`] into a flat
//!   SoA IR (`CompiledFormulaProgram`) only when `SceneStore` structural logic mutates
//!   (`logic_mutation_rev` / `len`); steady 60Hz ticks perform zero heap allocations.
//! - Evaluates Formula graphs in two deterministic lanes (continuous Dataflow + discrete Impulse)
//!   with fail-closed type/NaN/quarantine checks and [`crate::scene_store::ComponentRole::Logic`]
//!   self-rewrite refusal.
//! - Emits type-separated Ring 1 discrete effects (rate-limited by
//!   [`MAX_RING1_WRITES_PER_SEC_PER_COMPONENT`]) and Ring 2 volatile continuous overrides; host
//!   applies effects authoritatively.
//! - Serializable runtime snapshot ([`DualAstRuntimeState`]) for 0-second host handover.
//!
//! Non-guarantees:
//! - Does not execute arbitrary bytecode or perform I/O; does not mutate `SceneStore` directly.

#![forbid(unsafe_code)]

mod effects;
mod emit;
mod engine;
mod engine_state;
mod formula_eval;
mod formula_impulse;
mod formula_ir;
mod formula_math;
mod formula_registry;

pub use effects::{
    DualAstRuntimeState, DualAstStepOutput, FormulaNodeRuntimeState, FormulaTriggerInputs,
    LogicEffect, NodeRuntimeState, Ring1DiscreteEffect, VolatileRing2Effect,
    MAX_DELAY_DURATION_SEC, MAX_IMPULSE_STEPS_PER_TICK, MAX_LOGIC_EFFECTS_PER_TICK,
    MAX_LOGIC_OPS_PER_TICK, MAX_PENDING_DELAYS_PER_NODE, MAX_PENDING_DELAYS_TOTAL,
    MAX_RING1_WRITES_PER_SEC_PER_COMPONENT, MAX_TRIGGER_ENTITIES_PER_TICK,
};
pub use engine::DualAstKernel;
pub use formula_eval::eval_formula_display_values;
