//! Deterministic sandboxed Dual-AST reactive logic kernel (S15).
//!
//! Guarantees:
//! - Pure Rust, `#![forbid(unsafe_code)]`, zero network / GPU / I/O dependencies.
//! - Bounded execution budget per tick ([`MAX_LOGIC_OPS_PER_TICK`], [`MAX_LOGIC_EFFECTS_PER_TICK`]).
//! - Rebuilds [`super::ast::LogicGraph`] only when `SceneStore` mutates (`max_lamport` / `len` / `component_count`);
//!   steady ticks reuse `effects_scratch` with zero heap allocations when idle.
//! - Emits pure [`LogicEffect`] outputs so Ring 1 (`SceneStore`) and Ring 2 (`SimArena`/`PhysicsWorld`)
//!   boundaries stay strictly separated; host applies effects authoritatively.
//! - Serializable runtime snapshot ([`DualAstRuntimeState`]) for future 0-second host handover.

#![forbid(unsafe_code)]

mod effects;
mod emit;
mod engine;

pub use effects::{
    DualAstRuntimeState, DualAstStepOutput, LogicEffect, NodeRuntimeState, Ring1DiscreteEffect,
    VolatileRing2Effect, MAX_LOGIC_EFFECTS_PER_TICK, MAX_LOGIC_OPS_PER_TICK,
    MAX_RING1_WRITES_PER_SEC_PER_COMPONENT,
};
pub use engine::DualAstKernel;
