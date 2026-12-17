//! `Grabbable` component specification (`Interaction`, s-714 / s-715 / s-769).
//!
//! Guarantees:
//! - Defines `Scalable` boolean toggle and projects Ring 2 `COMP_GRABBABLE` summary bit.
//!
//! Non-guarantees:
//! - Standalone grab without an enabled Collider in the enclosing `ObjectRoot` scope.

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_bool_prop, encode_bool_prop, validate_any_bool, ComponentCategory, ComponentSpec,
    FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Sparse field specifications for [`ComponentKind::Grabbable`].
static GRABBABLE_FIELD_SPECS: &[FieldSpec] = &[FieldSpec {
    field_id: edit_field_id::GRABBABLE_SCALABLE,
    label: "Scalable",
    kind: FieldValueKind::Bool,
    default_value: || PropValue::Bool(true),
    validate: validate_any_bool,
    wire_encode: encode_bool_prop,
    wire_decode: decode_bool_prop,
}];

/// Static component specification for [`ComponentKind::Grabbable`].
pub static GRABBABLE_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::Grabbable,
    title: "Grabbable",
    role: ComponentRole::Grab,
    category: ComponentCategory::Interaction,
    category_path: &["Interaction"],
    arena_summary_bit: Some(crate::sim_arena::COMP_GRABBABLE),
    fields: GRABBABLE_FIELD_SPECS,
};
