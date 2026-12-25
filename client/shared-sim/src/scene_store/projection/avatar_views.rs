//! Value-type `AvatarRoot` / `AvatarWearer` views and URI/owner resolvers (`ComponentRole::Avatar` · s-1148).
//!
//! Guarantees:
//! - Zero-allocation `Copy` views ([`AvatarRootView`], [`AvatarWearerView`]) and borrowed `&str`
//!   getters over live, attached, enabled `AvatarRoot` / `AvatarWearer` components.
//! - Fails closed (`None`) on missing, detached, disabled, non-live, malformed URI, invalid
//!   `owner_sub`, out-of-range `eye_height_m`, or unknown schema version.
//!
//! Non-guarantees:
//! - Ownership ACL enforcement (see `host-server::edit::acl::avatar`).

use alchemy_protocol::{
    asset_uri_blob_blake3_bytes, edit_field_id, is_valid_avatar_eye_height_m,
    is_valid_avatar_schema_version, is_valid_non_empty_avatar_owner_sub, parse_asset_uri,
    AssetUriRef, AVATAR_EYE_HEIGHT_DEFAULT_M, AVATAR_SCHEMA_VERSION_V1,
};

use super::super::op::PropValue;
use super::super::registry::{AvatarRootView, AvatarWearerView, ComponentKind};
use super::super::store::SceneStore;
use super::super::{ComponentId, EntityId};

fn first_enabled_component_of_kind(
    store: &SceneStore,
    owner: EntityId,
    kind: ComponentKind,
) -> Option<ComponentId> {
    if !store.is_live(owner) {
        return None;
    }
    store
        .entity_components(owner)
        .filter(|rec| rec.attached && rec.enabled && rec.kind == kind)
        .map(|rec| rec.id)
        .min()
}

/// Borrow the validated `alch://` Asset URI from a live, enabled [`ComponentKind::AvatarRoot`]
/// component (`None` when unset/empty, disabled, detached, trashed, or invalid · s-1148).
pub fn avatar_root_asset_uri(store: &SceneStore, component_id: ComponentId) -> Option<&str> {
    let rec = store.component(component_id)?;
    if !(rec.attached
        && rec.enabled
        && store.is_live(rec.owner)
        && rec.kind == ComponentKind::AvatarRoot)
    {
        return None;
    }
    let Some(PropValue::Bytes(bytes)) =
        store.component_property(component_id, edit_field_id::AVATAR_ASSET_URI)
    else {
        return None;
    };
    let uri = core::str::from_utf8(bytes).ok()?;
    match parse_asset_uri(uri).ok()? {
        AssetUriRef::Blob { .. } => Some(uri),
        AssetUriRef::Empty => None,
    }
}

/// Borrow the validated non-empty `AVATAR_OWNER_SUB` from a live, enabled
/// [`ComponentKind::AvatarRoot`] component (`None` when unset/empty/invalid · s-1148).
pub fn avatar_root_owner_sub(store: &SceneStore, component_id: ComponentId) -> Option<&str> {
    let rec = store.component(component_id)?;
    if !(rec.attached
        && rec.enabled
        && store.is_live(rec.owner)
        && rec.kind == ComponentKind::AvatarRoot)
    {
        return None;
    }
    let Some(PropValue::Bytes(bytes)) =
        store.component_property(component_id, edit_field_id::AVATAR_OWNER_SUB)
    else {
        return None;
    };
    let sub = core::str::from_utf8(bytes).ok()?;
    is_valid_non_empty_avatar_owner_sub(sub).then_some(sub)
}

/// Extract a zero-allocation [`AvatarRootView`] from a live, enabled [`ComponentKind::AvatarRoot`]
/// component (s-1148).
pub fn avatar_root_view(store: &SceneStore, component_id: ComponentId) -> Option<AvatarRootView> {
    let uri = avatar_root_asset_uri(store, component_id)?;
    let blake3 = asset_uri_blob_blake3_bytes(uri)?;
    let eye_height_m =
        match store.component_property(component_id, edit_field_id::AVATAR_EYE_HEIGHT_M) {
            Some(PropValue::F32(h)) if is_valid_avatar_eye_height_m(*h) => *h,
            None => AVATAR_EYE_HEIGHT_DEFAULT_M,
            Some(_) => return None,
        };
    let schema_version =
        match store.component_property(component_id, edit_field_id::AVATAR_SCHEMA_VERSION) {
            Some(PropValue::U32(v)) if is_valid_avatar_schema_version(*v) => *v,
            None => AVATAR_SCHEMA_VERSION_V1,
            Some(_) => return None,
        };
    let view = AvatarRootView {
        blake3,
        eye_height_m,
        schema_version,
    };
    view.is_valid().then_some(view)
}

/// First enabled [`AvatarRootView`] (min `ComponentId`) owned by `owner` (s-1148).
pub fn entity_avatar_root_view(store: &SceneStore, owner: EntityId) -> Option<AvatarRootView> {
    let cid = first_enabled_component_of_kind(store, owner, ComponentKind::AvatarRoot)?;
    avatar_root_view(store, cid)
}

/// Borrow the validated non-empty `AVATAR_OWNER_SUB` of the first enabled `AvatarRoot` on `owner`.
pub fn entity_avatar_root_owner_sub(store: &SceneStore, owner: EntityId) -> Option<&str> {
    let cid = first_enabled_component_of_kind(store, owner, ComponentKind::AvatarRoot)?;
    avatar_root_owner_sub(store, cid)
}

/// Borrow the validated `alch://` Asset URI from a live, enabled [`ComponentKind::AvatarWearer`]
/// component (`None` when unset/empty, disabled, detached, trashed, or invalid · s-1148).
pub fn avatar_wearer_asset_uri(store: &SceneStore, component_id: ComponentId) -> Option<&str> {
    let rec = store.component(component_id)?;
    if !(rec.attached
        && rec.enabled
        && store.is_live(rec.owner)
        && rec.kind == ComponentKind::AvatarWearer)
    {
        return None;
    }
    let Some(PropValue::Bytes(bytes)) =
        store.component_property(component_id, edit_field_id::AVATAR_WEARER_ASSET_URI)
    else {
        return None;
    };
    let uri = core::str::from_utf8(bytes).ok()?;
    match parse_asset_uri(uri).ok()? {
        AssetUriRef::Blob { .. } => Some(uri),
        AssetUriRef::Empty => None,
    }
}

/// Extract a zero-allocation [`AvatarWearerView`] from a live, enabled
/// [`ComponentKind::AvatarWearer`] component (s-1148).
pub fn avatar_wearer_view(
    store: &SceneStore,
    component_id: ComponentId,
) -> Option<AvatarWearerView> {
    let uri = avatar_wearer_asset_uri(store, component_id)?;
    let blake3 = asset_uri_blob_blake3_bytes(uri)?;
    let source_node =
        match store.component_property(component_id, edit_field_id::AVATAR_WEARER_SOURCE_NODE) {
            Some(PropValue::EntityRef(eid)) => *eid,
            None => 0,
            Some(_) => return None,
        };
    Some(AvatarWearerView {
        blake3,
        source_node,
    })
}

/// First enabled [`AvatarWearerView`] (min `ComponentId`) owned by `owner` (s-1148).
pub fn entity_avatar_wearer_view(store: &SceneStore, owner: EntityId) -> Option<AvatarWearerView> {
    let cid = first_enabled_component_of_kind(store, owner, ComponentKind::AvatarWearer)?;
    avatar_wearer_view(store, cid)
}
