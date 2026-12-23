//! Dual-AST representation for deterministic sandboxed reactive Logic (S15).
//!
//! Guarantees:
//! - Deterministic graph extraction from [`crate::scene_store::SceneStore`] (`ComponentKind::Logic`) ordered by
//!   `component_id` ascending and bounded by [`MAX_LOGIC_NODES_PER_TICK`].
//! - Kahn topological ordering with explicit cycle detection (`cycle_nodes`) so evaluation
//!   cannot loop infinitely even on hostile cyclic references.
//! - Bidirectional canonical text DSL representation (`to_dsl_text` / `parse_dsl_text`)
//!   with strict finite-number and size bounds (no dynamic code execution / `eval`).
//!
//! Non-guarantees:
//! - Turing-complete scripting, arbitrary heap allocation, or external I/O.

#![forbid(unsafe_code)]

mod dsl;
mod formula_connect;
mod formula_dsl;
mod formula_graph;
mod formula_types;
mod graph;
mod nodes;

pub use dsl::parse_dsl_text;
pub use formula_connect::{
    can_bind_external_ref, can_connect_port, can_disconnect_port, data_input_field_id,
    default_const_value_for_type, infer_data_input_value_type, op_data_input_count,
    op_has_data_out, op_has_impulse_in, op_has_impulse_out, op_impulse_output_count,
    plan_pull_input_const, plan_pull_output_display, plan_ref_node_spawn,
    would_create_dataflow_cycle, would_create_impulse_cycle, FormulaConnectPlan,
    FormulaConnectReject, FormulaExternalRef, FormulaExternalRefPlan, FormulaExternalRefReject,
    FormulaInputPort, FormulaOutputPort, FormulaPullSpawnKind, FormulaPullSpawnPlan,
    FormulaPullSpawnReject, FormulaPullWireTarget, FormulaRefNodeSpawnSpec, FormulaRefSpawnMode,
    FormulaRefSpawnReject,
};
pub(crate) use formula_dsl::is_reserved_identifier as is_reserved_formula_identifier;
pub use formula_dsl::{
    format_formula_dsl, parse_formula_dsl, FormulaDslError, FormulaDslErrorKind, FormulaDslSpan,
    MAX_FORMULA_DSL_BLOCK_DEPTH, MAX_FORMULA_DSL_EXPR_DEPTH,
};
pub use formula_graph::{FormulaFeedbackEdge, FormulaGraph, FormulaGraphNode, FormulaGraphRoot};
pub use formula_types::{
    FormulaFieldChannel, FormulaOp, FormulaValue, FormulaValueType, FORMULA_ROOT_SCHEMA_VERSION_V1,
};
pub use graph::LogicGraph;
pub use nodes::{
    DslParseError, LogicCompareOp, LogicGraphNode, LogicNodeKind, LogicTargetOp,
    MAX_DSL_TEXT_BYTES, MAX_LOGIC_NODES_PER_TICK,
};
