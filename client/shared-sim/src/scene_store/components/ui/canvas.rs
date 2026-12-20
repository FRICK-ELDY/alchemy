//! `Canvas` component specification (`UI` category, band `1100..=1199`).
//!
//! Guarantees:
//! - Defines bounded physical dimensions (meters), virtual pixel resolution, background RGBA,
//!   and laser interactability toggle for a world-space UI board.
//! - Rejects non-finite, non-positive, or out-of-range dimensions fail-closed.
//!
//! Non-guarantees:
//! - Multi-canvas nesting or 3D physics colliders (rendered as 1 OBB panel in `world_ui`).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_bool_prop, decode_component_ref_prop, decode_f32_prop, decode_f32x4_prop,
    encode_bool_prop, encode_component_ref_prop, encode_f32_prop, encode_f32x4_prop,
    validate_any_bool, validate_color_rgba, validate_component_ref, ComponentCategory,
    ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default physical width in meters for [`ComponentKind::Canvas`].
pub const UI_CANVAS_DEFAULT_WIDTH_M: f32 = 1.0;
/// Default physical height in meters for [`ComponentKind::Canvas`].
pub const UI_CANVAS_DEFAULT_HEIGHT_M: f32 = 0.6;
/// Default virtual pixel width for [`ComponentKind::Canvas`].
pub const UI_CANVAS_DEFAULT_RES_X: f32 = 640.0;
/// Default virtual pixel height for [`ComponentKind::Canvas`].
pub const UI_CANVAS_DEFAULT_RES_Y: f32 = 384.0;
/// Default dark smoke background RGBA for [`ComponentKind::Canvas`].
pub const UI_CANVAS_DEFAULT_BG_COLOR: [f32; 4] = [0.08, 0.09, 0.12, 0.92];

fn validate_canvas_meters(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(m) if m.is_finite() && (0.05..=20.0).contains(m))
}

fn validate_canvas_res(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(px) if px.is_finite() && (64.0..=4096.0).contains(px))
}

/// Sparse field specifications for [`ComponentKind::Canvas`].
pub static UI_CANVAS_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::UI_CANVAS_WIDTH_M,
        label: "Width (m)",
        kind: FieldValueKind::F32Range {
            min: 0.05,
            max: 20.0,
        },
        default_value: || PropValue::F32(UI_CANVAS_DEFAULT_WIDTH_M),
        validate: validate_canvas_meters,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_CANVAS_HEIGHT_M,
        label: "Height (m)",
        kind: FieldValueKind::F32Range {
            min: 0.05,
            max: 20.0,
        },
        default_value: || PropValue::F32(UI_CANVAS_DEFAULT_HEIGHT_M),
        validate: validate_canvas_meters,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_CANVAS_RES_X,
        label: "Res X",
        kind: FieldValueKind::F32Range {
            min: 64.0,
            max: 4096.0,
        },
        default_value: || PropValue::F32(UI_CANVAS_DEFAULT_RES_X),
        validate: validate_canvas_res,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_CANVAS_RES_Y,
        label: "Res Y",
        kind: FieldValueKind::F32Range {
            min: 64.0,
            max: 4096.0,
        },
        default_value: || PropValue::F32(UI_CANVAS_DEFAULT_RES_Y),
        validate: validate_canvas_res,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_CANVAS_BG_COLOR,
        label: "Background",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(UI_CANVAS_DEFAULT_BG_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_CANVAS_INTERACTABLE,
        label: "Interactable",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(true),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::UI_CANVAS_COLLIDER,
        label: "Collider",
        kind: FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Collider),
        },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
];

/// Static component specification for [`ComponentKind::Canvas`].
pub static UI_CANVAS_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::Canvas,
    title: "Canvas",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI"],
    arena_summary_bit: None,
    fields: UI_CANVAS_FIELD_SPECS,
};
