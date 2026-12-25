//! Data contracts and safety caps for `ALCHEMY_avatar` v1 glTF extension (s-1156).

use std::collections::BTreeMap;

use crate::liltoon_import::LilToonImportResult;

/// Current supported `ALCHEMY_avatar` extension schema version.
pub const ALCHEMY_AVATAR_SCHEMA_VERSION: u32 = 1;

/// Maximum Modular Avatar expression toggles parsed per avatar (matches `MAX_MA_TOGGLES_PER_AVATAR`).
pub const MAX_ALCHEMY_EXPRESSIONS: usize = 32;

/// Maximum BlendShape morph bindings per expression toggle.
pub const MAX_ALCHEMY_EXPRESSION_BINDINGS: usize = 8;

/// Maximum Submesh visibility toggles per expression toggle.
pub const MAX_ALCHEMY_SUBMESH_TOGGLES: usize = 8;

/// Minimum allowed `eye_height_m` (meters).
pub const MIN_EYE_HEIGHT_M: f32 = 0.2;

/// Maximum allowed `eye_height_m` (meters).
pub const MAX_EYE_HEIGHT_M: f32 = 3.0;

/// Override arbitration mode for blink / mouth channels in an `ALCHEMY_avatar` expression toggle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlchemyOverrideMode {
    #[default]
    None,
    Block,
    Blend,
}

impl AlchemyOverrideMode {
    pub(super) fn from_str_lossy(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "block" => Some(Self::Block),
            "blend" => Some(Self::Blend),
            _ => None,
        }
    }
}

/// Single named BlendShape binding in an `ALCHEMY_avatar` expression toggle.
#[derive(Clone, Debug, PartialEq)]
pub struct AlchemyMorphBindingSpec {
    pub target_name: String,
    pub weight: f32,
}

/// Single Submesh visibility toggle in an `ALCHEMY_avatar` expression toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlchemySubmeshToggleSpec {
    pub submesh_index: usize,
    pub visible: bool,
}

/// Modular Avatar / VRC expression menu toggle extracted from `ALCHEMY_avatar.expressions`.
#[derive(Clone, Debug, PartialEq)]
pub struct AlchemyExpressionToggleSpec {
    pub id: u32,
    pub name: String,
    pub exclusive_group: Option<u8>,
    pub default_active: bool,
    pub override_blink: AlchemyOverrideMode,
    pub override_mouth: AlchemyOverrideMode,
    pub morph_bindings: Vec<AlchemyMorphBindingSpec>,
    pub submesh_toggles: Vec<AlchemySubmeshToggleSpec>,
}

/// Validated `ALCHEMY_avatar` v1 extension metadata extracted from a glTF JSON document.
#[derive(Clone, Debug, PartialEq)]
pub struct AlchemyAvatarExtension {
    pub schema_version: u32,
    pub eye_height_m: Option<f32>,
    pub liltoon_materials: BTreeMap<usize, LilToonImportResult>,
    pub expressions: Vec<AlchemyExpressionToggleSpec>,
    pub exporter_warnings: Vec<String>,
}
