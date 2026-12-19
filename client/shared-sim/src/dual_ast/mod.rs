//! Sandboxed deterministic Dual-AST reactive logic kernel (S15).

#![forbid(unsafe_code)]

pub mod ast;
pub mod kernel;

pub use ast::{
    parse_dsl_text, DslParseError, LogicCompareOp, LogicGraph, LogicGraphNode, LogicNodeKind,
    LogicTargetOp, MAX_DSL_TEXT_BYTES, MAX_LOGIC_NODES_PER_TICK,
};
pub use kernel::{
    DualAstKernel, DualAstRuntimeState, DualAstStepOutput, LogicEffect, NodeRuntimeState,
    Ring1DiscreteEffect, VolatileRing2Effect, MAX_LOGIC_EFFECTS_PER_TICK, MAX_LOGIC_OPS_PER_TICK,
    MAX_RING1_WRITES_PER_SEC_PER_COMPONENT,
};

#[cfg(test)]
mod tests;
