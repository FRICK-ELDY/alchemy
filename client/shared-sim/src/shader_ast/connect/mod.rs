//! Single-source-of-truth port connection, cycle, and external reference pre-validation
//! for `ShaderGraph` (s-1052).
//!
//! Guarantees:
//! - Deterministic pure-logic pre-validation shared by client 3D spatial Shader node wiring UI
//!   and tests: rejects self-connections, cross-root wiring, quarantined/disabled nodes,
//!   unsupported ports, type mismatches, invalid `ExtractChannel` indices, and cycles fail-closed.
//! - Validates `s-905` external `Texture2D` (`ComponentRole::Texture`) reference binds onto
//!   `ShaderOp::ParamTexture` (`SHADER_NODE_TEXTURE_REF`) fail-closed.
//!
//! Non-guarantees:
//! - Network ACL / SoftLease / CAS checks (enforced by `host-server/src/edit/`).
//! - 3D spatial ray picking or preview wire rendering (see `client/app/src/dual_editor/`).

#![forbid(unsafe_code)]

mod cycle;
mod external_ref;
mod port;
mod spawn_plan;

#[cfg(test)]
mod edge_tests;
#[cfg(test)]
mod spawn_plan_tests;
#[cfg(test)]
mod tests;

pub use cycle::would_create_shader_cycle;
pub use external_ref::can_bind_shader_external_ref;
pub use port::{
    can_connect_shader_port, can_disconnect_shader_port, op_has_shader_data_out,
    op_shader_input_count, shader_input_field_id,
};
pub use spawn_plan::{
    default_shader_const_f32x4, infer_shader_input_value_type, plan_shader_pull_input_const,
    plan_shader_texture_ref_spawn, ShaderPullSpawnPlan, ShaderPullSpawnReject,
    ShaderTextureRefSpawnSpec,
};

use super::types::ShaderValueType;
use crate::scene_store::{ComponentId, ComponentKind, EntityId, PropValue};

/// Output port kind on a `ShaderNode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShaderOutputPort {
    /// Typed shader value output (right side of card; absent on `SurfaceOut`).
    DataOut,
}

/// Input port kind on a `ShaderNode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShaderInputPort {
    /// Typed shader value input slot (`0 => IN_A`, `1 => IN_B`, `2 => IN_C`, `3 => IN_D`).
    DataIn(u8),
}

/// Validated edit plan produced by [`can_connect_shader_port`] or [`can_disconnect_shader_port`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShaderConnectPlan {
    pub target_entity_id: EntityId,
    pub target_component_id: ComponentId,
    pub field_id: u32,
    pub value_component_id: ComponentId,
}

/// Fail-closed rejection reason from [`can_connect_shader_port`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderConnectReject {
    SourceNotFound,
    TargetNotFound,
    SourceQuarantined,
    TargetQuarantined,
    SourceDisabled,
    TargetDisabled,
    DifferentRoot,
    SelfConnection,
    UnsupportedSourcePort,
    UnsupportedTargetPort,
    InvalidChannelIndex,
    TypeMismatch {
        expected: &'static str,
        actual: ShaderValueType,
    },
    CycleDetected,
}

/// External scene reference payload for `ShaderNode` (aligned with `s-905` `HeldRefGrab`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderExternalRef {
    Entity(EntityId),
    Component {
        owner_entity_id: EntityId,
        component_id: ComponentId,
        kind: ComponentKind,
    },
}

/// Validated edit plan produced by [`can_bind_shader_external_ref`].
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderExternalRefPlan {
    pub target_entity_id: EntityId,
    pub target_component_id: ComponentId,
    pub field_id: u32,
    pub value: PropValue,
}

/// Fail-closed rejection reason from [`can_bind_shader_external_ref`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderExternalRefReject {
    NodeNotFound,
    NodeQuarantined,
    NodeDisabled,
    ReferenceNotLive,
    ComponentNotAttached,
    ComponentDisabled,
    UnsupportedNodeOp,
    TypeMismatch,
}
