//! Platform-independent client core logic (S21 / S27).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`
//! - Compiles cleanly for `wasm32-unknown-unknown --release`
//! - Zero OS / network / window / XR dependencies (`zenoh`, `ureq`, `openxr`, `ash`, `keyring`, `libc`)
//! - Zero `std::thread` or `std::time::Instant` in production code
//!
//! # Non-guarantees
//! - Native transport adapters (`zenoh`, HTTP) and GPU command encoding (`wgpu`) remain in `client/app`.

#![forbid(unsafe_code)]

pub mod clock;
pub mod gizmo;
pub mod lighting;
pub mod material;
pub mod pending_edits;
pub mod transport;
pub mod undo_stack;

pub use clock::{Clock, ManualClock};
pub use gizmo::{
    GizmoAxis, GizmoCommand, GizmoCommitEntry, GizmoMeshData, GizmoMode, GizmoRuntime, GizmoSpace,
    GizmoTargetPose, GizmoVertex, SnapConfig, GIZMO_SCRUB_PUT_MIN_MS,
};
pub use lighting::{
    GpuPunctualLight, WorldLightsUniform, AMBIENT_MODE_FLAT, AMBIENT_MODE_HEMISPHERE,
    LIGHT_KIND_POINT, LIGHT_KIND_SPOT, MAX_PUNCTUAL_LIGHTS,
};
pub use material::{
    MaterialPbsUniform, MaterialToonUniform, MAX_EMISSIVE, MAX_OUTLINE_WIDTH, MIN_ROUGHNESS,
    MIN_SHADE_BLUR,
};
pub use pending_edits::{PendingEditOp, PendingEditOverlay, MAX_PENDING_EDITS};
pub use transport::{SpaceTransport, SubscriptionId, TransportError};
pub use undo_stack::{
    allocate_undo_component_id, UndoDispatchPlan, UndoFlightKind, UndoRecord, UndoStack,
    DEFAULT_MAX_DEPTH,
};
