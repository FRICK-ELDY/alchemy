//! Structured error types for Formula AST Diff Apply planning and Phase B resolution (s-912).
//!
//! Guarantees:
//! - Every failure condition is represented explicitly (fail-closed, no panics).
//! - Preserves [`FormulaDslError`] line/column spans for UI diagnostics.
//!
//! Non-guarantees:
//! - Localized UI strings (callers may format or render structured fields).

#![forbid(unsafe_code)]

use std::fmt;

use super::super::ast::FormulaDslError;
use crate::scene_store::EntityId;

/// Error returned while planning or resolving a Formula text ⇄ `SceneStore` diff apply (s-912).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormulaDiffError {
    /// Target entity does not exist or has no valid v1 `FormulaRoot` component.
    RootNotFound { entity_id: EntityId },
    /// Formula DSL lex/parse/typecheck failed (fail-closed; zero Ops emitted).
    Parse(FormulaDslError),
    /// Phase B S13 `apply_batch` would exceed `MAX_EDIT_BATCH_OPS` (fail-closed; zero Ops emitted).
    BatchLimitExceeded { op_count: usize, max: usize },
    /// Phase A `EditSpawnPrefab` would exceed `MAX_PREFAB_SPAWN_NODES` or `MAX_PREFAB_SPAWN_COMPONENTS`.
    PrefabLimitExceeded {
        nodes: usize,
        max_nodes: usize,
        components: usize,
        max_components: usize,
    },
    /// A node name or constant payload failed wire field validation.
    InvalidPayload { detail: String },
    /// Host `EditCommit` remap table did not cover a local ID spawned in Phase A.
    InvalidRemap { detail: String },
}

impl fmt::Display for FormulaDiffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RootNotFound { entity_id } => {
                write!(f, "FormulaRoot not found on entity {entity_id}")
            }
            Self::Parse(err) => write!(f, "{err}"),
            Self::BatchLimitExceeded { op_count, max } => {
                write!(
                    f,
                    "diff requires {op_count} batch ops, exceeding limit of {max}"
                )
            }
            Self::PrefabLimitExceeded {
                nodes,
                max_nodes,
                components,
                max_components,
            } => write!(
                f,
                "prefab requires {nodes}/{max_nodes} nodes and {components}/{max_components} components"
            ),
            Self::InvalidPayload { detail } => write!(f, "invalid formula payload: {detail}"),
            Self::InvalidRemap { detail } => write!(f, "invalid Phase A remap: {detail}"),
        }
    }
}

impl std::error::Error for FormulaDiffError {}

impl From<FormulaDslError> for FormulaDiffError {
    fn from(err: FormulaDslError) -> Self {
        Self::Parse(err)
    }
}
