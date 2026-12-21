//! Sandboxed deterministic Dual-AST reactive logic kernel (S15).

#![forbid(unsafe_code)]

pub mod ast;
pub mod diff;
pub mod kernel;

pub use ast::{
    format_formula_dsl, parse_dsl_text, parse_formula_dsl, DslParseError, FormulaDslError,
    FormulaDslErrorKind, FormulaDslSpan, FormulaFeedbackEdge, FormulaFieldChannel, FormulaGraph,
    FormulaGraphNode, FormulaGraphRoot, FormulaOp, FormulaValue, FormulaValueType, LogicCompareOp,
    LogicGraph, LogicGraphNode, LogicNodeKind, LogicTargetOp, FORMULA_ROOT_SCHEMA_VERSION_V1,
    MAX_DSL_TEXT_BYTES, MAX_FORMULA_DSL_EXPR_DEPTH, MAX_LOGIC_NODES_PER_TICK,
};
pub use diff::{
    extract_formula_root_graph, format_formula_root_dsl, plan_formula_create_new_root,
    plan_formula_diff_for_existing_root, plan_formula_text_diff, FormulaDiffError, FormulaDiffPlan,
};
pub use kernel::{
    DualAstKernel, DualAstRuntimeState, DualAstStepOutput, FormulaNodeRuntimeState, LogicEffect,
    NodeRuntimeState, Ring1DiscreteEffect, VolatileRing2Effect, MAX_IMPULSE_STEPS_PER_TICK,
    MAX_LOGIC_EFFECTS_PER_TICK, MAX_LOGIC_OPS_PER_TICK, MAX_RING1_WRITES_PER_SEC_PER_COMPONENT,
};

#[cfg(test)]
mod tests;
