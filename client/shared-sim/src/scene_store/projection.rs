//! Role-based Ring 1 runtime projection helpers (s-715 / s-733 / s-735 / s-737 / s-770 / s-788).
//!
//! Guarantees:
//! - Role-based `ComponentRef` resolve ([`resolve_component_ref_by_role`]): explicit non-zero
//!   ref wins across entities when attached, enabled, live owner, and matching `accepts`
//!   (`Some(role)` = strict role match; `None` = any role for e.g. `Logic`). Missing / detached /
//!   disabled / wrong role / trashed owner fails closed (`None`, no implicit fallback).
//! - Value-type views ([`MeshAssetView`] / [`ColliderAssetView`] / [`MaterialAssetView`] /
//!   [`ResolvedRendererView`] / [`RigidBodyView`]) abstract rendering, physics, and `SimArena`
//!   projection over [`ComponentRole`] rather than concrete kinds like `BoxMesh` / `BoxCollider`.
//! - `MeshRenderer` mesh/material require **non-zero** explicit refs (s-734; `0`/unset = unresolved = no draw);
//!   body / Grab scope mediation ([`entity_enclosing_body_or_object_root`] · s-788) prefers the
//!   nearest enclosing valid `RigidBody` (cutting nested `RigidBody` subtrees) and falls back to
//!   `ObjectRoot` (s-735) so physics bodies and Grab move targets never split;
//!   Material-only `HALF_EXTENT` draw fallback **removed** (s-737; [`MATERIAL_ONLY_DRAW_FALLBACK_RETENTION`]).
//!
//! Non-guarantees: multi-Material lists; BakeMesh; anisotropic host CuboidBoxes
//! (uniform max-axis half-extent mirror); unlimited ancestor Collider scan
//! outside ObjectRoot; auto-upgrade of Manifest-only cuboids to MeshRenderer.

use alchemy_protocol::{asset_uri_blob_blake3_bytes, edit_field_id, parse_asset_uri, AssetUriRef};

use super::op::PropValue;
use super::registry::{
    sphere_segment_count_for_preset, ColliderAssetView, ComponentKind, ComponentRole,
    MaterialAssetView, MeshAssetView, ResolvedRendererView, RigidBodyMotionType, RigidBodyView,
    QUAD_MESH_DEFAULT_DEPTH, QUAD_MESH_DEFAULT_WIDTH, RIGID_BODY_DEFAULT_GRAVITY_SCALE,
    RIGID_BODY_DEFAULT_LINEAR_DAMPING, RIGID_BODY_DEFAULT_MASS, RIGID_BODY_DEFAULT_MOTION_TYPE,
    SPHERE_COLLIDER_DEFAULT_RADIUS, SPHERE_MESH_DEFAULT_RADIUS,
    SPHERE_MESH_DEFAULT_SEGMENTS_PRESET,
};
use super::store::SceneStore;
use super::{ComponentId, EntityId};

/// Marker for Material-only (`HALF_EXTENT`) draw fallback retention (design §5.4 / §8 / s-737).
///
/// Value `"removed"`: Material-only entities never project draw half-extent from node
/// `HALF_EXTENT`. Component-less Manifest / primitive nodes may still read
/// `HALF_EXTENT` via [`entity_projected_draw_half_extent`] (not this fallback).
pub const MATERIAL_ONLY_DRAW_FALLBACK_RETENTION: &str = "removed";

/// Resolve an explicit `ComponentRef` by [`ComponentRole`] (fail-closed · s-770).
///
/// - `explicit_ref == 0` (unset sentinel) always returns `None` (no implicit fallback;
///   use [`entity_first_enabled_component_by_role`] when scanning an entity's own components).
/// - Non-zero `explicit_ref`: resolves iff the target component is attached, enabled,
///   its owner is live, and `accepts.is_none_or(|r| rec.kind.role() == r)` (cross-entity
///   asset slots supported). Missing / detached / disabled / wrong role / trashed owner
///   all return `None`.
pub fn resolve_component_ref_by_role(
    store: &SceneStore,
    accepts: Option<ComponentRole>,
    explicit_ref: u64,
) -> Option<ComponentId> {
    if explicit_ref == 0 {
        return None;
    }
    let rec = store.component(explicit_ref)?;
    let role_ok = accepts.is_none_or(|role| rec.kind.role() == role);
    (rec.attached && rec.enabled && store.is_live(rec.owner) && role_ok).then_some(explicit_ref)
}

/// Resolve an explicit `ComponentRef` by [`ComponentRole`] restricted to `owner` (s-770).
///
/// Fails closed on `explicit_ref == 0`, cross-entity owner, wrong role, disabled, detached,
/// or trashed owner.
pub fn resolve_same_entity_component_ref_by_role(
    store: &SceneStore,
    owner: EntityId,
    accepts: Option<ComponentRole>,
    explicit_ref: u64,
) -> Option<ComponentId> {
    let id = resolve_component_ref_by_role(store, accepts, explicit_ref)?;
    let rec = store.component(id)?;
    (rec.owner == owner).then_some(id)
}

/// Find the minimum enabled attached `ComponentId` on live `owner` matching `accepts` (s-770).
///
/// Distinct from [`resolve_component_ref_by_role`] so explicit `ComponentRef(0)` sentinels
/// cannot silently fall back to same-entity implicit lookup.
pub fn entity_first_enabled_component_by_role(
    store: &SceneStore,
    owner: EntityId,
    accepts: Option<ComponentRole>,
) -> Option<ComponentId> {
    if !store.is_live(owner) {
        return None;
    }
    store
        .entity_components(owner)
        .filter(|c| c.attached && c.enabled && accepts.is_none_or(|role| c.kind.role() == role))
        .map(|c| c.id)
        .min()
}

/// Resolve `ComponentRef` for a specific concrete [`ComponentKind`] (s-733 / design §5.2).
///
/// Prefer [`resolve_component_ref_by_role`] for role-abstract asset links.
pub fn resolve_component_ref(
    store: &SceneStore,
    owner: EntityId,
    kind: ComponentKind,
    explicit_ref: u64,
) -> Option<ComponentId> {
    if explicit_ref != 0 {
        let rec = store.component(explicit_ref)?;
        return (rec.attached && rec.enabled && rec.kind == kind && store.is_live(rec.owner))
            .then_some(explicit_ref);
    }
    if !store.is_live(owner) {
        return None;
    }
    store
        .entity_components(owner)
        .filter(|c| c.attached && c.enabled && c.kind == kind)
        .map(|c| c.id)
        .min()
}

/// Resolve `ComponentRef` restricted to the same `owner` and concrete [`ComponentKind`].
pub fn resolve_same_entity_component_ref(
    store: &SceneStore,
    owner: EntityId,
    kind: ComponentKind,
    explicit_ref: u64,
) -> Option<ComponentId> {
    let id = resolve_component_ref(store, owner, kind, explicit_ref)?;
    if explicit_ref == 0 {
        return Some(id);
    }
    let rec = store.component(id)?;
    (rec.owner == owner).then_some(id)
}

/// True when `owner` is live and has at least one attached & enabled component of `kind`.
#[inline]
pub fn entity_has_enabled_kind(store: &SceneStore, owner: EntityId, kind: ComponentKind) -> bool {
    store.is_live(owner)
        && store
            .entity_components(owner)
            .any(|c| c.attached && c.enabled && c.kind == kind)
}

/// True when `owner` is live and has at least one attached & enabled component with `role` (s-770).
#[inline]
pub fn entity_has_enabled_role(store: &SceneStore, owner: EntityId, role: ComponentRole) -> bool {
    store.is_live(owner)
        && store
            .entity_components(owner)
            .any(|c| c.attached && c.enabled && c.kind.role() == role)
}

/// True when `owner` has any enabled spatial object-authoring role (`Mesh` / `Material` /
/// `Renderer` / `Collider` / `Grab` / `Marker`), suppressing legacy node `FLAGS` Grab (s-737 / s-770).
#[inline]
pub fn entity_has_component_authoring_role(store: &SceneStore, owner: EntityId) -> bool {
    store.is_live(owner)
        && store
            .entity_components(owner)
            .any(|c| c.attached && c.enabled && c.kind.role().is_spatial_authoring())
}

fn f32x3_size_or_default(value: Option<&PropValue>, default: [f32; 3]) -> Option<[f32; 3]> {
    match value {
        Some(PropValue::F32x3(a)) if a.iter().all(|&x| x.is_finite() && x > 0.0) => Some(*a),
        None => {
            if default.iter().all(|&x| x.is_finite() && x > 0.0) {
                Some(default)
            } else {
                None
            }
        }
        Some(_) => None,
    }
}

/// Extract a [`MeshAssetView`] from a live, enabled [`ComponentRole::Mesh`] component (s-770).
pub fn mesh_asset_view(store: &SceneStore, component_id: ComponentId) -> Option<MeshAssetView> {
    let rec = store.component(component_id)?;
    if !(rec.attached
        && rec.enabled
        && store.is_live(rec.owner)
        && rec.kind.role() == ComponentRole::Mesh)
    {
        return None;
    }
    match rec.kind {
        ComponentKind::BoxMesh => {
            let half_extents = f32x3_size_or_default(
                store.component_property(component_id, edit_field_id::BOX_MESH_SIZE),
                [0.5, 0.5, 0.5],
            )?;
            let uv_scale = f32x3_size_or_default(
                store.component_property(component_id, edit_field_id::BOX_MESH_UV_SCALE),
                [1.0, 1.0, 1.0],
            )?;
            Some(MeshAssetView::Box {
                half_extents,
                uv_scale,
            })
        }
        ComponentKind::SphereMesh => {
            let radius =
                match store.component_property(component_id, edit_field_id::SPHERE_MESH_RADIUS) {
                    Some(PropValue::F32(r)) => *r,
                    None => SPHERE_MESH_DEFAULT_RADIUS,
                    Some(_) => return None,
                };
            let preset =
                match store.component_property(component_id, edit_field_id::SPHERE_MESH_SEGMENTS) {
                    Some(PropValue::U32(p)) => *p,
                    None => SPHERE_MESH_DEFAULT_SEGMENTS_PRESET,
                    Some(_) => return None,
                };
            let segments = sphere_segment_count_for_preset(preset)?;
            let view = MeshAssetView::Sphere { radius, segments };
            view.is_valid().then_some(view)
        }
        ComponentKind::QuadMesh => {
            let width = match store.component_property(component_id, edit_field_id::QUAD_MESH_WIDTH)
            {
                Some(PropValue::F32(w)) => *w,
                None => QUAD_MESH_DEFAULT_WIDTH,
                Some(_) => return None,
            };
            let depth = match store.component_property(component_id, edit_field_id::QUAD_MESH_DEPTH)
            {
                Some(PropValue::F32(d)) => *d,
                None => QUAD_MESH_DEFAULT_DEPTH,
                Some(_) => return None,
            };
            let view = MeshAssetView::Quad { width, depth };
            view.is_valid().then_some(view)
        }
        ComponentKind::StaticMesh => {
            let uri = static_mesh_asset_uri(store, component_id)?;
            let blake3 = asset_uri_blob_blake3_bytes(uri)?;
            let view = MeshAssetView::Static { blake3 };
            view.is_valid().then_some(view)
        }
        _ => None,
    }
}

/// Borrow the validated `alch://` Asset URI from a live, enabled [`ComponentKind::StaticMesh`]
/// component (`None` when unset/empty, disabled, detached, trashed, or invalid · s-814).
pub fn static_mesh_asset_uri(store: &SceneStore, component_id: ComponentId) -> Option<&str> {
    let rec = store.component(component_id)?;
    if !(rec.attached
        && rec.enabled
        && store.is_live(rec.owner)
        && rec.kind == ComponentKind::StaticMesh)
    {
        return None;
    }
    let Some(PropValue::Bytes(bytes)) =
        store.component_property(component_id, edit_field_id::STATIC_MESH_ASSET_URI)
    else {
        return None;
    };
    let uri = core::str::from_utf8(bytes).ok()?;
    match parse_asset_uri(uri).ok()? {
        AssetUriRef::Blob { .. } => Some(uri),
        AssetUriRef::Empty => None,
    }
}

/// True iff `blake3_hex` (case-insensitive 64-hex) is already referenced by any live node
/// (`NODE_PROP_BLAKE3`) or live `StaticMesh` component in `store` (s-814 ownership-laundering
/// quarantine helper).
pub fn scene_contains_blob_blake3(store: &SceneStore, blake3_hex: &str) -> bool {
    if blake3_hex.len() != 64 || !blake3_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    for &eid in store.entity_ids() {
        if !store.is_live(eid) {
            continue;
        }
        if let Some(hex) = store.node_blake3_hex(eid) {
            if hex.eq_ignore_ascii_case(blake3_hex) {
                return true;
            }
        }
        for rec in store.entity_components(eid) {
            if !(rec.attached && rec.kind == ComponentKind::StaticMesh) {
                continue;
            }
            let Some(PropValue::Bytes(bytes)) =
                store.component_property(rec.id, edit_field_id::STATIC_MESH_ASSET_URI)
            else {
                continue;
            };
            let Ok(uri) = core::str::from_utf8(bytes) else {
                continue;
            };
            if let Ok(AssetUriRef::Blob {
                blake3_hex: existing,
                ..
            }) = parse_asset_uri(uri)
            {
                if existing.eq_ignore_ascii_case(blake3_hex) {
                    return true;
                }
            }
        }
    }
    false
}

/// Collect `(entity_id, canonical_uri)` pairs for every live entity whose enabled `MeshRenderer`
/// resolves to a valid [`ComponentKind::StaticMesh`] (s-814).
pub fn collect_resolved_static_mesh_uris(store: &SceneStore) -> Vec<(EntityId, String)> {
    let mut ids: Vec<EntityId> = store.entity_ids().to_vec();
    ids.sort_unstable();
    let mut out = Vec::new();
    for eid in ids {
        if !store.is_live(eid) {
            continue;
        }
        let Some(view) = entity_renderer_view(store, eid) else {
            continue;
        };
        if matches!(view.mesh, MeshAssetView::Static { .. }) {
            if let Some(uri) = static_mesh_asset_uri(store, view.mesh_id) {
                out.push((eid, uri.to_string()));
            }
        }
    }
    out
}

/// Extract a [`ColliderAssetView`] from a live, enabled [`ComponentRole::Collider`] component (s-770 / s-772).
pub fn collider_asset_view(
    store: &SceneStore,
    component_id: ComponentId,
) -> Option<ColliderAssetView> {
    let rec = store.component(component_id)?;
    if !(rec.attached
        && rec.enabled
        && store.is_live(rec.owner)
        && rec.kind.role() == ComponentRole::Collider)
    {
        return None;
    }
    match rec.kind {
        ComponentKind::BoxCollider => {
            let half_extents = f32x3_size_or_default(
                store.component_property(component_id, edit_field_id::BOX_COLLIDER_SIZE),
                [0.5, 0.5, 0.5],
            )?;
            Some(ColliderAssetView::Box { half_extents })
        }
        ComponentKind::SphereCollider => {
            let radius = match store
                .component_property(component_id, edit_field_id::SPHERE_COLLIDER_RADIUS)
            {
                Some(PropValue::F32(r)) => *r,
                None => SPHERE_COLLIDER_DEFAULT_RADIUS,
                Some(_) => return None,
            };
            let view = ColliderAssetView::Sphere { radius };
            view.is_valid().then_some(view)
        }
        _ => None,
    }
}

/// Extract a [`MaterialAssetView`] from a live, enabled [`ComponentRole::Material`] component (s-770).
pub fn material_asset_view(
    store: &SceneStore,
    component_id: ComponentId,
) -> Option<MaterialAssetView> {
    let rec = store.component(component_id)?;
    if !(rec.attached
        && rec.enabled
        && store.is_live(rec.owner)
        && rec.kind.role() == ComponentRole::Material)
    {
        return None;
    }
    match rec.kind {
        ComponentKind::Material => {
            let shader =
                match store.component_property(component_id, edit_field_id::MATERIAL_SHADER) {
                    Some(PropValue::U32(k)) => *k,
                    None => 0,
                    Some(_) => return None,
                };
            let metallic =
                match store.component_property(component_id, edit_field_id::MATERIAL_METALLIC) {
                    Some(PropValue::F32(f)) => *f,
                    None => 0.0,
                    Some(_) => return None,
                };
            let roughness =
                match store.component_property(component_id, edit_field_id::MATERIAL_ROUGHNESS) {
                    Some(PropValue::F32(f)) => *f,
                    None => 0.5,
                    Some(_) => return None,
                };
            let emissive_rgba = match store
                .component_property(component_id, edit_field_id::MATERIAL_EMISSIVE_RGBA)
            {
                Some(PropValue::F32x4(c)) => *c,
                None => [0.0, 0.0, 0.0, 0.0],
                Some(_) => return None,
            };
            let view = MaterialAssetView::PbsMetallic {
                shader,
                metallic,
                roughness,
                emissive_rgba,
            };
            view.is_valid().then_some(view)
        }
        _ => None,
    }
}

/// First enabled [`MeshAssetView`] (min `ComponentId`) owned by `owner` (s-770).
pub fn entity_mesh_asset_view(store: &SceneStore, owner: EntityId) -> Option<MeshAssetView> {
    let cid = entity_first_enabled_component_by_role(store, owner, Some(ComponentRole::Mesh))?;
    mesh_asset_view(store, cid)
}

/// First enabled [`ColliderAssetView`] (min `ComponentId`) owned by `owner` (s-770).
pub fn entity_collider_asset_view(
    store: &SceneStore,
    owner: EntityId,
) -> Option<ColliderAssetView> {
    let cid = entity_first_enabled_component_by_role(store, owner, Some(ComponentRole::Collider))?;
    collider_asset_view(store, cid)
}

/// Extract a [`RigidBodyView`] from a live, enabled [`ComponentRole::PhysicsBody`] component (s-787 / s-789).
///
/// Fails closed (`None`) on missing / detached / disabled / non-`PhysicsBody` component,
/// non-live owner, unknown `MotionType`, type mismatch, non-finite / non-positive `Mass`,
/// or out-of-range `GravityScale` / `LinearDamping`.
pub fn rigid_body_view(store: &SceneStore, component_id: ComponentId) -> Option<RigidBodyView> {
    if component_id == 0 {
        return None;
    }
    let rec = store.component(component_id)?;
    if !(rec.attached
        && rec.enabled
        && store.is_live(rec.owner)
        && rec.kind.role() == ComponentRole::PhysicsBody)
    {
        return None;
    }
    match rec.kind {
        ComponentKind::RigidBody => {
            let motion_raw = match store
                .component_property(component_id, edit_field_id::RIGID_BODY_MOTION_TYPE)
            {
                Some(PropValue::U32(m)) => *m,
                None => RIGID_BODY_DEFAULT_MOTION_TYPE,
                Some(_) => return None,
            };
            let motion_type = RigidBodyMotionType::from_u32(motion_raw)?;
            let mass = match store.component_property(component_id, edit_field_id::RIGID_BODY_MASS)
            {
                Some(PropValue::F32(m)) => *m,
                None => RIGID_BODY_DEFAULT_MASS,
                Some(_) => return None,
            };
            let gravity_scale = match store
                .component_property(component_id, edit_field_id::RIGID_BODY_GRAVITY_SCALE)
            {
                Some(PropValue::F32(g)) => *g,
                None => RIGID_BODY_DEFAULT_GRAVITY_SCALE,
                Some(_) => return None,
            };
            let linear_damping = match store
                .component_property(component_id, edit_field_id::RIGID_BODY_LINEAR_DAMPING)
            {
                Some(PropValue::F32(d)) => *d,
                None => RIGID_BODY_DEFAULT_LINEAR_DAMPING,
                Some(_) => return None,
            };
            let view = RigidBodyView {
                motion_type,
                mass,
                gravity_scale,
                linear_damping,
            };
            view.is_valid().then_some(view)
        }
        _ => None,
    }
}

/// First enabled [`RigidBodyView`] (min `ComponentId`) owned by `owner` (s-787).
pub fn entity_rigid_body_view(store: &SceneStore, owner: EntityId) -> Option<RigidBodyView> {
    let cid =
        entity_first_enabled_component_by_role(store, owner, Some(ComponentRole::PhysicsBody))?;
    rigid_body_view(store, cid)
}

/// First enabled [`MaterialAssetView`] (min `ComponentId`) owned by `owner` (s-770).
pub fn entity_material_asset_view(
    store: &SceneStore,
    owner: EntityId,
) -> Option<MaterialAssetView> {
    let cid = entity_first_enabled_component_by_role(store, owner, Some(ComponentRole::Material))?;
    material_asset_view(store, cid)
}

/// Local half-extents from an enabled `BoxMesh` on `owner` (FieldSpec default when unset).
pub fn entity_box_mesh_half_extents(store: &SceneStore, owner: EntityId) -> Option<[f32; 3]> {
    let cid = resolve_same_entity_component_ref(store, owner, ComponentKind::BoxMesh, 0)?;
    mesh_asset_view(store, cid).map(MeshAssetView::bounding_half_extents)
}

/// Local half-extents from an enabled `BoxCollider` on `owner` (FieldSpec default when unset).
pub fn entity_box_collider_half_extents(store: &SceneStore, owner: EntityId) -> Option<[f32; 3]> {
    let cid = resolve_same_entity_component_ref(store, owner, ComponentKind::BoxCollider, 0)?;
    collider_asset_view(store, cid).map(ColliderAssetView::bounding_half_extents)
}

/// Role-driven local bounds `(half_extents, corner_radius)`: prefers enabled `Collider`,
/// else enabled `Mesh` on `owner` (`SimPatch::SetProceduralBounds` projection · s-770).
pub fn entity_procedural_bounds_projection(
    store: &SceneStore,
    owner: EntityId,
) -> Option<([f32; 3], f32)> {
    entity_collider_asset_view(store, owner)
        .map(|v| (v.bounding_half_extents(), v.corner_radius()))
        .or_else(|| {
            entity_mesh_asset_view(store, owner)
                .map(|v| (v.bounding_half_extents(), v.corner_radius()))
        })
}

/// Role-driven local half-extents: prefers enabled `Collider`, else enabled `Mesh` on `owner` (s-770).
pub fn entity_procedural_bounds_half_extents(
    store: &SceneStore,
    owner: EntityId,
) -> Option<[f32; 3]> {
    entity_procedural_bounds_projection(store, owner).map(|(he, _)| he)
}

/// Compatibility alias for [`entity_procedural_bounds_half_extents`] (prefer role-based name).
#[inline]
pub fn entity_procedural_box_half_extents(store: &SceneStore, owner: EntityId) -> Option<[f32; 3]> {
    entity_procedural_bounds_half_extents(store, owner)
}

/// Uniform half-extent mirror for legacy `BoxDefs` / host `CuboidBoxes` (max axis).
#[inline]
pub fn uniform_half_extent(half_extents: [f32; 3]) -> f32 {
    half_extents[0].max(half_extents[1]).max(half_extents[2])
}

fn renderer_asset_refs(store: &SceneStore, renderer_id: ComponentId) -> Option<(u64, u64)> {
    let rec = store.component(renderer_id)?;
    match rec.kind {
        ComponentKind::MeshRenderer => {
            let mesh =
                match store.component_property(renderer_id, edit_field_id::MESH_RENDERER_MESH) {
                    Some(PropValue::ComponentRef(r)) => *r,
                    _ => 0,
                };
            let material = match store
                .component_property(renderer_id, edit_field_id::MESH_RENDERER_MATERIAL)
            {
                Some(PropValue::ComponentRef(r)) => *r,
                _ => 0,
            };
            Some((mesh, material))
        }
        _ => None,
    }
}

/// Resolve an enabled [`ComponentRole::Renderer`] on `owner` into [`ResolvedRendererView`] (s-770).
///
/// Mesh / Material must be **explicit** non-zero `ComponentRef`s (s-734) whose targets resolve
/// fail-closed under `ComponentRole::Mesh` and `ComponentRole::Material` respectively.
pub fn entity_renderer_view(store: &SceneStore, owner: EntityId) -> Option<ResolvedRendererView> {
    let renderer_id =
        entity_first_enabled_component_by_role(store, owner, Some(ComponentRole::Renderer))?;
    let (mesh_ref, mat_ref) = renderer_asset_refs(store, renderer_id)?;
    let mesh_id = resolve_component_ref_by_role(store, Some(ComponentRole::Mesh), mesh_ref)?;
    let material_id = resolve_component_ref_by_role(store, Some(ComponentRole::Material), mat_ref)?;
    let mesh = mesh_asset_view(store, mesh_id)?;
    let material = material_asset_view(store, material_id)?;
    Some(ResolvedRendererView {
        renderer_id,
        mesh_id,
        material_id,
        mesh,
        material,
    })
}

/// Canonical draw half-extent when an enabled `Renderer` resolves `Mesh` + `Material` roles.
///
/// Mesh／Material must be **explicit** non-zero `ComponentRef`s (s-734). `0` / unset is
/// unresolved (= no draw); no same-entity implicit fill. Resolved ids may live on other
/// entities ([`resolve_component_ref_by_role`], s-733 / s-770).
///
/// Returns `None` when a `Renderer` is present but unresolved (no Material-only fallback).
pub fn entity_mesh_renderer_draw_half_extent(store: &SceneStore, owner: EntityId) -> Option<f32> {
    entity_renderer_view(store, owner).map(|view| view.mesh.uniform_half_extent())
}

/// Material-only legacy draw path — **removed** (s-737).
///
/// Always returns `None`. Kept as a named API so retention tests can pin
/// [`MATERIAL_ONLY_DRAW_FALLBACK_RETENTION`] without resurrecting the shortcut.
pub fn entity_material_only_fallback_half_extent(
    _store: &SceneStore,
    _owner: EntityId,
) -> Option<f32> {
    None
}

/// Draw geometry from an enabled `Renderer` (`Some(MeshAssetView)`), or `None` when
/// no resolved `Renderer` draws this entity (s-772).
///
/// Callers rendering procedural shapes pair this with [`entity_projected_draw_half_extent`] so
/// resolved `Renderer` entities select their exact [`MeshAssetView`] (`Box` / `Sphere`) while
/// legacy Manifest / primitive nodes continue to draw via node `HALF_EXTENT`.
pub fn entity_projected_draw_mesh(store: &SceneStore, owner: EntityId) -> Option<MeshAssetView> {
    entity_renderer_view(store, owner).map(|view| view.mesh)
}

/// Draw half-extent: `Renderer` role path first; else delegates to the legacy
/// compatibility boundary ([`super::legacy_compat::legacy_node_half_extent`]) when
/// no `Renderer` is enabled **and** no `Material` is enabled (component-less Manifest /
/// primitive seeds).
///
/// s-737 removes **Material-only** draw from the legacy node property. s-773 isolates
/// the legacy read itself into [`super::legacy_compat`].
pub fn entity_projected_draw_half_extent(store: &SceneStore, owner: EntityId) -> Option<f32> {
    if entity_has_enabled_role(store, owner, ComponentRole::Renderer) {
        return entity_mesh_renderer_draw_half_extent(store, owner);
    }
    // s-737: Material without Renderer is fail-closed (no legacy half-extent draw).
    if entity_has_enabled_role(store, owner, ComponentRole::Material) {
        return None;
    }
    super::legacy_compat::legacy_node_half_extent(store, owner)
}

/// Nearest live ancestor-or-self that has a valid, enabled `RigidBody` (`ComponentRole::PhysicsBody` · s-788).
///
/// Walks parents up to [`super::MAX_PARENT_HOPS`]. Fails closed on disabled / detached /
/// invalid `RigidBody` components (via [`entity_rigid_body_view`]).
pub fn entity_enclosing_rigid_body(store: &SceneStore, owner: EntityId) -> Option<EntityId> {
    if owner == 0 || !store.is_live(owner) {
        return None;
    }
    let mut cur = owner;
    for _ in 0..=super::MAX_PARENT_HOPS {
        if entity_rigid_body_view(store, cur).is_some() {
            return Some(cur);
        }
        match store.parent(cur) {
            Some(p) if p != 0 && store.is_live(p) => cur = p,
            _ => return None,
        }
    }
    None
}

/// Nearest live ancestor-or-self that has an enabled `ObjectRoot` (s-735).
///
/// Walks parents up to [`super::MAX_PARENT_HOPS`]. Returns `None` when no ObjectRoot
/// is found (Phase1 same-entity Grab fallback applies).
pub fn entity_enclosing_object_root(store: &SceneStore, owner: EntityId) -> Option<EntityId> {
    if owner == 0 || !store.is_live(owner) {
        return None;
    }
    let mut cur = owner;
    for _ in 0..=super::MAX_PARENT_HOPS {
        if entity_has_enabled_kind(store, cur, ComponentKind::ObjectRoot) {
            return Some(cur);
        }
        match store.parent(cur) {
            Some(p) if p != 0 && store.is_live(p) => cur = p,
            _ => return None,
        }
    }
    None
}

/// Nearest body/object scope root for `owner` (s-788: `RigidBody` first, `ObjectRoot` fallback).
///
/// Follows the Unity / Resonite body-root rule: each entity belongs to the nearest live
/// ancestor-or-self with a valid, enabled `RigidBody`. Only when no enclosing `RigidBody`
/// exists does resolution fall back to [`entity_enclosing_object_root`]. Shared by host
/// physics projection (`CuboidBoxes`), Grab move-target selection, and client hit/highlight
/// mediation so dual bodies and Grab target splits cannot occur.
#[inline]
pub fn entity_enclosing_body_or_object_root(
    store: &SceneStore,
    owner: EntityId,
) -> Option<EntityId> {
    entity_enclosing_rigid_body(store, owner).or_else(|| entity_enclosing_object_root(store, owner))
}

/// Live entities in `root`'s **exclusive** `RigidBody` or `ObjectRoot` scope (BFS; s-735 / s-788).
///
/// Dual to [`entity_enclosing_body_or_object_root`]:
/// - When `root` carries a valid, enabled `RigidBody`, descends into all live descendants
///   except subtrees rooted at another live entity with a valid, enabled `RigidBody`
///   (nested `RigidBody` boundary cut).
/// - Otherwise (`ObjectRoot` fallback scope), descends into live descendants except subtrees
///   rooted at either a valid, enabled `RigidBody` or an enabled `ObjectRoot`.
fn body_or_object_root_exclusive_entity_ids(store: &SceneStore, root: EntityId) -> Vec<EntityId> {
    if root == 0 || !store.is_live(root) {
        return Vec::new();
    }
    let is_rigid_body_scope = entity_rigid_body_view(store, root).is_some();
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(root);
    while let Some(eid) = queue.pop_front() {
        out.push(eid);
        for &child in store.children_of(Some(eid)) {
            if !store.is_live(child) {
                continue;
            }
            if entity_rigid_body_view(store, child).is_some() {
                continue;
            }
            if !is_rigid_body_scope
                && entity_has_enabled_kind(store, child, ComponentKind::ObjectRoot)
            {
                continue;
            }
            queue.push_back(child);
        }
    }
    out
}

/// First enabled [`ColliderAssetView`] with finite positive extent in the enclosing
/// `RigidBody` (preferred) or `ObjectRoot` exclusive scope (or on `owner` for Phase1;
/// s-735 / s-770 / s-788).
pub fn entity_object_root_collider_view(
    store: &SceneStore,
    owner: EntityId,
) -> Option<ColliderAssetView> {
    if let Some(scope_root) = entity_enclosing_body_or_object_root(store, owner) {
        return body_or_object_root_exclusive_entity_ids(store, scope_root)
            .into_iter()
            .find_map(|eid| {
                let view = entity_collider_asset_view(store, eid)?;
                let he = view.uniform_half_extent();
                (he.is_finite() && he > 0.0).then_some(view)
            });
    }
    let view = entity_collider_asset_view(store, owner)?;
    let he = view.uniform_half_extent();
    (he.is_finite() && he > 0.0).then_some(view)
}

/// Uniform half-extent from the first sized `Collider`-role component in the enclosing
/// `RigidBody` / `ObjectRoot` exclusive scope (or on `owner` for Phase1). Shared by client
/// hit and host Cuboid Size.
pub fn entity_object_root_collider_half_extent(store: &SceneStore, owner: EntityId) -> Option<f32> {
    entity_object_root_collider_view(store, owner).map(ColliderAssetView::uniform_half_extent)
}

/// Grab gate (s-735 / s-770 / s-788 / design §5.2).
///
/// - With an enclosing `RigidBody` (preferred) or `ObjectRoot`: **only the scope root entity**
///   is grabbable, and only when its **exclusive** scope has both an enabled `Grab`-role component
///   and a valid, sized `Collider`-role component (`entity_collider_asset_view`; nested child
///   `RigidBody` / `ObjectRoot` subtrees are separate bodies/objects).
/// - Without enclosing `RigidBody` or `ObjectRoot` (Phase1): same-entity `Grab` + valid `Collider`.
pub fn entity_component_grabbable(store: &SceneStore, owner: EntityId) -> bool {
    if let Some(root) = entity_enclosing_body_or_object_root(store, owner) {
        if owner != root {
            return false;
        }
        let mut has_grab = false;
        let mut has_collider = false;
        for eid in body_or_object_root_exclusive_entity_ids(store, root) {
            if !has_grab && entity_has_enabled_role(store, eid, ComponentRole::Grab) {
                has_grab = true;
            }
            if !has_collider && entity_collider_asset_view(store, eid).is_some() {
                has_collider = true;
            }
            if has_grab && has_collider {
                return true;
            }
        }
        return false;
    }
    entity_has_enabled_role(store, owner, ComponentRole::Grab)
        && entity_collider_asset_view(store, owner).is_some()
}

/// Cuboid / Grab **move** target for a collider-bearing entity (s-735 / s-770 / s-788).
///
/// Prefers nearest enclosing valid `RigidBody`, else enclosing `ObjectRoot`, else
/// `collider_owner` (Phase1).
#[inline]
pub fn entity_collider_promote_target(store: &SceneStore, collider_owner: EntityId) -> EntityId {
    entity_enclosing_body_or_object_root(store, collider_owner).unwrap_or(collider_owner)
}

/// Compatibility alias for [`entity_collider_promote_target`].
#[inline]
pub fn entity_procedural_box_promote_target(
    store: &SceneStore,
    collider_owner: EntityId,
) -> EntityId {
    entity_collider_promote_target(store, collider_owner)
}

/// Uniform half-extent for Grab / client hit when `owner` is the Grab move target (s-735 / s-770 / s-788).
///
/// Reads size from an enabled `Collider`-role component in the exclusive `RigidBody` (preferred)
/// or `ObjectRoot` fallback scope (or on `owner` for Phase1). Independent of `Renderer` draw
/// projection so a body / `ObjectRoot` can carry hit size without a local `Renderer`.
pub fn entity_grab_hit_half_extent(store: &SceneStore, owner: EntityId) -> Option<f32> {
    if !entity_component_grabbable(store, owner) {
        return None;
    }
    entity_object_root_collider_half_extent(store, owner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_store::{CrdtOp, OpTimestamp, PropValue};

    fn ts(l: u64) -> OpTimestamp {
        OpTimestamp::new(l, 0)
    }

    fn spawn(store: &mut SceneStore, id: EntityId, lamport: u64) {
        assert_eq!(
            store.apply(CrdtOp::SpawnNode {
                ts: ts(lamport),
                node: id,
                parent: None,
            }),
            crate::scene_store::ApplyOutcome::Applied
        );
    }

    fn spawn_under(store: &mut SceneStore, id: EntityId, parent: EntityId, lamport: u64) {
        assert_eq!(
            store.apply(CrdtOp::SpawnNode {
                ts: ts(lamport),
                node: id,
                parent: Some(parent),
            }),
            crate::scene_store::ApplyOutcome::Applied
        );
    }

    fn attach(
        store: &mut SceneStore,
        lamport: u64,
        cid: ComponentId,
        owner: EntityId,
        kind: ComponentKind,
    ) {
        assert_eq!(
            store.apply(CrdtOp::AttachComponent {
                ts: ts(lamport),
                component_id: cid,
                owner,
                kind,
            }),
            crate::scene_store::ApplyOutcome::Applied
        );
    }

    fn set_component_ref(
        store: &mut SceneStore,
        lamport: u64,
        component_id: ComponentId,
        prop_key: u32,
        target: ComponentId,
    ) {
        assert_eq!(
            store.apply(CrdtOp::SetComponentProperty {
                ts: ts(lamport),
                component_id,
                prop_key,
                value: PropValue::ComponentRef(target),
            }),
            crate::scene_store::ApplyOutcome::Applied
        );
    }

    #[test]
    fn implicit_ref_picks_min_enabled_component_id() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        attach(&mut store, 2, 200, 10, ComponentKind::BoxMesh);
        attach(&mut store, 3, 100, 10, ComponentKind::BoxMesh);
        assert_eq!(
            resolve_same_entity_component_ref(&store, 10, ComponentKind::BoxMesh, 0),
            Some(100)
        );
    }

    #[test]
    fn explicit_invalid_ref_does_not_fall_back() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        attach(&mut store, 2, 100, 10, ComponentKind::BoxMesh);
        assert_eq!(
            resolve_same_entity_component_ref(&store, 10, ComponentKind::BoxMesh, 999),
            None
        );
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 999),
            None
        );
    }

    /// s-733: explicit ComponentRef resolves across entity owners.
    #[test]
    fn resolve_component_ref_allows_cross_entity_explicit() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        spawn(&mut store, 20, 2);
        attach(&mut store, 3, 100, 20, ComponentKind::BoxMesh);
        assert_eq!(
            resolve_same_entity_component_ref(&store, 10, ComponentKind::BoxMesh, 100),
            None,
            "same-entity resolver must reject other owner"
        );
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 100),
            Some(100)
        );
    }

    /// s-733: missing / disabled / wrong kind stay fail-closed (no implicit fallback).
    #[test]
    fn resolve_component_ref_explicit_fail_closed() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        spawn(&mut store, 20, 2);
        attach(&mut store, 3, 100, 20, ComponentKind::BoxMesh);
        attach(&mut store, 4, 200, 20, ComponentKind::Material);
        assert!(store
            .apply(CrdtOp::SetComponentEnabled {
                ts: ts(5),
                component_id: 100,
                enabled: false,
            })
            .is_success());
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 100),
            None,
            "disabled"
        );
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 200),
            None,
            "wrong kind"
        );
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 999),
            None,
            "missing"
        );
        // Local BoxMesh exists but must not rescue a bad explicit id.
        attach(&mut store, 6, 300, 10, ComponentKind::BoxMesh);
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 100),
            None
        );
        // Detached explicit ref stays fail-closed.
        attach(&mut store, 7, 400, 20, ComponentKind::BoxMesh);
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 400),
            Some(400)
        );
        assert!(store
            .apply(CrdtOp::DetachComponent {
                ts: ts(8),
                component_id: 400,
            })
            .is_success());
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 400),
            None,
            "detached"
        );
        // Trashed asset owner stays fail-closed (component row may remain).
        attach(&mut store, 9, 500, 20, ComponentKind::BoxMesh);
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 500),
            Some(500)
        );
        store
            .move_to_trash_sparse(20, ts(10))
            .expect("trash asset entity");
        assert!(!store.is_live(20));
        assert_eq!(
            resolve_component_ref(&store, 10, ComponentKind::BoxMesh, 500),
            None,
            "trashed owner"
        );
    }

    /// s-733: MeshRenderer on draw entity + assets on sibling entity → draw half-extent.
    #[test]
    fn mesh_renderer_draw_reads_cross_entity_mesh_and_material() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1); // render (MeshRenderer)
        spawn(&mut store, 20, 2); // mesh asset
        spawn(&mut store, 30, 3); // material asset
        attach(&mut store, 4, 1, 20, ComponentKind::BoxMesh);
        attach(&mut store, 5, 2, 30, ComponentKind::Material);
        attach(&mut store, 6, 3, 10, ComponentKind::MeshRenderer);
        // s-734: unset (0) refs → no draw even before cross-entity resolve runs.
        assert_eq!(entity_mesh_renderer_draw_half_extent(&store, 10), None);
        set_component_ref(&mut store, 7, 3, edit_field_id::MESH_RENDERER_MESH, 1);
        set_component_ref(&mut store, 8, 3, edit_field_id::MESH_RENDERER_MATERIAL, 2);
        assert_eq!(entity_mesh_renderer_draw_half_extent(&store, 10), Some(0.5));
        // Custom BoxMesh size on the asset entity feeds draw half-extent.
        assert_eq!(
            store.apply(CrdtOp::SetComponentProperty {
                ts: ts(9),
                component_id: 1,
                prop_key: edit_field_id::BOX_MESH_SIZE,
                value: PropValue::F32x3([0.25, 0.4, 0.1]),
            }),
            crate::scene_store::ApplyOutcome::Applied
        );
        assert_eq!(entity_mesh_renderer_draw_half_extent(&store, 10), Some(0.4));
    }

    /// s-734: unset (`0`) mesh/material refs do not draw even when assets share the entity.
    #[test]
    fn mesh_renderer_draw_requires_explicit_refs_not_implicit_zero() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        attach(&mut store, 2, 1, 10, ComponentKind::BoxMesh);
        attach(&mut store, 3, 2, 10, ComponentKind::Material);
        attach(&mut store, 4, 3, 10, ComponentKind::MeshRenderer);
        assert_eq!(entity_mesh_renderer_draw_half_extent(&store, 10), None);
        set_component_ref(&mut store, 5, 3, edit_field_id::MESH_RENDERER_MESH, 1);
        assert_eq!(
            entity_mesh_renderer_draw_half_extent(&store, 10),
            None,
            "material still unset"
        );
        set_component_ref(&mut store, 6, 3, edit_field_id::MESH_RENDERER_MATERIAL, 2);
        assert_eq!(entity_mesh_renderer_draw_half_extent(&store, 10), Some(0.5));
        assert_eq!(
            store.summary_enabled_bits(10) & crate::sim_arena::COMP_MESH_RENDER,
            crate::sim_arena::COMP_MESH_RENDER
        );
        assert_eq!(
            store.summary_enabled_bits(10) & crate::sim_arena::COMP_COLLIDER,
            0
        );
    }

    #[test]
    fn material_alone_does_not_set_mesh_render_bit() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        attach(&mut store, 2, 1, 10, ComponentKind::Material);
        assert_eq!(
            store.summary_enabled_bits(10) & crate::sim_arena::COMP_MESH_RENDER,
            0
        );
    }

    #[test]
    fn grab_requires_collider_and_grabbable() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        attach(&mut store, 2, 1, 10, ComponentKind::Grabbable);
        assert!(!entity_component_grabbable(&store, 10));
        attach(&mut store, 3, 2, 10, ComponentKind::BoxCollider);
        assert!(entity_component_grabbable(&store, 10));
        assert_eq!(
            store.summary_enabled_bits(10)
                & (crate::sim_arena::COMP_COLLIDER | crate::sim_arena::COMP_GRABBABLE),
            crate::sim_arena::COMP_COLLIDER | crate::sim_arena::COMP_GRABBABLE
        );
    }

    /// s-737: Material-only `HALF_EXTENT` draw fallback is removed (always `None`).
    #[test]
    fn material_only_fallback_removed_never_projects_half_extent() {
        assert_eq!(MATERIAL_ONLY_DRAW_FALLBACK_RETENTION, "removed");
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        attach(&mut store, 2, 1, 10, ComponentKind::Material);
        let _ = store.apply(CrdtOp::SetProperty {
            ts: ts(3),
            node: 10,
            prop_key: edit_field_id::HALF_EXTENT,
            value: PropValue::F32(0.4),
        });
        assert_eq!(entity_material_only_fallback_half_extent(&store, 10), None);
        assert_eq!(
            entity_projected_draw_half_extent(&store, 10),
            None,
            "Material-only must not draw from node HALF_EXTENT"
        );
        attach(&mut store, 4, 2, 10, ComponentKind::MeshRenderer);
        assert_eq!(entity_projected_draw_half_extent(&store, 10), None);
    }

    /// s-737: component-less Manifest / primitive nodes still project node HALF_EXTENT.
    #[test]
    fn component_less_node_half_extent_still_projects() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        let _ = store.apply(CrdtOp::SetProperty {
            ts: ts(2),
            node: 10,
            prop_key: edit_field_id::HALF_EXTENT,
            value: PropValue::F32(0.35),
        });
        assert_eq!(entity_projected_draw_half_extent(&store, 10), Some(0.35));
    }

    /// s-737: +B / hierarchy path draws and grabs without node HALF_EXTENT / FLAGS.
    #[test]
    fn s737_hierarchy_projects_draw_and_grab_without_half_extent_or_flags() {
        let mut store = SceneStore::new();
        spawn(&mut store, 100, 1); // box ObjectRoot
        spawn_under(&mut store, 101, 100, 2); // assets
        spawn_under(&mut store, 102, 100, 3); // view
        spawn_under(&mut store, 103, 101, 4); // mesh
        spawn_under(&mut store, 104, 101, 5); // material
        spawn_under(&mut store, 105, 102, 6); // render
        attach(&mut store, 10, 1, 100, ComponentKind::ObjectRoot);
        attach(&mut store, 11, 2, 100, ComponentKind::Grabbable);
        attach(&mut store, 12, 3, 103, ComponentKind::BoxMesh);
        attach(&mut store, 13, 4, 104, ComponentKind::Material);
        attach(&mut store, 14, 5, 105, ComponentKind::MeshRenderer);
        attach(&mut store, 15, 6, 105, ComponentKind::BoxCollider);
        set_component_ref(&mut store, 16, 5, edit_field_id::MESH_RENDERER_MESH, 3);
        set_component_ref(&mut store, 17, 5, edit_field_id::MESH_RENDERER_MATERIAL, 4);
        assert!(store.node_half_extent(100).is_none());
        assert!(store.node_half_extent(105).is_none());
        assert_eq!(entity_projected_draw_half_extent(&store, 105), Some(0.5));
        assert!(entity_component_grabbable(&store, 100));
        assert!(!entity_component_grabbable(&store, 105));
        assert_eq!(entity_grab_hit_half_extent(&store, 100), Some(0.5));
    }

    #[test]
    fn attach_box_mesh_enqueues_set_procedural_bounds() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        let _ = store.drain_patches();
        attach(&mut store, 2, 1, 10, ComponentKind::BoxMesh);
        let patches = store.drain_patches();
        assert!(patches.iter().any(|p| matches!(
            p,
            crate::scene_store::SimPatch::SetProceduralBounds {
                slot: 10,
                half_extents: [0.5, 0.5, 0.5],
                ..
            }
        )));
    }

    /// s-718 + s-734: SpawnNode + Attach 6 種 + 明示 Mesh/Material Ref で描画・Grab。
    #[test]
    fn s718_spawn_attach_six_kinds_projects_draw_and_grab() {
        let mut store = SceneStore::new();
        spawn(&mut store, 718, 1);
        attach(&mut store, 2, 1, 718, ComponentKind::ObjectRoot);
        attach(&mut store, 3, 2, 718, ComponentKind::Grabbable);
        attach(&mut store, 4, 3, 718, ComponentKind::BoxMesh);
        attach(&mut store, 5, 4, 718, ComponentKind::Material);
        attach(&mut store, 6, 5, 718, ComponentKind::MeshRenderer);
        attach(&mut store, 7, 6, 718, ComponentKind::BoxCollider);
        assert_eq!(
            entity_projected_draw_half_extent(&store, 718),
            None,
            "s-734: attach alone is not enough"
        );
        set_component_ref(&mut store, 8, 5, edit_field_id::MESH_RENDERER_MESH, 3);
        set_component_ref(&mut store, 9, 5, edit_field_id::MESH_RENDERER_MATERIAL, 4);
        assert_eq!(entity_projected_draw_half_extent(&store, 718), Some(0.5));
        assert!(entity_component_grabbable(&store, 718));
        assert_eq!(
            store.summary_enabled_bits(718)
                & (crate::sim_arena::COMP_MESH_RENDER
                    | crate::sim_arena::COMP_COLLIDER
                    | crate::sim_arena::COMP_GRABBABLE),
            crate::sim_arena::COMP_MESH_RENDER
                | crate::sim_arena::COMP_COLLIDER
                | crate::sim_arena::COMP_GRABBABLE
        );
    }

    /// s-735: Grabbable on ObjectRoot + BoxCollider on descendant → only ObjectRoot is grabbable.
    #[test]
    fn s735_object_root_subtree_separates_grabbable_and_collider() {
        let mut store = SceneStore::new();
        spawn(&mut store, 100, 1);
        spawn_under(&mut store, 101, 100, 2);
        attach(&mut store, 10, 3, 100, ComponentKind::ObjectRoot);
        attach(&mut store, 11, 4, 100, ComponentKind::Grabbable);
        attach(&mut store, 12, 5, 101, ComponentKind::BoxCollider);
        assert_eq!(entity_enclosing_object_root(&store, 101), Some(100));
        assert_eq!(entity_procedural_box_promote_target(&store, 101), 100);
        assert!(entity_component_grabbable(&store, 100));
        assert!(
            !entity_component_grabbable(&store, 101),
            "collider child must not be the Grab move target"
        );
    }

    /// s-735: components outside the ObjectRoot boundary do not unlock Grab.
    #[test]
    fn s735_grabbable_outside_object_root_is_fail_closed() {
        let mut store = SceneStore::new();
        spawn(&mut store, 200, 1);
        spawn_under(&mut store, 201, 200, 2);
        spawn_under(&mut store, 202, 201, 3);
        // ObjectRoot only on mid node; Grabbable on ancestor outside that boundary.
        attach(&mut store, 20, 4, 201, ComponentKind::ObjectRoot);
        attach(&mut store, 21, 5, 200, ComponentKind::Grabbable);
        attach(&mut store, 22, 6, 202, ComponentKind::BoxCollider);
        assert_eq!(entity_enclosing_object_root(&store, 202), Some(201));
        assert!(!entity_component_grabbable(&store, 201));
        assert!(!entity_component_grabbable(&store, 202));
        assert!(!entity_component_grabbable(&store, 200));
    }

    /// s-735: Grabbable and BoxCollider on different descendants under ObjectRoot.
    #[test]
    fn s735_grabbable_and_collider_on_separate_descendants() {
        let mut store = SceneStore::new();
        spawn(&mut store, 300, 1);
        spawn_under(&mut store, 301, 300, 2);
        spawn_under(&mut store, 302, 300, 3);
        attach(&mut store, 30, 4, 300, ComponentKind::ObjectRoot);
        attach(&mut store, 31, 5, 301, ComponentKind::Grabbable);
        attach(&mut store, 32, 6, 302, ComponentKind::BoxCollider);
        assert!(entity_component_grabbable(&store, 300));
        assert!(!entity_component_grabbable(&store, 301));
        assert!(!entity_component_grabbable(&store, 302));
        assert_eq!(entity_procedural_box_promote_target(&store, 302), 300);
        assert_eq!(entity_grab_hit_half_extent(&store, 300), Some(0.5));
        assert_eq!(entity_grab_hit_half_extent(&store, 301), None);
    }

    /// s-735: nested ObjectRoot — outer must not inherit inner Grab; promote stays nearest.
    #[test]
    fn s735_nested_object_root_scopes_do_not_cross() {
        let mut store = SceneStore::new();
        spawn(&mut store, 400, 1); // outer ObjectRoot
        spawn_under(&mut store, 401, 400, 2); // inner ObjectRoot + Grabbable + Collider
        attach(&mut store, 40, 1, 400, ComponentKind::ObjectRoot);
        attach(&mut store, 41, 2, 401, ComponentKind::ObjectRoot);
        attach(&mut store, 42, 3, 401, ComponentKind::Grabbable);
        attach(&mut store, 43, 4, 401, ComponentKind::BoxCollider);
        assert_eq!(entity_enclosing_object_root(&store, 401), Some(401));
        assert_eq!(entity_procedural_box_promote_target(&store, 401), 401);
        assert!(entity_component_grabbable(&store, 401));
        assert!(
            !entity_component_grabbable(&store, 400),
            "outer ObjectRoot must not grab via nested ObjectRoot components"
        );
        assert_eq!(entity_grab_hit_half_extent(&store, 401), Some(0.5));
        assert_eq!(entity_grab_hit_half_extent(&store, 400), None);
    }

    /// s-770: `resolve_component_ref_by_role`, `resolve_same_entity_component_ref_by_role`,
    /// and `entity_first_enabled_component_by_role` are fail-closed for `Some(role)`,
    /// `explicit_ref == 0`, cross-entity same-entity checks, and keep arbitrary-role resolution
    /// for `None` (Logic `SOURCE/TARGET_COMPONENT`).
    #[test]
    fn s770_resolve_component_ref_by_role_fail_closed_and_logic_any_role() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        spawn(&mut store, 20, 2);
        attach(&mut store, 3, 100, 20, ComponentKind::BoxMesh);
        attach(&mut store, 4, 200, 20, ComponentKind::Material);
        attach(&mut store, 5, 300, 20, ComponentKind::BoxCollider);
        attach(&mut store, 6, 400, 20, ComponentKind::Light);
        attach(&mut store, 7, 500, 10, ComponentKind::BoxMesh);

        // Matching role resolves across entities.
        assert_eq!(
            resolve_component_ref_by_role(&store, Some(ComponentRole::Mesh), 100),
            Some(100)
        );
        assert_eq!(
            resolve_component_ref_by_role(&store, Some(ComponentRole::Material), 200),
            Some(200)
        );
        // explicit_ref == 0 is always None (no implicit fallback).
        assert_eq!(
            resolve_component_ref_by_role(&store, Some(ComponentRole::Mesh), 0),
            None
        );
        assert_eq!(resolve_component_ref_by_role(&store, None, 0), None);

        // Same-entity ref resolver accepts only refs owned by `owner` and rejects 0 / cross-entity.
        assert_eq!(
            resolve_same_entity_component_ref_by_role(&store, 10, Some(ComponentRole::Mesh), 500),
            Some(500)
        );
        assert_eq!(
            resolve_same_entity_component_ref_by_role(&store, 10, Some(ComponentRole::Mesh), 100),
            None,
            "cross-entity ref must be rejected by same-entity resolver"
        );
        assert_eq!(
            resolve_same_entity_component_ref_by_role(&store, 10, Some(ComponentRole::Mesh), 0),
            None,
            "explicit_ref == 0 must be rejected by same-entity resolver"
        );
        // First enabled component lookup on owner.
        assert_eq!(
            entity_first_enabled_component_by_role(&store, 10, Some(ComponentRole::Mesh)),
            Some(500)
        );
        assert_eq!(
            entity_first_enabled_component_by_role(&store, 10, Some(ComponentRole::Material)),
            None
        );

        // Mismatched role fails closed with no fallback to local BoxMesh(500).
        assert_eq!(
            resolve_component_ref_by_role(&store, Some(ComponentRole::Mesh), 200),
            None,
            "Material must not satisfy Mesh role"
        );
        assert_eq!(
            resolve_component_ref_by_role(&store, Some(ComponentRole::Mesh), 300),
            None,
            "Collider must not satisfy Mesh role"
        );
        assert_eq!(
            resolve_component_ref_by_role(&store, Some(ComponentRole::Material), 100),
            None,
            "Mesh must not satisfy Material role"
        );
        // `accepts: None` (Logic SOURCE/TARGET_COMPONENT) resolves any live enabled role.
        for cid in [100u64, 200, 300, 400] {
            assert_eq!(
                resolve_component_ref_by_role(&store, None, cid),
                Some(cid),
                "unconstrained ComponentRef must resolve component {cid}"
            );
        }
        // Disabled / detached / trashed owner stay fail-closed even when `accepts: None`.
        assert!(store
            .apply(CrdtOp::SetComponentEnabled {
                ts: ts(8),
                component_id: 400,
                enabled: false,
            })
            .is_success());
        assert_eq!(resolve_component_ref_by_role(&store, None, 400), None);
        assert!(store
            .apply(CrdtOp::DetachComponent {
                ts: ts(9),
                component_id: 300,
            })
            .is_success());
        assert_eq!(resolve_component_ref_by_role(&store, None, 300), None);
        store
            .move_to_trash_sparse(20, ts(10))
            .expect("trash owner 20");
        assert_eq!(
            resolve_component_ref_by_role(&store, Some(ComponentRole::Mesh), 100),
            None
        );
        assert_eq!(resolve_component_ref_by_role(&store, None, 200), None);
        assert_eq!(
            resolve_same_entity_component_ref_by_role(&store, 20, Some(ComponentRole::Mesh), 100),
            None,
            "trashed owner must fail closed in same-entity resolver"
        );
        assert_eq!(
            entity_first_enabled_component_by_role(&store, 20, Some(ComponentRole::Mesh)),
            None,
            "trashed owner must fail closed in first-enabled lookup"
        );
    }

    /// s-770: Renderer / Mesh / Material / Collider value-type views and wrong-role rejection.
    #[test]
    fn s770_asset_views_and_renderer_reject_swapped_roles() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        spawn(&mut store, 20, 2);
        attach(&mut store, 3, 1, 20, ComponentKind::BoxMesh);
        attach(&mut store, 4, 2, 20, ComponentKind::Material);
        attach(&mut store, 5, 3, 10, ComponentKind::MeshRenderer);
        attach(&mut store, 6, 4, 10, ComponentKind::BoxCollider);

        assert_eq!(
            entity_collider_asset_view(&store, 10),
            Some(ColliderAssetView::Box {
                half_extents: [0.5, 0.5, 0.5],
            })
        );
        assert_eq!(
            entity_mesh_asset_view(&store, 20),
            Some(MeshAssetView::Box {
                half_extents: [0.5, 0.5, 0.5],
                uv_scale: [1.0, 1.0, 1.0],
            })
        );
        assert_eq!(
            entity_material_asset_view(&store, 20),
            Some(MaterialAssetView::PbsMetallic {
                shader: 0,
                metallic: 0.0,
                roughness: 0.5,
                emissive_rgba: [0.0, 0.0, 0.0, 0.0],
            })
        );

        // Swapped roles (Material in Mesh slot, Mesh in Material slot) fail closed.
        set_component_ref(&mut store, 7, 3, edit_field_id::MESH_RENDERER_MESH, 2);
        set_component_ref(&mut store, 8, 3, edit_field_id::MESH_RENDERER_MATERIAL, 1);
        assert_eq!(entity_renderer_view(&store, 10), None);
        assert_eq!(entity_mesh_renderer_draw_half_extent(&store, 10), None);

        // Correct roles resolve complete ResolvedRendererView.
        set_component_ref(&mut store, 9, 3, edit_field_id::MESH_RENDERER_MESH, 1);
        set_component_ref(&mut store, 10, 3, edit_field_id::MESH_RENDERER_MATERIAL, 2);
        let resolved = entity_renderer_view(&store, 10).expect("resolved renderer view");
        assert_eq!(resolved.renderer_id, 3);
        assert_eq!(resolved.mesh_id, 1);
        assert_eq!(resolved.material_id, 2);
        assert_eq!(resolved.mesh.uniform_half_extent(), 0.5);
    }

    /// s-770: asset views fail closed on invalid property values (NaN / <=0 / out-of-range /
    /// wrong PropValue variant) and invalid component states (disabled / detached / trashed),
    /// and `entity_component_grabbable` shares the same valid-collider gate.
    #[test]
    fn s770_asset_views_fail_closed_on_invalid_values_and_states() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        attach(&mut store, 2, 1, 10, ComponentKind::BoxMesh);
        attach(&mut store, 3, 2, 10, ComponentKind::BoxCollider);
        attach(&mut store, 4, 3, 10, ComponentKind::Material);
        attach(&mut store, 5, 4, 10, ComponentKind::Grabbable);
        assert!(entity_component_grabbable(&store, 10));

        // Corrupt BoxCollider size via direct LWW overwrite -> ColliderAssetView & Grabbable both reject.
        for bad_size in [
            PropValue::F32x3([f32::NAN, 0.5, 0.5]),
            PropValue::F32x3([0.0, 0.5, 0.5]),
            PropValue::F32x3([-1.0, 0.5, 0.5]),
            PropValue::F32(0.5), // wrong variant
        ] {
            let mut s = store.clone();
            assert!(s
                .apply(CrdtOp::SetComponentProperty {
                    ts: ts(20),
                    component_id: 2,
                    prop_key: edit_field_id::BOX_COLLIDER_SIZE,
                    value: bad_size,
                })
                .is_success());
            assert_eq!(collider_asset_view(&s, 2), None);
            assert_eq!(entity_collider_asset_view(&s, 10), None);
            assert!(
                !entity_component_grabbable(&s, 10),
                "invalid BoxCollider size must fail-closed entity_component_grabbable"
            );
        }

        // Corrupt BoxMesh size / uv_scale -> MeshAssetView rejects.
        for (fid, val) in [
            (
                edit_field_id::BOX_MESH_SIZE,
                PropValue::F32x3([f32::NAN, 0.5, 0.5]),
            ),
            (
                edit_field_id::BOX_MESH_SIZE,
                PropValue::F32x3([0.0, 0.5, 0.5]),
            ),
            (
                edit_field_id::BOX_MESH_SIZE,
                PropValue::F32x3([-0.5, 0.5, 0.5]),
            ),
            (edit_field_id::BOX_MESH_SIZE, PropValue::U32(1)),
            (
                edit_field_id::BOX_MESH_UV_SCALE,
                PropValue::F32x3([1.0, f32::INFINITY, 1.0]),
            ),
        ] {
            let mut s = store.clone();
            assert!(s
                .apply(CrdtOp::SetComponentProperty {
                    ts: ts(21),
                    component_id: 1,
                    prop_key: fid,
                    value: val,
                })
                .is_success());
            assert_eq!(mesh_asset_view(&s, 1), None);
        }

        // Corrupt Material properties (shader > 1, roughness < 0.04, metallic out of [0,1], NaN emissive, wrong variant).
        for (fid, val) in [
            (edit_field_id::MATERIAL_SHADER, PropValue::U32(2)),
            (edit_field_id::MATERIAL_SHADER, PropValue::F32(0.0)),
            (edit_field_id::MATERIAL_ROUGHNESS, PropValue::F32(0.03)),
            (edit_field_id::MATERIAL_ROUGHNESS, PropValue::F32(f32::NAN)),
            (edit_field_id::MATERIAL_METALLIC, PropValue::F32(-0.1)),
            (edit_field_id::MATERIAL_METALLIC, PropValue::F32(1.5)),
            (
                edit_field_id::MATERIAL_EMISSIVE_RGBA,
                PropValue::F32x4([0.0, f32::NAN, 0.0, 0.0]),
            ),
        ] {
            let mut s = store.clone();
            assert!(s
                .apply(CrdtOp::SetComponentProperty {
                    ts: ts(22),
                    component_id: 3,
                    prop_key: fid,
                    value: val,
                })
                .is_success());
            assert_eq!(material_asset_view(&s, 3), None);
        }

        // Disabled / detached / trashed owner all return None.
        let mut s_dis = store.clone();
        assert!(s_dis
            .apply(CrdtOp::SetComponentEnabled {
                ts: ts(30),
                component_id: 1,
                enabled: false,
            })
            .is_success());
        assert_eq!(mesh_asset_view(&s_dis, 1), None);

        let mut s_det = store.clone();
        assert!(s_det
            .apply(CrdtOp::DetachComponent {
                ts: ts(30),
                component_id: 2,
            })
            .is_success());
        assert_eq!(collider_asset_view(&s_det, 2), None);

        let mut s_trash = store.clone();
        s_trash.move_to_trash_sparse(10, ts(30)).expect("trash 10");
        assert_eq!(mesh_asset_view(&s_trash, 1), None);
        assert_eq!(collider_asset_view(&s_trash, 2), None);
        assert_eq!(material_asset_view(&s_trash, 3), None);
    }

    /// s-770: `SimPatch::SetProceduralBounds` prefers `Collider` over `Mesh`, emits no patch
    /// when non-bounds fields (e.g. `BOX_MESH_UV_SCALE`) or disabled components are edited, and
    /// clears bounds to `[0.0; 3]` on disable / detach.
    #[test]
    fn s770_procedural_bounds_patch_precedence_no_churn_and_clear() {
        use crate::scene_store::patch::SimPatch;

        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1);
        let _ = store.drain_patches();

        // Attach BoxMesh -> emits mesh default bounds [0.5; 3].
        attach(&mut store, 2, 1, 10, ComponentKind::BoxMesh);
        let patches = store.drain_patches();
        assert!(patches.iter().any(|p| matches!(
            p,
            SimPatch::SetProceduralBounds {
                half_extents,
                corner_radius,
                ..
            } if *half_extents == [0.5, 0.5, 0.5] && *corner_radius == 0.0
        )));

        // Editing BOX_MESH_UV_SCALE does not change bounds -> must emit NO SetProceduralBounds.
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(3),
                component_id: 1,
                prop_key: edit_field_id::BOX_MESH_UV_SCALE,
                value: PropValue::F32x3([2.0, 2.0, 2.0]),
            })
            .is_success());
        assert!(
            store
                .drain_patches()
                .iter()
                .all(|p| !matches!(p, SimPatch::SetProceduralBounds { .. })),
            "UV scale edit must not churn SetProceduralBounds"
        );

        // Attach BoxCollider with larger size -> Collider wins over Mesh.
        attach(&mut store, 4, 2, 10, ComponentKind::BoxCollider);
        let _ = store.drain_patches();
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(5),
                component_id: 2,
                prop_key: edit_field_id::BOX_COLLIDER_SIZE,
                value: PropValue::F32x3([2.0, 4.0, 6.0]),
            })
            .is_success());
        let patches = store.drain_patches();
        assert!(patches.iter().any(|p| matches!(
            p,
            SimPatch::SetProceduralBounds { half_extents, .. } if *half_extents == [2.0, 4.0, 6.0]
        )));

        // While Collider is active, editing BoxMesh size does not change projected bounds -> no patch.
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(6),
                component_id: 1,
                prop_key: edit_field_id::BOX_MESH_SIZE,
                value: PropValue::F32x3([8.0, 8.0, 8.0]),
            })
            .is_success());
        assert!(
            store
                .drain_patches()
                .iter()
                .all(|p| !matches!(p, SimPatch::SetProceduralBounds { .. })),
            "mesh resize while collider takes precedence must not emit duplicate bounds patch"
        );

        // Disable BoxCollider -> falls back to BoxMesh ([8.0; 3]).
        assert!(store
            .apply(CrdtOp::SetComponentEnabled {
                ts: ts(7),
                component_id: 2,
                enabled: false,
            })
            .is_success());
        let patches = store.drain_patches();
        assert!(patches.iter().any(|p| matches!(
            p,
            SimPatch::SetProceduralBounds { half_extents, .. } if *half_extents == [8.0, 8.0, 8.0]
        )));

        // Editing disabled BoxCollider emits NO SetProceduralBounds.
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(8),
                component_id: 2,
                prop_key: edit_field_id::BOX_COLLIDER_SIZE,
                value: PropValue::F32x3([10.0, 10.0, 10.0]),
            })
            .is_success());
        assert!(
            store
                .drain_patches()
                .iter()
                .all(|p| !matches!(p, SimPatch::SetProceduralBounds { .. })),
            "disabled collider edit must not emit SetProceduralBounds"
        );

        // Detach BoxMesh -> clears bounds to [0.0; 3].
        assert!(store
            .apply(CrdtOp::DetachComponent {
                ts: ts(9),
                component_id: 1,
            })
            .is_success());
        let patches = store.drain_patches();
        assert!(patches.iter().any(|p| matches!(
            p,
            SimPatch::SetProceduralBounds {
                half_extents,
                corner_radius,
                ..
            } if *half_extents == [0.0, 0.0, 0.0] && *corner_radius == 0.0
        )));
    }

    /// s-772: SphereMesh + SphereCollider role views, cross-entity MeshRenderer Box↔Sphere swap,
    /// SetProceduralBounds corner_radius projection (with no churn on Segments edit), and fail-closed
    /// quarantine against corrupted LWW properties.
    #[test]
    fn s772_sphere_mesh_and_collider_views_role_swap_bounds_and_fail_closed() {
        use crate::scene_store::SimPatch;

        let mut store = SceneStore::new();
        for (lamport, node, parent) in [(1u64, 10u32, None), (2, 20, Some(10)), (3, 30, Some(10))] {
            assert!(store
                .apply(CrdtOp::SpawnNode {
                    ts: ts(lamport),
                    node,
                    parent,
                })
                .is_success());
        }

        attach(&mut store, 4, 1, 10, ComponentKind::ObjectRoot);
        attach(&mut store, 5, 2, 10, ComponentKind::Grabbable);
        attach(&mut store, 6, 3, 20, ComponentKind::MeshRenderer);
        attach(&mut store, 7, 4, 20, ComponentKind::Material);
        attach(&mut store, 8, 5, 30, ComponentKind::SphereMesh);
        let _ = store.drain_patches();

        // SphereMesh default values: radius = 0.5, segments = Medium (24).
        assert_eq!(
            mesh_asset_view(&store, 5),
            Some(MeshAssetView::Sphere {
                radius: 0.5,
                segments: 24,
            })
        );
        assert_eq!(
            entity_procedural_bounds_projection(&store, 30),
            Some(([0.5, 0.5, 0.5], 0.5))
        );

        // Editing SphereMesh Radius updates bounds & corner_radius.
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(9),
                component_id: 5,
                prop_key: edit_field_id::SPHERE_MESH_RADIUS,
                value: PropValue::F32(1.25),
            })
            .is_success());
        let patches = store.drain_patches();
        assert!(patches.iter().any(|p| matches!(
            p,
            SimPatch::SetProceduralBounds {
                slot: 30,
                half_extents,
                corner_radius,
            } if *half_extents == [1.25, 1.25, 1.25] && *corner_radius == 1.25
        )));

        // Editing SphereMesh Segments (High = 2 -> 36) updates view without churning SetProceduralBounds.
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(10),
                component_id: 5,
                prop_key: edit_field_id::SPHERE_MESH_SEGMENTS,
                value: PropValue::U32(2),
            })
            .is_success());
        assert!(
            store
                .drain_patches()
                .iter()
                .all(|p| !matches!(p, SimPatch::SetProceduralBounds { .. })),
            "Segments preset edit must not churn SetProceduralBounds"
        );
        assert_eq!(
            mesh_asset_view(&store, 5),
            Some(MeshAssetView::Sphere {
                radius: 1.25,
                segments: 36,
            })
        );

        // Cross-entity MeshRenderer -> SphereMesh + Material resolves ResolvedRendererView.
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(11),
                component_id: 3,
                prop_key: edit_field_id::MESH_RENDERER_MESH,
                value: PropValue::ComponentRef(5),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(12),
                component_id: 3,
                prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
                value: PropValue::ComponentRef(4),
            })
            .is_success());
        let resolved = entity_renderer_view(&store, 20).expect("resolved sphere renderer");
        assert_eq!(resolved.mesh_id, 5);
        assert_eq!(
            resolved.mesh,
            MeshAssetView::Sphere {
                radius: 1.25,
                segments: 36,
            }
        );
        assert_eq!(entity_projected_draw_mesh(&store, 20), Some(resolved.mesh));
        assert_eq!(entity_projected_draw_half_extent(&store, 20), Some(1.25));

        // Swap MeshRenderer.MESH to BoxMesh (same ComponentRole::Mesh) -> view flips to Box.
        attach(&mut store, 13, 6, 30, ComponentKind::BoxMesh);
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(14),
                component_id: 3,
                prop_key: edit_field_id::MESH_RENDERER_MESH,
                value: PropValue::ComponentRef(6),
            })
            .is_success());
        assert!(matches!(
            entity_projected_draw_mesh(&store, 20),
            Some(MeshAssetView::Box { .. })
        ));
        // Swap back to SphereMesh.
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(15),
                component_id: 3,
                prop_key: edit_field_id::MESH_RENDERER_MESH,
                value: PropValue::ComponentRef(5),
            })
            .is_success());
        assert!(matches!(
            entity_projected_draw_mesh(&store, 20),
            Some(MeshAssetView::Sphere {
                radius,
                segments: 36,
            }) if (radius - 1.25).abs() < 1e-6
        ));

        // No collider yet -> ObjectRoot not grabbable.
        assert!(!entity_component_grabbable(&store, 10));

        // Attach SphereCollider under ObjectRoot -> grabbable + SPHERE tape shape.
        attach(&mut store, 16, 7, 30, ComponentKind::SphereCollider);
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(17),
                component_id: 7,
                prop_key: edit_field_id::SPHERE_COLLIDER_RADIUS,
                value: PropValue::F32(0.85),
            })
            .is_success());
        assert!(entity_component_grabbable(&store, 10));
        assert!(!entity_component_grabbable(&store, 30));
        assert_eq!(entity_collider_promote_target(&store, 30), 10);
        let col_view =
            entity_object_root_collider_view(&store, 10).expect("ObjectRoot sphere collider");
        assert_eq!(col_view, ColliderAssetView::Sphere { radius: 0.85 });
        assert_eq!(
            col_view.to_tape_collider_shape(),
            crate::tape::ColliderShape {
                shape_type: crate::tape::ColliderShape::SPHERE,
                extents: [0.85, 0.0, 0.0],
            }
        );
        assert_eq!(entity_grab_hit_half_extent(&store, 10), Some(0.85));

        // Fail-closed: corrupt SphereCollider radius -> ColliderAssetView & Grabbable reject.
        for (lamport, bad) in [
            (20, PropValue::F32(0.0)),
            (21, PropValue::F32(-1.0)),
            (22, PropValue::F32(f32::NAN)),
            (23, PropValue::F32(f32::INFINITY)),
            (24, PropValue::U32(1)),
        ] {
            assert!(store
                .apply(CrdtOp::SetComponentProperty {
                    ts: ts(lamport),
                    component_id: 7,
                    prop_key: edit_field_id::SPHERE_COLLIDER_RADIUS,
                    value: bad,
                })
                .is_success());
            assert_eq!(collider_asset_view(&store, 7), None);
            assert!(!entity_component_grabbable(&store, 10));
        }

        // Fail-closed: corrupt SphereMesh radius or segments -> MeshAssetView & Renderer reject.
        for (lamport, key, bad) in [
            (30, edit_field_id::SPHERE_MESH_RADIUS, PropValue::F32(0.0)),
            (31, edit_field_id::SPHERE_MESH_RADIUS, PropValue::F32(-0.5)),
            (
                32,
                edit_field_id::SPHERE_MESH_RADIUS,
                PropValue::F32(f32::NAN),
            ),
            (33, edit_field_id::SPHERE_MESH_RADIUS, PropValue::F32(0.5)),
            (34, edit_field_id::SPHERE_MESH_SEGMENTS, PropValue::U32(99)),
            (35, edit_field_id::SPHERE_MESH_SEGMENTS, PropValue::F32(1.0)),
        ] {
            assert!(store
                .apply(CrdtOp::SetComponentProperty {
                    ts: ts(lamport),
                    component_id: 5,
                    prop_key: key,
                    value: bad,
                })
                .is_success());
            if lamport == 33 {
                assert!(mesh_asset_view(&store, 5).is_some());
                assert!(entity_renderer_view(&store, 20).is_some());
            } else {
                assert_eq!(mesh_asset_view(&store, 5), None);
                assert_eq!(entity_renderer_view(&store, 20), None);
            }
        }
    }

    #[test]
    fn s787_rigid_body_sim_arena_summary_snapshot_and_duplicate_roundtrip() {
        use crate::scene_store::{duplicate_subtree_in_store, ExternalRefPolicy, RoomSnapshot};
        use crate::sim_arena::{SimArena, COMP_RIGID_BODY};

        let mut store = SceneStore::new();
        let mut arena = SimArena::with_slots(32);

        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: ts(1),
                node: 10,
                parent: None,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: ts(2),
                component_id: 101,
                owner: 10,
                kind: ComponentKind::RigidBody,
            })
            .is_success());

        // Drain patches into SimArena -> COMP_RIGID_BODY summary bits set on slot 10.
        let patches = store.drain_patches();
        arena.step0_carry_and_apply_patches(&patches);
        assert_eq!(arena.attached_bits(10) & COMP_RIGID_BODY, COMP_RIGID_BODY);
        assert_eq!(arena.enabled_bits(10) & COMP_RIGID_BODY, COMP_RIGID_BODY);
        assert!(entity_has_component_authoring_role(&store, 10));

        // Defaults: Dynamic, 1.0 kg, GravityScale 1.0, LinearDamping 0.0.
        assert_eq!(
            entity_rigid_body_view(&store, 10),
            Some(RigidBodyView {
                motion_type: RigidBodyMotionType::Dynamic,
                mass: 1.0,
                gravity_scale: 1.0,
                linear_damping: 0.0,
            })
        );

        // Edit MotionType = Kinematic (1), Mass = 5.0 kg, GravityScale = -2.5, LinearDamping = 0.4.
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(3),
                component_id: 101,
                prop_key: edit_field_id::RIGID_BODY_MOTION_TYPE,
                value: PropValue::U32(RigidBodyMotionType::Kinematic.as_u32()),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(4),
                component_id: 101,
                prop_key: edit_field_id::RIGID_BODY_MASS,
                value: PropValue::F32(5.0),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(5),
                component_id: 101,
                prop_key: edit_field_id::RIGID_BODY_GRAVITY_SCALE,
                value: PropValue::F32(-2.5),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(6),
                component_id: 101,
                prop_key: edit_field_id::RIGID_BODY_LINEAR_DAMPING,
                value: PropValue::F32(0.4),
            })
            .is_success());
        assert_eq!(
            entity_rigid_body_view(&store, 10),
            Some(RigidBodyView {
                motion_type: RigidBodyMotionType::Kinematic,
                mass: 5.0,
                gravity_scale: -2.5,
                linear_damping: 0.4,
            })
        );

        // RoomSnapshot wire proto roundtrip preserves RigidBody + MotionType + Mass + GravityScale + LinearDamping.
        let snap = RoomSnapshot::from_scene_store(&store, 1, 6, [0u8; 32]);
        let proto = snap.to_proto();
        let restored = RoomSnapshot::from_proto(&proto).to_scene_store();
        assert_eq!(
            entity_rigid_body_view(&restored, 10),
            Some(RigidBodyView {
                motion_type: RigidBodyMotionType::Kinematic,
                mass: 5.0,
                gravity_scale: -2.5,
                linear_damping: 0.4,
            })
        );

        // Duplicate subtree preserves all RigidBody dynamics parameters on the cloned entity.
        let mut next_eid = 20u32;
        let mut next_cid = 200u64;
        let remap = duplicate_subtree_in_store(
            &mut store,
            10,
            None,
            || {
                let id = next_eid;
                next_eid += 1;
                Some(id)
            },
            || {
                let id = next_cid;
                next_cid += 1;
                Some(id)
            },
            ExternalRefPolicy::Keep,
            ts(7),
        )
        .expect("duplicate RigidBody subtree");
        let dup_eid = remap.root_entity_id;
        let dup_patches = store.drain_patches();
        arena.step0_carry_and_apply_patches(&dup_patches);
        assert_eq!(
            arena.enabled_bits(dup_eid) & COMP_RIGID_BODY,
            COMP_RIGID_BODY
        );
        assert_eq!(
            entity_rigid_body_view(&store, dup_eid),
            Some(RigidBodyView {
                motion_type: RigidBodyMotionType::Kinematic,
                mass: 5.0,
                gravity_scale: -2.5,
                linear_damping: 0.4,
            })
        );

        // Fail-closed: corrupt MotionType / Mass / GravityScale / LinearDamping rejects view.
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(8),
                component_id: 101,
                prop_key: edit_field_id::RIGID_BODY_MOTION_TYPE,
                value: PropValue::U32(99),
            })
            .is_success());
        assert_eq!(rigid_body_view(&store, 101), None);
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(9),
                component_id: 101,
                prop_key: edit_field_id::RIGID_BODY_MOTION_TYPE,
                value: PropValue::U32(RigidBodyMotionType::Dynamic.as_u32()),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(10),
                component_id: 101,
                prop_key: edit_field_id::RIGID_BODY_MASS,
                value: PropValue::F32(0.0),
            })
            .is_success());
        assert_eq!(rigid_body_view(&store, 101), None);
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(11),
                component_id: 101,
                prop_key: edit_field_id::RIGID_BODY_MASS,
                value: PropValue::F32(2.0),
            })
            .is_success());
        assert!(rigid_body_view(&store, 101).is_some());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(12),
                component_id: 101,
                prop_key: edit_field_id::RIGID_BODY_GRAVITY_SCALE,
                value: PropValue::F32(99.0),
            })
            .is_success());
        assert_eq!(rigid_body_view(&store, 101), None);
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(13),
                component_id: 101,
                prop_key: edit_field_id::RIGID_BODY_GRAVITY_SCALE,
                value: PropValue::F32(1.0),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(14),
                component_id: 101,
                prop_key: edit_field_id::RIGID_BODY_LINEAR_DAMPING,
                value: PropValue::F32(1.5),
            })
            .is_success());
        assert_eq!(rigid_body_view(&store, 101), None);

        // Disable clears enabled_masks bit while keeping attached_masks bit; detach clears both.
        assert!(store
            .apply(CrdtOp::SetComponentEnabled {
                ts: ts(15),
                component_id: 101,
                enabled: false,
            })
            .is_success());
        let dis_patches = store.drain_patches();
        arena.step0_carry_and_apply_patches(&dis_patches);
        assert_eq!(arena.attached_bits(10) & COMP_RIGID_BODY, COMP_RIGID_BODY);
        assert_eq!(arena.enabled_bits(10) & COMP_RIGID_BODY, 0);
        assert_eq!(entity_rigid_body_view(&store, 10), None);

        assert!(store
            .apply(CrdtOp::DetachComponent {
                ts: ts(16),
                component_id: 101,
            })
            .is_success());
        let det_patches = store.drain_patches();
        arena.step0_carry_and_apply_patches(&det_patches);
        assert_eq!(arena.attached_bits(10) & COMP_RIGID_BODY, 0);
        assert_eq!(arena.enabled_bits(10) & COMP_RIGID_BODY, 0);
    }

    /// s-788: `RigidBody` takes priority over `ObjectRoot` as the enclosing body/grab scope root,
    /// nested `RigidBody` cuts boundaries cleanly, and disabling/detaching `RigidBody` falls back
    /// to `ObjectRoot` without split targets. `SetComponentProperty` on `RigidBody` bumps
    /// `component_projection_rev` so host-server sync runs immediately.
    #[test]
    fn s788_rigid_body_priority_nested_boundary_and_object_root_fallback() {
        let mut store = SceneStore::new();
        let ts = |l: u64| OpTimestamp::new(l, 1);

        // (a) ObjectRoot(10, Grabbable) -> child(20, RigidBody) -> col(30, BoxCollider(0.4))
        for (node, parent, lamport) in [(10, None, 1), (20, Some(10), 2), (30, Some(20), 3)] {
            assert!(store
                .apply(CrdtOp::SpawnNode {
                    ts: ts(lamport),
                    node,
                    parent,
                })
                .is_success());
        }
        for (cid, owner, kind, lamport) in [
            (101, 10, ComponentKind::ObjectRoot, 4),
            (102, 10, ComponentKind::Grabbable, 5),
            (103, 20, ComponentKind::RigidBody, 6),
            (104, 30, ComponentKind::BoxCollider, 7),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: ts(lamport),
                    component_id: cid,
                    owner,
                    kind,
                })
                .is_success());
        }
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(8),
                component_id: 104,
                prop_key: edit_field_id::BOX_COLLIDER_SIZE,
                value: PropValue::F32x3([0.4, 0.4, 0.4]),
            })
            .is_success());

        // Child RigidBody(20) wins over enclosing ObjectRoot(10) for col(30).
        assert_eq!(entity_enclosing_rigid_body(&store, 30), Some(20));
        assert_eq!(entity_enclosing_body_or_object_root(&store, 30), Some(20));
        assert_eq!(entity_collider_promote_target(&store, 30), 20);
        assert_eq!(entity_object_root_collider_view(&store, 10), None);
        assert_eq!(
            entity_object_root_collider_view(&store, 20),
            Some(ColliderAssetView::Box {
                half_extents: [0.4, 0.4, 0.4],
            })
        );
        // Grab on 10 does not cross into child RigidBody(20) scope; neither 10 nor 20 is grabbable yet.
        assert!(!entity_component_grabbable(&store, 10));
        assert!(!entity_component_grabbable(&store, 20));
        assert!(!entity_component_grabbable(&store, 30));

        // Attaching Grabbable on 20 (or its descendant 30) makes 20 — and only 20 — the grab target.
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: ts(9),
                component_id: 105,
                owner: 20,
                kind: ComponentKind::Grabbable,
            })
            .is_success());
        assert!(entity_component_grabbable(&store, 20));
        assert!(!entity_component_grabbable(&store, 10));
        assert!(!entity_component_grabbable(&store, 30));

        // (b) Disabling RigidBody(103) falls back cleanly to ObjectRoot(10).
        assert!(store
            .apply(CrdtOp::SetComponentEnabled {
                ts: ts(10),
                component_id: 103,
                enabled: false,
            })
            .is_success());
        assert_eq!(entity_enclosing_rigid_body(&store, 30), None);
        assert_eq!(entity_enclosing_body_or_object_root(&store, 30), Some(10));
        assert_eq!(entity_collider_promote_target(&store, 30), 10);
        assert_eq!(
            entity_object_root_collider_view(&store, 10),
            Some(ColliderAssetView::Box {
                half_extents: [0.4, 0.4, 0.4],
            })
        );
        assert!(entity_component_grabbable(&store, 10));
        assert!(!entity_component_grabbable(&store, 20));

        // Re-enabling RigidBody(103) restores 20 as body root.
        assert!(store
            .apply(CrdtOp::SetComponentEnabled {
                ts: ts(11),
                component_id: 103,
                enabled: true,
            })
            .is_success());
        assert_eq!(entity_collider_promote_target(&store, 30), 20);
        assert!(entity_component_grabbable(&store, 20));
        assert!(!entity_component_grabbable(&store, 10));

        // (c) Nested RigidBody cuts boundary: outer(100: RB+Box 0.5) -> inner(101: RB+Sphere 0.25) -> leaf(102: Box 0.9)
        for (node, parent, lamport) in [(100, None, 20), (101, Some(100), 21), (102, Some(101), 22)]
        {
            assert!(store
                .apply(CrdtOp::SpawnNode {
                    ts: ts(lamport),
                    node,
                    parent,
                })
                .is_success());
        }
        for (cid, owner, kind, lamport) in [
            (201, 100, ComponentKind::RigidBody, 23),
            (202, 100, ComponentKind::BoxCollider, 24),
            (203, 101, ComponentKind::RigidBody, 25),
            (204, 101, ComponentKind::SphereCollider, 26),
            (205, 102, ComponentKind::BoxCollider, 27),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: ts(lamport),
                    component_id: cid,
                    owner,
                    kind,
                })
                .is_success());
        }
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(28),
                component_id: 204,
                prop_key: edit_field_id::SPHERE_COLLIDER_RADIUS,
                value: PropValue::F32(0.25),
            })
            .is_success());
        assert_eq!(entity_collider_promote_target(&store, 100), 100);
        assert_eq!(entity_collider_promote_target(&store, 101), 101);
        assert_eq!(entity_collider_promote_target(&store, 102), 101);
        assert_eq!(
            entity_object_root_collider_view(&store, 100),
            Some(ColliderAssetView::Box {
                half_extents: [0.5, 0.5, 0.5],
            })
        );
        assert_eq!(
            entity_object_root_collider_view(&store, 101),
            Some(ColliderAssetView::Sphere { radius: 0.25 })
        );

        // (d) Parent RigidBody(200) -> child ObjectRoot(201) + BoxCollider(0.7):
        //     upward resolution and downward exclusive BFS stay strictly dual.
        for (node, parent, lamport) in [(200, None, 30), (201, Some(200), 31)] {
            assert!(store
                .apply(CrdtOp::SpawnNode {
                    ts: ts(lamport),
                    node,
                    parent,
                })
                .is_success());
        }
        for (cid, owner, kind, lamport) in [
            (301, 200, ComponentKind::RigidBody, 32),
            (302, 201, ComponentKind::ObjectRoot, 33),
            (303, 201, ComponentKind::BoxCollider, 34),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: ts(lamport),
                    component_id: cid,
                    owner,
                    kind,
                })
                .is_success());
        }
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(35),
                component_id: 303,
                prop_key: edit_field_id::BOX_COLLIDER_SIZE,
                value: PropValue::F32x3([0.7, 0.7, 0.7]),
            })
            .is_success());
        assert_eq!(entity_enclosing_body_or_object_root(&store, 201), Some(200));
        assert_eq!(entity_collider_promote_target(&store, 201), 200);
        assert_eq!(
            entity_object_root_collider_view(&store, 200),
            Some(ColliderAssetView::Box {
                half_extents: [0.7, 0.7, 0.7],
            })
        );

        // (e) SetComponentProperty on RigidBody advances component_projection_rev.
        let rev_before = store.component_projection_rev();
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(36),
                component_id: 301,
                prop_key: edit_field_id::RIGID_BODY_MASS,
                value: PropValue::F32(4.0),
            })
            .is_success());
        let rev_after_mass = store.component_projection_rev();
        assert!(
            rev_after_mass > rev_before,
            "RigidBody.Mass edit must advance component_projection_rev"
        );
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(37),
                component_id: 301,
                prop_key: edit_field_id::RIGID_BODY_MOTION_TYPE,
                value: PropValue::U32(RigidBodyMotionType::Kinematic.as_u32()),
            })
            .is_success());
        assert!(
            store.component_projection_rev() > rev_after_mass,
            "RigidBody.MotionType edit must advance component_projection_rev"
        );
    }

    #[test]
    fn s814_static_mesh_projection_and_known_blake3_scan() {
        let mut store = SceneStore::new();
        let hex_a = "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";
        let hex_b = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let uri_a = format!("alch:///blob/{hex_a}");
        let uri_b = format!("alch://assets.example.org/blob/{hex_b}");

        store.seed_node(50, Some(0));
        for (cid, kind, lamport) in [
            (5001, ComponentKind::StaticMesh, 2),
            (5002, ComponentKind::Material, 3),
            (5003, ComponentKind::MeshRenderer, 4),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: ts(lamport),
                    component_id: cid,
                    owner: 50,
                    kind,
                })
                .is_success());
        }
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(5),
                component_id: 5003,
                prop_key: edit_field_id::MESH_RENDERER_MESH,
                value: PropValue::ComponentRef(5001),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(6),
                component_id: 5003,
                prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
                value: PropValue::ComponentRef(5002),
            })
            .is_success());

        // Unset URI -> fail-closed None (not drawn, not listed for remount).
        assert_eq!(mesh_asset_view(&store, 5001), None);
        assert_eq!(entity_projected_draw_mesh(&store, 50), None);
        assert!(collect_resolved_static_mesh_uris(&store).is_empty());
        assert!(!scene_contains_blob_blake3(&store, hex_a));

        // Valid relative URI -> MeshAssetView::Static + known blake3 + resolved list.
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(7),
                component_id: 5001,
                prop_key: edit_field_id::STATIC_MESH_ASSET_URI,
                value: PropValue::Bytes(uri_a.as_bytes().to_vec()),
            })
            .is_success());
        let expected_digest = alchemy_protocol::decode_blake3_hex_32(hex_a).unwrap();
        assert_eq!(
            mesh_asset_view(&store, 5001),
            Some(MeshAssetView::Static {
                blake3: expected_digest
            })
        );
        assert_eq!(
            entity_projected_draw_mesh(&store, 50),
            Some(MeshAssetView::Static {
                blake3: expected_digest
            })
        );
        assert_eq!(static_mesh_asset_uri(&store, 5001), Some(uri_a.as_str()));
        assert!(scene_contains_blob_blake3(&store, hex_a));
        assert!(!scene_contains_blob_blake3(&store, hex_b));
        assert_eq!(
            collect_resolved_static_mesh_uris(&store),
            vec![(50, uri_a.clone())]
        );

        // Federated URI also resolves and preserves authority for client-side gate.
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(8),
                component_id: 5001,
                prop_key: edit_field_id::STATIC_MESH_ASSET_URI,
                value: PropValue::Bytes(uri_b.as_bytes().to_vec()),
            })
            .is_success());
        assert_eq!(
            collect_resolved_static_mesh_uris(&store),
            vec![(50, uri_b.clone())]
        );
        assert!(scene_contains_blob_blake3(&store, hex_b));
        assert!(!scene_contains_blob_blake3(&store, hex_a));

        // Disabled StaticMesh fails closed for draw but attached record still tracks known blake3.
        assert!(store
            .apply(CrdtOp::SetComponentEnabled {
                ts: ts(9),
                component_id: 5001,
                enabled: false,
            })
            .is_success());
        assert_eq!(entity_projected_draw_mesh(&store, 50), None);
        assert!(collect_resolved_static_mesh_uris(&store).is_empty());
        assert!(scene_contains_blob_blake3(&store, hex_b));
    }
}
