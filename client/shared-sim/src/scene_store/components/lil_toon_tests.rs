//! Unit tests for `ComponentKind::LilToonMaterial`, `LILTOON_MATERIAL_COMPONENT_SPEC`,
//! `MaterialAssetView::LilToon`, wire encode/decode, boundary validation, and
//! `MeshRenderer.Material` resolution (s-1043).

use alchemy_protocol::edit_field_id;

use super::{
    category_path_children, component_specs_with_role, lookup_field_spec, ComponentCategory,
    ComponentKind, ComponentRole, ComponentSpec, FieldValueKind, LilToonCullMode,
    LilToonMaterialView, LilToonRenderMode, MatCapBlendMode, MaterialAssetView,
    LILTOON_LIGHT_MAX_LIMIT_CEILING, LILTOON_MAX_MATCAP_STRENGTH, LILTOON_MAX_NORMAL_SCALE,
    LILTOON_MAX_OUTLINE_WIDTH, LILTOON_MAX_RIM_POWER, LILTOON_MAX_RIM_STRENGTH,
    LILTOON_MAX_SPECULAR_STRENGTH, LILTOON_MAX_UV_ST, LILTOON_MIN_RIM_POWER,
    LILTOON_MIN_SHADOW_BLUR,
};
use crate::scene_store::{
    entity_material_asset_view, entity_renderer_view, lil_toon_material_view, material_asset_view,
    resolve_component_ref_by_role, CrdtOp, OpTimestamp, PropValue, SceneStore,
};

#[test]
fn lil_toon_spec_role_category_and_wire_roundtrip() {
    assert_eq!(ComponentKind::LilToonMaterial.as_u16(), 39);
    assert_eq!(
        ComponentKind::from_u16(39),
        Some(ComponentKind::LilToonMaterial)
    );
    assert_eq!(
        ComponentKind::LilToonMaterial.role(),
        ComponentRole::Material
    );

    let spec = ComponentSpec::lookup(ComponentKind::LilToonMaterial);
    assert_eq!(spec.title, "lilToon");
    assert_eq!(spec.category, ComponentCategory::Assets);
    assert_eq!(spec.category_path, &["Assets", "Materials"]);
    assert_eq!(spec.arena_summary_bit, None);
    assert_eq!(spec.fields.len(), 48);

    let mat_role_specs = component_specs_with_role(ComponentRole::Material);
    assert!(mat_role_specs
        .iter()
        .any(|s| s.kind == ComponentKind::LilToonMaterial));

    let materials_cat = category_path_children(&["Assets", "Materials"]);
    assert!(materials_cat.subcategories.is_empty());
    assert!(materials_cat
        .components
        .iter()
        .any(|s| s.kind == ComponentKind::LilToonMaterial && s.title == "lilToon"));

    // Every registered field round-trips its default through wire_encode -> decode_and_validate.
    for f in spec.fields {
        assert!(
            edit_field_id::is_in_component_band(39, f.field_id),
            "field {} ({}) outside band 3900..=3999",
            f.label,
            f.field_id
        );
        let default = f.default_prop();
        assert!(
            (f.validate)(&default),
            "default failed validate: {}",
            f.label
        );
        let Some(encoded) = f.encode(&default) else {
            panic!("default failed wire_encode: {}", f.label);
        };
        let Some(decoded) = f.decode_and_validate(&encoded) else {
            panic!("default failed decode_and_validate: {}", f.label);
        };
        assert_eq!(decoded, default, "roundtrip mismatch for {}", f.label);
    }

    // LILTOON_SHADER_REF accepts ComponentRole::Shader only.
    let Some(shader_ref_spec) = lookup_field_spec(edit_field_id::LILTOON_SHADER_REF) else {
        panic!("LILTOON_SHADER_REF spec missing");
    };
    assert_eq!(
        shader_ref_spec.kind,
        FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Shader),
        }
    );

    // All 7 texture slot refs accept ComponentRole::Texture only (s-1044 / s-1045 / s-1046).
    for tex_field in [
        edit_field_id::LILTOON_BASE_COLOR_TEX,
        edit_field_id::LILTOON_NORMAL_TEX,
        edit_field_id::LILTOON_SHADOW_MASK_TEX,
        edit_field_id::LILTOON_EMISSION_TEX,
        edit_field_id::LILTOON_ALPHA_MASK_TEX,
        edit_field_id::LILTOON_MATCAP_TEX,
        edit_field_id::LILTOON_OUTLINE_WIDTH_MASK_TEX,
    ] {
        let Some(tex_spec) = lookup_field_spec(tex_field) else {
            panic!("missing texture slot spec {tex_field}");
        };
        assert_eq!(
            tex_spec.kind,
            FieldValueKind::ComponentRef {
                accepts: Some(ComponentRole::Texture),
            }
        );
    }
}

#[test]
fn lil_toon_field_boundary_validation_rejects_out_of_range_and_non_finite() {
    let check_f32 = |field_id: u32, ok: &[f32], bad: &[f32]| {
        let Some(spec) = lookup_field_spec(field_id) else {
            panic!("missing spec for {field_id}");
        };
        for &v in ok {
            assert!(
                (spec.validate)(&PropValue::F32(v)),
                "expected valid {v} for {field_id}"
            );
        }
        for &v in bad {
            assert!(
                !(spec.validate)(&PropValue::F32(v)),
                "expected invalid {v} for {field_id}"
            );
        }
        assert!(!(spec.validate)(&PropValue::U32(0)));
    };

    check_f32(
        edit_field_id::LILTOON_SHADOW_STRENGTH,
        &[0.0, 0.5, 1.0],
        &[-0.01, 1.01, f32::NAN, f32::INFINITY],
    );
    check_f32(
        edit_field_id::LILTOON_SHADOW_BORDER,
        &[-1.0, 0.0, 1.0],
        &[-1.01, 1.01, f32::NAN, f32::NEG_INFINITY],
    );
    check_f32(
        edit_field_id::LILTOON_SHADOW_BLUR,
        &[LILTOON_MIN_SHADOW_BLUR, 0.5, 1.0],
        &[0.0, -0.1, 1.01, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_SHADOW_2ND_STRENGTH,
        &[0.0, 0.75, 1.0],
        &[-0.1, 1.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_SHADOW_2ND_BORDER,
        &[-1.0, -0.25, 1.0],
        &[-1.5, 1.5, f32::INFINITY],
    );
    check_f32(
        edit_field_id::LILTOON_SHADOW_2ND_BLUR,
        &[LILTOON_MIN_SHADOW_BLUR, 0.1, 1.0],
        &[0.0, 1.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_AS_UNLIT,
        &[0.0, 0.5, 1.0],
        &[-0.1, 1.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_AMBIENT_STRENGTH,
        &[0.0, 1.0],
        &[-0.1, 1.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_LIGHT_MIN_LIMIT,
        &[0.0, 0.05, 1.0],
        &[-0.1, 1.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_LIGHT_MAX_LIMIT,
        &[0.0, 1.0, LILTOON_LIGHT_MAX_LIMIT_CEILING],
        &[-0.1, LILTOON_LIGHT_MAX_LIMIT_CEILING + 0.1, f32::INFINITY],
    );
    check_f32(
        edit_field_id::LILTOON_SHADOW_MAIN_STRENGTH,
        &[0.0, 0.5, 1.0],
        &[-0.1, 1.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_NORMAL_SCALE,
        &[0.0, 1.0, LILTOON_MAX_NORMAL_SCALE],
        &[
            -0.1,
            LILTOON_MAX_NORMAL_SCALE + 0.01,
            f32::NAN,
            f32::INFINITY,
        ],
    );
    check_f32(
        edit_field_id::LILTOON_RIM_STRENGTH,
        &[0.0, 0.35, LILTOON_MAX_RIM_STRENGTH],
        &[-0.1, LILTOON_MAX_RIM_STRENGTH + 0.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_RIM_POWER,
        &[LILTOON_MIN_RIM_POWER, 4.0, LILTOON_MAX_RIM_POWER],
        &[0.0, 0.49, LILTOON_MAX_RIM_POWER + 0.1, f32::INFINITY],
    );
    check_f32(
        edit_field_id::LILTOON_RIM_BORDER,
        &[0.0, 0.5, 1.0],
        &[-0.01, 1.01, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_RIM_BLUR,
        &[LILTOON_MIN_SHADOW_BLUR, 0.5, 1.0],
        &[0.0, -0.1, 1.01, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_RIM_DIR_MASK,
        &[0.0, 0.5, 1.0],
        &[-0.1, 1.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_RIM_SHADE_STRENGTH,
        &[0.0, 0.5, 1.0],
        &[-0.1, 1.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_MATCAP_STRENGTH,
        &[0.0, 1.0, LILTOON_MAX_MATCAP_STRENGTH],
        &[-0.1, LILTOON_MAX_MATCAP_STRENGTH + 0.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_MATCAP_MASK_STRENGTH,
        &[0.0, 0.5, 1.0],
        &[-0.1, 1.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_SPECULAR_STRENGTH,
        &[0.0, 1.0, LILTOON_MAX_SPECULAR_STRENGTH],
        &[-0.1, LILTOON_MAX_SPECULAR_STRENGTH + 0.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_SPECULAR_BORDER,
        &[0.0, 0.5, 1.0],
        &[-0.1, 1.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_SPECULAR_BLUR,
        &[LILTOON_MIN_SHADOW_BLUR, 0.1, 1.0],
        &[0.0, -0.1, 1.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_SPECULAR_METALLIC,
        &[0.0, 0.5, 1.0],
        &[-0.1, 1.1, f32::NAN],
    );

    // MatCap blend mode accepts 0..=2 and rejects unknown u32 values fail-closed (s-1045).
    let Some(blend_spec) = lookup_field_spec(edit_field_id::LILTOON_MATCAP_BLEND_MODE) else {
        panic!("missing LILTOON_MATCAP_BLEND_MODE spec");
    };
    for v in [0u32, 1, 2] {
        assert!((blend_spec.validate)(&PropValue::U32(v)));
        assert!(MatCapBlendMode::from_u32(v).is_some());
    }
    assert!(!(blend_spec.validate)(&PropValue::U32(3)));
    assert!(!(blend_spec.validate)(&PropValue::U32(u32::MAX)));
    assert!(!(blend_spec.validate)(&PropValue::F32(0.0)));
    assert_eq!(MatCapBlendMode::from_u32(3), None);

    // Render mode & Cull mode accept 0..=2 and reject unknown u32 values fail-closed (s-1046).
    let Some(render_mode_spec) = lookup_field_spec(edit_field_id::LILTOON_RENDER_MODE) else {
        panic!("missing LILTOON_RENDER_MODE spec");
    };
    for v in [0u32, 1, 2] {
        assert!((render_mode_spec.validate)(&PropValue::U32(v)));
        assert!(LilToonRenderMode::from_u32(v).is_some());
    }
    assert!(!(render_mode_spec.validate)(&PropValue::U32(3)));
    assert!(!(render_mode_spec.validate)(&PropValue::U32(u32::MAX)));
    assert_eq!(LilToonRenderMode::from_u32(3), None);

    let Some(cull_mode_spec) = lookup_field_spec(edit_field_id::LILTOON_CULL_MODE) else {
        panic!("missing LILTOON_CULL_MODE spec");
    };
    for v in [0u32, 1, 2] {
        assert!((cull_mode_spec.validate)(&PropValue::U32(v)));
        assert!(LilToonCullMode::from_u32(v).is_some());
    }
    assert!(!(cull_mode_spec.validate)(&PropValue::U32(3)));
    assert!(!(cull_mode_spec.validate)(&PropValue::U32(u32::MAX)));
    assert_eq!(LilToonCullMode::from_u32(3), None);

    // Alpha cutoff & outline scalar bounds (s-1046).
    check_f32(
        edit_field_id::LILTOON_ALPHA_CUTOFF,
        &[0.0, 0.5, 1.0],
        &[-0.01, 1.01, f32::NAN, f32::INFINITY],
    );
    check_f32(
        edit_field_id::LILTOON_OUTLINE_WIDTH,
        &[0.0, 0.005, LILTOON_MAX_OUTLINE_WIDTH],
        &[-0.001, LILTOON_MAX_OUTLINE_WIDTH + 0.01, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_OUTLINE_DISTANCE_SCALE,
        &[0.0, 0.5, 1.0],
        &[-0.1, 1.1, f32::NAN],
    );
    check_f32(
        edit_field_id::LILTOON_OUTLINE_BASE_COLOR_MIX,
        &[0.0, 0.5, 1.0],
        &[-0.1, 1.1, f32::NAN],
    );

    // Main UV scale/offset validates finite bounds in [-LILTOON_MAX_UV_ST, LILTOON_MAX_UV_ST].
    let Some(uv_spec) = lookup_field_spec(edit_field_id::LILTOON_MAIN_UV_SCALE_OFFSET) else {
        panic!("missing LILTOON_MAIN_UV_SCALE_OFFSET spec");
    };
    assert!((uv_spec.validate)(&PropValue::F32x4([
        1.0,
        2.0,
        -LILTOON_MAX_UV_ST,
        LILTOON_MAX_UV_ST,
    ])));
    assert!(!(uv_spec.validate)(&PropValue::F32x4([
        LILTOON_MAX_UV_ST + 1.0,
        1.0,
        0.0,
        0.0,
    ])));
    assert!(!(uv_spec.validate)(&PropValue::F32x4([
        1.0,
        f32::NAN,
        0.0,
        0.0,
    ])));

    // ColorRgba fields reject <0, >1, and non-finite.
    for cid in [
        edit_field_id::LILTOON_BASE_COLOR,
        edit_field_id::LILTOON_SHADOW_COLOR,
        edit_field_id::LILTOON_SHADOW_2ND_COLOR,
        edit_field_id::LILTOON_RIM_COLOR,
        edit_field_id::LILTOON_MATCAP_COLOR,
        edit_field_id::LILTOON_SPECULAR_COLOR,
        edit_field_id::LILTOON_OUTLINE_COLOR,
    ] {
        let Some(spec) = lookup_field_spec(cid) else {
            panic!("missing color spec {cid}");
        };
        assert!((spec.validate)(&PropValue::F32x4([0.0, 0.5, 1.0, 1.0])));
        assert!(!(spec.validate)(&PropValue::F32x4([-0.1, 0.5, 1.0, 1.0])));
        assert!(!(spec.validate)(&PropValue::F32x4([0.0, 1.1, 1.0, 1.0])));
        assert!(!(spec.validate)(&PropValue::F32x4([
            f32::NAN,
            0.0,
            0.0,
            1.0
        ])));
    }

    // Emissive allows HDR (>= 0.0) and rejects negative / NaN.
    let Some(em_spec) = lookup_field_spec(edit_field_id::LILTOON_EMISSIVE_RGBA) else {
        panic!("missing emissive spec");
    };
    assert!((em_spec.validate)(&PropValue::F32x4([0.0, 5.0, 12.0, 2.0])));
    assert!(!(em_spec.validate)(&PropValue::F32x4([
        -0.1, 0.0, 0.0, 0.0
    ])));
    assert!(!(em_spec.validate)(&PropValue::F32x4([
        f32::INFINITY,
        0.0,
        0.0,
        0.0
    ])));
}

#[test]
fn lil_toon_material_asset_view_and_mesh_renderer_resolution() {
    let mut store = SceneStore::new();
    let ts1 = OpTimestamp::new(1, 1);

    // Entity 1: draw target with BoxMesh + MeshRenderer -> LilToonMaterial(3901) on Entity 2
    for node in [1, 2] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                node,
                parent: None,
                ts: ts1,
            })
            .is_success());
    }
    for (owner, component_id, kind) in [
        (1, 100, ComponentKind::BoxMesh),
        (1, 101, ComponentKind::MeshRenderer),
        (2, 3901, ComponentKind::LilToonMaterial),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner,
                component_id,
                kind,
                ts: ts1,
            })
            .is_success());
    }
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 101,
            prop_key: edit_field_id::MESH_RENDERER_MESH,
            value: PropValue::ComponentRef(100),
            ts: ts1,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 101,
            prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
            value: PropValue::ComponentRef(3901),
            ts: ts1,
        })
        .is_success());

    // Role resolution accepts LilToonMaterial as ComponentRole::Material.
    assert_eq!(
        resolve_component_ref_by_role(&store, Some(ComponentRole::Material), 3901),
        Some(3901)
    );
    assert_eq!(
        lil_toon_material_view(&store, 3901),
        Some(LilToonMaterialView::default())
    );
    assert_eq!(
        material_asset_view(&store, 3901),
        Some(MaterialAssetView::LilToon(LilToonMaterialView::default()))
    );
    assert_eq!(
        entity_material_asset_view(&store, 2),
        Some(MaterialAssetView::LilToon(LilToonMaterialView::default()))
    );

    // MeshRenderer resolves cross-entity LilToonMaterial via entity_renderer_view.
    let Some(resolved) = entity_renderer_view(&store, 1) else {
        panic!("expected ResolvedRendererView with LilToonMaterial");
    };
    assert_eq!(resolved.material_id, 3901);
    assert_eq!(
        resolved.material,
        MaterialAssetView::LilToon(LilToonMaterialView::default())
    );

    // Edit 2nd shadow + as_unlit + emissive and verify projection updates.
    let ts2 = OpTimestamp::new(2, 1);
    for (prop_key, value) in [
        (
            edit_field_id::LILTOON_SHADOW_2ND_STRENGTH,
            PropValue::F32(0.8),
        ),
        (edit_field_id::LILTOON_AS_UNLIT, PropValue::F32(0.25)),
        (
            edit_field_id::LILTOON_EMISSIVE_RGBA,
            PropValue::F32x4([0.5, 0.2, 1.0, 2.0]),
        ),
    ] {
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: 3901,
                prop_key,
                value,
                ts: ts2,
            })
            .is_success());
    }

    let Some(MaterialAssetView::LilToon(updated)) = material_asset_view(&store, 3901) else {
        panic!("expected MaterialAssetView::LilToon");
    };
    assert!((updated.shadow_2nd_strength - 0.8).abs() < 1e-6);
    assert!((updated.as_unlit - 0.25).abs() < 1e-6);
    assert_eq!(updated.emissive_rgba, [0.5, 0.2, 1.0, 2.0]);

    // Disabling LilToonMaterial fails closed to None on both material_asset_view and entity_renderer_view.
    let ts3 = OpTimestamp::new(3, 1);
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            component_id: 3901,
            enabled: false,
            ts: ts3,
        })
        .is_success());
    assert_eq!(material_asset_view(&store, 3901), None);
    assert_eq!(entity_renderer_view(&store, 1), None);
}
