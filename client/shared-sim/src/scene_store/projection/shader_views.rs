//! Value-type `ShaderRoot` asset views (`ComponentRole::Shader` · s-1041).
//!
//! Guarantees:
//! - [`shader_asset_view`] fails closed (`None`) on missing, detached, disabled, trashed-owner,
//!   wrong-role, unknown `ShaderMode`, type mismatch, or unsupported `schema_version`.
//! - Zero heap allocation on hot projection queries (`ShaderAssetView` is `Copy`).
//!
//! Non-guarantees:
//! - Shader IR compilation, WGSL codegen, or GPU PSO caching (see `client/app` · s-1047..s-1049).

use alchemy_protocol::edit_field_id;

use super::super::op::PropValue;
use super::super::registry::{
    ComponentKind, ComponentRole, ShaderAssetView, ShaderMode, SHADER_ROOT_DEFAULT_MODE,
    SHADER_ROOT_SCHEMA_VERSION_V1,
};
use super::super::store::SceneStore;
use super::super::{ComponentId, EntityId};

/// Extract a [`ShaderAssetView`] from a live, enabled [`ComponentRole::Shader`] component (s-1041).
///
/// Fails closed (`None`) on missing / detached / disabled / non-`Shader` component,
/// non-live owner, unknown `Mode`, non-bool `Unpacked`, or unsupported `SchemaVersion`.
pub fn shader_asset_view(store: &SceneStore, component_id: ComponentId) -> Option<ShaderAssetView> {
    if component_id == 0 {
        return None;
    }
    let rec = store.component(component_id)?;
    if !(rec.attached
        && rec.enabled
        && store.is_live(rec.owner)
        && rec.kind.role() == ComponentRole::Shader)
    {
        return None;
    }
    match rec.kind {
        ComponentKind::ShaderRoot => {
            let mode_raw =
                match store.component_property(component_id, edit_field_id::SHADER_ROOT_MODE) {
                    Some(PropValue::U32(v)) => *v,
                    None => SHADER_ROOT_DEFAULT_MODE,
                    Some(_) => return None,
                };
            let mode = ShaderMode::from_u32(mode_raw)?;
            let unpacked =
                match store.component_property(component_id, edit_field_id::SHADER_ROOT_UNPACKED) {
                    Some(PropValue::Bool(b)) => *b,
                    None => false,
                    Some(_) => return None,
                };
            let schema_version = match store
                .component_property(component_id, edit_field_id::SHADER_ROOT_SCHEMA_VERSION)
            {
                Some(PropValue::U32(v)) => *v,
                None => SHADER_ROOT_SCHEMA_VERSION_V1,
                Some(_) => return None,
            };
            if schema_version != SHADER_ROOT_SCHEMA_VERSION_V1 {
                return None;
            }
            Some(ShaderAssetView {
                mode,
                unpacked,
                schema_version,
            })
        }
        _ => None,
    }
}

/// First enabled [`ShaderAssetView`] (`ShaderRoot`, min `ComponentId`) owned by `owner` (s-1041).
pub fn entity_shader_asset_view(store: &SceneStore, owner: EntityId) -> Option<ShaderAssetView> {
    if !store.is_live(owner) {
        return None;
    }
    let cid = store
        .entity_components(owner)
        .filter(|c| c.enabled && c.kind == ComponentKind::ShaderRoot)
        .map(|c| c.id)
        .min()?;
    shader_asset_view(store, cid)
}
