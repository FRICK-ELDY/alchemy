//! 3D Direct-Manipulation Gizmo & VR two-hand manipulation core (S14).
//!
//! Guarantees:
//! - Pure geometry/math core in `alchemy-client-core` (zero GPU / network / Instant; shared by Desktop & OpenXR)
//! - Distance-scaled 3-axis ray hit-testing for Translate (arrows), Rotate (rings), Scale (cubes)
//! - World / Local coordinate frame switching and deterministic Grid / Angle / Scale snapping
//! - Single-entity and multi-selection (up to `MAX_EDIT_BATCH_OPS`) batch transform preview & commit
//! - OpenXR two-hand grab uniform scale + rotation + midpoint move with snapping
//! - Single-draw-call colored triangle mesh generation for `wgpu_overlays::GizmoOverlay`
//!
//! Non-guarantees:
//! - GPU rendering (→ `surface/xr/wgpu_overlays.rs`)
//! - Wire scrub / edit signing & publishing (→ `spatial_lens/inspector_edit.rs`)
//! - Host-side authority arbitration (→ `host-server::live_edit`)

#![forbid(unsafe_code)]

mod drag;
mod mesh;
mod runtime;
mod snap;
#[cfg(test)]
mod tests;
mod two_hand;

pub use drag::{hit_test_gizmo, GizmoDrag};
#[cfg(test)]
pub use mesh::build_gizmo_mesh;
pub use mesh::{build_gizmo_mesh_into, GizmoMeshData, GizmoVertex};
pub use runtime::{GizmoCommand, GizmoRuntime, GIZMO_SCRUB_PUT_MIN_MS};
pub use snap::{
    gizmo_frame, gizmo_scale_for_distance, snap_scalar, GizmoAxis, GizmoCommitEntry, GizmoMode,
    GizmoSpace, GizmoTargetPose, SnapConfig, ANGLE_SNAP_PRESETS_DEG, GIZMO_POS_COMMIT_EPS,
    GIZMO_ROT_COMMIT_EPS, GIZMO_SCALE_COMMIT_EPS, GIZMO_SCALE_MAX, GIZMO_SCALE_MIN,
    GRID_SNAP_PRESETS_M, SCALE_SNAP_PRESETS,
};
pub use two_hand::TwoHandManipState;
