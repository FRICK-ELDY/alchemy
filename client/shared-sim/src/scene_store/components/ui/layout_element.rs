//! `LayoutElement` component specification (`UI / Layout` category, band `2100..=2199` · s-866).
//!
//! Guarantees:
//! - Defines bounded intrinsic sizing constraints (`MinWidth`, `MinHeight`, `PreferredWidth`,
//!   `PreferredHeight` in `-1.0..=4096.0`; `FlexibleWidth`, `FlexibleHeight` in `-1.0..=100.0`,
//!   where `< 0` means unset) and `IgnoreLayout` (`bool`, default `false`).
//! - Rejects non-finite or out-of-range values fail-closed.
//!
//! Non-guarantees:
//! - 2-pass layout execution solver (implemented in `world_ui` / s-867).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_bool_prop, decode_f32_prop, encode_bool_prop, encode_f32_prop, validate_any_bool,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Sentinel value indicating an unset `LayoutElement` sizing constraint (`-1.0`).
pub const LAYOUT_ELEMENT_UNSET: f32 = -1.0;
/// Maximum virtual-pixel size for `Min` / `Preferred` constraints (`4096.0`).
pub const LAYOUT_ELEMENT_MAX_SIZE_PX: f32 = 4096.0;
/// Maximum weight for `Flexible` sizing constraints (`100.0`).
pub const LAYOUT_ELEMENT_MAX_FLEX: f32 = 100.0;

fn validate_size_px(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32(s) if s.is_finite() && (LAYOUT_ELEMENT_UNSET..=LAYOUT_ELEMENT_MAX_SIZE_PX).contains(s)
    )
}

fn validate_flex(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32(f) if f.is_finite() && (LAYOUT_ELEMENT_UNSET..=LAYOUT_ELEMENT_MAX_FLEX).contains(f)
    )
}

/// Sparse field specifications for [`ComponentKind::LayoutElement`].
pub static LAYOUT_ELEMENT_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::LAYOUT_ELEMENT_MIN_WIDTH,
        label: "Min Width",
        kind: FieldValueKind::F32Range {
            min: LAYOUT_ELEMENT_UNSET,
            max: LAYOUT_ELEMENT_MAX_SIZE_PX,
        },
        default_value: || PropValue::F32(LAYOUT_ELEMENT_UNSET),
        validate: validate_size_px,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LAYOUT_ELEMENT_MIN_HEIGHT,
        label: "Min Height",
        kind: FieldValueKind::F32Range {
            min: LAYOUT_ELEMENT_UNSET,
            max: LAYOUT_ELEMENT_MAX_SIZE_PX,
        },
        default_value: || PropValue::F32(LAYOUT_ELEMENT_UNSET),
        validate: validate_size_px,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LAYOUT_ELEMENT_PREFERRED_WIDTH,
        label: "Pref Width",
        kind: FieldValueKind::F32Range {
            min: LAYOUT_ELEMENT_UNSET,
            max: LAYOUT_ELEMENT_MAX_SIZE_PX,
        },
        default_value: || PropValue::F32(LAYOUT_ELEMENT_UNSET),
        validate: validate_size_px,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LAYOUT_ELEMENT_PREFERRED_HEIGHT,
        label: "Pref Height",
        kind: FieldValueKind::F32Range {
            min: LAYOUT_ELEMENT_UNSET,
            max: LAYOUT_ELEMENT_MAX_SIZE_PX,
        },
        default_value: || PropValue::F32(LAYOUT_ELEMENT_UNSET),
        validate: validate_size_px,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_WIDTH,
        label: "Flex Width",
        kind: FieldValueKind::F32Range {
            min: LAYOUT_ELEMENT_UNSET,
            max: LAYOUT_ELEMENT_MAX_FLEX,
        },
        default_value: || PropValue::F32(LAYOUT_ELEMENT_UNSET),
        validate: validate_flex,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_HEIGHT,
        label: "Flex Height",
        kind: FieldValueKind::F32Range {
            min: LAYOUT_ELEMENT_UNSET,
            max: LAYOUT_ELEMENT_MAX_FLEX,
        },
        default_value: || PropValue::F32(LAYOUT_ELEMENT_UNSET),
        validate: validate_flex,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LAYOUT_ELEMENT_IGNORE_LAYOUT,
        label: "Ignore Layout",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(false),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
];

/// Static component specification for [`ComponentKind::LayoutElement`].
pub static LAYOUT_ELEMENT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::LayoutElement,
    title: "LayoutElement",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Layout"],
    arena_summary_bit: None,
    fields: LAYOUT_ELEMENT_FIELD_SPECS,
};
