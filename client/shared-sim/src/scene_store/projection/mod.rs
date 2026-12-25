//! Role-based Ring 1 runtime projection helpers (s-715 / s-733 / s-735 / s-737 / s-770 / s-788).
//!
//! Guarantees:
//! - Role-based `ComponentRef` resolve ([`resolve_component_ref_by_role`]): explicit non-zero
//!   ref wins across entities when attached, enabled, live owner, and matching `accepts`
//!   (`Some(role)` = strict role match; `None` = any role for e.g. `Logic`). Missing / detached /
//!   disabled / wrong role / trashed owner fails closed (`None`, no implicit fallback).
//! - Value-type views ([`super::MeshAssetView`] / [`super::ColliderAssetView`] /
//!   [`super::MaterialAssetView`] / [`super::ResolvedRendererView`] / [`super::RigidBodyView`])
//!   abstract rendering, physics, and `SimArena` projection over [`super::ComponentRole`] rather
//!   than concrete kinds like `BoxMesh` / `BoxCollider`.
//! - `MeshRenderer` mesh/material require **non-zero** explicit refs (s-734; `0`/unset = unresolved = no draw);
//!   body / Grab scope mediation ([`entity_enclosing_body_or_object_root`] · s-788) prefers the
//!   nearest enclosing valid `RigidBody` (cutting nested `RigidBody` subtrees) and falls back to
//!   `ObjectRoot` (s-735) so physics bodies and Grab move targets never split;
//!   Material-only `HALF_EXTENT` draw fallback **removed** (s-737; [`MATERIAL_ONLY_DRAW_FALLBACK_RETENTION`]).
//!
//! Non-guarantees: multi-Material lists; BakeMesh; anisotropic host CuboidBoxes
//! (uniform max-axis half-extent mirror); unlimited ancestor Collider scan
//! outside ObjectRoot; auto-upgrade of Manifest-only cuboids to MeshRenderer.

mod asset_views;
mod avatar_views;
mod body_scope;
mod canvas_drive;
mod draw;
mod lil_toon_view;
mod mirror_views;
mod resolve;
mod shader_views;
mod texture_views;

#[cfg(test)]
mod tests;

pub use asset_views::{
    collider_asset_view, entity_box_collider_half_extents, entity_box_collider_offset,
    entity_box_mesh_half_extents, entity_collider_asset_view, entity_material_asset_view,
    entity_mesh_asset_view, entity_procedural_bounds_half_extents,
    entity_procedural_bounds_projection, entity_procedural_bounds_with_offset_projection,
    entity_procedural_box_half_extents, entity_rigid_body_view, material_asset_view,
    mesh_asset_view, rigid_body_view, scene_contains_blob_blake3, static_mesh_asset_uri,
    uniform_half_extent,
};
pub use avatar_views::{
    avatar_root_asset_uri, avatar_root_owner_sub, avatar_root_view, avatar_wearer_asset_uri,
    avatar_wearer_view, entity_avatar_root_owner_sub, entity_avatar_root_view,
    entity_avatar_wearer_view,
};
pub use body_scope::{
    entity_collider_promote_target, entity_component_grabbable,
    entity_enclosing_body_or_object_root, entity_enclosing_object_root,
    entity_enclosing_rigid_body, entity_grab_hit_collider_view, entity_grab_hit_half_extent,
    entity_object_root_collider_half_extent, entity_object_root_collider_view,
    entity_procedural_box_promote_target,
};
pub use canvas_drive::{
    canvas_driven_target_collider_id, is_box_collider_field_driven,
    resolve_canvas_driven_box_collider, DrivenBoxCollider, UI_CANVAS_DRIVEN_COLLIDER_HALF_Z,
};
pub use draw::{
    collect_resolved_static_mesh_uris, entity_material_only_fallback_half_extent,
    entity_mesh_renderer_draw_half_extent, entity_projected_draw_half_extent,
    entity_projected_draw_mesh, entity_renderer_view, MATERIAL_ONLY_DRAW_FALLBACK_RETENTION,
};
pub use lil_toon_view::lil_toon_material_view;
pub use mirror_views::{entity_planar_mirror_view, planar_mirror_view};
pub use resolve::{
    entity_first_enabled_component_by_role, entity_has_component_authoring_role,
    entity_has_enabled_kind, entity_has_enabled_role, resolve_component_ref,
    resolve_component_ref_by_role, resolve_same_entity_component_ref,
    resolve_same_entity_component_ref_by_role,
};
pub use shader_views::{entity_shader_asset_view, shader_asset_view};
pub use texture_views::{
    collect_resolved_texture_2d_requests, entity_texture_2d_asset_view, texture_2d_asset_uri,
    texture_2d_asset_view, ResolvedTexture2DRequest,
};
