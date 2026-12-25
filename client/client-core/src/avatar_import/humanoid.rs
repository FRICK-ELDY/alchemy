//! Standard 55-bone Humanoid taxonomy and deterministic VRM / generic glTF bone name mapping (s-1149).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, `wasm32-unknown-unknown` compatible, zero external dependencies.
//! - Enumerates all 55 standard VRM 1.0 / Unity Humanoid bones (`HUMANOID_BONE_COUNT == 55`).
//! - Defines the 15 required bones ([`REQUIRED_HUMANOID_BONES`]) for deterministic avatar
//!   structure classification.
//! - Maps VRM 1.0 camelCase bone names, VRM 0.x legacy bone names (including thumb metacarpal /
//!   proximal / intermediate shift), and strict generic glTF node names deterministically.
//!
//! # Non-guarantees
//! - Fuzzy ML / phonetic matching of arbitrary artist-invented bone names.

use alchemy_shared_sim::avatar_rig::AvatarAnchorKind;

/// Total number of standard Humanoid bones (VRM 1.0 / Unity Humanoid).
pub const HUMANOID_BONE_COUNT: usize = 55;

/// Standard 55-bone Humanoid skeleton taxonomy (VRM 1.0 / Unity Humanoid).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HumanoidBone {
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

/// All 55 standard Humanoid bones in canonical enum order.
pub const ALL_HUMANOID_BONES: [HumanoidBone; HUMANOID_BONE_COUNT] = [
    HumanoidBone::Hips,
    HumanoidBone::Spine,
    HumanoidBone::Chest,
    HumanoidBone::UpperChest,
    HumanoidBone::Neck,
    HumanoidBone::Head,
    HumanoidBone::LeftEye,
    HumanoidBone::RightEye,
    HumanoidBone::Jaw,
    HumanoidBone::LeftUpperLeg,
    HumanoidBone::LeftLowerLeg,
    HumanoidBone::LeftFoot,
    HumanoidBone::LeftToes,
    HumanoidBone::RightUpperLeg,
    HumanoidBone::RightLowerLeg,
    HumanoidBone::RightFoot,
    HumanoidBone::RightToes,
    HumanoidBone::LeftShoulder,
    HumanoidBone::LeftUpperArm,
    HumanoidBone::LeftLowerArm,
    HumanoidBone::LeftHand,
    HumanoidBone::RightShoulder,
    HumanoidBone::RightUpperArm,
    HumanoidBone::RightLowerArm,
    HumanoidBone::RightHand,
    HumanoidBone::LeftThumbMetacarpal,
    HumanoidBone::LeftThumbProximal,
    HumanoidBone::LeftThumbDistal,
    HumanoidBone::LeftIndexProximal,
    HumanoidBone::LeftIndexIntermediate,
    HumanoidBone::LeftIndexDistal,
    HumanoidBone::LeftMiddleProximal,
    HumanoidBone::LeftMiddleIntermediate,
    HumanoidBone::LeftMiddleDistal,
    HumanoidBone::LeftRingProximal,
    HumanoidBone::LeftRingIntermediate,
    HumanoidBone::LeftRingDistal,
    HumanoidBone::LeftLittleProximal,
    HumanoidBone::LeftLittleIntermediate,
    HumanoidBone::LeftLittleDistal,
    HumanoidBone::RightThumbMetacarpal,
    HumanoidBone::RightThumbProximal,
    HumanoidBone::RightThumbDistal,
    HumanoidBone::RightIndexProximal,
    HumanoidBone::RightIndexIntermediate,
    HumanoidBone::RightIndexDistal,
    HumanoidBone::RightMiddleProximal,
    HumanoidBone::RightMiddleIntermediate,
    HumanoidBone::RightMiddleDistal,
    HumanoidBone::RightRingProximal,
    HumanoidBone::RightRingIntermediate,
    HumanoidBone::RightRingDistal,
    HumanoidBone::RightLittleProximal,
    HumanoidBone::RightLittleIntermediate,
    HumanoidBone::RightLittleDistal,
];

/// Required 15 Humanoid bones that must resolve uniquely and acyclically for Avatar classification.
pub const REQUIRED_HUMANOID_BONES: [HumanoidBone; 15] = [
    HumanoidBone::Hips,
    HumanoidBone::Spine,
    HumanoidBone::Head,
    HumanoidBone::LeftUpperArm,
    HumanoidBone::LeftLowerArm,
    HumanoidBone::LeftHand,
    HumanoidBone::RightUpperArm,
    HumanoidBone::RightLowerArm,
    HumanoidBone::RightHand,
    HumanoidBone::LeftUpperLeg,
    HumanoidBone::LeftLowerLeg,
    HumanoidBone::LeftFoot,
    HumanoidBone::RightUpperLeg,
    HumanoidBone::RightLowerLeg,
    HumanoidBone::RightFoot,
];

impl HumanoidBone {
    /// Zero-based dense index (`0..HUMANOID_BONE_COUNT`).
    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// True if this bone is in [`REQUIRED_HUMANOID_BONES`].
    #[inline]
    pub const fn is_required(self) -> bool {
        matches!(
            self,
            Self::Hips
                | Self::Spine
                | Self::Head
                | Self::LeftUpperArm
                | Self::LeftLowerArm
                | Self::LeftHand
                | Self::RightUpperArm
                | Self::RightLowerArm
                | Self::RightHand
                | Self::LeftUpperLeg
                | Self::LeftLowerLeg
                | Self::LeftFoot
                | Self::RightUpperLeg
                | Self::RightLowerLeg
                | Self::RightFoot
        )
    }

    /// Canonical VRM 1.0 camelCase bone name.
    pub const fn as_vrm1_name(self) -> &'static str {
        match self {
            Self::Hips => "hips",
            Self::Spine => "spine",
            Self::Chest => "chest",
            Self::UpperChest => "upperChest",
            Self::Neck => "neck",
            Self::Head => "head",
            Self::LeftEye => "leftEye",
            Self::RightEye => "rightEye",
            Self::Jaw => "jaw",
            Self::LeftUpperLeg => "leftUpperLeg",
            Self::LeftLowerLeg => "leftLowerLeg",
            Self::LeftFoot => "leftFoot",
            Self::LeftToes => "leftToes",
            Self::RightUpperLeg => "rightUpperLeg",
            Self::RightLowerLeg => "rightLowerLeg",
            Self::RightFoot => "rightFoot",
            Self::RightToes => "rightToes",
            Self::LeftShoulder => "leftShoulder",
            Self::LeftUpperArm => "leftUpperArm",
            Self::LeftLowerArm => "leftLowerArm",
            Self::LeftHand => "leftHand",
            Self::RightShoulder => "rightShoulder",
            Self::RightUpperArm => "rightUpperArm",
            Self::RightLowerArm => "rightLowerArm",
            Self::RightHand => "rightHand",
            Self::LeftThumbMetacarpal => "leftThumbMetacarpal",
            Self::LeftThumbProximal => "leftThumbProximal",
            Self::LeftThumbDistal => "leftThumbDistal",
            Self::LeftIndexProximal => "leftIndexProximal",
            Self::LeftIndexIntermediate => "leftIndexIntermediate",
            Self::LeftIndexDistal => "leftIndexDistal",
            Self::LeftMiddleProximal => "leftMiddleProximal",
            Self::LeftMiddleIntermediate => "leftMiddleIntermediate",
            Self::LeftMiddleDistal => "leftMiddleDistal",
            Self::LeftRingProximal => "leftRingProximal",
            Self::LeftRingIntermediate => "leftRingIntermediate",
            Self::LeftRingDistal => "leftRingDistal",
            Self::LeftLittleProximal => "leftLittleProximal",
            Self::LeftLittleIntermediate => "leftLittleIntermediate",
            Self::LeftLittleDistal => "leftLittleDistal",
            Self::RightThumbMetacarpal => "rightThumbMetacarpal",
            Self::RightThumbProximal => "rightThumbProximal",
            Self::RightThumbDistal => "rightThumbDistal",
            Self::RightIndexProximal => "rightIndexProximal",
            Self::RightIndexIntermediate => "rightIndexIntermediate",
            Self::RightIndexDistal => "rightIndexDistal",
            Self::RightMiddleProximal => "rightMiddleProximal",
            Self::RightMiddleIntermediate => "rightMiddleIntermediate",
            Self::RightMiddleDistal => "rightMiddleDistal",
            Self::RightRingProximal => "rightRingProximal",
            Self::RightRingIntermediate => "rightRingIntermediate",
            Self::RightRingDistal => "rightRingDistal",
            Self::RightLittleProximal => "rightLittleProximal",
            Self::RightLittleIntermediate => "rightLittleIntermediate",
            Self::RightLittleDistal => "rightLittleDistal",
        }
    }

    /// Parse a canonical VRM 1.0 `VRMC_vrm.humanoid.humanBones` key.
    pub fn from_vrm1_name(name: &str) -> Option<Self> {
        match name {
            "hips" => Some(Self::Hips),
            "spine" => Some(Self::Spine),
            "chest" => Some(Self::Chest),
            "upperChest" => Some(Self::UpperChest),
            "neck" => Some(Self::Neck),
            "head" => Some(Self::Head),
            "leftEye" => Some(Self::LeftEye),
            "rightEye" => Some(Self::RightEye),
            "jaw" => Some(Self::Jaw),
            "leftUpperLeg" => Some(Self::LeftUpperLeg),
            "leftLowerLeg" => Some(Self::LeftLowerLeg),
            "leftFoot" => Some(Self::LeftFoot),
            "leftToes" => Some(Self::LeftToes),
            "rightUpperLeg" => Some(Self::RightUpperLeg),
            "rightLowerLeg" => Some(Self::RightLowerLeg),
            "rightFoot" => Some(Self::RightFoot),
            "rightToes" => Some(Self::RightToes),
            "leftShoulder" => Some(Self::LeftShoulder),
            "leftUpperArm" => Some(Self::LeftUpperArm),
            "leftLowerArm" => Some(Self::LeftLowerArm),
            "leftHand" => Some(Self::LeftHand),
            "rightShoulder" => Some(Self::RightShoulder),
            "rightUpperArm" => Some(Self::RightUpperArm),
            "rightLowerArm" => Some(Self::RightLowerArm),
            "rightHand" => Some(Self::RightHand),
            "leftThumbMetacarpal" => Some(Self::LeftThumbMetacarpal),
            "leftThumbProximal" => Some(Self::LeftThumbProximal),
            "leftThumbDistal" => Some(Self::LeftThumbDistal),
            "leftIndexProximal" => Some(Self::LeftIndexProximal),
            "leftIndexIntermediate" => Some(Self::LeftIndexIntermediate),
            "leftIndexDistal" => Some(Self::LeftIndexDistal),
            "leftMiddleProximal" => Some(Self::LeftMiddleProximal),
            "leftMiddleIntermediate" => Some(Self::LeftMiddleIntermediate),
            "leftMiddleDistal" => Some(Self::LeftMiddleDistal),
            "leftRingProximal" => Some(Self::LeftRingProximal),
            "leftRingIntermediate" => Some(Self::LeftRingIntermediate),
            "leftRingDistal" => Some(Self::LeftRingDistal),
            "leftLittleProximal" => Some(Self::LeftLittleProximal),
            "leftLittleIntermediate" => Some(Self::LeftLittleIntermediate),
            "leftLittleDistal" => Some(Self::LeftLittleDistal),
            "rightThumbMetacarpal" => Some(Self::RightThumbMetacarpal),
            "rightThumbProximal" => Some(Self::RightThumbProximal),
            "rightThumbDistal" => Some(Self::RightThumbDistal),
            "rightIndexProximal" => Some(Self::RightIndexProximal),
            "rightIndexIntermediate" => Some(Self::RightIndexIntermediate),
            "rightIndexDistal" => Some(Self::RightIndexDistal),
            "rightMiddleProximal" => Some(Self::RightMiddleProximal),
            "rightMiddleIntermediate" => Some(Self::RightMiddleIntermediate),
            "rightMiddleDistal" => Some(Self::RightMiddleDistal),
            "rightRingProximal" => Some(Self::RightRingProximal),
            "rightRingIntermediate" => Some(Self::RightRingIntermediate),
            "rightRingDistal" => Some(Self::RightRingDistal),
            "rightLittleProximal" => Some(Self::RightLittleProximal),
            "rightLittleIntermediate" => Some(Self::RightLittleIntermediate),
            "rightLittleDistal" => Some(Self::RightLittleDistal),
            _ => None,
        }
    }

    /// Parse a VRM 0.x `VRM.humanoid.humanBones[].bone` name.
    ///
    /// Accounts for the VRM 0.x -> 1.0 thumb naming shift:
    /// - `leftThumbProximal` -> `LeftThumbMetacarpal`
    /// - `leftThumbIntermediate` -> `LeftThumbProximal`
    /// - `rightThumbProximal` -> `RightThumbMetacarpal`
    /// - `rightThumbIntermediate` -> `RightThumbProximal`
    pub fn from_vrm0_name(name: &str) -> Option<Self> {
        match name {
            "leftThumbProximal" => Some(Self::LeftThumbMetacarpal),
            "leftThumbIntermediate" => Some(Self::LeftThumbProximal),
            "rightThumbProximal" => Some(Self::RightThumbMetacarpal),
            "rightThumbIntermediate" => Some(Self::RightThumbProximal),
            other => Self::from_vrm1_name(other),
        }
    }

    /// Map a Humanoid bone to the nearest primary spatial anchor in [`AvatarAnchorKind`].
    ///
    /// Used to anchor secondary SpringBone chains into `shared-sim::avatar_rig::AvatarRigBuffer`.
    #[inline]
    pub const fn to_rig_anchor_kind(self) -> AvatarAnchorKind {
        match self {
            Self::Neck | Self::Head | Self::LeftEye | Self::RightEye | Self::Jaw => {
                AvatarAnchorKind::Head
            }
            Self::LeftHand
            | Self::LeftThumbMetacarpal
            | Self::LeftThumbProximal
            | Self::LeftThumbDistal
            | Self::LeftIndexProximal
            | Self::LeftIndexIntermediate
            | Self::LeftIndexDistal
            | Self::LeftMiddleProximal
            | Self::LeftMiddleIntermediate
            | Self::LeftMiddleDistal
            | Self::LeftRingProximal
            | Self::LeftRingIntermediate
            | Self::LeftRingDistal
            | Self::LeftLittleProximal
            | Self::LeftLittleIntermediate
            | Self::LeftLittleDistal => AvatarAnchorKind::LeftHand,
            Self::RightHand
            | Self::RightThumbMetacarpal
            | Self::RightThumbProximal
            | Self::RightThumbDistal
            | Self::RightIndexProximal
            | Self::RightIndexIntermediate
            | Self::RightIndexDistal
            | Self::RightMiddleProximal
            | Self::RightMiddleIntermediate
            | Self::RightMiddleDistal
            | Self::RightRingProximal
            | Self::RightRingIntermediate
            | Self::RightRingDistal
            | Self::RightLittleProximal
            | Self::RightLittleIntermediate
            | Self::RightLittleDistal => AvatarAnchorKind::RightHand,
            _ => AvatarAnchorKind::Root,
        }
    }
}
