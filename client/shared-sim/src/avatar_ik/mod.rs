//! Humanoid IK contract (SoA I/O, safety budgets) and Desktop / VR 3-Point / Full-Body IK solver
//! (s-1151).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, pure Rust (`glam` only), OS / clock / renderer independent, no
//!   new external crates.
//! - Zero `SceneStore` / `SimArena` slot consumption and zero Zenoh 30Hz wire bandwidth growth:
//!   evaluates 55 standard Humanoid bones client-locally from sparse spatial anchors.
//! - Fixed-size SoA pose output ([`HumanoidPoseSoA`]) and caller-owned scratch ([`IkScratch`])
//!   with zero steady-state heap allocations per frame.
//! - Fail-closed input quarantine: `NaN` / `±Inf` / out-of-range coordinates, degenerate or
//!   zero-length bones, extreme scales, and extreme `dt` never panic, diverge, or emit non-finite
//!   or unnormalized quaternions.
//! - Teleport threshold snap resets locomotion / smoothing history without foot dragging.
//! - Hard per-avatar iteration cap ([`MAX_IK_ITERATIONS`]) enforces bounded frame budgets.
//!
//! # Non-guarantees
//! - `host-server` 60Hz tick IK execution or Zenoh 30Hz delivery of 55-bone poses.
//! - Vendor-specific HMD / tracker SDK integration (abstract tracker targets only).
//! - Exact triangle-level terrain foot contact physics (floor plane / simple ray height only).

#![forbid(unsafe_code)]

mod limbs;
mod locomotion;
mod math;
mod profile;
mod solver;
mod types;

#[cfg(test)]
mod tests;

pub use math::{
    safe_normalize, safe_rotation_arc, sanitize_quat, solve_two_bone_ik, TwoBoneResult,
};
pub use profile::{
    HumanoidRigProfile, IkCalibration, MAX_AVATAR_SCALE, MIN_AVATAR_SCALE, MIN_BONE_LENGTH_M,
};
pub use solver::solve_humanoid_ik;
pub use types::{
    AvatarIkState, FullBodyTrackers, HumanoidPoseSoA, IkBone, IkInput, IkMode, IkPoseTarget,
    IkSafetyConfig, IkScratch, IkSolveOutcome, ALL_IK_BONES, DEFAULT_IK_MAX_ABS_COORD,
    DEFAULT_IK_MAX_DT, DEFAULT_IK_TELEPORT_THRESHOLD_M, HUMANOID_BONE_COUNT, MAX_IK_ITERATIONS,
};
