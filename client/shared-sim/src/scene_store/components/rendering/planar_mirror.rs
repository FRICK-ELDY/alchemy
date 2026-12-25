//! `PlanarMirror` component specification (`Rendering`).
//!
//! Guarantees:
//! - Defines bounded `MaxDistance` (`0.5..=100.0` m, default `10.0`), `ResolutionScale`
//!   (`0.125..=1.0`, default `0.5`), and `LayerMode` (`0 = AvatarsOnly`, default `0`).
//! - All field IDs reside in the `ComponentKind::PlanarMirror = 48` band (`4800..=4899`).
//! - Unknown layer mode discriminants or out-of-range / non-finite floats fail closed.
//! - Uses `ComponentRole::Marker` so attaching `PlanarMirror` alongside `MeshRenderer` +
//!   `QuadMesh` never shadows `entity_renderer_view`'s `ComponentRole::Renderer` lookup.
//!
//! Non-guarantees:
//! - Full-world reflection layers, recursive mirror-in-mirror reflection, or GPU RTT allocation
//!   (bounded client-side in `SceneGpu`).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32_prop, decode_u32_prop, encode_f32_prop, encode_u32_prop, ComponentCategory,
    ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Minimum allowed camera activation distance for [`ComponentKind::PlanarMirror`] in meters.
pub const PLANAR_MIRROR_MIN_MAX_DISTANCE: f32 = 0.5;

/// Default camera activation distance for [`ComponentKind::PlanarMirror`] in meters.
pub const PLANAR_MIRROR_DEFAULT_MAX_DISTANCE: f32 = 10.0;

/// Maximum allowed camera activation distance for [`ComponentKind::PlanarMirror`] in meters.
pub const PLANAR_MIRROR_MAX_MAX_DISTANCE: f32 = 100.0;

/// Minimum allowed offscreen RTT resolution scale for [`ComponentKind::PlanarMirror`].
pub const PLANAR_MIRROR_MIN_RESOLUTION_SCALE: f32 = 0.125;

/// Default offscreen RTT resolution scale for [`ComponentKind::PlanarMirror`].
pub const PLANAR_MIRROR_DEFAULT_RESOLUTION_SCALE: f32 = 0.5;

/// Maximum allowed offscreen RTT resolution scale for [`ComponentKind::PlanarMirror`].
pub const PLANAR_MIRROR_MAX_RESOLUTION_SCALE: f32 = 1.0;

/// Default wire discriminant for [`PlanarMirrorLayerMode::AvatarsOnly`].
pub const PLANAR_MIRROR_DEFAULT_LAYER_MODE: u32 = 0;

/// Inspector enum labels for `PLANAR_MIRROR_LAYER_MODE`.
pub const PLANAR_MIRROR_LAYER_MODE_LABELS: &[&str] = &["AvatarsOnly"];

/// Reflection layer budget mode for a [`ComponentKind::PlanarMirror`] surface.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PlanarMirrorLayerMode {
    /// Reflect avatars and avatar rigs only (Phase 1 low-cost budget; skips world geometry).
    #[default]
    AvatarsOnly = 0,
}

impl PlanarMirrorLayerMode {
    /// Wire `u32` discriminant.
    #[inline]
    #[must_use]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }

    /// Parse from wire `u32` discriminant (unknown values fail closed with `None`).
    #[inline]
    #[must_use]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::AvatarsOnly),
            _ => None,
        }
    }
}

/// Validated value-type projection of an enabled [`ComponentKind::PlanarMirror`] component.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanarMirrorView {
    /// Maximum camera distance in meters at which the mirror pass activates.
    pub max_distance: f32,
    /// Offscreen RTT scale relative to the active render target (`0.125..=1.0`).
    pub resolution_scale: f32,
    /// Reflection layer filter mode.
    pub layer_mode: PlanarMirrorLayerMode,
}

impl PlanarMirrorView {
    /// True when all numeric parameters are finite and within their spec bounds.
    #[inline]
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.max_distance.is_finite()
            && (PLANAR_MIRROR_MIN_MAX_DISTANCE..=PLANAR_MIRROR_MAX_MAX_DISTANCE)
                .contains(&self.max_distance)
            && self.resolution_scale.is_finite()
            && (PLANAR_MIRROR_MIN_RESOLUTION_SCALE..=PLANAR_MIRROR_MAX_RESOLUTION_SCALE)
                .contains(&self.resolution_scale)
    }
}

fn validate_max_distance(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32(d)
            if d.is_finite()
                && (PLANAR_MIRROR_MIN_MAX_DISTANCE..=PLANAR_MIRROR_MAX_MAX_DISTANCE).contains(d)
    )
}

fn validate_resolution_scale(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32(s)
            if s.is_finite()
                && (PLANAR_MIRROR_MIN_RESOLUTION_SCALE..=PLANAR_MIRROR_MAX_RESOLUTION_SCALE)
                    .contains(s)
    )
}

fn validate_layer_mode(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(m) if PlanarMirrorLayerMode::from_u32(*m).is_some())
}

/// Sparse field specifications for [`ComponentKind::PlanarMirror`].
pub static PLANAR_MIRROR_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::PLANAR_MIRROR_MAX_DISTANCE,
        label: "MaxDistance",
        kind: FieldValueKind::F32Range {
            min: PLANAR_MIRROR_MIN_MAX_DISTANCE,
            max: PLANAR_MIRROR_MAX_MAX_DISTANCE,
        },
        default_value: || PropValue::F32(PLANAR_MIRROR_DEFAULT_MAX_DISTANCE),
        validate: validate_max_distance,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::PLANAR_MIRROR_RESOLUTION_SCALE,
        label: "ResolutionScale",
        kind: FieldValueKind::F32Range {
            min: PLANAR_MIRROR_MIN_RESOLUTION_SCALE,
            max: PLANAR_MIRROR_MAX_RESOLUTION_SCALE,
        },
        default_value: || PropValue::F32(PLANAR_MIRROR_DEFAULT_RESOLUTION_SCALE),
        validate: validate_resolution_scale,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::PLANAR_MIRROR_LAYER_MODE,
        label: "LayerMode",
        kind: FieldValueKind::U32Enum {
            labels: PLANAR_MIRROR_LAYER_MODE_LABELS,
        },
        default_value: || PropValue::U32(PLANAR_MIRROR_DEFAULT_LAYER_MODE),
        validate: validate_layer_mode,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::PlanarMirror`].
pub static PLANAR_MIRROR_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::PlanarMirror,
    title: "PlanarMirror",
    role: ComponentRole::Marker,
    category: ComponentCategory::Rendering,
    category_path: &["Rendering"],
    arena_summary_bit: None,
    fields: PLANAR_MIRROR_FIELD_SPECS,
};
