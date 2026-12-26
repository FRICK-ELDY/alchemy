//! Shared scene classification for host-server and client (x0030 / P4-2).
//!
//! Guarantees: [`EntityKind`] + [`classify_scene_entry`] priority matches x0027;
//! [`ManifestIndex`] one-pass mesh / box / grabbable maps; shared interaction +
//! demo id constants; [`scene_entry_color_rgba`]; runtime held slots via
//! [`slot_graph::SlotGraph`] (x0056); Zero-Base spatial lifecycle primitives in
//! [`tape`] / [`topology`] / [`spatial`] / [`xpbd`] / [`bridge`] (x00a3);
//! Sim Arena 3-face + Carry-Over + bridge publish in [`sim_arena`] / [`bridge`]
//! (x00da / x00db / x00dc / s-1122); Scene Store SparseSet + LWW / cycle reject +
//! [`SimPatch`] queue → Arena Drain in [`scene_store`] / [`sim_arena`]
//! (x00dd / x00de / x00df / x00e0); [`slot_undo`] ↔ Scene Store (x00e1);
//! [`SoftLease`] edit lock (x00e2); logical delete via [`TRASH_ENTITY_ID`] +
//! [`TrashStore`] GC (x00e3; host Save still projects `pending_despawns`);
//! 3-layer IDs + capped 3-tier [`WireToLocal`] (x00e4 / S26 / s-1123; edit/PROTOCOL_PIN still
//! `entity_id: u32`); [`SequencedOp`] / op_chain fold + [`RoomSnapshot`] 枠 (x00e5);
//! [`avatar_rig::AvatarRigBuffer`] secondary-bone XPBD outside Scene Store slots
//! (x00e8; host tick unwired);
//! [`avatar_ik::solve_humanoid_ik`] 55-bone Humanoid IK contract & Desktop / VR 3-Point /
//! Full-Body solver outside Scene Store slots (s-1151; client-local only);
//! [`rigid_solver::RigidSolver`] Ring 2 Step 2 boundary + [`rigid_solver::NoopRigidSolver`]
//! (x00e9; host tick unwired / Noop — solver body は別決).
//! Non-guarantees: Rapier / client-side Dual-AST prediction; contact/gaze Logic
//! triggers and VR wire visualization (Kernel itself is in [`dual_ast`]; host
//! `step_dual_ast` wiring is host-server); Elixir `DemoScene` codegen
//! (Rust mirror in [`demo`]; seal drift caught by x0079 vector); arbitrary-depth
//! Slot graphs (→ x0059); Zenoh edit / Save I/O (host `LiveEditLedger` facade);
//! GPU wiring (client `epoch_view`); PROTOCOL_PIN quantized pose（[`delta_codec`]
//! は x00ae；host dirty 30Hz は x00b1; not V_ack/XOR）; cross-arch determinism (Q2).
//! Host `SimBackend` + contact-on wiring is x00ad (`host-server`);
//! SimArena Ring3 publish + GPU interp path is s-1122 (`sim_arena` / `bridge` / client);
//! SoftLease↔grab mediation
//! lives in host-server (this crate exposes SoftLease primitives); full StableUuid
//! wire/Save cutover; `…/snapshot` / `…/sim_state` transport replacement.

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};

use alchemy_protocol::{scene_entry_is_user_root, SceneEntry};

pub mod avatar_ik;
pub mod avatar_rig;
pub mod bridge;
pub mod delta_codec;
pub mod demo;
pub mod dual_ast;
pub mod ids;
pub mod node_catalog;
pub mod rigid_solver;
pub mod scene_store;
pub mod shader_ast;
pub mod sim_arena;
pub(crate) mod simd;
pub mod slot_graph;
pub mod slot_undo;
pub mod spatial;
pub mod tape;
pub mod topology;
pub mod xpbd;

pub use bridge::{
    epoch_sheet_from_sim_face, publish_arena_faces_then_rotate,
    publish_arena_faces_then_rotate_recycle, publish_arena_then_rotate,
    publish_arena_then_rotate_recycle, seed_arena_from_sheet, stamp_teleport_flags_from_arena_work,
    ArenaPublishedFaces, ArenaSnapshotPair, EpochFaces, EpochSnapshotPair, FrameBridge,
};
pub use sim_arena::{NO_HOLDER, STATE_IS_GRABBED};
pub use spatial::{CellId, CELL_HYSTERESIS_M, CELL_SIZE_M};
pub use tape::{
    vec_clone_from_tracked, ColliderShape, EpochHotGrowCounter, EpochSheet, NodeHandle,
    PendingPatch, ReadinessMask, WorldTransformf64, XpbdConstraintRow,
};
pub use topology::{
    propagate_world_transforms, recompute_local_from_world, resolve_hierarchy_depth_bucket,
    FlatTopology, TopologyError,
};

pub use dual_ast::{
    can_bind_external_ref, can_connect_port, can_disconnect_port, data_input_field_id,
    eval_formula_display_values, extract_formula_root_graph, format_formula_dsl,
    format_formula_root_dsl, op_data_input_count, op_has_data_out, op_has_impulse_in,
    op_has_impulse_out, op_impulse_output_count, parse_dsl_text, parse_formula_dsl,
    plan_formula_create_new_root, plan_formula_diff_for_existing_root, plan_formula_text_diff,
    would_create_dataflow_cycle, would_create_impulse_cycle, DslParseError, DualAstKernel,
    DualAstRuntimeState, DualAstStepOutput, FormulaConnectPlan, FormulaConnectReject,
    FormulaDiffError, FormulaDiffPlan, FormulaDslError, FormulaDslErrorKind, FormulaDslSpan,
    FormulaExternalRef, FormulaExternalRefPlan, FormulaExternalRefReject, FormulaFeedbackEdge,
    FormulaFieldChannel, FormulaGraph, FormulaGraphNode, FormulaGraphRoot, FormulaInputPort,
    FormulaNodeRuntimeState, FormulaOp, FormulaOutputPort, FormulaTriggerInputs, FormulaValue,
    FormulaValueType, LogicCompareOp, LogicEffect, LogicGraph, LogicGraphNode, LogicNodeKind,
    LogicTargetOp, NodeRuntimeState, Ring1DiscreteEffect, VolatileRing2Effect,
    FORMULA_ROOT_SCHEMA_VERSION_V1, MAX_DELAY_DURATION_SEC, MAX_DSL_TEXT_BYTES,
    MAX_FORMULA_DSL_BLOCK_DEPTH, MAX_FORMULA_DSL_EXPR_DEPTH, MAX_IMPULSE_STEPS_PER_TICK,
    MAX_LOGIC_EFFECTS_PER_TICK, MAX_LOGIC_NODES_PER_TICK, MAX_LOGIC_OPS_PER_TICK,
    MAX_PENDING_DELAYS_PER_NODE, MAX_PENDING_DELAYS_TOTAL, MAX_RING1_WRITES_PER_SEC_PER_COMPONENT,
    MAX_TRIGGER_ENTITIES_PER_TICK,
};
pub use ids::{
    entity_id_from_stable_embed, entity_id_from_wire, local_from_entity_id, make_peer_component_id,
    stable_from_entity_id, stable_uuid_from_bytes, stable_uuid_to_bytes, wire_from_entity_id,
    IdMapError, LocalSlotId, StableUuid, WireSlotId, WireToLocal, ROOT_UUID, SLOT_ABSENT,
    TRASH_ENTITY_ID, TRASH_UUID, USER_ROOT_BAND_LEN, USER_ROOT_BAND_START,
    WIRE_TO_LOCAL_DEFAULT_MAX_ENTRIES, WIRE_TO_LOCAL_DENSE_LIMIT,
};
pub use node_catalog::{
    catalog_entries, complete_dsl_symbols, complete_dsl_symbols_from, dsl_templates,
    format_node_insert_text, format_node_signature, formula_catalog_entry, lookup_dsl_template,
    lookup_node_entry, node_category_children, node_category_children_from, search_node_catalog,
    search_node_catalog_from, shader_catalog_entry, DslTemplate, NodeCatalogEntry,
    NodeCategoryChildren, NodeCompletionCandidate, NodeDomain, NodePayloadSpec, NodePortLane,
    NodePortSpec, NodePortType, FORMULA_DSL_TEMPLATES, FORMULA_NODE_CATALOG, SHADER_DSL_TEMPLATES,
    SHADER_NODE_CATALOG,
};
pub use scene_store::{
    actor_id_from_sub, apply_duplicate_plan, apply_duplicate_plan_sparse, avatar_root_asset_uri,
    avatar_root_owner_sub, avatar_root_view, avatar_wearer_asset_uri, avatar_wearer_view,
    canvas_driven_target_collider_id, categories_with_component_specs, category_path_children,
    category_path_children_from, collect_resolved_static_mesh_uris,
    collect_resolved_texture_2d_requests, collider_asset_view, component_specs_in_category,
    component_specs_with_role, cone_preset_index_for_sides, cone_sides_count_for_preset,
    decode_component_ref_prop, decode_entity_ref_prop, digest_crdt_op, digest_crdt_op_into,
    duplicate_subtree_in_store, encode_component_ref_prop, encode_entity_ref_prop,
    entity_avatar_root_owner_sub, entity_avatar_root_view, entity_avatar_wearer_view,
    entity_box_collider_half_extents, entity_box_collider_offset, entity_box_mesh_half_extents,
    entity_collider_asset_view, entity_collider_promote_target, entity_component_grabbable,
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
    entity_shader_asset_view, entity_texture_2d_asset_view, export_subtree_prefab,
    export_subtree_prefab_document, fold_edit_ops_chain, fold_op_chain, fold_op_chain_hash,
    fold_op_chain_into, is_box_collider_field_driven, is_trash_entity_id, legacy_compat,
    lil_toon_material_view, lookup_field_spec, material_asset_view, mesh_asset_view,
    planar_mirror_view, prop_value_from_spawn_proto, prop_value_to_spawn_proto, remap_prop_value,
    remap_prop_value_for_field, remap_subtree_prefab, remap_subtree_with_fixed_map,
    resolve_canvas_driven_box_collider, resolve_component_ref, resolve_component_ref_by_role,
    resolve_same_entity_component_ref, resolve_same_entity_component_ref_by_role, rigid_body_view,
    scene_contains_blob_blake3, shader_asset_view, sphere_preset_index_for_segments,
    sphere_segment_count_for_preset, static_mesh_asset_uri, subtree_prefab_from_edit_spawn_prefab,
    texture_2d_asset_uri, texture_2d_asset_view, uniform_half_extent, ApplyOutcome, AvatarRootView,
    AvatarWearerView, CategoryPathChildren, ColliderAssetView, ComponentCategory, ComponentId,
    ComponentKind, ComponentRecord, ComponentRole, ComponentSpec, CrdtOp, DrivenBoxCollider,
    DuplicateIdRemap, DuplicatePlan, EntityId, ExternalRefPolicy, FieldSpec, FieldValueKind,
    LilToonCullMode, LilToonMaterialView, LilToonRenderMode, MatCapBlendMode, MaterialAssetView,
    MeshAssetView, OpTimestamp, PlanarMirrorLayerMode, PlanarMirrorView, PrefabComponent,
    PrefabNode, PrefabNodeTrs, PropValue, ResolvedRendererView, ResolvedTexture2DRequest,
    RigidBodyMotionType, RigidBodyView, RoomSnapshot, RoomSnapshotComponent, RoomSnapshotNode,
    RoomSnapshotPose, SceneStore, SceneStoreSnapshot, SequencedOp, ShaderAssetView, ShaderMode,
    SimPatch, SoftLease, SoftLeaseConflict, SoftLeaseTable, SparseSet, SubtreePrefab,
    SubtreePrefabDocument, Texture2DAssetView, TextureColorSpace, TextureFilterMode,
    TextureWrapMode, TrashStore, ALL_COMPONENT_SPECS, AVATAR_ROOT_COMPONENT_SPEC,
    AVATAR_ROOT_FIELD_SPECS, AVATAR_WEARER_COMPONENT_SPEC, AVATAR_WEARER_FIELD_SPECS,
    CONE_COLLIDER_COMPONENT_SPEC, CONE_COLLIDER_DEFAULT_HEIGHT, CONE_COLLIDER_DEFAULT_OFFSET,
    CONE_COLLIDER_DEFAULT_RADIUS, CONE_MESH_COMPONENT_SPEC, CONE_MESH_DEFAULT_HEIGHT,
    CONE_MESH_DEFAULT_RADIUS, CONE_MESH_DEFAULT_SIDES_PRESET, CONE_MESH_SIDES_COUNTS,
    CONE_MESH_SIDES_PRESET_LABELS, FORMULA_NODE_COMPONENT_SPEC, FORMULA_NODE_CONST_MAX,
    FORMULA_NODE_CONST_MIN, FORMULA_NODE_FIELD_ID_MAX, FORMULA_NODE_FIELD_SPECS,
    FORMULA_ROOT_COMPONENT_SPEC, FORMULA_ROOT_FIELD_SPECS, LIGHT_COMPONENT_SPEC, LIGHT_FIELD_SPECS,
    LILTOON_CULL_MODE_LABELS, LILTOON_DEFAULT_ALPHA_CUTOFF, LILTOON_DEFAULT_AMBIENT_STRENGTH,
    LILTOON_DEFAULT_AS_UNLIT, LILTOON_DEFAULT_BASE_COLOR, LILTOON_DEFAULT_CULL_MODE,
    LILTOON_DEFAULT_EMISSIVE_RGBA, LILTOON_DEFAULT_LIGHT_MAX_LIMIT,
    LILTOON_DEFAULT_LIGHT_MIN_LIMIT, LILTOON_DEFAULT_MAIN_UV_SCALE_OFFSET,
    LILTOON_DEFAULT_MATCAP_BLEND_MODE, LILTOON_DEFAULT_MATCAP_COLOR,
    LILTOON_DEFAULT_MATCAP_MASK_STRENGTH, LILTOON_DEFAULT_MATCAP_STRENGTH,
    LILTOON_DEFAULT_NORMAL_SCALE, LILTOON_DEFAULT_OUTLINE_BASE_COLOR_MIX,
    LILTOON_DEFAULT_OUTLINE_COLOR, LILTOON_DEFAULT_OUTLINE_DISTANCE_SCALE,
    LILTOON_DEFAULT_OUTLINE_WIDTH, LILTOON_DEFAULT_RENDER_MODE, LILTOON_DEFAULT_RIM_BLUR,
    LILTOON_DEFAULT_RIM_BORDER, LILTOON_DEFAULT_RIM_COLOR, LILTOON_DEFAULT_RIM_DIR_MASK,
    LILTOON_DEFAULT_RIM_POWER, LILTOON_DEFAULT_RIM_SHADE_STRENGTH, LILTOON_DEFAULT_RIM_STRENGTH,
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
    MATERIAL_COMPONENT_SPEC, MATERIAL_FIELD_SPECS, MATERIAL_ONLY_DRAW_FALLBACK_RETENTION,
    MAX_CATEGORY_PATH_SUBCATEGORIES, MAX_LAMPORT_DRIFT, MAX_PARENT_HOPS, NODE_FIELD_SPECS,
    OP_CHAIN_DOMAIN, PLANAR_MIRROR_COMPONENT_SPEC, PLANAR_MIRROR_DEFAULT_LAYER_MODE,
    PLANAR_MIRROR_DEFAULT_MAX_DISTANCE, PLANAR_MIRROR_DEFAULT_RESOLUTION_SCALE,
    PLANAR_MIRROR_FIELD_SPECS, PLANAR_MIRROR_LAYER_MODE_LABELS, PLANAR_MIRROR_MAX_MAX_DISTANCE,
    PLANAR_MIRROR_MAX_RESOLUTION_SCALE, PLANAR_MIRROR_MIN_MAX_DISTANCE,
    PLANAR_MIRROR_MIN_RESOLUTION_SCALE, QUAD_MESH_COMPONENT_SPEC, QUAD_MESH_DEFAULT_DEPTH,
    QUAD_MESH_DEFAULT_WIDTH, RIGID_BODY_COMPONENT_SPEC, RIGID_BODY_DEFAULT_GRAVITY_SCALE,
    RIGID_BODY_DEFAULT_LINEAR_DAMPING, RIGID_BODY_DEFAULT_MASS, RIGID_BODY_DEFAULT_MOTION_TYPE,
    RIGID_BODY_FIELD_SPECS, RIGID_BODY_GRAVITY_SCALE_MAX, RIGID_BODY_GRAVITY_SCALE_MIN,
    RIGID_BODY_LINEAR_DAMPING_MAX, RIGID_BODY_LINEAR_DAMPING_MIN, RIGID_BODY_MOTION_TYPE_LABELS,
    SHADER_NODE_COMPONENT_SPEC, SHADER_NODE_FIELD_SPECS, SHADER_ROOT_COMPONENT_SPEC,
    SHADER_ROOT_DEFAULT_MODE, SHADER_ROOT_FIELD_SPECS, SHADER_ROOT_MODE_LABELS,
    SHADER_ROOT_SCHEMA_VERSION_V1, SOFT_LEASE_TTL_TICKS, SPHERE_COLLIDER_COMPONENT_SPEC,
    SPHERE_COLLIDER_DEFAULT_RADIUS, SPHERE_MESH_COMPONENT_SPEC, SPHERE_MESH_DEFAULT_RADIUS,
    SPHERE_MESH_DEFAULT_SEGMENTS_PRESET, SPHERE_MESH_SEGMENT_COUNTS,
    SPHERE_MESH_SEGMENT_PRESET_LABELS, STATIC_MESH_COMPONENT_SPEC, STATIC_MESH_FIELD_SPECS,
    TEXTURE_2D_COLOR_SPACE_LABELS, TEXTURE_2D_COMPONENT_SPEC, TEXTURE_2D_DEFAULT_COLOR_SPACE,
    TEXTURE_2D_DEFAULT_FILTER_MODE, TEXTURE_2D_DEFAULT_WRAP_MODE, TEXTURE_2D_FIELD_SPECS,
    TEXTURE_2D_FILTER_MODE_LABELS, TEXTURE_2D_WRAP_MODE_LABELS, TRASH_MAX_ENTRIES, TRASH_TTL_TICKS,
    UI_CANVAS_DRIVEN_COLLIDER_HALF_Z,
};
pub use shader_ast::{
    builtin_liltoon_dsl, builtin_pbs_dsl, emit_wgsl, extract_all_shader_graphs,
    extract_shader_root_graph, format_shader_dsl, format_shader_root_dsl, is_valid_shader_ident,
    pack_dual_ast_uniform_bytes, parse_shader_dsl, plan_shader_create_new_root,
    plan_shader_diff_for_existing_root, plan_shader_text_diff, resolve_dual_ast_texture_refs,
    resolve_effective_param_value, resolve_effective_texture_ref, DynamicParamValue,
    DynamicParamsError, EmittedWgsl, MaterialDynamicParams, ShaderDiffError, ShaderDiffPlan,
    ShaderDslError, ShaderDslErrorKind, ShaderDslSpan, ShaderGraph, ShaderGraphNode,
    ShaderGraphRoot, ShaderOp, ShaderParamDecl, ShaderParamSchema, ShaderTextureDecl,
    ShaderUniformField, ShaderUniformLayout, ShaderValidationError, ShaderValueType, WgslEmitError,
    MAX_SHADER_DSL_BYTES, MAX_SHADER_DSL_EXPR_DEPTH, MAX_SHADER_NAME_BYTES, MAX_SHADER_NODES,
    MAX_SHADER_PARAMS, MAX_SHADER_SAMPLES, MAX_SHADER_TEX_SLOTS, SHADER_NODE_CONST_MAX,
    SHADER_NODE_CONST_MIN,
};
pub use slot_graph::{ReparentError, SlotGraph};
pub use slot_undo::{SlotTransition, SlotUndoStack, UndoError};

/// Max Grab start / client pick / hold aim·offset distance (meters).
/// Host `finite` (start gate + hold clamp x0041) + client `world_hit`.
/// Maximum distance (meters) for Grab ray hit, start gate, and hold aim/offset (#562).
/// Allows Resonite-style long-range raycast grabs (e.g. distant sky objects).
pub const MAX_GRAB_HIT_DISTANCE: f32 = 10_000.0;

/// Host mesh ball collider radius (client visual scale pairs with this).
pub const PHYS_BALL_RADIUS: f32 = 0.25;

/// Default cuboid half-extent when Manifest omits per-entity size (draw fallback).
pub const DEFAULT_BOX_HALF_EXTENT: f32 = 0.25;

/// Logical kind of a SceneManifest entry (not a wire field).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntityKind {
    UserRoot,
    Mesh,
    Box,
    Ignored,
}

/// Classify one entry. Priority (host + client must match, x0027):
/// 1. user_root id band → [`EntityKind::UserRoot`]
/// 2. `blake3` non-empty → [`EntityKind::Mesh`] (`half_extent` / Grab ignored for box path)
/// 3. `half_extent > 0` → [`EntityKind::Box`]
/// 4. else → [`EntityKind::Ignored`]
pub fn classify_scene_entry(entry: &SceneEntry) -> EntityKind {
    if scene_entry_is_user_root(entry.entity_id) {
        EntityKind::UserRoot
    } else if !entry.blake3.is_empty() {
        EntityKind::Mesh
    } else if entry.half_extent > 0.0 {
        // blake3 already empty here; same as protocol `scene_entry_is_box`.
        EntityKind::Box
    } else {
        EntityKind::Ignored
    }
}

/// One-pass index of Manifest entries for draw / Grab / mesh id (no poses).
#[derive(Clone, Debug, Default)]
pub struct ManifestIndex {
    /// First mesh entry id (blake3 non-empty), if any.
    pub mesh_entity_id: Option<u32>,
    pub half_extents: HashMap<u32, f32>,
    pub grabbable: HashSet<u32>,
}

impl ManifestIndex {
    /// Build index with the same classification priority as [`classify_scene_entry`].
    pub fn from_entries(entries: &[SceneEntry]) -> Self {
        let mut mesh_entity_id = None;
        let mut half_extents = HashMap::new();
        let mut grabbable = HashSet::new();
        for entry in entries {
            match classify_scene_entry(entry) {
                EntityKind::Mesh => {
                    if mesh_entity_id.is_none() {
                        mesh_entity_id = Some(entry.entity_id);
                    }
                }
                EntityKind::Box => {
                    half_extents.insert(entry.entity_id, entry.half_extent);
                    if legacy_compat::legacy_node_is_grabbable_flag(entry.flags) {
                        grabbable.insert(entry.entity_id);
                    }
                }
                EntityKind::UserRoot | EntityKind::Ignored => {}
            }
        }
        Self {
            mesh_entity_id,
            half_extents,
            grabbable,
        }
    }
}

/// Tint from Manifest; `a == 0` → opaque white (host / client agreement).
pub fn scene_entry_color_rgba(entry: &SceneEntry) -> (f32, f32, f32, f32) {
    if entry.a > 0.0 {
        (entry.r, entry.g, entry.b, entry.a)
    } else {
        (1.0, 1.0, 1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::{
        scene_entry_is_box, scene_entry_is_user_root, SCENE_FLAG_GRABBABLE, USER_ROOT_ENTITY_FIRST,
    };

    fn entry(entity_id: u32, blake3: &str, half_extent: f32, flags: u32) -> SceneEntry {
        SceneEntry {
            entity_id,
            blake3: blake3.into(),
            half_extent,
            flags,
            a: 1.0,
            ..Default::default()
        }
    }

    #[test]
    fn classify_matches_protocol_helpers() {
        let root = entry(USER_ROOT_ENTITY_FIRST, "", 0.25, SCENE_FLAG_GRABBABLE);
        assert_eq!(classify_scene_entry(&root), EntityKind::UserRoot);
        assert!(scene_entry_is_user_root(root.entity_id));

        let mesh = entry(1, "abc", 0.25, 0);
        assert_eq!(classify_scene_entry(&mesh), EntityKind::Mesh);
        assert!(!scene_entry_is_box(
            &mesh.blake3,
            mesh.half_extent,
            mesh.entity_id
        ));

        let cuboid = entry(10, "", 0.25, SCENE_FLAG_GRABBABLE);
        assert_eq!(classify_scene_entry(&cuboid), EntityKind::Box);
        assert!(scene_entry_is_box(
            &cuboid.blake3,
            cuboid.half_extent,
            cuboid.entity_id
        ));

        let ignored = entry(99, "", 0.0, 0);
        assert_eq!(classify_scene_entry(&ignored), EntityKind::Ignored);
    }

    #[test]
    fn manifest_index_first_mesh_and_grabbable_boxes() {
        let entries = vec![
            entry(USER_ROOT_ENTITY_FIRST, "", 0.0, 0),
            entry(1, "mesh-a", 0.0, 0),
            entry(2, "mesh-b", 0.0, 0),
            entry(10, "", 0.25, SCENE_FLAG_GRABBABLE),
            entry(11, "", 0.3, 0),
        ];
        let idx = ManifestIndex::from_entries(&entries);
        assert_eq!(idx.mesh_entity_id, Some(1));
        assert_eq!(idx.half_extents.get(&10), Some(&0.25));
        assert_eq!(idx.half_extents.get(&11), Some(&0.3));
        assert!(idx.grabbable.contains(&10));
        assert!(!idx.grabbable.contains(&11));
        assert!(!idx.half_extents.contains_key(&1));
    }

    #[test]
    fn color_rgba_defaults_when_a_zero() {
        let mut e = entry(1, "", 0.0, 0);
        e.r = 0.2;
        e.g = 0.3;
        e.b = 0.4;
        e.a = 0.0;
        assert_eq!(scene_entry_color_rgba(&e), (1.0, 1.0, 1.0, 1.0));
        e.a = 0.5;
        assert_eq!(scene_entry_color_rgba(&e), (0.2, 0.3, 0.4, 0.5));
    }
}
