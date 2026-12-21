//! `DevTool` Common Tool marker component specification (`Interaction / Tools`, s-936).
//!
//! Guarantees:
//! - Marker component with no sparse fields (`Enabled` is controlled via `SetComponentEnabled`).
//! - Identifies a live Slot as a Common Tool (`DevTool`) without relying solely on
//!   `NODE_NAME == "DevTool"` string matching, surviving user renames while remaining fail-closed
//!   when detached or disabled.
//!
//! Non-guarantees:
//! - Ring 2 summary bit projection (`arena_summary_bit = None`).
//! - Tool equip state or raycast behavior (owned by `client/app/src/tools/`).

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{ComponentCategory, ComponentSpec, FieldSpec};

/// DevTool: marker only (no sparse fields; band `3500..=3599` reserved · s-936).
static DEV_TOOL_FIELD_SPECS: &[FieldSpec] = &[];

/// Static component specification for [`ComponentKind::DevTool`].
pub static DEV_TOOL_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::DevTool,
    title: "DevTool",
    role: ComponentRole::Marker,
    category: ComponentCategory::Interaction,
    category_path: &["Interaction", "Tools"],
    arena_summary_bit: None,
    fields: DEV_TOOL_FIELD_SPECS,
};
