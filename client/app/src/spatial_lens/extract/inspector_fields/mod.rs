//! Inspector property/component field emission and GPU primitive packing entrypoints.
//!
//! Guarantees: emits Transform / Component / Child・Parent entity rows into `AdaptedViewBuilder` and
//! packs `GpuUiPrim` buffers for Personal Lens (Tier-1 / Tier-2) and demo panels.
//! Non-guarantees: Hierarchy tree layout (see `layout`) or state mutation (see `state`).

mod component_field;
mod driven_field;
pub(in super::super) mod dynamic_shader_params;
mod emit;
pub(in super::super) mod mesh_material_slots;
mod pack;
mod schema_row;

pub(super) use emit::push_inspector_fields;
#[cfg(test)]
pub use pack::pack_personal_lens_with_frame_tier2;
pub use pack::{pack_personal_lens_with_frame, pack_personal_lens_with_frame_tier2_with_held_ref};
