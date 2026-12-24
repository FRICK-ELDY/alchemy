//! Value-type `Texture2D` asset views and URI resolution (`ComponentRole::Texture` · s-1042 / s-1102).
//!
//! Guarantees:
//! - [`texture_2d_asset_uri`] and [`texture_2d_asset_view`] fail closed (`None`) on missing,
//!   detached, disabled, trashed-owner, wrong-role, unset/invalid URI, or unknown enum values.
//! - [`collect_resolved_texture_2d_requests`] deterministically collects deduplicated
//!   `(blake3, color_space, asset_uri)` fetch requests from live, enabled, attached `Texture2D`
//!   components, excluding disabled, detached, trashed/deleted, and invalid-URI components.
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

/// Deterministic `Texture2D` async-fetch request extracted from live `SceneStore` components (s-1102).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedTexture2DRequest {
    pub blake3: [u8; 32],
    pub color_space: TextureColorSpace,
    pub asset_uri: String,
}

/// Collect deterministic, deduplicated `(blake3, color_space, asset_uri)` fetch requests for all
/// live, attached, enabled [`ComponentKind::Texture2D`] components in `store` (s-1102).
///
/// Excludes disabled, detached, trashed/non-live owner, unset/invalid URI, and invalid-enum
/// components. Results are sorted by `(blake3, color_space.as_u32(), asset_uri)` and deduplicated
/// by `(blake3, color_space, asset_uri)`.
pub fn collect_resolved_texture_2d_requests(store: &SceneStore) -> Vec<ResolvedTexture2DRequest> {
    let mut out: Vec<ResolvedTexture2DRequest> = Vec::new();
    for &eid in store.entity_ids() {
        if !store.is_live(eid) {
            continue;
        }
        for rec in store.entity_components(eid) {
            if !(rec.attached && rec.enabled && rec.kind == ComponentKind::Texture2D) {
                continue;
            }
            let Some(view) = texture_2d_asset_view(store, rec.id) else {
                continue;
            };
            let Some(uri) = texture_2d_asset_uri(store, rec.id) else {
                continue;
            };
            out.push(ResolvedTexture2DRequest {
                blake3: view.blake3,
                color_space: view.color_space,
                asset_uri: uri.to_owned(),
            });
        }
    }
    out.sort_by(|a, b| {
        a.blake3
            .cmp(&b.blake3)
            .then_with(|| a.color_space.as_u32().cmp(&b.color_space.as_u32()))
            .then_with(|| a.asset_uri.cmp(&b.asset_uri))
    });
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_store::{CrdtOp, OpTimestamp, TRASH_ENTITY_ID};
    use alchemy_protocol::texture_color_space;

    const HEX_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const HEX_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    #[test]
    fn collect_resolved_texture_2d_requests_filters_and_deduplicates_deterministically() {
        let mut store = SceneStore::new();
        let mut lamport = 1u64;
        let mut next_ts = || {
            let ts = OpTimestamp::new(lamport, 1);
            lamport += 1;
            ts
        };

        for eid in [10u32, 20, 30, 40, 50] {
            assert!(store
                .apply(CrdtOp::SpawnNode {
                    node: eid,
                    parent: None,
                    ts: next_ts(),
                })
                .is_success());
        }

        // Entity 10: valid Texture2D (Srgb, HEX_B)
        let uri_b = format!("alch:///blob/{HEX_B}");
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner: 10,
                component_id: 101,
                kind: ComponentKind::Texture2D,
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: 101,
                prop_key: edit_field_id::TEXTURE_2D_ASSET_URI,
                value: PropValue::Bytes(uri_b.as_bytes().to_vec()),
                ts: next_ts(),
            })
            .is_success());

        // Entity 20: duplicate of (HEX_B, Srgb) + distinct (HEX_A, Linear)
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner: 20,
                component_id: 201,
                kind: ComponentKind::Texture2D,
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: 201,
                prop_key: edit_field_id::TEXTURE_2D_ASSET_URI,
                value: PropValue::Bytes(uri_b.as_bytes().to_vec()),
                ts: next_ts(),
            })
            .is_success());

        let uri_a = format!("alch://assets.example.com/blob/{HEX_A}");
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner: 20,
                component_id: 202,
                kind: ComponentKind::Texture2D,
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: 202,
                prop_key: edit_field_id::TEXTURE_2D_ASSET_URI,
                value: PropValue::Bytes(uri_a.as_bytes().to_vec()),
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: 202,
                prop_key: edit_field_id::TEXTURE_2D_COLOR_SPACE,
                value: PropValue::U32(texture_color_space::LINEAR),
                ts: next_ts(),
            })
            .is_success());

        // Entity 30: disabled Texture2D -> excluded
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner: 30,
                component_id: 301,
                kind: ComponentKind::Texture2D,
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: 301,
                prop_key: edit_field_id::TEXTURE_2D_ASSET_URI,
                value: PropValue::Bytes(format!("alch:///blob/{HEX_A}").into_bytes()),
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentEnabled {
                component_id: 301,
                enabled: false,
                ts: next_ts(),
            })
            .is_success());

        // Entity 40: detached Texture2D + invalid URI Texture2D -> both excluded
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner: 40,
                component_id: 401,
                kind: ComponentKind::Texture2D,
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: 401,
                prop_key: edit_field_id::TEXTURE_2D_ASSET_URI,
                value: PropValue::Bytes(format!("alch:///blob/{HEX_A}").into_bytes()),
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::DetachComponent {
                component_id: 401,
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner: 40,
                component_id: 402,
                kind: ComponentKind::Texture2D,
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: 402,
                prop_key: edit_field_id::TEXTURE_2D_ASSET_URI,
                value: PropValue::Bytes(b"https://evil.example.org/a.png".to_vec()),
                ts: next_ts(),
            })
            .is_success());

        // Entity 50: trashed owner -> excluded
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner: 50,
                component_id: 501,
                kind: ComponentKind::Texture2D,
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: 501,
                prop_key: edit_field_id::TEXTURE_2D_ASSET_URI,
                value: PropValue::Bytes(format!("alch:///blob/{HEX_A}").into_bytes()),
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::MoveNode {
                node: 50,
                new_parent: Some(TRASH_ENTITY_ID),
                ts: next_ts(),
            })
            .is_success());

        let collected = collect_resolved_texture_2d_requests(&store);
        assert_eq!(
            collected,
            vec![
                ResolvedTexture2DRequest {
                    blake3: [0xaa; 32],
                    color_space: TextureColorSpace::Linear,
                    asset_uri: uri_a,
                },
                ResolvedTexture2DRequest {
                    blake3: [0xbb; 32],
                    color_space: TextureColorSpace::Srgb,
                    asset_uri: uri_b,
                },
            ]
        );
    }
}
