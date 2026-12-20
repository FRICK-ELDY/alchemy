//! `ContextRadialRoot` marker component specification (`UI` category, band `3000..=3099` reserved · s-888).
//!
//! Guarantees:
//! - Marker component with no sparse fields (`Enabled` is controlled via `SetComponentEnabled`).
//! - Identifies the root Slot of a shared Context Radial UIX subtree for `host-server` ACL
//!   (`CoEditor` `SpawnPrefab` self-owned scope exception and `Privileged` op-restriction / `Despawn`-only
//!   moderation exception) and client-side owner-only pointer filtering.
//!
//! Non-guarantees:
//! - Ring 2 summary bit projection (`arena_summary_bit = None`).

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{ComponentCategory, ComponentSpec, FieldSpec};

/// ContextRadialRoot: marker only (no sparse fields; band `3000..=3099` reserved · s-888).
static CONTEXT_RADIAL_ROOT_FIELD_SPECS: &[FieldSpec] = &[];

/// Static component specification for [`ComponentKind::ContextRadialRoot`].
pub static CONTEXT_RADIAL_ROOT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::ContextRadialRoot,
    title: "ContextRadialRoot",
    role: ComponentRole::Marker,
    category: ComponentCategory::UI,
    category_path: &["UI"],
    arena_summary_bit: None,
    fields: CONTEXT_RADIAL_ROOT_FIELD_SPECS,
};
