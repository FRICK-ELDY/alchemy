//! Legacy Node-field compatibility adapter boundary (`HALF_EXTENT`, `PRIMITIVE_KIND`,
//! and `SCENE_FLAG_GRABBABLE` on `FLAGS` · s-773).
//!
//! # Guarantees
//! - Isolates **all** runtime read/write/validation/wire-compat handling for deprecated
//!   node-level shape and grab properties (`edit_field_id::HALF_EXTENT`,
//!   `edit_field_id::PRIMITIVE_KIND`, and the `SCENE_FLAG_GRABBABLE` bit of
//!   `edit_field_id::FLAGS`) into this single adapter module so rendering, physics
//!   projection, and Inspector mainlines remain 100% component-driven.
//! - Preserves `SCENE_FLAG_LOCKED` (the canonical edit-protection ACL bit on `FLAGS`)
//!   untouched across every flag helper — this module **never** clears, weakens, or
//!   overrides ACL bits.
//! - Keeps backward compatibility for component-less legacy Manifest seeds (including
//!   [`crate::demo::demo_scene_entries`]), legacy `EditCreateNode`, and schema-v2
//!   `EditSpawnPrefab` nodes.
//!
//! # Non-guarantees
//! - Component-canonical draw/collider/grab resolution (lives in [`super::projection`]
//!   and [`super::components::roles`]).
//! - Offline bulk migration of saved legacy world databases.
//! - Removal of frozen wire constants from `alchemy-protocol`.

use alchemy_protocol::{
    edit_field_id, primitive_kind, scene_entry_grabbable, PrefabSpawnProp, SCENE_FLAG_GRABBABLE,
};

use super::projection::entity_has_component_authoring_role;
use super::{EntityId, PropValue, SceneStore};
use crate::DEFAULT_BOX_HALF_EXTENT;

/// Validated half-extent bounds for legacy primitive / Prefab node properties (meters; S13).
pub const LEGACY_HALF_EXTENT_RANGE: std::ops::RangeInclusive<f32> = 0.05..=20.0;

/// Read positive finite legacy node `HALF_EXTENT` (meters) from `store`, if present (S12 / s-773).
pub fn legacy_node_half_extent(store: &SceneStore, entity_id: EntityId) -> Option<f32> {
    match store.property(entity_id, edit_field_id::HALF_EXTENT) {
        Some(PropValue::F32(he)) if he.is_finite() && *he > 0.0 => Some(*he),
        _ => None,
    }
}

/// Read legacy node `PRIMITIVE_KIND` from `store`, if present (S13 / s-773).
pub fn legacy_node_primitive_kind(store: &SceneStore, entity_id: EntityId) -> Option<u32> {
    match store.property(entity_id, edit_field_id::PRIMITIVE_KIND) {
        Some(PropValue::U32(pk)) => Some(*pk),
        _ => None,
    }
}

/// True when a component-less legacy node explicitly carries `PRIMITIVE_KIND == SPHERE`.
pub fn legacy_node_is_sphere_primitive(store: &SceneStore, entity_id: EntityId) -> bool {
    legacy_node_primitive_kind(store, entity_id) == Some(primitive_kind::SPHERE)
}

/// Extra range/domain validation for legacy node properties carried in `EditSpawnPrefab` (S13 / s-773).
///
/// Non-legacy keys return `true` (caller already runs `NODE_FIELD_SPECS` validation).
pub fn validate_legacy_node_prop(field_id: u32, value: &PropValue) -> bool {
    match field_id {
        edit_field_id::HALF_EXTENT => matches!(
            value,
            PropValue::F32(he) if he.is_finite() && LEGACY_HALF_EXTENT_RANGE.contains(he)
        ),
        edit_field_id::PRIMITIVE_KIND => matches!(
            value,
            PropValue::U32(pk) if primitive_kind::is_valid(*pk)
        ),
        _ => true,
    }
}

/// Construct `(HALF_EXTENT, PropValue::F32)` when `half_extent` is finite and positive (Manifest / CreateNode seed).
pub fn legacy_half_extent_prop(half_extent: f32) -> Option<(u32, PropValue)> {
    (half_extent.is_finite() && half_extent > 0.0)
        .then_some((edit_field_id::HALF_EXTENT, PropValue::F32(half_extent)))
}

/// Construct `(PRIMITIVE_KIND, PropValue::U32)` for legacy node creation mirrors.
pub fn legacy_primitive_kind_prop(pk: u32) -> (u32, PropValue) {
    (edit_field_id::PRIMITIVE_KIND, PropValue::U32(pk))
}

/// Default `(half_extent, flags, primitive_kind)` for legacy `EditCreateNode` primitives (S13 / s-773).
///
/// `EMPTY` nodes emit zero half-extent and zero flags; legacy solid primitives (`BOX` / `SPHERE`)
/// emit [`DEFAULT_BOX_HALF_EXTENT`] and `SCENE_FLAG_GRABBABLE`.
pub fn legacy_primitive_create_defaults(pk: u32) -> (f32, u32, u32) {
    if pk == primitive_kind::EMPTY {
        (0.0_f32, 0u32, pk)
    } else {
        (DEFAULT_BOX_HALF_EXTENT, SCENE_FLAG_GRABBABLE, pk)
    }
}

/// Extract legacy `(half_extent, primitive_kind)` from decoded `PrefabNode.props` for physics spawn (S13 / s-773).
pub fn legacy_prefab_node_shape_from_props(props: &[(u32, PropValue)]) -> (f32, u32) {
    let half_extent = props
        .iter()
        .find_map(|(k, v)| {
            (*k == edit_field_id::HALF_EXTENT)
                .then_some(v)
                .and_then(|v| match *v {
                    PropValue::F32(he) if he.is_finite() && he > 0.0 => Some(he),
                    _ => None,
                })
        })
        .unwrap_or(0.0);
    let pk = props
        .iter()
        .find_map(|(k, v)| {
            (*k == edit_field_id::PRIMITIVE_KIND)
                .then_some(v)
                .and_then(|v| match *v {
                    PropValue::U32(k) => Some(k),
                    _ => None,
                })
        })
        .unwrap_or(if half_extent > 0.0 {
            primitive_kind::BOX
        } else {
            primitive_kind::EMPTY
        });
    (half_extent, pk)
}

/// Extract legacy `(half_extent, is_grabbable)` from wire `EditSpawnPrefab` node props for
/// client render-def mirroring (S13 / s-773).
pub fn legacy_spawn_prefab_half_extent_and_grabbable(props: &[PrefabSpawnProp]) -> (f32, bool) {
    let mut he = 0.0f32;
    let mut flags = 0u32;
    for prop in props {
        match (prop.prop_key, prop.value.as_ref()) {
            (
                edit_field_id::HALF_EXTENT,
                Some(alchemy_protocol::prefab_spawn_prop::Value::F32Val(v)),
            ) => he = *v,
            (edit_field_id::FLAGS, Some(alchemy_protocol::prefab_spawn_prop::Value::U32Val(v))) => {
                flags = *v
            }
            _ => {}
        }
    }
    let valid_he = if he.is_finite() && he > 0.0 { he } else { 0.0 };
    (valid_he, scene_entry_grabbable(flags))
}

/// Read the legacy `SCENE_FLAG_GRABBABLE` bit from a `SceneEntry.flags` / `FLAGS` u32 (s-773).
#[inline]
pub fn legacy_node_is_grabbable_flag(flags: u32) -> bool {
    scene_entry_grabbable(flags)
}

/// Legacy Grab eligibility for component-less Manifest / primitive nodes only (s-737 / s-770 / s-773).
///
/// Suppressed whenever any spatial object-authoring role is enabled on `entity_id`
/// (which strictly subsumes `ObjectRoot` / `Grabbable` / `Collider` component grabbing;
/// component path never falls back to `FLAGS`). Checks the cheap `FLAGS` bit before
/// scanning components so non-grabbable nodes short-circuit with zero allocation.
pub fn legacy_node_grab_eligible(
    store: &SceneStore,
    entity_id: EntityId,
    has_projected_draw_extent: bool,
) -> bool {
    if !has_projected_draw_extent || !scene_entry_grabbable(store.node_flags(entity_id)) {
        return false;
    }
    !entity_has_component_authoring_role(store, entity_id)
}

/// Wire output adapter: mirror component-canonical `can_grab` onto `SCENE_FLAG_GRABBABLE`
/// for `SceneEntry.flags` wire compatibility while preserving all other bits (notably
/// `SCENE_FLAG_LOCKED` ACL · s-773).
///
/// **Never** use the returned flags as an input SSoT for physics or grab decisions on
/// component-authored entities.
#[inline]
pub fn wire_flags_with_grabbable_compat(existing_flags: u32, can_grab: bool) -> u32 {
    if can_grab {
        existing_flags | SCENE_FLAG_GRABBABLE
    } else {
        existing_flags & !SCENE_FLAG_GRABBABLE
    }
}

/// Legacy `SceneEntry.flags` value for grabbable boxes in [`crate::demo::demo_scene_entries`]
/// (pinned by the Elixir `World.DemoScene` ManifestSeal vector · x0079 / s-773).
#[inline]
pub const fn demo_grabbable_compat_flags() -> u32 {
    SCENE_FLAG_GRABBABLE
}

#[cfg(test)]
mod tests {
    use alchemy_protocol::{
        edit_field_id, primitive_kind, scene_entry_locked, PrefabSpawnProp, SCENE_FLAG_GRABBABLE,
        SCENE_FLAG_LOCKED,
    };

    use super::*;
    use crate::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

    #[test]
    fn wire_flags_adapter_mirrors_grabbable_without_touching_locked_acl() {
        let locked_only = SCENE_FLAG_LOCKED;
        let locked_and_grab = wire_flags_with_grabbable_compat(locked_only, true);
        assert!(scene_entry_locked(locked_and_grab));
        assert!(legacy_node_is_grabbable_flag(locked_and_grab));

        let locked_restored = wire_flags_with_grabbable_compat(locked_and_grab, false);
        assert!(scene_entry_locked(locked_restored));
        assert!(!legacy_node_is_grabbable_flag(locked_restored));
        assert_eq!(locked_restored, SCENE_FLAG_LOCKED);
    }

    #[test]
    fn legacy_node_grab_eligible_allows_component_less_and_blocks_component_authored() {
        let mut store = SceneStore::new();
        assert!(store
            .apply_sparse(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(1, 0),
                node: 10,
                parent: None,
            })
            .is_success());
        assert!(store
            .apply_sparse(CrdtOp::SetProperty {
                ts: OpTimestamp::new(2, 0),
                node: 10,
                prop_key: edit_field_id::FLAGS,
                value: PropValue::U32(SCENE_FLAG_GRABBABLE | SCENE_FLAG_LOCKED),
            })
            .is_success());
        assert!(legacy_node_grab_eligible(&store, 10, true));
        assert!(!legacy_node_grab_eligible(&store, 10, false));

        // Attaching any spatial authoring role (e.g. Material) suppresses legacy FLAGS grab,
        // while SCENE_FLAG_LOCKED remains intact on the node.
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(3, 0),
                owner: 10,
                component_id: 101,
                kind: ComponentKind::Material,
            })
            .is_success());
        assert!(!legacy_node_grab_eligible(&store, 10, true));
        assert!(scene_entry_locked(store.node_flags(10)));
    }

    #[test]
    fn legacy_prop_helpers_validate_bounds_and_extract_prefab_shapes() {
        assert!(validate_legacy_node_prop(
            edit_field_id::HALF_EXTENT,
            &PropValue::F32(0.5)
        ));
        assert!(!validate_legacy_node_prop(
            edit_field_id::HALF_EXTENT,
            &PropValue::F32(0.01)
        ));
        assert!(!validate_legacy_node_prop(
            edit_field_id::HALF_EXTENT,
            &PropValue::F32(f32::NAN)
        ));
        assert!(validate_legacy_node_prop(
            edit_field_id::PRIMITIVE_KIND,
            &PropValue::U32(primitive_kind::SPHERE)
        ));
        assert!(!validate_legacy_node_prop(
            edit_field_id::PRIMITIVE_KIND,
            &PropValue::U32(99)
        ));

        let (he, pk) = legacy_prefab_node_shape_from_props(&[
            (edit_field_id::HALF_EXTENT, PropValue::F32(0.4)),
            (
                edit_field_id::PRIMITIVE_KIND,
                PropValue::U32(primitive_kind::SPHERE),
            ),
        ]);
        assert!((he - 0.4).abs() < 1e-6);
        assert_eq!(pk, primitive_kind::SPHERE);

        let (he_default, pk_default) = legacy_prefab_node_shape_from_props(&[(
            edit_field_id::HALF_EXTENT,
            PropValue::F32(0.3),
        )]);
        assert!((he_default - 0.3).abs() < 1e-6);
        assert_eq!(pk_default, primitive_kind::BOX);

        let (proto_he, proto_grab) = legacy_spawn_prefab_half_extent_and_grabbable(&[
            PrefabSpawnProp {
                prop_key: edit_field_id::HALF_EXTENT,
                value: Some(alchemy_protocol::prefab_spawn_prop::Value::F32Val(0.35)),
            },
            PrefabSpawnProp {
                prop_key: edit_field_id::FLAGS,
                value: Some(alchemy_protocol::prefab_spawn_prop::Value::U32Val(
                    SCENE_FLAG_GRABBABLE | SCENE_FLAG_LOCKED,
                )),
            },
        ]);
        assert!((proto_he - 0.35).abs() < 1e-6);
        assert!(proto_grab);

        assert_eq!(
            legacy_primitive_create_defaults(primitive_kind::EMPTY),
            (0.0, 0, primitive_kind::EMPTY)
        );
        assert_eq!(
            legacy_primitive_create_defaults(primitive_kind::SPHERE),
            (
                DEFAULT_BOX_HALF_EXTENT,
                SCENE_FLAG_GRABBABLE,
                primitive_kind::SPHERE
            )
        );
    }
}
