//! Edit-lane reject codes, `EditSetField` field IDs, and wire enum value validators.
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Preserves all public re-exports (`edit_reject`, `edit_field_id`, and enum validator modules).
//!
//! Non-guarantees:
//! - Value encoding/decoding or BLAKE3 hashing (see [`crate::edit_field`]).

mod avatar_ids;
mod enums;
mod ids;
mod lil_toon_ids;
mod reject;
mod ui_phase_b_ids;

pub use enums::{
    liltoon_cull_mode, liltoon_render_mode, matcap_blend_mode, node_browser_domain, primitive_kind,
    shader_mode, texture_color_space, texture_filter_mode, texture_wrap_mode,
};
pub use ids::edit_field_id;
pub use reject::edit_reject;
