//! Scene Store — SparseSet + Host-Sequenced LWW / cycle reject + SimPatch queue
//! + SoftLease + Trash + 3-layer ID coexistence + op_chain / RoomSnapshot 枠
//!   (x00dd…x00e5).
//!
//! Guarantees: [`SparseSet<T>`] with `index` (hash `EntityId` → dense) /
//! `dense_slots` / `dense_values`; key = [`EntityId`] (`u32`); dense walk of live
//! entries; memory is not sized by the largest entity id (#504);
//! [`SceneStore`] Property-level LWW + cyclic [`CrdtOp::MoveNode`] Reject
//! (No-op); [`OpTimestamp`] with lamport drift reject gate;
//! [`SimPatch`] queue (Spawn/Move auto-enqueue; dense transform via
//! [`SceneStore::enqueue_patch`]) for Arena Step 0 Drain;
//! host boot / physics-ok seed via [`SceneStore::seed_node`] (no patch);
//! host facade node ops via [`SceneStore::apply_sparse`] (LWW, no patch enqueue);
//! s-715 / s-770 component Attach/Detach/Enabled/SetField via [`SceneStore::apply`]
//! (summary + role-projected [`SimPatch::SetProceduralBounds`] enqueue);
//! [`SceneStore::remove_node`] clears orphan parents + enqueues [`SimPatch::FreeSlot`];
//! logical delete = [`CrdtOp::MoveNode`] to [`TRASH_ENTITY_ID`] + [`TrashStore`]
//! count/TTL GC (hard remove via [`SceneStore::remove_node_sparse`]; host Save
//! still projects `pending_despawns`);
//! [`SoftLease`] / [`SoftLeaseTable`] structural edit lock (host gate acquires);
//! 3-layer ID types + [`crate::ids::WireToLocal`] skeleton (x00e4; live path
//! still keys on [`EntityId`]);
//! [`SequencedOp`] / [`fold_op_chain_hash`] / [`RoomSnapshot`] skeleton (x00e5).
//! Non-guarantees: Zenoh edit / Save I/O / tip 採番 (host facade);
//! PROTOCOL_PIN / edit `entity_id` cutover to StableUuid; Dual-auth JWT path
//! (host); physical grab SSoT; SlotUndo Intent wire (library + host facade peel);
//! wire carriage of `op_chain_hash`; `…/snapshot` / `…/sim_state` replacement;
//! host_loop auto-fold of the op chain.
//!
//! # Live re-Spawn
//!
//! [`CrdtOp::SpawnNode`] on an already-live id is **not** node regenerate:
//! equal/older ts → [`ApplyOutcome::RejectedStale`]; newer ts → parent LWW
//! only ([`ApplyOutcome::AppliedAsReparent`]), props kept.
//!
//! # Sparse vs dense vs 3-layer IDs
//!
//! - **sparse key** = [`EntityId`] (Phase 1b; remains through x00e4 coexistence).
//! - **dense index** = packed live-entry walk index — not `entity_id` itself.
//! - **Arena [`crate::ids::LocalSlotId`]** = Phase 1b still equals `entity_id`
//!   numerically when emitting [`SimPatch`]; remap via [`crate::ids::WireToLocal`]
//!   when wire ≠ local.
//! - **[`crate::ids::StableUuid`] / [`crate::ids::WireSlotId`]** = skeleton only;
//!   CrdtOp / PROTOCOL_PIN edit still use [`EntityId`].
//!
//! # Id aliases
//!
//! [`EntityId`], [`crate::ids::WireSlotId`], and [`crate::ids::LocalSlotId`] are
//! plain `u32` aliases — the type system will not catch mix-ups. Prefer
//! [`crate::ids`] helpers (`wire_from_entity_id` / `local_from_entity_id` /
//! `WireToLocal`) at new call sites. `u32::MAX` is **not** a valid [`EntityId`]
//! (sparse ABSENT). [`TRASH_ENTITY_ID`] is the virtual trash parent (not a
//! sparse row).

#![forbid(unsafe_code)]

mod components;
mod cow_tables;
mod duplicate;
pub mod legacy_compat;
mod op;
mod op_chain;
mod patch;
mod projection;
mod registry;
mod room_snapshot;
mod snapshot;
mod soft_lease;
mod sparse_set;
mod store;
mod timestamp;
mod trash;

pub use duplicate::{
    apply_duplicate_plan, apply_duplicate_plan_sparse, duplicate_subtree_in_store,
    export_subtree_prefab, export_subtree_prefab_document, prop_value_from_spawn_proto,
    prop_value_to_spawn_proto, remap_prop_value, remap_prop_value_for_field, remap_subtree_prefab,
    remap_subtree_with_fixed_map, subtree_prefab_from_edit_spawn_prefab, DuplicateIdRemap,
    DuplicatePlan, ExternalRefPolicy, PrefabComponent, PrefabNode, PrefabNodeTrs, SubtreePrefab,
    SubtreePrefabDocument,
};
pub use op::{CrdtOp, PropValue};
pub use op_chain::{
    digest_crdt_op, digest_crdt_op_into, digest_edit_ops, fold_edit_ops_chain, fold_op_chain,
    fold_op_chain_hash, fold_op_chain_into, SequencedOp, OP_CHAIN_DOMAIN,
};
pub use patch::SimPatch;
pub use projection::{
    avatar_root_asset_uri, avatar_root_owner_sub, avatar_root_view, avatar_wearer_asset_uri,
    avatar_wearer_view, canvas_driven_target_collider_id, collect_resolved_static_mesh_uris,
    collect_resolved_texture_2d_requests, collider_asset_view, entity_avatar_root_owner_sub,
    entity_avatar_root_view, entity_avatar_wearer_view, entity_box_collider_half_extents,
    entity_box_collider_offset, entity_box_mesh_half_extents, entity_collider_asset_view,
    entity_collider_promote_target, entity_component_grabbable,
    entity_enclosing_body_or_object_root, entity_enclosing_object_root,
    entity_enclosing_rigid_body, entity_first_enabled_component_by_role,
    entity_grab_hit_collider_view, entity_grab_hit_half_extent,
    entity_has_component_authoring_role, entity_has_enabled_kind, entity_has_enabled_role,
    entity_material_asset_view, entity_material_only_fallback_half_extent, entity_mesh_asset_view,
    entity_mesh_renderer_draw_half_extent, entity_object_root_collider_half_extent,
    entity_object_root_collider_view, entity_planar_mirror_view,
    entity_procedural_bounds_half_extents, entity_procedural_bounds_projection,
    entity_procedural_bounds_with_offset_projection, entity_procedural_box_half_extents,
    entity_procedural_box_promote_target, entity_projected_draw_half_extent,
    entity_projected_draw_mesh, entity_renderer_view, entity_rigid_body_view,
    entity_shader_asset_view, entity_texture_2d_asset_view, is_box_collider_field_driven,
    lil_toon_material_view, material_asset_view, mesh_asset_view, planar_mirror_view,
    resolve_canvas_driven_box_collider, resolve_component_ref, resolve_component_ref_by_role,
    resolve_same_entity_component_ref, resolve_same_entity_component_ref_by_role, rigid_body_view,
    scene_contains_blob_blake3, shader_asset_view, static_mesh_asset_uri, texture_2d_asset_uri,
    texture_2d_asset_view, uniform_half_extent, DrivenBoxCollider, ResolvedTexture2DRequest,
    MATERIAL_ONLY_DRAW_FALLBACK_RETENTION, UI_CANVAS_DRIVEN_COLLIDER_HALF_Z,
};
pub use registry::{
    categories_with_component_specs, category_path_children, category_path_children_from,
    component_specs_in_category, component_specs_with_role, cone_preset_index_for_sides,
    cone_sides_count_for_preset, decode_component_ref_prop, decode_entity_ref_prop,
    encode_component_ref_prop, encode_entity_ref_prop, lookup_field_spec,
    sanitize_text_field_input, sphere_preset_index_for_segments, sphere_segment_count_for_preset,
    validate_arc_layout_geometry, validate_outlined_arc_geometry, AvatarRootView, AvatarWearerView,
    CategoryPathChildren, ColliderAssetView, ComponentCategory, ComponentKind, ComponentRole,
    ComponentSpec, ContentFitMode, FieldSpec, FieldValueKind, LilToonCullMode, LilToonMaterialView,
    LilToonRenderMode, MatCapBlendMode, MaterialAssetView, MeshAssetView, PlanarMirrorLayerMode,
    PlanarMirrorView, ResolvedRendererView, RigidBodyMotionType, RigidBodyView, ShaderAssetView,
    ShaderMode, Texture2DAssetView, TextureColorSpace, TextureFilterMode, TextureWrapMode,
    ALL_COMPONENT_SPECS, ARC_LAYOUT_COMPONENT_SPEC, ARC_LAYOUT_DEFAULT_INNER_RADIUS,
    ARC_LAYOUT_DEFAULT_LABEL_RADIUS, ARC_LAYOUT_DEFAULT_OUTER_RADIUS,
    ARC_LAYOUT_DEFAULT_SEPARATION, ARC_LAYOUT_DEFAULT_START_ANGLE, ARC_LAYOUT_DEFAULT_TOTAL_ARC,
    ARC_LAYOUT_FIELD_SPECS, AVATAR_ROOT_COMPONENT_SPEC, AVATAR_ROOT_FIELD_SPECS,
    AVATAR_WEARER_COMPONENT_SPEC, AVATAR_WEARER_FIELD_SPECS, BOX_COLLIDER_COMPONENT_SPEC,
    BOX_MESH_COMPONENT_SPEC, CHECKBOX_COMPONENT_SPEC, CHECKBOX_DEFAULT_CHECK_COLOR,
    CHECKBOX_DEFAULT_HOVER_COLOR, CHECKBOX_FIELD_SPECS, CONE_COLLIDER_COMPONENT_SPEC,
    CONE_COLLIDER_DEFAULT_HEIGHT, CONE_COLLIDER_DEFAULT_OFFSET, CONE_COLLIDER_DEFAULT_RADIUS,
    CONE_MESH_COMPONENT_SPEC, CONE_MESH_DEFAULT_HEIGHT, CONE_MESH_DEFAULT_RADIUS,
    CONE_MESH_DEFAULT_SIDES_PRESET, CONE_MESH_SIDES_COUNTS, CONE_MESH_SIDES_PRESET_LABELS,
    CONTENT_SIZE_FITTER_COMPONENT_SPEC, CONTENT_SIZE_FITTER_FIELD_SPECS, DEV_TOOL_COMPONENT_SPEC,
    FORMULA_NODE_COMPONENT_SPEC, FORMULA_NODE_CONST_MAX, FORMULA_NODE_CONST_MIN,
    FORMULA_NODE_FIELD_ID_MAX, FORMULA_NODE_FIELD_SPECS, FORMULA_NODE_IMPULSE_IN_SLOT_MAX,
    FORMULA_ROOT_COMPONENT_SPEC, FORMULA_ROOT_FIELD_SPECS, GRABBABLE_COMPONENT_SPEC,
    GRID_LAYOUT_COMPONENT_SPEC, GRID_LAYOUT_DEFAULT_CELL_SIZE, GRID_LAYOUT_DEFAULT_PADDING,
    GRID_LAYOUT_FIELD_SPECS, GRID_LAYOUT_MAX_CELL_PX, GRID_LAYOUT_MAX_COLUMNS,
    GRID_LAYOUT_MAX_SPACING_PX, HORIZONTAL_LAYOUT_COMPONENT_SPEC, HORIZONTAL_LAYOUT_FIELD_SPECS,
    INTERACTION_BLOCK_COMPONENT_SPEC, INTERACTION_BLOCK_FIELD_SPECS, LAYOUT_ELEMENT_COMPONENT_SPEC,
    LAYOUT_ELEMENT_FIELD_SPECS, LAYOUT_ELEMENT_MAX_FLEX, LAYOUT_ELEMENT_MAX_SIZE_PX,
    LAYOUT_ELEMENT_UNSET, LIGHT_COMPONENT_SPEC, LIGHT_FIELD_SPECS, LILTOON_CULL_MODE_LABELS,
    LILTOON_DEFAULT_ALPHA_CUTOFF, LILTOON_DEFAULT_AMBIENT_STRENGTH, LILTOON_DEFAULT_AS_UNLIT,
    LILTOON_DEFAULT_BASE_COLOR, LILTOON_DEFAULT_CULL_MODE, LILTOON_DEFAULT_EMISSIVE_RGBA,
    LILTOON_DEFAULT_LIGHT_MAX_LIMIT, LILTOON_DEFAULT_LIGHT_MIN_LIMIT,
    LILTOON_DEFAULT_MAIN_UV_SCALE_OFFSET, LILTOON_DEFAULT_MATCAP_BLEND_MODE,
    LILTOON_DEFAULT_MATCAP_COLOR, LILTOON_DEFAULT_MATCAP_MASK_STRENGTH,
    LILTOON_DEFAULT_MATCAP_STRENGTH, LILTOON_DEFAULT_NORMAL_SCALE,
    LILTOON_DEFAULT_OUTLINE_BASE_COLOR_MIX, LILTOON_DEFAULT_OUTLINE_COLOR,
    LILTOON_DEFAULT_OUTLINE_DISTANCE_SCALE, LILTOON_DEFAULT_OUTLINE_WIDTH,
    LILTOON_DEFAULT_RENDER_MODE, LILTOON_DEFAULT_RIM_BLUR, LILTOON_DEFAULT_RIM_BORDER,
    LILTOON_DEFAULT_RIM_COLOR, LILTOON_DEFAULT_RIM_DIR_MASK, LILTOON_DEFAULT_RIM_POWER,
    LILTOON_DEFAULT_RIM_SHADE_STRENGTH, LILTOON_DEFAULT_RIM_STRENGTH,
    LILTOON_DEFAULT_SHADOW_2ND_BLUR, LILTOON_DEFAULT_SHADOW_2ND_BORDER,
    LILTOON_DEFAULT_SHADOW_2ND_COLOR, LILTOON_DEFAULT_SHADOW_2ND_STRENGTH,
    LILTOON_DEFAULT_SHADOW_BLUR, LILTOON_DEFAULT_SHADOW_BORDER, LILTOON_DEFAULT_SHADOW_COLOR,
    LILTOON_DEFAULT_SHADOW_MAIN_STRENGTH, LILTOON_DEFAULT_SHADOW_STRENGTH,
    LILTOON_DEFAULT_SPECULAR_BLUR, LILTOON_DEFAULT_SPECULAR_BORDER, LILTOON_DEFAULT_SPECULAR_COLOR,
    LILTOON_DEFAULT_SPECULAR_METALLIC, LILTOON_DEFAULT_SPECULAR_STRENGTH,
    LILTOON_LIGHT_MAX_LIMIT_CEILING, LILTOON_MATCAP_BLEND_MODE_LABELS,
    LILTOON_MATERIAL_COMPONENT_SPEC, LILTOON_MATERIAL_FIELD_SPECS, LILTOON_MAX_MATCAP_STRENGTH,
    LILTOON_MAX_NORMAL_SCALE, LILTOON_MAX_OUTLINE_WIDTH, LILTOON_MAX_RIM_POWER,
    LILTOON_MAX_RIM_STRENGTH, LILTOON_MAX_SPECULAR_STRENGTH, LILTOON_MAX_UV_ST,
    LILTOON_MIN_RIM_POWER, LILTOON_MIN_SHADOW_BLUR, LILTOON_RENDER_MODE_LABELS,
    LOGIC_COMPONENT_SPEC, LOGIC_FIELD_SPECS, LOGIC_SCALAR_MAX, LOGIC_SCALAR_MIN, LOGIC_VALUE_B_MAX,
    MASK_COMPONENT_SPEC, MASK_FIELD_SPECS, MATERIAL_COMPONENT_SPEC, MATERIAL_FIELD_SPECS,
    MAX_CATEGORY_PATH_SUBCATEGORIES, MESH_RENDERER_COMPONENT_SPEC, MODAL_OVERLAY_COMPONENT_SPEC,
    MODAL_OVERLAY_DEFAULT_DIM_COLOR, MODAL_OVERLAY_DEFAULT_Z_ORDER, MODAL_OVERLAY_FIELD_SPECS,
    MODAL_OVERLAY_MAX_Z_ORDER, NODE_FIELD_SPECS, OBJECT_ROOT_COMPONENT_SPEC,
    OUTLINED_ARC_COMPONENT_SPEC, OUTLINED_ARC_DEFAULT_BORDER_COLOR,
    OUTLINED_ARC_DEFAULT_BORDER_WIDTH, OUTLINED_ARC_DEFAULT_FILL_COLOR,
    OUTLINED_ARC_DEFAULT_INNER_RADIUS, OUTLINED_ARC_DEFAULT_OUTER_RADIUS,
    OUTLINED_ARC_DEFAULT_START_ANGLE, OUTLINED_ARC_DEFAULT_SWEEP_ANGLE, OUTLINED_ARC_FIELD_SPECS,
    PLANAR_MIRROR_COMPONENT_SPEC, PLANAR_MIRROR_DEFAULT_LAYER_MODE,
    PLANAR_MIRROR_DEFAULT_MAX_DISTANCE, PLANAR_MIRROR_DEFAULT_RESOLUTION_SCALE,
    PLANAR_MIRROR_FIELD_SPECS, PLANAR_MIRROR_LAYER_MODE_LABELS, PLANAR_MIRROR_MAX_MAX_DISTANCE,
    PLANAR_MIRROR_MAX_RESOLUTION_SCALE, PLANAR_MIRROR_MIN_MAX_DISTANCE,
    PLANAR_MIRROR_MIN_RESOLUTION_SCALE, QUAD_MESH_COMPONENT_SPEC, QUAD_MESH_DEFAULT_DEPTH,
    QUAD_MESH_DEFAULT_WIDTH, RIGID_BODY_COMPONENT_SPEC, RIGID_BODY_DEFAULT_GRAVITY_SCALE,
    RIGID_BODY_DEFAULT_LINEAR_DAMPING, RIGID_BODY_DEFAULT_MASS, RIGID_BODY_DEFAULT_MOTION_TYPE,
    RIGID_BODY_FIELD_SPECS, RIGID_BODY_GRAVITY_SCALE_MAX, RIGID_BODY_GRAVITY_SCALE_MIN,
    RIGID_BODY_LINEAR_DAMPING_MAX, RIGID_BODY_LINEAR_DAMPING_MIN, RIGID_BODY_MOTION_TYPE_LABELS,
    SCROLL_RECT_COMPONENT_SPEC, SCROLL_RECT_DEFAULT_SENSITIVITY, SCROLL_RECT_FIELD_SPECS,
    SCROLL_RECT_MAX_CONTENT_PX, SCROLL_RECT_MAX_SENSITIVITY, SCROLL_RECT_MIN_SENSITIVITY,
    SHADER_NODE_COMPONENT_SPEC, SHADER_NODE_FIELD_SPECS, SHADER_ROOT_COMPONENT_SPEC,
    SHADER_ROOT_DEFAULT_MODE, SHADER_ROOT_FIELD_SPECS, SHADER_ROOT_MODE_LABELS,
    SHADER_ROOT_SCHEMA_VERSION_V1, SLIDER_COMPONENT_SPEC, SLIDER_DEFAULT_FILL_COLOR,
    SLIDER_DEFAULT_HANDLE_COLOR, SLIDER_FIELD_SPECS, SLIDER_SCALAR_MAX, SLIDER_SCALAR_MIN,
    SPHERE_COLLIDER_COMPONENT_SPEC, SPHERE_COLLIDER_DEFAULT_RADIUS, SPHERE_MESH_COMPONENT_SPEC,
    SPHERE_MESH_DEFAULT_RADIUS, SPHERE_MESH_DEFAULT_SEGMENTS_PRESET, SPHERE_MESH_SEGMENT_COUNTS,
    SPHERE_MESH_SEGMENT_PRESET_LABELS, STATIC_MESH_COMPONENT_SPEC, STATIC_MESH_FIELD_SPECS,
    TEXTURE_2D_COLOR_SPACE_LABELS, TEXTURE_2D_COMPONENT_SPEC, TEXTURE_2D_DEFAULT_COLOR_SPACE,
    TEXTURE_2D_DEFAULT_FILTER_MODE, TEXTURE_2D_DEFAULT_WRAP_MODE, TEXTURE_2D_FIELD_SPECS,
    TEXTURE_2D_FILTER_MODE_LABELS, TEXTURE_2D_WRAP_MODE_LABELS, TEXT_FIELD_COMPONENT_SPEC,
    TEXT_FIELD_DEFAULT_CARET_COLOR, TEXT_FIELD_DEFAULT_FONT_SIZE, TEXT_FIELD_DEFAULT_MAX_CHARS,
    TEXT_FIELD_DEFAULT_SELECTION_COLOR, TEXT_FIELD_DEFAULT_TEXT_COLOR, TEXT_FIELD_FIELD_SPECS,
    TEXT_FIELD_MAX_BYTES, TEXT_FIELD_MAX_CHARS_CEILING, TEXT_FIELD_MAX_PLACEHOLDER_BYTES,
    TEXT_FIELD_MIN_CHARS, UI_BUTTON_COMPONENT_SPEC, UI_BUTTON_DEFAULT_HOVER_COLOR,
    UI_BUTTON_DEFAULT_PRESS_COLOR, UI_BUTTON_FIELD_SPECS, UI_CANVAS_COMPONENT_SPEC,
    UI_CANVAS_DEFAULT_BG_COLOR, UI_CANVAS_DEFAULT_HEIGHT_M, UI_CANVAS_DEFAULT_RES_X,
    UI_CANVAS_DEFAULT_RES_Y, UI_CANVAS_DEFAULT_WIDTH_M, UI_CANVAS_FIELD_SPECS,
    UI_IMAGE_COMPONENT_SPEC, UI_IMAGE_DEFAULT_BORDER_COLOR, UI_IMAGE_DEFAULT_BORDER_WIDTH,
    UI_IMAGE_DEFAULT_COLOR, UI_IMAGE_DEFAULT_CORNER_RADIUS, UI_IMAGE_FIELD_SPECS,
    UI_LAYOUT_DEFAULT_PADDING, UI_LAYOUT_DEFAULT_SPACING, UI_RECT_COMPONENT_SPEC,
    UI_RECT_DEFAULT_ANCHORS, UI_RECT_DEFAULT_OFFSETS, UI_RECT_FIELD_SPECS, UI_TEXT_COMPONENT_SPEC,
    UI_TEXT_DEFAULT_COLOR, UI_TEXT_DEFAULT_SIZE, UI_TEXT_FIELD_SPECS,
    VERTICAL_LAYOUT_COMPONENT_SPEC, VERTICAL_LAYOUT_FIELD_SPECS,
};
pub use room_snapshot::{RoomSnapshot, RoomSnapshotComponent, RoomSnapshotNode, RoomSnapshotPose};
pub use snapshot::SceneStoreSnapshot;
pub use soft_lease::{
    actor_id_from_sub, SoftLease, SoftLeaseConflict, SoftLeaseTable, SOFT_LEASE_TTL_TICKS,
};
pub use sparse_set::SparseSet;
pub use store::{ApplyOutcome, ComponentRecord, SceneStore, MAX_PARENT_HOPS};
pub use timestamp::{OpTimestamp, MAX_LAMPORT_DRIFT};
pub use trash::{
    is_trash_entity_id, TrashStore, TRASH_ENTITY_ID, TRASH_MAX_ENTRIES, TRASH_TTL_TICKS, TRASH_UUID,
};

/// Phase 1b Scene Store key (wire / Manifest `entity_id`).
///
/// Not a dense row index and not [`crate::ids::LocalSlotId`]. During x00e4
/// coexistence this remains the live edit / SparseSet key; see [`crate::ids`].
/// Must be host/quarantine-bounded; **must not** be `u32::MAX` (sparse ABSENT)
/// and **must not** be [`TRASH_ENTITY_ID`] as a spawnable node.
pub type EntityId = u32;

/// Globally unique first-class component instance ID (S1).
///
/// `0` is reserved (invalid). New `AttachComponent` ops must always use a fresh
/// monotonic ID and never reuse a detached ID.
pub type ComponentId = u64;
