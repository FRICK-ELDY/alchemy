//! `SceneInspector` component specification (`UI` category, band `2900..=2999` · s-886).
//!
//! Guarantees:
//! - Defines `RootEntity` (`2900`) and `SelectedEntity` (`2901`) as `EntityRef` (`0` = unset)
//!   so a shared room `SceneStore` Slot (`ObjectRoot` + `Canvas` + driven `BoxCollider` +
//!   `Grabbable` + `SceneInspector`) represents a live spatial inspector panel.
//! - Rejects malformed wire payloads fail-closed via [`decode_entity_ref_prop`].
//!
//! Non-guarantees:
//! - Ring 2 summary bit projection (`arena_summary_bit = None`).
//! - Multi-panel conflict arbitration or room permission gates (see s-887).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_entity_ref_prop, encode_entity_ref_prop, validate_entity_ref, ComponentCategory,
    ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Sparse field specifications for [`ComponentKind::SceneInspector`].
pub static SCENE_INSPECTOR_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::SCENE_INSPECTOR_ROOT_ENTITY,
        label: "Root Entity",
        kind: FieldValueKind::EntityRef,
        default_value: || PropValue::EntityRef(0),
        validate: validate_entity_ref,
        wire_encode: encode_entity_ref_prop,
        wire_decode: decode_entity_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY,
        label: "Selected Entity",
        kind: FieldValueKind::EntityRef,
        default_value: || PropValue::EntityRef(0),
        validate: validate_entity_ref,
        wire_encode: encode_entity_ref_prop,
        wire_decode: decode_entity_ref_prop,
    },
];

/// Static component specification for [`ComponentKind::SceneInspector`].
pub static SCENE_INSPECTOR_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::SceneInspector,
    title: "SceneInspector",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI"],
    arena_summary_bit: None,
    fields: SCENE_INSPECTOR_FIELD_SPECS,
};
