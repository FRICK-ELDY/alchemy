//! Unit tests for `AvatarRoot` (`46`) / `AvatarWearer` (`47`) specs, value views,
//! `duplicate/remap.rs` compatibility, and `scene_contains_blob_blake3` extraction (s-1148).

use std::collections::HashMap;

use alchemy_protocol::{
    edit_field_id, AVATAR_EYE_HEIGHT_DEFAULT_M, AVATAR_EYE_HEIGHT_MAX_M, AVATAR_EYE_HEIGHT_MIN_M,
    AVATAR_SCHEMA_VERSION_V1,
};

use super::super::duplicate::{remap_prop_value_for_field, ExternalRefPolicy};
use super::super::op::{CrdtOp, PropValue};
use super::super::projection::{
    avatar_root_asset_uri, avatar_root_owner_sub, avatar_root_view, avatar_wearer_asset_uri,
    avatar_wearer_view, entity_avatar_root_owner_sub, entity_avatar_root_view,
    entity_avatar_wearer_view, scene_contains_blob_blake3,
};
use super::super::store::SceneStore;
use super::super::timestamp::OpTimestamp;
use super::{
    component_specs_with_role, lookup_field_spec, AvatarRootView, AvatarWearerView,
    ComponentCategory, ComponentKind, ComponentRole, ComponentSpec,
};

const HEX_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEX_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn assert_copy<T: Copy>() {}

#[test]
fn avatar_component_kinds_roundtrip_and_unknown_discriminant_fails_closed() {
    assert_eq!(ComponentKind::AvatarRoot.as_u16(), 46);
    assert_eq!(ComponentKind::AvatarWearer.as_u16(), 47);
    assert_eq!(ComponentKind::from_u16(46), Some(ComponentKind::AvatarRoot));
    assert_eq!(
        ComponentKind::from_u16(47),
        Some(ComponentKind::AvatarWearer)
    );
    assert_eq!(ComponentKind::from_u16(49), None);
    assert_eq!(ComponentKind::from_u16(u16::MAX), None);
    assert_eq!(ComponentKind::from_u16(0), None);

    assert_eq!(ComponentKind::AvatarRoot.arena_summary_bit(), None);
    assert_eq!(ComponentKind::AvatarWearer.arena_summary_bit(), None);
    assert_eq!(ComponentKind::AvatarRoot.role(), ComponentRole::Avatar);
    assert_eq!(ComponentKind::AvatarWearer.role(), ComponentRole::Avatar);
    assert!(!ComponentRole::Avatar.is_spatial_authoring());

    let root_spec = ComponentSpec::lookup(ComponentKind::AvatarRoot);
    assert_eq!(root_spec.title, "AvatarRoot");
    assert_eq!(root_spec.category, ComponentCategory::Data);
    assert_eq!(root_spec.category_path, &["Data", "Avatar"]);

    let wearer_spec = ComponentSpec::lookup(ComponentKind::AvatarWearer);
    assert_eq!(wearer_spec.title, "AvatarWearer");
    assert_eq!(wearer_spec.category, ComponentCategory::Data);
    assert_eq!(wearer_spec.category_path, &["Data", "Avatar"]);

    let role_kinds: Vec<ComponentKind> = component_specs_with_role(ComponentRole::Avatar)
        .into_iter()
        .map(|s| s.kind)
        .collect();
    assert_eq!(
        role_kinds,
        vec![ComponentKind::AvatarRoot, ComponentKind::AvatarWearer]
    );
}

#[test]
fn avatar_field_specs_validate_and_reject_invalid_values() {
    let Some(uri_spec) = lookup_field_spec(edit_field_id::AVATAR_ASSET_URI) else {
        panic!("missing AVATAR_ASSET_URI spec");
    };
    let uri = format!("alch:///blob/{HEX_A}");
    assert!(uri_spec.decode_and_validate(uri.as_bytes()).is_some());
    assert!(uri_spec.decode_and_validate(b"").is_some());
    assert!(uri_spec
        .decode_and_validate(b"https://evil.example/a.vrm")
        .is_none());

    let Some(owner_spec) = lookup_field_spec(edit_field_id::AVATAR_OWNER_SUB) else {
        panic!("missing AVATAR_OWNER_SUB spec");
    };
    assert!(owner_spec.decode_and_validate(b"alice-sub").is_some());
    assert!(owner_spec.decode_and_validate(b" alice ").is_none());
    assert!(owner_spec.decode_and_validate(b"alice\nbob").is_none());

    let Some(eye_spec) = lookup_field_spec(edit_field_id::AVATAR_EYE_HEIGHT_M) else {
        panic!("missing AVATAR_EYE_HEIGHT_M spec");
    };
    assert!(eye_spec
        .decode_and_validate(&AVATAR_EYE_HEIGHT_MIN_M.to_le_bytes())
        .is_some());
    assert!(eye_spec
        .decode_and_validate(&AVATAR_EYE_HEIGHT_MAX_M.to_le_bytes())
        .is_some());
    assert!(eye_spec
        .decode_and_validate(&f32::NAN.to_le_bytes())
        .is_none());
    assert!(eye_spec
        .decode_and_validate(&(AVATAR_EYE_HEIGHT_MAX_M + 0.1).to_le_bytes())
        .is_none());

    let Some(ver_spec) = lookup_field_spec(edit_field_id::AVATAR_SCHEMA_VERSION) else {
        panic!("missing AVATAR_SCHEMA_VERSION spec");
    };
    assert!(ver_spec
        .decode_and_validate(&AVATAR_SCHEMA_VERSION_V1.to_le_bytes())
        .is_some());
    assert!(ver_spec.decode_and_validate(&0u32.to_le_bytes()).is_none());
    assert!(ver_spec.decode_and_validate(&2u32.to_le_bytes()).is_none());
}

#[test]
fn avatar_views_are_copy_and_scene_contains_blob_blake3_tracks_live_avatar_components() {
    assert_copy::<AvatarRootView>();
    assert_copy::<AvatarWearerView>();

    let mut store = SceneStore::new();
    let ts = OpTimestamp::new(1, 1);
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 10,
            parent: None,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 20,
            parent: None,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 10,
            component_id: 4601,
            kind: ComponentKind::AvatarRoot,
            ts,
        })
        .is_success());
    let uri_a = format!("alch:///blob/{HEX_A}");
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 4601,
            prop_key: edit_field_id::AVATAR_ASSET_URI,
            value: PropValue::Bytes(uri_a.as_bytes().to_vec()),
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 4601,
            prop_key: edit_field_id::AVATAR_OWNER_SUB,
            value: PropValue::Bytes(b"alice".to_vec()),
            ts,
        })
        .is_success());

    assert_eq!(avatar_root_asset_uri(&store, 4601), Some(uri_a.as_str()));
    assert_eq!(avatar_root_owner_sub(&store, 4601), Some("alice"));
    assert_eq!(entity_avatar_root_owner_sub(&store, 10), Some("alice"));
    let Some(root_view) = avatar_root_view(&store, 4601) else {
        panic!("expected AvatarRootView");
    };
    assert_eq!(entity_avatar_root_view(&store, 10), Some(root_view));
    assert_eq!(root_view.eye_height_m, AVATAR_EYE_HEIGHT_DEFAULT_M);
    assert_eq!(root_view.schema_version, AVATAR_SCHEMA_VERSION_V1);
    assert!(root_view.is_valid());
    assert!(scene_contains_blob_blake3(&store, HEX_A));
    assert!(!scene_contains_blob_blake3(&store, HEX_B));

    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 20,
            component_id: 4701,
            kind: ComponentKind::AvatarWearer,
            ts,
        })
        .is_success());
    let uri_b = format!("alch:///blob/{HEX_B}");
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 4701,
            prop_key: edit_field_id::AVATAR_WEARER_ASSET_URI,
            value: PropValue::Bytes(uri_b.as_bytes().to_vec()),
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 4701,
            prop_key: edit_field_id::AVATAR_WEARER_SOURCE_NODE,
            value: PropValue::EntityRef(10),
            ts,
        })
        .is_success());

    assert_eq!(avatar_wearer_asset_uri(&store, 4701), Some(uri_b.as_str()));
    let Some(wearer_view) = avatar_wearer_view(&store, 4701) else {
        panic!("expected AvatarWearerView");
    };
    assert_eq!(entity_avatar_wearer_view(&store, 20), Some(wearer_view));
    assert_eq!(wearer_view.source_node, 10);
    assert!(scene_contains_blob_blake3(&store, HEX_B));

    // Detaching AvatarWearer removes its blake3 from scene_contains_blob_blake3.
    let ts2 = OpTimestamp::new(2, 1);
    assert!(store
        .apply(CrdtOp::DetachComponent {
            component_id: 4701,
            ts: ts2,
        })
        .is_success());
    assert!(!scene_contains_blob_blake3(&store, HEX_B));
    assert_eq!(entity_avatar_wearer_view(&store, 20), None);
}

#[test]
fn avatar_wearer_source_node_remaps_internal_and_respects_external_policy() {
    let entity_lookup = HashMap::from([(10u32, 110u32)]);
    let component_lookup = HashMap::new();

    let internal = remap_prop_value_for_field(
        edit_field_id::AVATAR_WEARER_SOURCE_NODE,
        &PropValue::EntityRef(10),
        &entity_lookup,
        &component_lookup,
        ExternalRefPolicy::Clear,
    );
    assert_eq!(internal, PropValue::EntityRef(110));

    let external_keep = remap_prop_value_for_field(
        edit_field_id::AVATAR_WEARER_SOURCE_NODE,
        &PropValue::EntityRef(999),
        &entity_lookup,
        &component_lookup,
        ExternalRefPolicy::Keep,
    );
    assert_eq!(external_keep, PropValue::EntityRef(999));

    let external_clear = remap_prop_value_for_field(
        edit_field_id::AVATAR_WEARER_SOURCE_NODE,
        &PropValue::EntityRef(999),
        &entity_lookup,
        &component_lookup,
        ExternalRefPolicy::Clear,
    );
    assert_eq!(external_clear, PropValue::EntityRef(0));
}
