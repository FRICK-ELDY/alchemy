//! Unit tests for `ComponentRole::Shader`, `ComponentKind::ShaderRoot`, `ShaderAssetView`,
//! `MATERIAL_SHADER_REF`, and `shader_asset_view` projection (s-1041).

use alchemy_protocol::{edit_field_id, shader_mode};

use super::{
    category_path_children, component_specs_with_role, lookup_field_spec, ComponentCategory,
    ComponentKind, ComponentRole, ComponentSpec, FieldValueKind, ShaderAssetView, ShaderMode,
    SHADER_ROOT_SCHEMA_VERSION_V1,
};
use crate::scene_store::{
    entity_shader_asset_view, resolve_component_ref_by_role, shader_asset_view, CrdtOp,
    OpTimestamp, PropValue, SceneStore,
};

#[test]
fn shader_root_spec_role_category_and_field_validation() {
    assert_eq!(ComponentRole::Shader as u8, 11);
    assert!(!ComponentRole::Shader.is_spatial_authoring());
    assert_eq!(ComponentKind::ShaderRoot.as_u16(), 36);
    assert_eq!(ComponentKind::from_u16(36), Some(ComponentKind::ShaderRoot));
    assert_eq!(ComponentKind::ShaderRoot.role(), ComponentRole::Shader);

    let spec = ComponentSpec::lookup(ComponentKind::ShaderRoot);
    assert_eq!(spec.title, "ShaderRoot");
    assert_eq!(spec.category, ComponentCategory::Assets);
    assert_eq!(spec.category_path, &["Assets", "Shaders"]);
    assert_eq!(spec.arena_summary_bit, None);
    assert_eq!(spec.fields.len(), 3);

    let role_specs = component_specs_with_role(ComponentRole::Shader);
    assert_eq!(role_specs.len(), 2);
    assert_eq!(role_specs[0].kind, ComponentKind::ShaderRoot);
    assert_eq!(role_specs[1].kind, ComponentKind::ShaderNode);

    let shaders_cat = category_path_children(&["Assets", "Shaders"]);
    assert!(shaders_cat.subcategories.is_empty());
    assert_eq!(shaders_cat.components.len(), 2);
    assert_eq!(shaders_cat.components[0].kind, ComponentKind::ShaderNode);
    assert_eq!(shaders_cat.components[1].kind, ComponentKind::ShaderRoot);

    // MATERIAL_SHADER_REF accepts ComponentRole::Shader only.
    let Some(shader_ref_spec) = lookup_field_spec(edit_field_id::MATERIAL_SHADER_REF) else {
        panic!("MATERIAL_SHADER_REF spec missing");
    };
    assert_eq!(shader_ref_spec.label, "Shader Ref");
    assert_eq!(
        shader_ref_spec.kind,
        FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Shader),
        }
    );
    assert_eq!(
        (shader_ref_spec.default_value)(),
        PropValue::ComponentRef(0)
    );

    // Mode validation: 0..=2 valid, 3+ rejected fail-closed.
    let Some(mode_spec) = lookup_field_spec(edit_field_id::SHADER_ROOT_MODE) else {
        panic!("SHADER_ROOT_MODE spec missing");
    };
    for valid in [
        shader_mode::PBS,
        shader_mode::LIL_TOON,
        shader_mode::DUAL_AST,
    ] {
        assert!((mode_spec.validate)(&PropValue::U32(valid)));
    }
    assert!(!(mode_spec.validate)(&PropValue::U32(3)));
    assert!(!(mode_spec.validate)(&PropValue::Bool(false)));

    // SchemaVersion validation: only v1 valid.
    let Some(ver_spec) = lookup_field_spec(edit_field_id::SHADER_ROOT_SCHEMA_VERSION) else {
        panic!("SHADER_ROOT_SCHEMA_VERSION spec missing");
    };
    assert!((ver_spec.validate)(&PropValue::U32(
        SHADER_ROOT_SCHEMA_VERSION_V1
    )));
    assert!(!(ver_spec.validate)(&PropValue::U32(0)));
    assert!(!(ver_spec.validate)(&PropValue::U32(2)));
    assert!(!(ver_spec.validate)(&PropValue::Bool(true)));
}

#[test]
fn shader_asset_view_projection_and_fail_closed_guards() {
    let mut store = SceneStore::new();
    let ts1 = OpTimestamp::new(1, 1);
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 10,
            parent: None,
            ts: ts1,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 10,
            component_id: 3601,
            kind: ComponentKind::ShaderRoot,
            ts: ts1,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 10,
            component_id: 3602,
            kind: ComponentKind::Material,
            ts: ts1,
        })
        .is_success());

    // Defaults when properties unset: Pbs, unpacked=false, schema_version=1.
    assert_eq!(
        shader_asset_view(&store, 3601),
        Some(ShaderAssetView {
            mode: ShaderMode::Pbs,
            unpacked: false,
            schema_version: SHADER_ROOT_SCHEMA_VERSION_V1,
        })
    );
    assert_eq!(
        entity_shader_asset_view(&store, 10),
        Some(ShaderAssetView {
            mode: ShaderMode::Pbs,
            unpacked: false,
            schema_version: SHADER_ROOT_SCHEMA_VERSION_V1,
        })
    );

    // Role-based ComponentRef accepts ShaderRoot and rejects Material.
    assert_eq!(
        resolve_component_ref_by_role(&store, Some(ComponentRole::Shader), 3601),
        Some(3601)
    );
    assert_eq!(
        resolve_component_ref_by_role(&store, Some(ComponentRole::Shader), 3602),
        None
    );
    assert_eq!(shader_asset_view(&store, 3602), None);
    assert_eq!(shader_asset_view(&store, 0), None);

    // Update Mode to LilToon and Unpacked to true.
    let ts2 = OpTimestamp::new(2, 1);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 3601,
            prop_key: edit_field_id::SHADER_ROOT_MODE,
            value: PropValue::U32(shader_mode::LIL_TOON),
            ts: ts2,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 3601,
            prop_key: edit_field_id::SHADER_ROOT_UNPACKED,
            value: PropValue::Bool(true),
            ts: ts2,
        })
        .is_success());
    assert_eq!(
        shader_asset_view(&store, 3601),
        Some(ShaderAssetView {
            mode: ShaderMode::LilToon,
            unpacked: true,
            schema_version: SHADER_ROOT_SCHEMA_VERSION_V1,
        })
    );

    // Disabling ShaderRoot fails closed to None.
    let ts3 = OpTimestamp::new(3, 1);
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            component_id: 3601,
            enabled: false,
            ts: ts3,
        })
        .is_success());
    assert_eq!(shader_asset_view(&store, 3601), None);
    assert_eq!(entity_shader_asset_view(&store, 10), None);

    // Re-enable, then corrupt schema_version -> fails closed.
    let ts4 = OpTimestamp::new(4, 1);
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            component_id: 3601,
            enabled: true,
            ts: ts4,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 3601,
            prop_key: edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
            value: PropValue::U32(99),
            ts: ts4,
        })
        .is_success());
    assert_eq!(shader_asset_view(&store, 3601), None);
}
