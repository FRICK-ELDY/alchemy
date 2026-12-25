//! `PlanarMirror` runtime projection helpers (`SceneStore` → [`PlanarMirrorView`]).
//!
//! Guarantees:
//! - Returns `None` fail-closed when the component is detached, disabled, owned by a dead/trashed
//!   entity, wrong kind, or holds out-of-range / wrong-typed properties.
//! - Applies spec defaults when sparse optional fields are unset.
//!
//! Non-guarantees:
//! - Camera frustum culling, RTT sizing, or mirror pass scheduling (client `SceneGpu`).

use alchemy_protocol::edit_field_id;

use super::super::op::PropValue;
use super::super::registry::{
    ComponentKind, PlanarMirrorLayerMode, PlanarMirrorView, PLANAR_MIRROR_DEFAULT_LAYER_MODE,
    PLANAR_MIRROR_DEFAULT_MAX_DISTANCE, PLANAR_MIRROR_DEFAULT_RESOLUTION_SCALE,
};
use super::super::store::SceneStore;
use super::super::{ComponentId, EntityId};

/// Extract a validated [`PlanarMirrorView`] from a live, enabled [`ComponentKind::PlanarMirror`].
pub fn planar_mirror_view(
    store: &SceneStore,
    component_id: ComponentId,
) -> Option<PlanarMirrorView> {
    let rec = store.component(component_id)?;
    if !(rec.attached
        && rec.enabled
        && store.is_live(rec.owner)
        && rec.kind == ComponentKind::PlanarMirror)
    {
        return None;
    }

    let max_distance =
        match store.component_property(component_id, edit_field_id::PLANAR_MIRROR_MAX_DISTANCE) {
            Some(PropValue::F32(d)) => *d,
            None => PLANAR_MIRROR_DEFAULT_MAX_DISTANCE,
            Some(_) => return None,
        };

    let resolution_scale = match store
        .component_property(component_id, edit_field_id::PLANAR_MIRROR_RESOLUTION_SCALE)
    {
        Some(PropValue::F32(s)) => *s,
        None => PLANAR_MIRROR_DEFAULT_RESOLUTION_SCALE,
        Some(_) => return None,
    };

    let raw_layer_mode =
        match store.component_property(component_id, edit_field_id::PLANAR_MIRROR_LAYER_MODE) {
            Some(PropValue::U32(m)) => *m,
            None => PLANAR_MIRROR_DEFAULT_LAYER_MODE,
            Some(_) => return None,
        };
    let layer_mode = PlanarMirrorLayerMode::from_u32(raw_layer_mode)?;

    let view = PlanarMirrorView {
        max_distance,
        resolution_scale,
        layer_mode,
    };
    view.is_valid().then_some(view)
}

/// Resolve the first live, enabled [`ComponentKind::PlanarMirror`] on `owner` (lowest
/// `component_id` wins deterministically).
pub fn entity_planar_mirror_view(store: &SceneStore, owner: EntityId) -> Option<PlanarMirrorView> {
    if !store.is_live(owner) {
        return None;
    }
    let cid = store
        .entity_components(owner)
        .filter(|rec| rec.attached && rec.enabled && rec.kind == ComponentKind::PlanarMirror)
        .map(|rec| rec.id)
        .min()?;
    planar_mirror_view(store, cid)
}
