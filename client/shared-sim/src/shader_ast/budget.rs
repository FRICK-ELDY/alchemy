//! Hard resource budgets and fail-closed validation error types for Shader IR (s-1047).
//!
//! Guarantees:
//! - Defines deterministic compile-time upper bounds for node count, parameter count,
//!   texture binding slots, and texture sample count per `ShaderRoot`.
//! - Every validation violation produces a structured [`ShaderValidationError`] so downstream
//!   DSL / WGSL / PSO stages fail closed without panicking.
//!
//! Non-guarantees:
//! - Dynamic GPU hardware limit probing or runtime shader profiling.

#![forbid(unsafe_code)]

use crate::scene_store::{ComponentId, EntityId};

use super::types::{ShaderOp, ShaderValueType};

/// Maximum `ShaderNode` instances permitted under a single `ShaderRoot` (fail-closed ceiling).
pub const MAX_SHADER_NODES: usize = 256;

/// Maximum exposed value parameters (`ParamFloat` / `ParamColor` / `ParamVec4`) per `ShaderRoot`.
pub const MAX_SHADER_PARAMS: usize = 32;

/// Maximum exposed texture slots (`ParamTexture`) per `ShaderRoot` (`@group(1)` binding ceiling).
pub const MAX_SHADER_TEX_SLOTS: usize = 8;

/// Maximum texture sample instructions (`SampleTex2D` + `MatCap`) per `ShaderRoot`.
pub const MAX_SHADER_SAMPLES: usize = 16;

/// Maximum UTF-8 byte length for a shader node / parameter identifier (`NODE_NAME` ceiling).
pub const MAX_SHADER_NAME_BYTES: usize = 64;

/// Structured fail-closed validation diagnostic emitted by [`super::ShaderGraph`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShaderValidationError {
    /// `ShaderRoot` had an unsupported `SHADER_ROOT_SCHEMA_VERSION`.
    InvalidRootSchemaVersion {
        root_component_id: ComponentId,
        found: u32,
    },
    /// `ShaderRoot` had an unknown enum value or mismatched property type on a root field.
    MalformedRootProperty {
        root_component_id: ComponentId,
        field_id: u32,
    },
    /// Multiple `ShaderRoot` components were attached to the same entity.
    DuplicateRootOnEntity {
        root_component_id: ComponentId,
        entity_id: EntityId,
    },
    /// A `ShaderNode` carried an unknown enum discriminant, non-finite float, or invalid range/channel.
    MalformedNode { component_id: ComponentId },
    /// Total `ShaderNode` count exceeded [`MAX_SHADER_NODES`].
    NodeBudgetExceeded { count: usize, max: usize },
    /// Exposed value parameter count exceeded [`MAX_SHADER_PARAMS`].
    ParamBudgetExceeded { count: usize, max: usize },
    /// Exposed texture slot count exceeded [`MAX_SHADER_TEX_SLOTS`].
    TexSlotBudgetExceeded { count: usize, max: usize },
    /// Texture sample instruction count exceeded [`MAX_SHADER_SAMPLES`].
    SampleBudgetExceeded { count: usize, max: usize },
    /// Pure DAG dependency cycle detected (loops are forbidden in Shader IR).
    CycleDetected { component_id: ComponentId },
    /// Input port references a non-existent, disabled, quarantined, or foreign-root component.
    DanglingInput {
        node_id: ComponentId,
        port: u8,
        target_id: ComponentId,
    },
    /// Connected upstream port type does not match the consumer port's required type.
    TypeMismatch {
        node_id: ComponentId,
        port: u8,
        expected: &'static str,
        actual: ShaderValueType,
    },
    /// Node's declared `value_type` is incompatible with its `op`.
    InvalidOutputType {
        node_id: ComponentId,
        op: ShaderOp,
        actual: ShaderValueType,
    },
    /// A required input port on `node_id` was left disconnected (`0`).
    MissingRequiredInput { node_id: ComponentId, port: u8 },
    /// A `Param*` node has an empty or non-identifier `NODE_NAME`.
    InvalidParamName { node_id: ComponentId, name: String },
    /// Two `Param*` nodes under the same `ShaderRoot` declared the same identifier.
    DuplicateParamName { node_id: ComponentId, name: String },
    /// More than one `SurfaceOut` node exists under the same `ShaderRoot`.
    MultipleSurfaceOutputs { node_id: ComponentId },
}
