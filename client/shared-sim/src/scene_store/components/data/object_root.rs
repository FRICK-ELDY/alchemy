//! `ObjectRoot` boundary marker component specification (`Data`, s-714 / s-735 / s-769).
//!
//! Guarantees:
//! - Marker component with no sparse fields (`Enabled` is controlled via `SetComponentEnabled`).
//! - Defines exclusive object scope boundary for Grab / Collider resolution.
//!
//! Non-guarantees:
//! - Ring 2 summary bit projection (`arena_summary_bit = None`).

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{ComponentCategory, ComponentSpec, FieldSpec};

/// ObjectRoot: marker only (Enabled via `SetComponentEnabled`; no sparse fields · s-714).
static OBJECT_ROOT_FIELD_SPECS: &[FieldSpec] = &[];

/// Static component specification for [`ComponentKind::ObjectRoot`].
pub static OBJECT_ROOT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::ObjectRoot,
    title: "ObjectRoot",
    role: ComponentRole::Marker,
    category: ComponentCategory::Data,
    category_path: &["Data"],
    arena_summary_bit: None,
    fields: OBJECT_ROOT_FIELD_SPECS,
};
