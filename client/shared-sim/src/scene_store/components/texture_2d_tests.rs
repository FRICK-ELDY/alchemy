//! Unit tests for `ComponentRole::Texture`, `ComponentKind::Texture2D`, `Texture2DAssetView`,
//! and `scene_contains_blob_blake3` compatibility (s-1042).

use alchemy_protocol::{
    asset_uri_blob_blake3_bytes, edit_field_id, texture_color_space, texture_filter_mode,
    texture_wrap_mode,
};

use super::{
    category_path_children, component_specs_with_role, lookup_field_spec, ComponentCategory,
    ComponentKind, ComponentRole, ComponentSpec, Texture2DAssetView, TextureColorSpace,
    TextureFilterMode, TextureWrapMode,
};
use crate::scene_store::projection::{
    entity_texture_2d_asset_view, scene_contains_blob_blake3, texture_2d_asset_uri,
    texture_2d_asset_view,
};
use crate::scene_store::{ApplyOutcome, CrdtOp, OpTimestamp, PropValue, SceneStore};

const SAMPLE_HEX_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SAMPLE_HEX_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn ts(lamport: u64) -> OpTimestamp {
    OpTimestamp {
        lamport,
        actor_id: 1,
    }
}

#[test]
fn texture_2d_registry_role_category_and_field_specs() {
    assert_eq!(ComponentRole::Texture as u8, 12);
    assert!(!ComponentRole::Texture.is_spatial_authoring());
    assert_eq!(ComponentKind::Texture2D.as_u16(), 38);
    assert_eq!(ComponentKind::from_u16(38), Some(ComponentKind::Texture2D));
    assert_eq!(ComponentKind::Texture2D.role(), ComponentRole::Texture);

    let spec = ComponentSpec::lookup(ComponentKind::Texture2D);
    assert_eq!(spec.title, "Texture2D");
    assert_eq!(spec.category, ComponentCategory::Assets);
    assert_eq!(spec.category_path, &["Assets", "Textures"]);
    assert_eq!(spec.arena_summary_bit, None);
    assert_eq!(spec.fields.len(), 4);

    let role_specs = component_specs_with_role(ComponentRole::Texture);
    assert_eq!(role_specs.len(), 1);
    assert_eq!(role_specs[0].kind, ComponentKind::Texture2D);

    let textures_cat = category_path_children(&["Assets", "Textures"]);
    assert!(textures_cat.subcategories.is_empty());
    assert_eq!(textures_cat.components.len(), 1);
    assert_eq!(textures_cat.components[0].kind, ComponentKind::Texture2D);

    let Some(uri_spec) = lookup_field_spec(edit_field_id::TEXTURE_2D_ASSET_URI) else {
        panic!("TEXTURE_2D_ASSET_URI spec missing");
    };
    let upper = format!(
        "alch://ASSETS.EXAMPLE.COM/blob/{}",
        SAMPLE_HEX_A.to_ascii_uppercase()
    );
    let expected = format!("alch://assets.example.com/blob/{SAMPLE_HEX_A}");
    assert_eq!(
        uri_spec.decode_and_validate(upper.as_bytes()),
        Some(PropValue::Bytes(expected.into_bytes()))
    );
    assert_eq!(
        uri_spec.decode_and_validate(b"https://example.com/a.png"),
        None
    );

    let Some(cs_spec) = lookup_field_spec(edit_field_id::TEXTURE_2D_COLOR_SPACE) else {
        panic!("TEXTURE_2D_COLOR_SPACE spec missing");
    };
    assert_eq!(
        cs_spec.decode_and_validate(&texture_color_space::SRGB.to_le_bytes()),
        Some(PropValue::U32(texture_color_space::SRGB))
    );
    assert_eq!(
        cs_spec.decode_and_validate(&texture_color_space::LINEAR.to_le_bytes()),
        Some(PropValue::U32(texture_color_space::LINEAR))
    );
    assert_eq!(cs_spec.decode_and_validate(&2u32.to_le_bytes()), None);

    let Some(wrap_spec) = lookup_field_spec(edit_field_id::TEXTURE_2D_WRAP_MODE) else {
        panic!("TEXTURE_2D_WRAP_MODE spec missing");
    };
    assert_eq!(
        wrap_spec.decode_and_validate(&texture_wrap_mode::MIRROR.to_le_bytes()),
        Some(PropValue::U32(texture_wrap_mode::MIRROR))
    );
    assert_eq!(wrap_spec.decode_and_validate(&3u32.to_le_bytes()), None);

    let Some(filter_spec) = lookup_field_spec(edit_field_id::TEXTURE_2D_FILTER_MODE) else {
        panic!("TEXTURE_2D_FILTER_MODE spec missing");
    };
    assert_eq!(
        filter_spec.decode_and_validate(&texture_filter_mode::NEAREST.to_le_bytes()),
        Some(PropValue::U32(texture_filter_mode::NEAREST))
    );
    assert_eq!(filter_spec.decode_and_validate(&2u32.to_le_bytes()), None);
}

#[test]
fn texture_2d_asset_view_defaults_overrides_and_fail_closed() {
    let mut store = SceneStore::new();
    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: ts(1),
            node: 10,
            parent: None,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        store.apply(CrdtOp::AttachComponent {
            ts: ts(2),
            component_id: 1001,
            owner: 10,
            kind: ComponentKind::Texture2D,
        }),
        ApplyOutcome::Applied
    );

    // Unset URI fails closed.
    assert_eq!(texture_2d_asset_uri(&store, 1001), None);
    assert_eq!(texture_2d_asset_view(&store, 1001), None);
    assert_eq!(entity_texture_2d_asset_view(&store, 10), None);
    assert_eq!(texture_2d_asset_view(&store, 0), None);

    let uri = format!("alch:///blob/{SAMPLE_HEX_A}");
    assert_eq!(
        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(3),
            component_id: 1001,
            prop_key: edit_field_id::TEXTURE_2D_ASSET_URI,
            value: PropValue::Bytes(uri.as_bytes().to_vec()),
        }),
        ApplyOutcome::Applied
    );

    let Some(expected_blake3) = asset_uri_blob_blake3_bytes(&uri) else {
        panic!("valid sample URI must decode blake3");
    };
    assert_eq!(texture_2d_asset_uri(&store, 1001), Some(uri.as_str()));
    assert_eq!(
        texture_2d_asset_view(&store, 1001),
        Some(Texture2DAssetView {
            blake3: expected_blake3,
            color_space: TextureColorSpace::Srgb,
            wrap_mode: TextureWrapMode::Repeat,
            filter_mode: TextureFilterMode::Linear,
        })
    );
    assert_eq!(
        entity_texture_2d_asset_view(&store, 10),
        texture_2d_asset_view(&store, 1001)
    );

    // Explicit Linear / Clamp / Nearest overrides.
    assert_eq!(
        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(4),
            component_id: 1001,
            prop_key: edit_field_id::TEXTURE_2D_COLOR_SPACE,
            value: PropValue::U32(texture_color_space::LINEAR),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(5),
            component_id: 1001,
            prop_key: edit_field_id::TEXTURE_2D_WRAP_MODE,
            value: PropValue::U32(texture_wrap_mode::CLAMP),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(6),
            component_id: 1001,
            prop_key: edit_field_id::TEXTURE_2D_FILTER_MODE,
            value: PropValue::U32(texture_filter_mode::NEAREST),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        texture_2d_asset_view(&store, 1001),
        Some(Texture2DAssetView {
            blake3: expected_blake3,
            color_space: TextureColorSpace::Linear,
            wrap_mode: TextureWrapMode::Clamp,
            filter_mode: TextureFilterMode::Nearest,
        })
    );

    // Unknown enum value in store fails closed.
    assert_eq!(
        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(7),
            component_id: 1001,
            prop_key: edit_field_id::TEXTURE_2D_WRAP_MODE,
            value: PropValue::U32(99),
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(texture_2d_asset_view(&store, 1001), None);

    // Restore valid wrap mode, then disable -> fail closed.
    assert_eq!(
        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(8),
            component_id: 1001,
            prop_key: edit_field_id::TEXTURE_2D_WRAP_MODE,
            value: PropValue::U32(texture_wrap_mode::MIRROR),
        }),
        ApplyOutcome::Applied
    );
    assert!(texture_2d_asset_view(&store, 1001).is_some());
    assert_eq!(
        store.apply(CrdtOp::SetComponentEnabled {
            ts: ts(9),
            component_id: 1001,
            enabled: false,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(texture_2d_asset_uri(&store, 1001), None);
    assert_eq!(texture_2d_asset_view(&store, 1001), None);
}

#[test]
fn scene_contains_blob_blake3_includes_live_texture_2d_and_excludes_detached() {
    let mut store = SceneStore::new();
    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: ts(1),
            node: 20,
            parent: None,
        }),
        ApplyOutcome::Applied
    );
    assert_eq!(
        store.apply(CrdtOp::AttachComponent {
            ts: ts(2),
            component_id: 2001,
            owner: 20,
            kind: ComponentKind::Texture2D,
        }),
        ApplyOutcome::Applied
    );
    let uri = format!("alch://assets.example.com/blob/{SAMPLE_HEX_B}");
    assert_eq!(
        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(3),
            component_id: 2001,
            prop_key: edit_field_id::TEXTURE_2D_ASSET_URI,
            value: PropValue::Bytes(uri.into_bytes()),
        }),
        ApplyOutcome::Applied
    );

    assert!(scene_contains_blob_blake3(&store, SAMPLE_HEX_B));
    assert!(scene_contains_blob_blake3(
        &store,
        &SAMPLE_HEX_B.to_ascii_uppercase()
    ));
    assert!(!scene_contains_blob_blake3(&store, SAMPLE_HEX_A));

    // Detaching removes the reference from live provenance.
    assert_eq!(
        store.apply(CrdtOp::DetachComponent {
            ts: ts(4),
            component_id: 2001,
        }),
        ApplyOutcome::Applied
    );
    assert!(!scene_contains_blob_blake3(&store, SAMPLE_HEX_B));
}
