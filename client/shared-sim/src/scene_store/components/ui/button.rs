//! `UiButton` component specification (`UI / Interaction` category, band `1600..=1699`).
//!
//! Guarantees:
//! - Defines hover/press highlight colors and a monotonic `TriggerPulse` counter
//!   (`edit_field_id::UI_BUTTON_PULSE`) that can be wired into `Logic` (`SOURCE_COMPONENT`)
//!   to drive world gimmicks via signed `EditSetField`.
//!
//! Non-guarantees:
//! - Arbitrary client-side callback scripting.

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32x4_prop, decode_u32_prop, encode_f32x4_prop, encode_u32_prop, validate_any_u32,
    validate_color_rgba, ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default hover highlight RGBA for [`ComponentKind::UiButton`].
pub const UI_BUTTON_DEFAULT_HOVER_COLOR: [f32; 4] = [0.28, 0.36, 0.52, 1.0];
/// Default press highlight RGBA for [`ComponentKind::UiButton`].
pub const UI_BUTTON_DEFAULT_PRESS_COLOR: [f32; 4] = [0.20, 0.52, 0.88, 1.0];

/// Sparse field specifications for [`ComponentKind::UiButton`].
pub static UI_BUTTON_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::UI_BUTTON_HOVER_COLOR,
        label: "Hover Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(UI_BUTTON_DEFAULT_HOVER_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_BUTTON_PRESS_COLOR,
        label: "Press Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(UI_BUTTON_DEFAULT_PRESS_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_BUTTON_PULSE,
        label: "Trigger",
        kind: FieldValueKind::TriggerPulse,
        default_value: || PropValue::U32(0),
        validate: validate_any_u32,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::UiButton`].
pub static UI_BUTTON_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::UiButton,
    title: "UI Button",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Interaction"],
    arena_summary_bit: None,
    fields: UI_BUTTON_FIELD_SPECS,
};
