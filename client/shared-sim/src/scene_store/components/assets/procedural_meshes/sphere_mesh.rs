//! `SphereMesh` procedural mesh component specification (`Assets / Procedural Meshes`, s-772).
//!
//! Guarantees:
//! - Defines finite positive `Radius` (`F32Positive`, field `900`) and bounded `Segments` preset
//!   (`U32Enum`, field `901`: `0 = Low (12)`, `1 = Medium (24)`, `2 = High (36)`).
//! - Both field IDs reside in the `ComponentKind::SphereMesh = 9` band (`900..=999`).
//! - Pure asset provider (`arena_summary_bit = None`).
//!
//! Non-guarantees:
//! - Arbitrary runtime tessellation counts or GPU buffer allocation (handled by client scene).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32_prop, decode_u32_prop, encode_f32_prop, encode_u32_prop, validate_positive_f32,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default `SphereMesh` radius in meters when unset.
pub const SPHERE_MESH_DEFAULT_RADIUS: f32 = 0.5;

/// Default `SphereMesh` tessellation preset index (`1 = Medium`).
pub const SPHERE_MESH_DEFAULT_SEGMENTS_PRESET: u32 = 1;

/// UI labels for `SphereMesh` `Segments` enum presets (`0..=2`).
pub const SPHERE_MESH_SEGMENT_PRESET_LABELS: &[&str] = &["Low", "Medium", "High"];

/// Longitude segment counts mapped 1:1 to [`SPHERE_MESH_SEGMENT_PRESET_LABELS`].
pub const SPHERE_MESH_SEGMENT_COUNTS: [u32; 3] = [12, 24, 36];

/// Map a wire `SPHERE_MESH_SEGMENTS` preset (`0..=2`) to its canonical longitude segment count.
///
/// Fail-closed: returns `None` for any out-of-range preset value.
#[inline]
pub const fn sphere_segment_count_for_preset(preset: u32) -> Option<u32> {
    let idx = preset as usize;
    if idx < SPHERE_MESH_SEGMENT_COUNTS.len() {
        Some(SPHERE_MESH_SEGMENT_COUNTS[idx])
    } else {
        None
    }
}

/// Map a canonical `SphereMesh` longitude segment count (`12 | 24 | 36`) back to its preset index
/// (`0..3`) for zero-alloc GPU buffer lookup.
///
/// Fail-closed: returns `None` for any unsupported segment count.
#[inline]
pub const fn sphere_preset_index_for_segments(segments: u32) -> Option<usize> {
    let mut i = 0;
    while i < SPHERE_MESH_SEGMENT_COUNTS.len() {
        if SPHERE_MESH_SEGMENT_COUNTS[i] == segments {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn validate_sphere_segments_preset(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(p) if sphere_segment_count_for_preset(*p).is_some())
}

/// Sparse field specifications for [`ComponentKind::SphereMesh`].
static SPHERE_MESH_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::SPHERE_MESH_RADIUS,
        label: "Radius",
        kind: FieldValueKind::F32Positive,
        default_value: || PropValue::F32(SPHERE_MESH_DEFAULT_RADIUS),
        validate: validate_positive_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SPHERE_MESH_SEGMENTS,
        label: "Segments",
        kind: FieldValueKind::U32Enum {
            labels: SPHERE_MESH_SEGMENT_PRESET_LABELS,
        },
        default_value: || PropValue::U32(SPHERE_MESH_DEFAULT_SEGMENTS_PRESET),
        validate: validate_sphere_segments_preset,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::SphereMesh`].
pub static SPHERE_MESH_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::SphereMesh,
    title: "SphereMesh",
    role: ComponentRole::Mesh,
    category: ComponentCategory::Assets,
    category_path: &["Assets", "Procedural Meshes"],
    arena_summary_bit: None,
    fields: SPHERE_MESH_FIELD_SPECS,
};
