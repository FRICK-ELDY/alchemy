//! `ConeMesh` procedural mesh component specification (`Assets / Procedural Meshes`, s-926).
//!
//! Guarantees:
//! - Defines finite positive `Radius` (`F32Positive`, field `3300`), finite positive `Height`
//!   (`F32Positive`, field `3301`), and bounded `Sides` preset (`U32Enum`, field `3302`:
//!   `0 = Low (12)`, `1 = Medium (24)`, `2 = High (36)`).
//! - All field IDs reside in the `ComponentKind::ConeMesh = 33` band (`3300..=3399`).
//! - Canonical local geometry: apex at `(0, +height / 2, 0)`, circular base at `y = -height / 2`
//!   with radius `radius` centered on the local origin.
//! - Pure asset provider (`arena_summary_bit = None`).
//!
//! Non-guarantees:
//! - Frustum / truncated cones (`RadiusTop`), arbitrary runtime side counts, or GPU buffer
//!   allocation (handled by client scene).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32_prop, decode_u32_prop, encode_f32_prop, encode_u32_prop, validate_positive_f32,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default `ConeMesh` base radius in meters when unset.
pub const CONE_MESH_DEFAULT_RADIUS: f32 = 0.5;

/// Default `ConeMesh` full height in meters when unset.
pub const CONE_MESH_DEFAULT_HEIGHT: f32 = 1.0;

/// Default `ConeMesh` tessellation preset index (`1 = Medium`).
pub const CONE_MESH_DEFAULT_SIDES_PRESET: u32 = 1;

/// UI labels for `ConeMesh` `Sides` enum presets (`0..=2`).
pub const CONE_MESH_SIDES_PRESET_LABELS: &[&str] = &["Low", "Medium", "High"];

/// Side segment counts mapped 1:1 to [`CONE_MESH_SIDES_PRESET_LABELS`].
pub const CONE_MESH_SIDES_COUNTS: [u32; 3] = [12, 24, 36];

/// Map a wire `CONE_MESH_SIDES` preset (`0..=2`) to its canonical side segment count.
///
/// Fail-closed: returns `None` for any out-of-range preset value.
#[inline]
pub const fn cone_sides_count_for_preset(preset: u32) -> Option<u32> {
    let idx = preset as usize;
    if idx < CONE_MESH_SIDES_COUNTS.len() {
        Some(CONE_MESH_SIDES_COUNTS[idx])
    } else {
        None
    }
}

/// Map a canonical `ConeMesh` side count (`12 | 24 | 36`) back to its preset index
/// (`0..3`) for zero-alloc GPU buffer lookup.
///
/// Fail-closed: returns `None` for any unsupported side count.
#[inline]
pub const fn cone_preset_index_for_sides(sides: u32) -> Option<usize> {
    let mut i = 0;
    while i < CONE_MESH_SIDES_COUNTS.len() {
        if CONE_MESH_SIDES_COUNTS[i] == sides {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn validate_cone_sides_preset(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(p) if cone_sides_count_for_preset(*p).is_some())
}

/// Sparse field specifications for [`ComponentKind::ConeMesh`].
static CONE_MESH_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::CONE_MESH_RADIUS,
        label: "Radius",
        kind: FieldValueKind::F32Positive,
        default_value: || PropValue::F32(CONE_MESH_DEFAULT_RADIUS),
        validate: validate_positive_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::CONE_MESH_HEIGHT,
        label: "Height",
        kind: FieldValueKind::F32Positive,
        default_value: || PropValue::F32(CONE_MESH_DEFAULT_HEIGHT),
        validate: validate_positive_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::CONE_MESH_SIDES,
        label: "Sides",
        kind: FieldValueKind::U32Enum {
            labels: CONE_MESH_SIDES_PRESET_LABELS,
        },
        default_value: || PropValue::U32(CONE_MESH_DEFAULT_SIDES_PRESET),
        validate: validate_cone_sides_preset,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::ConeMesh`].
pub static CONE_MESH_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::ConeMesh,
    title: "ConeMesh",
    role: ComponentRole::Mesh,
    category: ComponentCategory::Assets,
    category_path: &["Assets", "Procedural Meshes"],
    arena_summary_bit: None,
    fields: CONE_MESH_FIELD_SPECS,
};
