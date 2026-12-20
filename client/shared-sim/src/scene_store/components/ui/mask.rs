//! `Mask` component specification (`UI / Graphics` category, band `2200..=2299` · s-866).
//!
//! Guarantees:
//! - Defines `ShowMaskGraphic` (`bool`, default `true`) for 0-DrawCall `clip_rect` intersection
//!   clipping of descendant UI primitives.
//!
//! Non-guarantees:
//! - Stencil-buffer non-rectangular masking or runtime clip propagation (implemented in `world_ui` / s-867).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_bool_prop, encode_bool_prop, validate_any_bool, ComponentCategory, ComponentSpec,
    FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Sparse field specifications for [`ComponentKind::Mask`].
pub static MASK_FIELD_SPECS: &[FieldSpec] = &[FieldSpec {
    field_id: edit_field_id::MASK_SHOW_MASK_GRAPHIC,
    label: "Show Graphic",
    kind: FieldValueKind::Bool,
    default_value: || PropValue::Bool(true),
    validate: validate_any_bool,
    wire_encode: encode_bool_prop,
    wire_decode: decode_bool_prop,
}];

/// Static component specification for [`ComponentKind::Mask`].
pub static MASK_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::Mask,
    title: "Mask",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Graphics"],
    arena_summary_bit: None,
    fields: MASK_FIELD_SPECS,
};
