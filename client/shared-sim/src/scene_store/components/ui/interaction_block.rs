//! `InteractionBlock` component specification (`UI / Interaction` category, band `2600..=2699` · s-868).
//!
//! Guarantees:
//! - Defines ray-blocking toggle (`BlocksRays`, default `true`) and laser cursor affordance hint
//!   (`CursorKind`: `0 = Default`, `1 = Interaction`, `2 = Slider`) with fail-closed validation.
//!
//! Non-guarantees:
//! - Cross-canvas occlusion (handled by 3D canvas ray distance `t`).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_bool_prop, decode_u32_prop, encode_bool_prop, encode_u32_prop, validate_any_bool,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

fn validate_cursor_kind(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(0..=2))
}

/// Sparse field specifications for [`ComponentKind::InteractionBlock`].
pub static INTERACTION_BLOCK_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::INTERACTION_BLOCK_BLOCKS_RAYS,
        label: "Blocks Rays",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(true),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::INTERACTION_BLOCK_CURSOR_KIND,
        label: "Cursor Kind",
        kind: FieldValueKind::U32Enum {
            labels: &["Default", "Interaction", "Slider"],
        },
        default_value: || PropValue::U32(0),
        validate: validate_cursor_kind,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::InteractionBlock`].
pub static INTERACTION_BLOCK_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::InteractionBlock,
    title: "InteractionBlock",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Interaction"],
    arena_summary_bit: None,
    fields: INTERACTION_BLOCK_FIELD_SPECS,
};
