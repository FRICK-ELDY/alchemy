//! Structured error types for Shader AST Diff Apply planning and Phase B resolution (s-1051).
//!
//! Guarantees:
//! - Every failure condition is represented explicitly (fail-closed, no panics).
//! - Preserves [`ShaderDslError`] 1-based line/column spans for UI diagnostics.
//!
//! Non-guarantees:
//! - Localized UI strings (callers may format or render structured fields).

#![forbid(unsafe_code)]

use std::fmt;

use super::super::dsl::ShaderDslError;
use crate::scene_store::EntityId;

/// Error returned while planning or resolving a Shader text ⇄ `SceneStore` diff apply (s-1051).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShaderDiffError {
    /// Target entity does not exist or has no valid v1 `ShaderRoot` component.
    RootNotFound { entity_id: EntityId },
    /// Shader DSL lex/parse/typecheck/budget check failed (fail-closed; zero Ops emitted).
    Parse(ShaderDslError),
    /// Phase B S13 `apply_batch` would exceed `MAX_EDIT_BATCH_OPS` (fail-closed; zero Ops emitted).
    BatchLimitExceeded { op_count: usize, max: usize },
    /// Phase A `EditSpawnPrefab` would exceed `MAX_PREFAB_SPAWN_NODES` or `MAX_PREFAB_SPAWN_COMPONENTS`.
    PrefabLimitExceeded {
        nodes: usize,
        max_nodes: usize,
        components: usize,
        max_components: usize,
    },
    /// A node name, constant, or parameter range payload failed wire field validation.
    InvalidPayload { detail: String },
    /// Host `EditCommit` remap table did not cover a local ID spawned in Phase A.
    InvalidRemap { detail: String },
}

impl fmt::Display for ShaderDiffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RootNotFound { entity_id } => {
                write!(f, "ShaderRoot not found on entity {entity_id}")
            }
            Self::Parse(err) => write!(f, "{err}"),
            Self::BatchLimitExceeded { op_count, max } => {
                write!(
                    f,
                    "shader diff requires {op_count} batch ops, exceeding limit of {max}"
                )
            }
            Self::PrefabLimitExceeded {
                nodes,
                max_nodes,
                components,
                max_components,
            } => write!(
                f,
                "shader prefab requires {nodes}/{max_nodes} nodes and {components}/{max_components} components"
            ),
            Self::InvalidPayload { detail } => write!(f, "invalid shader payload: {detail}"),
            Self::InvalidRemap { detail } => write!(f, "invalid Phase A remap: {detail}"),
        }
    }
}

impl std::error::Error for ShaderDiffError {}

impl From<ShaderDslError> for ShaderDiffError {
    fn from(err: ShaderDslError) -> Self {
        Self::Parse(err)
    }
}
