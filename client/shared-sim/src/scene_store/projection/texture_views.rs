//! Value-type `Texture2D` asset views and URI resolution (`ComponentRole::Texture` · s-1042).
//!
//! Guarantees:
//! - [`texture_2d_asset_uri`] and [`texture_2d_asset_view`] fail closed (`None`) on missing,
//!   detached, disabled, trashed-owner, wrong-role, unset/invalid URI, or unknown enum values.
//! - Zero heap allocation on hot projection queries (`Texture2DAssetView` is `Copy`).
//!
//! Non-guarantees:
//! - Network resolution, image decoding, or GPU texture allocation (see `client/app`).

use alchemy_protocol::{asset_uri_blob_blake3_bytes, edit_field_id, parse_asset_uri, AssetUriRef};

use super::super::op::PropValue;
use super::super::registry::{
    ComponentKind, ComponentRole, Texture2DAssetView, TextureColorSpace, TextureFilterMode,
    TextureWrapMode, TEXTURE_2D_DEFAULT_COLOR_SPACE, TEXTURE_2D_DEFAULT_FILTER_MODE,
    TEXTURE_2D_DEFAULT_WRAP_MODE,
};
use super::super::store::SceneStore;
use super::super::{ComponentId, EntityId};
use super::resolve::entity_first_enabled_component_by_role;

/// Borrow the validated `alch://` Asset URI from a live, enabled [`ComponentKind::Texture2D`]
/// component (`None` when unset/empty, disabled, detached, trashed, or invalid · s-1042).
pub fn texture_2d_asset_uri(store: &SceneStore, component_id: ComponentId) -> Option<&str> {
    if component_id == 0 {
        return None;
    }
    let rec = store.component(component_id)?;
    if !(rec.attached
        && rec.enabled
        && store.is_live(rec.owner)
        && rec.kind == ComponentKind::Texture2D)
    {
        return None;
    }
    let Some(PropValue::Bytes(bytes)) =
        store.component_property(component_id, edit_field_id::TEXTURE_2D_ASSET_URI)
    else {
        return None;
    };
    let uri = core::str::from_utf8(bytes).ok()?;
    match parse_asset_uri(uri).ok()? {
        AssetUriRef::Blob { .. } => Some(uri),
        AssetUriRef::Empty => None,
    }
}

/// Extract a [`Texture2DAssetView`] from a live, enabled [`ComponentRole::Texture`] component (s-1042).
///
/// Fails closed (`None`) on missing / detached / disabled / non-`Texture` component,
/// non-live owner, unset or invalid `alch://` URI, or unknown color space / wrap / filter enum.
pub fn texture_2d_asset_view(
    store: &SceneStore,
    component_id: ComponentId,
) -> Option<Texture2DAssetView> {
    if component_id == 0 {
        return None;
    }
    let rec = store.component(component_id)?;
    if !(rec.attached
        && rec.enabled
        && store.is_live(rec.owner)
        && rec.kind.role() == ComponentRole::Texture)
    {
        return None;
    }
    match rec.kind {
        ComponentKind::Texture2D => {
            let uri = texture_2d_asset_uri(store, component_id)?;
            let blake3 = asset_uri_blob_blake3_bytes(uri)?;
            let color_space_raw = match store
                .component_property(component_id, edit_field_id::TEXTURE_2D_COLOR_SPACE)
            {
                Some(PropValue::U32(v)) => *v,
                None => TEXTURE_2D_DEFAULT_COLOR_SPACE,
                Some(_) => return None,
            };
            let color_space = TextureColorSpace::from_u32(color_space_raw)?;
            let wrap_mode_raw =
                match store.component_property(component_id, edit_field_id::TEXTURE_2D_WRAP_MODE) {
                    Some(PropValue::U32(v)) => *v,
                    None => TEXTURE_2D_DEFAULT_WRAP_MODE,
                    Some(_) => return None,
                };
            let wrap_mode = TextureWrapMode::from_u32(wrap_mode_raw)?;
            let filter_mode_raw = match store
                .component_property(component_id, edit_field_id::TEXTURE_2D_FILTER_MODE)
            {
                Some(PropValue::U32(v)) => *v,
                None => TEXTURE_2D_DEFAULT_FILTER_MODE,
                Some(_) => return None,
            };
            let filter_mode = TextureFilterMode::from_u32(filter_mode_raw)?;
            Some(Texture2DAssetView {
                blake3,
                color_space,
                wrap_mode,
                filter_mode,
            })
        }
        _ => None,
    }
}

/// First enabled [`Texture2DAssetView`] (min `ComponentId`) owned by `owner` (s-1042).
pub fn entity_texture_2d_asset_view(
    store: &SceneStore,
    owner: EntityId,
) -> Option<Texture2DAssetView> {
    let cid = entity_first_enabled_component_by_role(store, owner, Some(ComponentRole::Texture))?;
    texture_2d_asset_view(store, cid)
}
