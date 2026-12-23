//! `FluxTool` Common Tool marker component specification (`Interaction / Tools`, s-1058).
//!
//! Guarantees:
//! - Marker component with no sparse fields (`Enabled` is controlled via `SetComponentEnabled`).
//! - Identifies a live Slot as a Common Tool (`FluxTool`) without relying on `NODE_NAME`
//!   string matching, surviving user renames while remaining fail-closed when detached or disabled.
//!
//! Non-guarantees:
//! - Ring 2 summary bit projection (`arena_summary_bit = None`).
//! - Tool equip state, raycast behavior, or spatial node operations (owned by `client/app/src/tools/`).

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{ComponentCategory, ComponentSpec, FieldSpec};

/// FluxTool: marker only (no sparse fields; band `4000..=4099` reserved · s-1058).
static FLUX_TOOL_FIELD_SPECS: &[FieldSpec] = &[];

/// Static component specification for [`ComponentKind::FluxTool`].
pub static FLUX_TOOL_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::FluxTool,
    title: "FluxTool",
    role: ComponentRole::Marker,
    category: ComponentCategory::Interaction,
    category_path: &["Interaction", "Tools"],
    arena_summary_bit: None,
    fields: FLUX_TOOL_FIELD_SPECS,
};
