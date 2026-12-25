//! Value-type asset and physics-body views (`Mesh` / `Collider` / `Material` / `RigidBody`) and bounds projections.

use alchemy_protocol::{asset_uri_blob_blake3_bytes, edit_field_id, parse_asset_uri, AssetUriRef};

use super::super::op::PropValue;
use super::super::registry::{
    cone_sides_count_for_preset, sphere_segment_count_for_preset, ColliderAssetView, ComponentKind,
    ComponentRole, MaterialAssetView, MeshAssetView, RigidBodyMotionType, RigidBodyView,
    CONE_COLLIDER_DEFAULT_HEIGHT, CONE_COLLIDER_DEFAULT_OFFSET, CONE_COLLIDER_DEFAULT_RADIUS,
    CONE_MESH_DEFAULT_HEIGHT, CONE_MESH_DEFAULT_RADIUS, CONE_MESH_DEFAULT_SIDES_PRESET,
    QUAD_MESH_DEFAULT_DEPTH, QUAD_MESH_DEFAULT_WIDTH, RIGID_BODY_DEFAULT_GRAVITY_SCALE,
    RIGID_BODY_DEFAULT_LINEAR_DAMPING, RIGID_BODY_DEFAULT_MASS, RIGID_BODY_DEFAULT_MOTION_TYPE,
    SPHERE_COLLIDER_DEFAULT_RADIUS, SPHERE_MESH_DEFAULT_RADIUS,
    SPHERE_MESH_DEFAULT_SEGMENTS_PRESET,
};
use super::super::store::SceneStore;
use super::super::{ComponentId, EntityId};
use super::canvas_drive::resolve_canvas_driven_box_collider;
use super::resolve::{entity_first_enabled_component_by_role, resolve_same_entity_component_ref};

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

fn f32x3_finite_or_default(value: Option<&PropValue>, default: [f32; 3]) -> Option<[f32; 3]> {
    match value {
        Some(PropValue::F32x3(a)) if a.iter().all(|x| x.is_finite()) => Some(*a),
        None => default.iter().all(|x| x.is_finite()).then_some(default),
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
        ComponentKind::ConeMesh => {
            let radius =
                match store.component_property(component_id, edit_field_id::CONE_MESH_RADIUS) {
                    Some(PropValue::F32(r)) => *r,
                    None => CONE_MESH_DEFAULT_RADIUS,
                    Some(_) => return None,
                };
            let height =
                match store.component_property(component_id, edit_field_id::CONE_MESH_HEIGHT) {
                    Some(PropValue::F32(h)) => *h,
                    None => CONE_MESH_DEFAULT_HEIGHT,
                    Some(_) => return None,
                };
            let preset =
                match store.component_property(component_id, edit_field_id::CONE_MESH_SIDES) {
                    Some(PropValue::U32(p)) => *p,
                    None => CONE_MESH_DEFAULT_SIDES_PRESET,
                    Some(_) => return None,
                };
            let sides = cone_sides_count_for_preset(preset)?;
            let view = MeshAssetView::Cone {
                radius,
                height,
                sides,
            };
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
/// (`NODE_PROP_BLAKE3`) or live `StaticMesh` / `Texture2D` component in `store`
/// (s-814 / s-1042 ownership-laundering quarantine helper).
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
            if !rec.attached {
                continue;
            }
            let uri_field_id = match rec.kind {
                ComponentKind::StaticMesh => edit_field_id::STATIC_MESH_ASSET_URI,
                ComponentKind::Texture2D => edit_field_id::TEXTURE_2D_ASSET_URI,
                ComponentKind::AvatarRoot => edit_field_id::AVATAR_ASSET_URI,
                ComponentKind::AvatarWearer => edit_field_id::AVATAR_WEARER_ASSET_URI,
                _ => continue,
            };
            let Some(PropValue::Bytes(bytes)) = store.component_property(rec.id, uri_field_id)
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
            if let Some(driven) = resolve_canvas_driven_box_collider(store, component_id) {
                return Some(ColliderAssetView::Box {
                    half_extents: driven.half_extents,
                    offset: driven.offset,
                });
            }
            let half_extents = f32x3_size_or_default(
                store.component_property(component_id, edit_field_id::BOX_COLLIDER_SIZE),
                [0.5, 0.5, 0.5],
            )?;
            let offset = f32x3_finite_or_default(
                store.component_property(component_id, edit_field_id::BOX_COLLIDER_OFFSET),
                [0.0, 0.0, 0.0],
            )?;
            Some(ColliderAssetView::Box {
                half_extents,
                offset,
            })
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
        ComponentKind::ConeCollider => {
            let radius =
                match store.component_property(component_id, edit_field_id::CONE_COLLIDER_RADIUS) {
                    Some(PropValue::F32(r)) => *r,
                    None => CONE_COLLIDER_DEFAULT_RADIUS,
                    Some(_) => return None,
                };
            let height =
                match store.component_property(component_id, edit_field_id::CONE_COLLIDER_HEIGHT) {
                    Some(PropValue::F32(h)) => *h,
                    None => CONE_COLLIDER_DEFAULT_HEIGHT,
                    Some(_) => return None,
                };
            let offset = f32x3_finite_or_default(
                store.component_property(component_id, edit_field_id::CONE_COLLIDER_OFFSET),
                CONE_COLLIDER_DEFAULT_OFFSET,
            )?;
            let view = ColliderAssetView::Cone {
                radius,
                height,
                offset,
            };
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
        ComponentKind::LilToonMaterial => {
            super::lil_toon_view::lil_toon_material_view(store, component_id)
                .map(MaterialAssetView::LilToon)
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

/// Local center offset from an enabled `BoxCollider` on `owner` (FieldSpec default when unset · s-883).
pub fn entity_box_collider_offset(store: &SceneStore, owner: EntityId) -> Option<[f32; 3]> {
    let cid = resolve_same_entity_component_ref(store, owner, ComponentKind::BoxCollider, 0)?;
    collider_asset_view(store, cid).map(ColliderAssetView::local_offset)
}

/// Role-driven local bounds `(half_extents, offset, corner_radius)`: prefers enabled `Collider`,
/// else enabled `Mesh` on `owner` (`SimPatch::SetProceduralBounds` projection · s-770 / s-883).
pub fn entity_procedural_bounds_with_offset_projection(
    store: &SceneStore,
    owner: EntityId,
) -> Option<([f32; 3], [f32; 3], f32)> {
    entity_collider_asset_view(store, owner)
        .map(|v| {
            (
                v.bounding_half_extents(),
                v.local_offset(),
                v.corner_radius(),
            )
        })
        .or_else(|| {
            entity_mesh_asset_view(store, owner).map(|v| {
                (
                    v.bounding_half_extents(),
                    [0.0, 0.0, 0.0],
                    v.corner_radius(),
                )
            })
        })
}

/// Role-driven local bounds `(half_extents, corner_radius)`: prefers enabled `Collider`,
/// else enabled `Mesh` on `owner` (`SimPatch::SetProceduralBounds` projection · s-770).
pub fn entity_procedural_bounds_projection(
    store: &SceneStore,
    owner: EntityId,
) -> Option<([f32; 3], f32)> {
    entity_procedural_bounds_with_offset_projection(store, owner).map(|(he, _, cr)| (he, cr))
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
