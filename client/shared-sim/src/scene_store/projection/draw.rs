//! Renderer resolution and draw-geometry projection (`MeshRenderer` / legacy draw boundary).

use alchemy_protocol::edit_field_id;

use super::super::op::PropValue;
use super::super::registry::{ComponentKind, ComponentRole, MeshAssetView, ResolvedRendererView};
use super::super::store::SceneStore;
use super::super::{ComponentId, EntityId};
use super::asset_views::{material_asset_view, mesh_asset_view, static_mesh_asset_uri};
use super::resolve::{
    entity_first_enabled_component_by_role, entity_has_enabled_role, resolve_component_ref_by_role,
};

/// Marker for Material-only (`HALF_EXTENT`) draw fallback retention (design §5.4 / §8 / s-737).
///
/// Value `"removed"`: Material-only entities never project draw half-extent from node
/// `HALF_EXTENT`. Component-less Manifest / primitive nodes may still read
/// `HALF_EXTENT` via [`entity_projected_draw_half_extent`] (not this fallback).
pub const MATERIAL_ONLY_DRAW_FALLBACK_RETENTION: &str = "removed";

fn renderer_asset_refs(
    store: &SceneStore,
    renderer_id: ComponentId,
) -> Option<(u64, u64, Option<&[u8]>)> {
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
            let materials_raw = match store
                .component_property(renderer_id, edit_field_id::MESH_RENDERER_MATERIALS)
            {
                Some(PropValue::Bytes(b)) => Some(b.as_slice()),
                _ => None,
            };
            Some((mesh, material, materials_raw))
        }
        _ => None,
    }
}

/// Resolve an enabled [`ComponentRole::Renderer`] on `owner` into [`ResolvedRendererView`] (s-770 / s-1103).
///
/// Mesh / Material must be **explicit** non-zero `ComponentRef`s (s-734) whose targets resolve
/// fail-closed under `ComponentRole::Mesh` and `ComponentRole::Material` respectively.
/// When `MESH_RENDERER_MATERIALS` (700) is present, each slot is resolved fail-closed under
/// `ComponentRole::Material`. If neither `MESH_RENDERER_MATERIALS` nor legacy
/// `MESH_RENDERER_MATERIAL` (64) yields at least one valid material reference, returns `None`
/// (preserving the `s-734` no-draw contract).
pub fn entity_renderer_view(store: &SceneStore, owner: EntityId) -> Option<ResolvedRendererView> {
    let renderer_id =
        entity_first_enabled_component_by_role(store, owner, Some(ComponentRole::Renderer))?;
    let (mesh_ref, legacy_mat_ref, materials_raw) = renderer_asset_refs(store, renderer_id)?;
    let mesh_id = resolve_component_ref_by_role(store, Some(ComponentRole::Mesh), mesh_ref)?;
    let mesh = mesh_asset_view(store, mesh_id)?;

    let mut material_slots = [None; alchemy_protocol::MAX_MESH_MATERIAL_SLOTS];
    let mut material_slot_count: u8 = 0;
    let mut first_valid_slot: Option<ComponentId> = None;

    if let Some(raw) = materials_raw {
        if let Some(refs) = alchemy_protocol::decode_component_ref_list(raw) {
            material_slot_count = refs.len() as u8;
            for (idx, raw_ref) in refs.into_iter().enumerate() {
                if let Some(cid) =
                    resolve_component_ref_by_role(store, Some(ComponentRole::Material), raw_ref)
                {
                    if material_asset_view(store, cid).is_some() {
                        material_slots[idx] = Some(cid);
                        if first_valid_slot.is_none() {
                            first_valid_slot = Some(cid);
                        }
                    }
                }
            }
        }
    }

    let material_id = match first_valid_slot {
        Some(cid) => cid,
        None => {
            resolve_component_ref_by_role(store, Some(ComponentRole::Material), legacy_mat_ref)?
        }
    };
    let material = material_asset_view(store, material_id)?;
    Some(ResolvedRendererView {
        renderer_id,
        mesh_id,
        material_id,
        mesh,
        material,
        material_slots,
        material_slot_count,
    })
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
/// compatibility boundary ([`super::super::legacy_compat::legacy_node_half_extent`]) when
/// no `Renderer` is enabled **and** no `Material` is enabled (component-less Manifest /
/// primitive seeds).
///
/// s-737 removes **Material-only** draw from the legacy node property. s-773 isolates
/// the legacy read itself into [`super::super::legacy_compat`].
pub fn entity_projected_draw_half_extent(store: &SceneStore, owner: EntityId) -> Option<f32> {
    if entity_has_enabled_role(store, owner, ComponentRole::Renderer) {
        return entity_mesh_renderer_draw_half_extent(store, owner);
    }
    // s-737: Material without Renderer is fail-closed (no legacy half-extent draw).
    if entity_has_enabled_role(store, owner, ComponentRole::Material) {
        return None;
    }
    super::super::legacy_compat::legacy_node_half_extent(store, owner)
}
