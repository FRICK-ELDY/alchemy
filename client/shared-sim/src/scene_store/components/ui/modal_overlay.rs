//! `ModalOverlay` component specification (`UI / Interaction` category, band `4300..=4399` · s-1119).
//!
//! Guarantees:
//! - Defines modal activation (`Active`), backdrop dim RGBA (`DimColor`), backdrop click-to-close
//!   hint (`CloseOnBackdrop`), and stacking priority (`ZOrder` in `0..=1000`) with fail-closed validation.
//!
//! Non-guarantees:
//! - Top-most render ordering or background hit-blocking (enforced in `client/app/src/world_ui`).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_bool_prop, decode_f32x4_prop, decode_u32_prop, encode_bool_prop, encode_f32x4_prop,
    encode_u32_prop, validate_any_bool, validate_color_rgba, ComponentCategory, ComponentSpec,
    FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default backdrop dim RGBA for [`ComponentKind::ModalOverlay`].
pub const MODAL_OVERLAY_DEFAULT_DIM_COLOR: [f32; 4] = [0.02, 0.03, 0.05, 0.55];
/// Default stacking Z-order for [`ComponentKind::ModalOverlay`].
pub const MODAL_OVERLAY_DEFAULT_Z_ORDER: u32 = 100;
/// Maximum allowed stacking Z-order for [`ComponentKind::ModalOverlay`].
pub const MODAL_OVERLAY_MAX_Z_ORDER: u32 = 1000;

fn validate_z_order(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(z) if *z <= MODAL_OVERLAY_MAX_Z_ORDER)
}

/// Sparse field specifications for [`ComponentKind::ModalOverlay`].
pub static MODAL_OVERLAY_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::MODAL_OVERLAY_ACTIVE,
        label: "Active",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(true),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::MODAL_OVERLAY_DIM_COLOR,
        label: "Dim Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(MODAL_OVERLAY_DEFAULT_DIM_COLOR),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::MODAL_OVERLAY_CLOSE_ON_BACKDROP,
        label: "Close On Backdrop",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(false),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::MODAL_OVERLAY_Z_ORDER,
        label: "Z Order",
        kind: FieldValueKind::U32Range {
            min: 0,
            max: MODAL_OVERLAY_MAX_Z_ORDER,
        },
        default_value: || PropValue::U32(MODAL_OVERLAY_DEFAULT_Z_ORDER),
        validate: validate_z_order,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::ModalOverlay`].
pub static MODAL_OVERLAY_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::ModalOverlay,
    title: "ModalOverlay",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Interaction"],
    arena_summary_bit: None,
    fields: MODAL_OVERLAY_FIELD_SPECS,
};
