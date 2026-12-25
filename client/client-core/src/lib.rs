//! Platform-independent client core logic (S21 / S27 / x0159).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`
//! - Compiles cleanly for `wasm32-unknown-unknown --release`
//! - Zero OS / network / window / XR dependencies (`zenoh`, `ureq`, `openxr`, `ash`, `keyring`, `libc`)
//! - Zero `std::thread` or `std::time::Instant` in production code
//! - [`wt_space`] executes `alchemy_protocol` SpaceTransport / `protocols` contracts (D11 / D17 / D20)
//!
//! # Non-guarantees
//! - Native transport adapters (`zenoh`, HTTP) and GPU command encoding (`wgpu`) remain in `client/app`.
//! - Live WebTransport sockets (browser shell — follow-up after x015a harness).

#![forbid(unsafe_code)]

pub mod avatar_import;
pub mod clock;
pub mod gizmo;
pub mod lighting;
pub mod liltoon_import;
pub mod material;
pub mod pending_edits;
pub mod transport;
pub mod undo_stack;
pub mod wt_space;

pub use avatar_import::{
    classify_avatar_structure, match_generic_humanoid_bone_name,
    parse_avatar_metadata_from_gltf_json, populate_avatar_rig_buffer, AvatarImportBudget,
    AvatarImportDiagnostics, AvatarImportError, AvatarImportSourceKind, AvatarImportWarning,
    AvatarImportWarningKind, AvatarMetadataSummary, AvatarStructureClassification, HumanoidBone,
    HumanoidBoneMap, NonAvatarReason, SpringBoneJointSpec, SpringBoneSpec, ALL_HUMANOID_BONES,
    HUMANOID_BONE_COUNT, MAX_AVATAR_DIAGNOSTICS, MAX_AVATAR_JOINTS, MAX_AVATAR_MORPH_TARGETS,
    MAX_AVATAR_NODES, MAX_AVATAR_SKELETON_DEPTH, MAX_AVATAR_SPRING_BONES, REQUIRED_HUMANOID_BONES,
};
pub use clock::{Clock, ManualClock};
pub use gizmo::{
    GizmoAxis, GizmoCommand, GizmoCommitEntry, GizmoMeshData, GizmoMode, GizmoRuntime, GizmoSpace,
    GizmoTargetPose, GizmoVertex, SnapConfig, GIZMO_SCRUB_PUT_MIN_MS,
};
pub use lighting::{
    GpuPunctualLight, WorldLightsUniform, AMBIENT_MODE_FLAT, AMBIENT_MODE_HEMISPHERE,
    LIGHT_KIND_POINT, LIGHT_KIND_SPOT, MAX_PUNCTUAL_LIGHTS,
};
pub use liltoon_import::{
    extract_materials_from_gltf_json, map_liltoon_json, map_liltoon_properties, map_vrm_mtoon_json,
    ClampRecord, ImportBudget, ImportDiagnostics, ImportSourceKind, ImportWarning,
    ImportWarningKind, LilToonImportError, LilToonImportResult, LilToonImportValue,
    LilToonPropertyMap, LilToonTextureRefs, TextureImportRef, MAX_IMPORT_DIAGNOSTICS,
    MAX_IMPORT_JSON_BYTES, MAX_IMPORT_JSON_DEPTH, MAX_IMPORT_MATERIALS, MAX_IMPORT_PROPERTIES,
    UNITY_LILTOON_OUTLINE_WIDTH_TO_METERS,
};
pub use material::{
    MaterialPbsUniform, MaterialToonUniform, MATCAP_BLEND_ADD, MATCAP_BLEND_MULTIPLY,
    MATCAP_BLEND_SCREEN, MAX_EMISSIVE, MAX_LIGHT_LIMIT, MAX_MATCAP_INTENSITY, MAX_NORMAL_SCALE,
    MAX_OUTLINE_WIDTH, MAX_RIM_INTENSITY, MAX_RIM_POWER, MAX_SPECULAR_STRENGTH, MAX_UV_ST,
    MIN_RIM_POWER, MIN_ROUGHNESS, MIN_SHADE_BLUR, TOON_RENDER_MODE_CUTOUT, TOON_RENDER_MODE_OPAQUE,
    TOON_RENDER_MODE_TRANSPARENT,
};
pub use pending_edits::{PendingEditOp, PendingEditOverlay, MAX_PENDING_EDITS};
pub use transport::{SpaceTransport, SubscriptionId, TransportError};
pub use undo_stack::{
    allocate_undo_component_id, UndoDispatchPlan, UndoFlightKind, UndoRecord, UndoStack,
    DEFAULT_MAX_DEPTH,
};
pub use wt_space::{
    check_inbound, echo_control_key, echo_datagram_key, frame_bus_key, input_bus_key,
    negotiate_wt_protocols, offer_protocols, plan_outbound, snapshot_bus_key, snapshot_key,
    CarriageSink, DatagramDropCounter, OutboundPlan, PathLimits, RecordingSink,
    SnapshotOnGapRequest, WtCarriage, WtSpaceError, WtSpaceSession, SNAPSHOT_KEY_SUFFIX,
    WT_KIND_AUDIO, WT_KIND_CONTROL, WT_KIND_ECHO_CONTROL, WT_KIND_ECHO_DATAGRAM, WT_KIND_EDIT,
    WT_KIND_FRAME_DELTA, WT_KIND_INPUT, WT_KIND_SNAPSHOT_QUERY, WT_PROTO_AUTH_HDR, WT_PROTO_PIN,
};
