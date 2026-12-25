//! `AvatarWearer` component specification (`Data / Avatar` category, band `4700..=4799` · s-1148).
//!
//! Guarantees:
//! - Attaches to a participant's `user_root` slot to synchronize the currently equipped avatar
//!   `alch://` Asset URI (`AVATAR_WEARER_ASSET_URI`) and optional source `AvatarRoot` entity ref
//!   (`AVATAR_WEARER_SOURCE_NODE`) via `SceneSnapshot` / `EditCommit`.
//! - Leaves `arena_summary_bit = None` and never carries Humanoid 55-bone or secondary-bone data.
//! - Treated as volatile session state excluded from canonical Room Save (`host-server` + `world-server`).
//!
//! Non-guarantees:
//! - Wear ownership ACL enforcement (see `host-server::edit::acl::avatar`).

use alchemy_protocol::edit_field_id;

use super::super::super::PropValue;
use super::super::catalog::ComponentKind;
use super::super::roles::ComponentRole;
use super::super::spec::{
    decode_asset_uri_prop, decode_entity_ref_prop, encode_asset_uri_prop, encode_entity_ref_prop,
    validate_asset_uri, validate_entity_ref, ComponentCategory, ComponentSpec, FieldSpec,
    FieldValueKind,
};

/// Sparse field specifications for [`ComponentKind::AvatarWearer`] (band `4700..=4799` · s-1148).
pub static AVATAR_WEARER_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::AVATAR_WEARER_ASSET_URI,
        label: "Equipped Asset URI",
        kind: FieldValueKind::AssetUri,
        default_value: || PropValue::Bytes(Vec::new()),
        validate: validate_asset_uri,
        wire_encode: encode_asset_uri_prop,
        wire_decode: decode_asset_uri_prop,
    },
    FieldSpec {
        field_id: edit_field_id::AVATAR_WEARER_SOURCE_NODE,
        label: "Source AvatarRoot",
        kind: FieldValueKind::EntityRef,
        default_value: || PropValue::EntityRef(0),
        validate: validate_entity_ref,
        wire_encode: encode_entity_ref_prop,
        wire_decode: decode_entity_ref_prop,
    },
];

/// Static component specification for [`ComponentKind::AvatarWearer`] (`k = 47`, band `4700..=4799`).
pub static AVATAR_WEARER_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::AvatarWearer,
    title: "AvatarWearer",
    role: ComponentRole::Avatar,
    category: ComponentCategory::Data,
    category_path: &["Data", "Avatar"],
    arena_summary_bit: None,
    fields: AVATAR_WEARER_FIELD_SPECS,
};
