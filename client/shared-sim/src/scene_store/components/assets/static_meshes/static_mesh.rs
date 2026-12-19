//! `StaticMesh` static asset mesh component specification (`Assets / Static Meshes`, s-814).
//!
//! Guarantees:
//! - Declares [`STATIC_MESH_COMPONENT_SPEC`] referencing an immutable content-addressed mesh via
//!   federated `alch://` Asset URI (`""` unset, `alch:///blob/<64-hex>`, or
//!   `alch://<authority>/blob/<64-hex>`).
//! - Field ID resides in the `ComponentKind::StaticMesh = 19` band (`1900..=1999`).
//! - Wire decode normalizes authority and 64-hex digest to lowercase and rejects invalid URIs
//!   fail-closed.
//!
//! Non-guarantees:
//! - Network resolution, PlaceRead / SpawnTicket authorization, or GLB decoding (see host/world/client).

use alchemy_protocol::edit_field_id;

use super::super::super::super::PropValue;
use super::super::super::catalog::ComponentKind;
use super::super::super::roles::ComponentRole;
use super::super::super::spec::{
    decode_asset_uri_prop, encode_asset_uri_prop, validate_asset_uri, ComponentCategory,
    ComponentSpec, FieldSpec, FieldValueKind,
};

/// Sparse field specifications for [`ComponentKind::StaticMesh`].
pub static STATIC_MESH_FIELD_SPECS: &[FieldSpec] = &[FieldSpec {
    field_id: edit_field_id::STATIC_MESH_ASSET_URI,
    label: "Asset URI",
    kind: FieldValueKind::AssetUri,
    default_value: || PropValue::Bytes(Vec::new()),
    validate: validate_asset_uri,
    wire_encode: encode_asset_uri_prop,
    wire_decode: decode_asset_uri_prop,
}];

/// Static component specification for [`ComponentKind::StaticMesh`].
pub static STATIC_MESH_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::StaticMesh,
    title: "StaticMesh",
    role: ComponentRole::Mesh,
    category: ComponentCategory::Assets,
    category_path: &["Assets", "Static Meshes"],
    arena_summary_bit: None,
    fields: STATIC_MESH_FIELD_SPECS,
};
