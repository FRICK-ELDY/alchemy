//! XR Formula / Shader two-phase Apply transport command and result types (s-1113).
//!
//! Guarantees: pure data definitions shared between XR `SpatialLensController`, `SharedState`,
//! and the Desktop Zenoh transport layer without transport or windowing dependencies.
//! Non-guarantees: wire publishing or commit state-machine transitions.

/// Target DSL editor for an XR two-phase text Apply request (s-1113).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XrTextApplyKind {
    Formula,
    Shader,
}

/// Wire payload prepared by the XR `SpatialLensController` for transport publishing (s-1113).
#[derive(Clone, Debug)]
pub enum XrTextApplyPayload {
    PhaseASpawnPrefab(alchemy_protocol::EditSpawnPrefab),
    PhaseBBatch(Vec<alchemy_protocol::EditOp>),
}

/// Transport publish outcome returned from the Zenoh-owning worker back to XR (s-1113).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XrTextApplyPublishResult {
    pub request_id: u64,
    pub kind: XrTextApplyKind,
    pub phase_b: bool,
    pub result: Result<u64, String>,
}
