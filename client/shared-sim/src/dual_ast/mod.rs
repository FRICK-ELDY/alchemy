//! Sandboxed deterministic Dual-AST reactive logic kernel (S15).

#![forbid(unsafe_code)]

pub mod ast;
pub mod diff;
pub mod kernel;

pub use ast::{
    can_bind_external_ref, can_connect_port, can_disconnect_port, data_input_field_id,
    default_const_value_for_type, format_formula_dsl, infer_data_input_value_type,
    op_data_input_count, op_has_data_out, op_has_impulse_in, op_has_impulse_out,
    op_impulse_output_count, parse_dsl_text, parse_formula_dsl, plan_pull_input_const,
    plan_pull_output_display, plan_ref_node_spawn, would_create_dataflow_cycle,
    would_create_impulse_cycle, DslParseError, FormulaConnectPlan, FormulaConnectReject,
    FormulaDslError, FormulaDslErrorKind, FormulaDslSpan, FormulaExternalRef,
    FormulaExternalRefPlan, FormulaExternalRefReject, FormulaFeedbackEdge, FormulaFieldChannel,
    FormulaGraph, FormulaGraphNode, FormulaGraphRoot, FormulaInputPort, FormulaOp,
    FormulaOutputPort, FormulaPullSpawnKind, FormulaPullSpawnPlan, FormulaPullSpawnReject,
    FormulaPullWireTarget, FormulaRefNodeSpawnSpec, FormulaRefSpawnMode, FormulaRefSpawnReject,
    FormulaValue, FormulaValueType, LogicCompareOp, LogicGraph, LogicGraphNode, LogicNodeKind,
    LogicTargetOp, FORMULA_ROOT_SCHEMA_VERSION_V1, MAX_DSL_TEXT_BYTES, MAX_FORMULA_DSL_BLOCK_DEPTH,
    MAX_FORMULA_DSL_EXPR_DEPTH, MAX_LOGIC_NODES_PER_TICK,
};
pub use diff::{
    extract_formula_root_graph, format_formula_root_dsl, plan_formula_create_new_root,
    plan_formula_diff_for_existing_root, plan_formula_text_diff, FormulaDiffError, FormulaDiffPlan,
};
pub use kernel::{
    eval_formula_display_values, DualAstKernel, DualAstRuntimeState, DualAstStepOutput,
    FormulaNodeRuntimeState, FormulaTriggerInputs, LogicEffect, NodeRuntimeState,
    Ring1DiscreteEffect, VolatileRing2Effect, MAX_DELAY_DURATION_SEC, MAX_IMPULSE_STEPS_PER_TICK,
    MAX_LOGIC_EFFECTS_PER_TICK, MAX_LOGIC_OPS_PER_TICK, MAX_PENDING_DELAYS_PER_NODE,
    MAX_PENDING_DELAYS_TOTAL, MAX_RING1_WRITES_PER_SEC_PER_COMPONENT,
    MAX_TRIGGER_ENTITIES_PER_TICK,
};

#[cfg(test)]
mod tests;
