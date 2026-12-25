//! Core SoA I/O types, bone taxonomy, safety configuration, and per-avatar IK state (s-1151).

use glam::{Quat, Vec3};

/// Total number of standard VRM 1.0 / Unity Humanoid bones (`0..55`).
pub const HUMANOID_BONE_COUNT: usize = 55;

/// Hard upper bound on solver iterations per avatar per frame.
pub const MAX_IK_ITERATIONS: u8 = 8;

/// Default maximum `dt` step (seconds) accepted by the IK solver (`1/30 s`).
pub const DEFAULT_IK_MAX_DT: f32 = 1.0 / 30.0;

/// Default teleport snap distance threshold (meters); aligned with `avatar_rig`.
pub const DEFAULT_IK_TELEPORT_THRESHOLD_M: f32 = 3.0;

/// Default maximum absolute coordinate (meters) considered finite & draw-safe.
pub const DEFAULT_IK_MAX_ABS_COORD: f32 = 100_000.0;

/// Standard 55-bone Humanoid taxonomy matching `alchemy_client_core::avatar_import::HumanoidBone`.
///
/// Discriminants `0..55` are part of the fixed SoA layout contract.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IkBone {
    // Torso (5)
    Hips = 0,
    Spine = 1,
    Chest = 2,
    UpperChest = 3,
    Neck = 4,

    // Head (4)
    Head = 5,
    LeftEye = 6,
    RightEye = 7,
    Jaw = 8,

    // Left Leg (4)
    LeftUpperLeg = 9,
    LeftLowerLeg = 10,
    LeftFoot = 11,
    LeftToes = 12,

    // Right Leg (4)
    RightUpperLeg = 13,
    RightLowerLeg = 14,
    RightFoot = 15,
    RightToes = 16,

    // Left Arm (4)
    LeftShoulder = 17,
    LeftUpperArm = 18,
    LeftLowerArm = 19,
    LeftHand = 20,

    // Right Arm (4)
    RightShoulder = 21,
    RightUpperArm = 22,
    RightLowerArm = 23,
    RightHand = 24,

    // Left Fingers (15)
    LeftThumbMetacarpal = 25,
    LeftThumbProximal = 26,
    LeftThumbDistal = 27,
    LeftIndexProximal = 28,
    LeftIndexIntermediate = 29,
    LeftIndexDistal = 30,
    LeftMiddleProximal = 31,
    LeftMiddleIntermediate = 32,
    LeftMiddleDistal = 33,
    LeftRingProximal = 34,
    LeftRingIntermediate = 35,
    LeftRingDistal = 36,
    LeftLittleProximal = 37,
    LeftLittleIntermediate = 38,
    LeftLittleDistal = 39,

    // Right Fingers (15)
    RightThumbMetacarpal = 40,
    RightThumbProximal = 41,
    RightThumbDistal = 42,
    RightIndexProximal = 43,
    RightIndexIntermediate = 44,
    RightIndexDistal = 45,
    RightMiddleProximal = 46,
    RightMiddleIntermediate = 47,
    RightMiddleDistal = 48,
    RightRingProximal = 49,
    RightRingIntermediate = 50,
    RightRingDistal = 51,
    RightLittleProximal = 52,
    RightLittleIntermediate = 53,
    RightLittleDistal = 54,
}

impl IkBone {
    /// Zero-based dense index (`0..HUMANOID_BONE_COUNT`).
    #[inline]
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// All 55 standard Humanoid bones in canonical enum order.
pub const ALL_IK_BONES: [IkBone; HUMANOID_BONE_COUNT] = [
    IkBone::Hips,
    IkBone::Spine,
    IkBone::Chest,
    IkBone::UpperChest,
    IkBone::Neck,
    IkBone::Head,
    IkBone::LeftEye,
    IkBone::RightEye,
    IkBone::Jaw,
    IkBone::LeftUpperLeg,
    IkBone::LeftLowerLeg,
    IkBone::LeftFoot,
    IkBone::LeftToes,
    IkBone::RightUpperLeg,
    IkBone::RightLowerLeg,
    IkBone::RightFoot,
    IkBone::RightToes,
    IkBone::LeftShoulder,
    IkBone::LeftUpperArm,
    IkBone::LeftLowerArm,
    IkBone::LeftHand,
    IkBone::RightShoulder,
    IkBone::RightUpperArm,
    IkBone::RightLowerArm,
    IkBone::RightHand,
    IkBone::LeftThumbMetacarpal,
    IkBone::LeftThumbProximal,
    IkBone::LeftThumbDistal,
    IkBone::LeftIndexProximal,
    IkBone::LeftIndexIntermediate,
    IkBone::LeftIndexDistal,
    IkBone::LeftMiddleProximal,
    IkBone::LeftMiddleIntermediate,
    IkBone::LeftMiddleDistal,
    IkBone::LeftRingProximal,
    IkBone::LeftRingIntermediate,
    IkBone::LeftRingDistal,
    IkBone::LeftLittleProximal,
    IkBone::LeftLittleIntermediate,
    IkBone::LeftLittleDistal,
    IkBone::RightThumbMetacarpal,
    IkBone::RightThumbProximal,
    IkBone::RightThumbDistal,
    IkBone::RightIndexProximal,
    IkBone::RightIndexIntermediate,
    IkBone::RightIndexDistal,
    IkBone::RightMiddleProximal,
    IkBone::RightMiddleIntermediate,
    IkBone::RightMiddleDistal,
    IkBone::RightRingProximal,
    IkBone::RightRingIntermediate,
    IkBone::RightRingDistal,
    IkBone::RightLittleProximal,
    IkBone::RightLittleIntermediate,
    IkBone::RightLittleDistal,
];

/// Fixed-size Structure-of-Arrays (SoA) Humanoid pose output (zero heap allocations).
///
/// Every rotation in `local_rotations` is guaranteed finite and unit-length (`is_normalized()`).
/// `hips_local_pos` is guaranteed finite in avatar-local coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HumanoidPoseSoA {
    /// Local translation of `Hips` relative to avatar root.
    pub hips_local_pos: Vec3,
    /// Per-bone local rotation in canonical [`IkBone`] order (`0..55`).
    pub local_rotations: [Quat; HUMANOID_BONE_COUNT],
    /// Mask indicating which bones were actively evaluated by the solver for this frame.
    pub bone_valid: [bool; HUMANOID_BONE_COUNT],
}

impl Default for HumanoidPoseSoA {
    fn default() -> Self {
        Self::identity()
    }
}

impl HumanoidPoseSoA {
    /// Create a finite identity pose with all 55 bones set to `Quat::IDENTITY`.
    #[must_use]
    pub const fn identity() -> Self {
        Self {
            hips_local_pos: Vec3::ZERO,
            local_rotations: [Quat::IDENTITY; HUMANOID_BONE_COUNT],
            bone_valid: [false; HUMANOID_BONE_COUNT],
        }
    }

    /// Read the local rotation of `bone`.
    #[inline]
    #[must_use]
    pub fn rotation(&self, bone: IkBone) -> Quat {
        self.local_rotations[bone.index()]
    }

    /// Write the local rotation of `bone` and mark it valid.
    #[inline]
    pub fn set_rotation(&mut self, bone: IkBone, rot: Quat) {
        let idx = bone.index();
        self.local_rotations[idx] = rot;
        self.bone_valid[idx] = true;
    }
}

/// Tracking / locomotion driving mode for [`solve_humanoid_ik`](super::solve_humanoid_ik).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IkMode {
    /// Desktop / remote-presence mode: procedural locomotion, upper-body sway, and gaze LookAt.
    Desktop,
    /// VR 3-point tracking (Head + LeftHand + RightHand) with pelvis & leg estimation.
    VrThreePoint,
    /// VR 6-to-11-point full-body tracking with graceful fallback for disconnected trackers.
    VrFullBody,
}

/// World-space target pose (position + orientation) for one tracked anchor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IkPoseTarget {
    pub position: Vec3,
    pub rotation: Quat,
}

impl IkPoseTarget {
    /// Construct a pose target.
    #[inline]
    #[must_use]
    pub const fn new(position: Vec3, rotation: Quat) -> Self {
        Self { position, rotation }
    }
}

/// Optional full-body tracker anchors (6-point to 11-point VR setups).
///
/// Any `None` tracker seamlessly falls back to 3-point estimation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FullBodyTrackers {
    pub pelvis: Option<IkPoseTarget>,
    pub chest: Option<IkPoseTarget>,
    pub left_foot: Option<IkPoseTarget>,
    pub right_foot: Option<IkPoseTarget>,
    pub left_elbow_hint: Option<Vec3>,
    pub right_elbow_hint: Option<Vec3>,
    pub left_knee_hint: Option<Vec3>,
    pub right_knee_hint: Option<Vec3>,
}

/// Per-frame solver input in world space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IkInput {
    pub mode: IkMode,
    /// Avatar root position on the floor / stage plane (world space).
    pub root_pos: Vec3,
    /// Avatar root orientation (world space).
    pub root_rot: Quat,
    /// Head target pose (world space).
    pub head: IkPoseTarget,
    /// Optional left hand target pose (world space).
    pub left_hand: Option<IkPoseTarget>,
    /// Optional right hand target pose (world space).
    pub right_hand: Option<IkPoseTarget>,
    /// Optional full-body trackers (used in [`IkMode::VrFullBody`], also blended if present).
    pub trackers: FullBodyTrackers,
    /// Floor height in world Y (meters).
    pub floor_y: f32,
    /// True when the avatar is grounded (Desktop jump / fall detection).
    pub grounded: bool,
    /// Optional world-space gaze direction for Desktop LookAt.
    pub look_dir: Option<Vec3>,
    /// Uniform user scale (`1.0` = default).
    pub user_scale: f32,
}

/// Safety and budget limits enforced by [`solve_humanoid_ik`](super::solve_humanoid_ik).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IkSafetyConfig {
    /// Maximum iterative solver passes per avatar (`clamped to 1..=MAX_IK_ITERATIONS`).
    pub max_iterations: u8,
    /// Distance jump (meters) above which smoothing/locomotion state snaps cleanly.
    pub teleport_threshold_m: f32,
    /// Maximum finite absolute coordinate (meters) before fail-closed quarantine.
    pub max_abs_coord: f32,
    /// Maximum `dt` (seconds) accepted per step.
    pub max_dt: f32,
}

impl Default for IkSafetyConfig {
    fn default() -> Self {
        Self {
            max_iterations: 4,
            teleport_threshold_m: DEFAULT_IK_TELEPORT_THRESHOLD_M,
            max_abs_coord: DEFAULT_IK_MAX_ABS_COORD,
            max_dt: DEFAULT_IK_MAX_DT,
        }
    }
}

impl IkSafetyConfig {
    /// Return sanitized iteration budget in `1..=MAX_IK_ITERATIONS`.
    #[inline]
    #[must_use]
    pub fn effective_max_iterations(&self) -> u8 {
        self.max_iterations.clamp(1, MAX_IK_ITERATIONS)
    }

    /// Return sanitized teleport threshold squared.
    #[inline]
    #[must_use]
    pub fn teleport_threshold_sq(&self) -> f32 {
        let t = if self.teleport_threshold_m.is_finite() && self.teleport_threshold_m > 0.0 {
            self.teleport_threshold_m
        } else {
            DEFAULT_IK_TELEPORT_THRESHOLD_M
        };
        t * t
    }

    /// Return sanitized maximum absolute coordinate bound.
    #[inline]
    #[must_use]
    pub fn effective_max_abs_coord(&self) -> f32 {
        if self.max_abs_coord.is_finite() && self.max_abs_coord > 1.0 {
            self.max_abs_coord
        } else {
            DEFAULT_IK_MAX_ABS_COORD
        }
    }

    /// Return sanitized `dt` clamped to `[0.0, effective_max_dt]`.
    #[inline]
    #[must_use]
    pub fn clamp_dt(&self, dt: f32) -> f32 {
        let max_dt = if self.max_dt.is_finite() && self.max_dt > 0.0 {
            self.max_dt.min(0.25)
        } else {
            DEFAULT_IK_MAX_DT
        };
        if dt.is_finite() && dt > 0.0 {
            dt.min(max_dt)
        } else {
            0.0
        }
    }
}

/// Outcome of a single [`solve_humanoid_ik`](super::solve_humanoid_ik) evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IkSolveOutcome {
    /// Solved normally within iteration budget.
    Solved { iterations_used: u8 },
    /// Teleport spike detected (or first frame); state snapped cleanly before solving.
    SnappedTeleport { iterations_used: u8 },
    /// Input failed finite / coordinate bounds quarantine; preserved last valid pose fail-closed.
    QuarantinedFallback,
}

/// Reusable caller-owned scratch workspace for zero-allocation IK evaluation.
#[derive(Clone, Debug)]
pub struct IkScratch {
    pub(crate) hips_pos: Vec3,
    pub(crate) hips_rot: Quat,
    pub(crate) chest_rot: Quat,
    pub(crate) left_shoulder_pos: Vec3,
    pub(crate) right_shoulder_pos: Vec3,
    pub(crate) left_hip_pos: Vec3,
    pub(crate) right_hip_pos: Vec3,
}

impl Default for IkScratch {
    fn default() -> Self {
        Self::new()
    }
}

impl IkScratch {
    /// Allocate a fixed-size zero-heap scratch workspace.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            hips_pos: Vec3::ZERO,
            hips_rot: Quat::IDENTITY,
            chest_rot: Quat::IDENTITY,
            left_shoulder_pos: Vec3::ZERO,
            right_shoulder_pos: Vec3::ZERO,
            left_hip_pos: Vec3::ZERO,
            right_hip_pos: Vec3::ZERO,
        }
    }
}

/// Per-avatar temporal IK state (locomotion phase, smoothed velocity, pole continuity, fallback).
#[derive(Clone, Debug)]
pub struct AvatarIkState {
    pub(crate) initialized: bool,
    pub(crate) last_root_pos: Vec3,
    pub(crate) last_head_pos: Vec3,
    pub(crate) smoothed_velocity: Vec3,
    pub(crate) body_yaw: f32,
    pub(crate) walk_phase: f32,
    pub(crate) walk_weight: f32,
    pub(crate) prev_left_elbow_pole: Vec3,
    pub(crate) prev_right_elbow_pole: Vec3,
    pub(crate) prev_left_knee_pole: Vec3,
    pub(crate) prev_right_knee_pole: Vec3,
    pub(crate) last_valid_pose: HumanoidPoseSoA,
}

impl Default for AvatarIkState {
    fn default() -> Self {
        Self::new()
    }
}

impl AvatarIkState {
    /// Create a fresh uninitialized per-avatar IK state.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            initialized: false,
            last_root_pos: Vec3::ZERO,
            last_head_pos: Vec3::ZERO,
            smoothed_velocity: Vec3::ZERO,
            body_yaw: 0.0,
            walk_phase: 0.0,
            walk_weight: 0.0,
            prev_left_elbow_pole: Vec3::new(-0.35, -0.35, 0.87),
            prev_right_elbow_pole: Vec3::new(0.35, -0.35, 0.87),
            prev_left_knee_pole: Vec3::NEG_Z,
            prev_right_knee_pole: Vec3::NEG_Z,
            last_valid_pose: HumanoidPoseSoA::identity(),
        }
    }

    /// Reset temporal smoothing and locomotion history (used on teleport or avatar swap).
    pub fn reset_temporal_history(&mut self, root_pos: Vec3, head_pos: Vec3, body_yaw: f32) {
        self.initialized = true;
        self.last_root_pos = if root_pos.is_finite() {
            root_pos
        } else {
            Vec3::ZERO
        };
        self.last_head_pos = if head_pos.is_finite() {
            head_pos
        } else {
            Vec3::new(0.0, 1.6, 0.0)
        };
        self.smoothed_velocity = Vec3::ZERO;
        self.body_yaw = if body_yaw.is_finite() { body_yaw } else { 0.0 };
        self.walk_phase = 0.0;
        self.walk_weight = 0.0;
        self.prev_left_elbow_pole = Vec3::new(-0.35, -0.35, 0.87).normalize();
        self.prev_right_elbow_pole = Vec3::new(0.35, -0.35, 0.87).normalize();
        self.prev_left_knee_pole = Vec3::NEG_Z;
        self.prev_right_knee_pole = Vec3::NEG_Z;
    }

    /// Read the most recent valid pose stored in this state.
    #[inline]
    #[must_use]
    pub fn last_valid_pose(&self) -> &HumanoidPoseSoA {
        &self.last_valid_pose
    }
}
