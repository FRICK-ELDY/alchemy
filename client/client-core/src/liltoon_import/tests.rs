use alchemy_shared_sim::{
    LilToonCullMode, LilToonRenderMode, MatCapBlendMode, LILTOON_MATERIAL_FIELD_SPECS,
    LILTOON_MAX_OUTLINE_WIDTH, LILTOON_MIN_RIM_POWER, LILTOON_MIN_SHADOW_BLUR,
};

use super::*;
use crate::material::{
    MATCAP_BLEND_MULTIPLY, MATCAP_BLEND_SCREEN, MAX_EMISSIVE, TOON_RENDER_MODE_CUTOUT,
    TOON_RENDER_MODE_OPAQUE, TOON_RENDER_MODE_TRANSPARENT,
};

fn approx_eq(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

fn assert_all_field_entries_valid(res: &LilToonImportResult) {
    assert!(
        res.material.is_valid(),
        "material view must satisfy is_valid()"
    );
    let uniform = res.to_toon_uniform();
    assert_eq!(
        uniform,
        uniform.sanitized(),
        "to_toon_uniform must be idempotent under sanitized()"
    );
    for (fid, val) in res.to_field_entries() {
        let Some(spec) = LILTOON_MATERIAL_FIELD_SPECS
            .iter()
            .find(|s| s.field_id == fid)
        else {
            panic!("exported unknown LilToonMaterial field_id {fid}");
        };
        assert!(
            (spec.validate)(&val),
            "exported value {val:?} failed shared-sim validator for field_id {fid} ({})",
            spec.label
        );
    }
}

#[test]
fn unity_liltoon_avatar_opaque_full_preset_matches_contract() {
    let mut props = LilToonPropertyMap::new();
    props.insert(
        "_Color".into(),
        LilToonImportValue::Vec4([0.95, 0.9, 0.85, 1.0]),
    );
    props.insert(
        "_MainTex".into(),
        LilToonImportValue::Text("avatar_body_albedo.png".into()),
    );
    props.insert(
        "_MainTex_ST".into(),
        LilToonImportValue::Vec4([2.0, 2.0, 0.25, -0.5]),
    );
    props.insert("_UseBumpMap".into(), LilToonImportValue::Bool(true));
    props.insert(
        "_BumpMap".into(),
        LilToonImportValue::Text("avatar_body_normal.png".into()),
    );
    props.insert("_BumpScale".into(), LilToonImportValue::Float(1.25));
    props.insert("_UseShadow".into(), LilToonImportValue::Bool(true));
    props.insert(
        "_ShadowColor".into(),
        LilToonImportValue::Vec4([0.7, 0.55, 0.6, 1.0]),
    );
    props.insert("_ShadowBorder".into(), LilToonImportValue::Float(0.5));
    props.insert("_ShadowBlur".into(), LilToonImportValue::Float(0.12));
    props.insert("_ShadowStrength".into(), LilToonImportValue::Float(0.85));
    props.insert(
        "_ShadowStrengthMask".into(),
        LilToonImportValue::Text("shadow_mask.png".into()),
    );
    props.insert(
        "_Shadow2ndColor".into(),
        LilToonImportValue::Vec4([0.4, 0.3, 0.45, 0.6]),
    );
    props.insert("_Shadow2ndBorder".into(), LilToonImportValue::Float(0.25));
    props.insert("_Shadow2ndBlur".into(), LilToonImportValue::Float(0.15));
    props.insert("_AsUnlit".into(), LilToonImportValue::Float(0.1));
    props.insert("_UseRim".into(), LilToonImportValue::Bool(true));
    props.insert(
        "_RimColor".into(),
        LilToonImportValue::Vec4([0.9, 0.95, 1.0, 0.8]),
    );
    props.insert("_RimFresnelPower".into(), LilToonImportValue::Float(6.0));
    props.insert("_RimBorder".into(), LilToonImportValue::Float(0.35));
    props.insert("_RimBlur".into(), LilToonImportValue::Float(0.2));
    props.insert("_UseMatCap".into(), LilToonImportValue::Bool(true));
    props.insert(
        "_MatCapTex".into(),
        LilToonImportValue::Text("hair_matcap.png".into()),
    );
    props.insert(
        "_MatCapColor".into(),
        LilToonImportValue::Vec4([1.0, 0.9, 0.8, 1.0]),
    );
    props.insert("_MatCapBlend".into(), LilToonImportValue::Float(0.75));
    props.insert("_MatCapBlendMode".into(), LilToonImportValue::Int(2)); // Screen
    props.insert("_UseEmission".into(), LilToonImportValue::Bool(true));
    props.insert(
        "_EmissionColor".into(),
        LilToonImportValue::Vec4([1.5, 0.4, 0.2, 2.0]),
    );
    props.insert(
        "_EmissionMap".into(),
        LilToonImportValue::Text("eye_emission.png".into()),
    );
    props.insert("_UseOutline".into(), LilToonImportValue::Bool(true));
    props.insert(
        "_OutlineColor".into(),
        LilToonImportValue::Vec4([0.12, 0.08, 0.1, 1.0]),
    );
    props.insert("_OutlineWidth".into(), LilToonImportValue::Float(0.8)); // 0.008 m
    props.insert(
        "_OutlineWidthMask".into(),
        LilToonImportValue::Text("outline_mask.png".into()),
    );
    props.insert("_OutlineFixWidth".into(), LilToonImportValue::Float(0.5));
    props.insert("_Cull".into(), LilToonImportValue::Int(2)); // Unity Back -> Alchemy Back
    props.insert("_TransparentMode".into(), LilToonImportValue::Int(0)); // Opaque

    let res = map_liltoon_properties(&props, &ImportBudget::default());
    assert_all_field_entries_valid(&res);
    assert!(res.diagnostics.warnings.is_empty());
    assert!(res.diagnostics.clamps.is_empty());

    let m = res.material;
    assert_eq!(m.base_color, [0.95, 0.9, 0.85, 1.0]);
    assert_eq!(m.main_uv_scale_offset, [2.0, 2.0, 0.25, -0.5]);
    assert!(approx_eq(m.normal_scale, 1.25));
    assert!(approx_eq(m.shadow_border, 0.0)); // 0.5 * 2 - 1
    assert!(approx_eq(m.shadow_blur, 0.12));
    assert!(approx_eq(m.shadow_strength, 0.85));
    assert!(approx_eq(m.shadow_2nd_strength, 0.6));
    assert!(approx_eq(m.shadow_2nd_border, -0.5)); // 0.25 * 2 - 1
    assert!(approx_eq(m.as_unlit, 0.1));
    assert!(approx_eq(m.rim_strength, 0.8));
    assert!(approx_eq(m.rim_power, 6.0));
    assert!(approx_eq(m.rim_border, 0.35));
    assert!(approx_eq(m.rim_blur, 0.2));
    assert_eq!(m.matcap_blend_mode, MatCapBlendMode::Screen);
    assert!(approx_eq(m.matcap_strength, 0.75));
    assert_eq!(m.emissive_rgba, [1.5, 0.4, 0.2, 2.0]);
    assert!(approx_eq(
        m.outline_width,
        0.8 * UNITY_LILTOON_OUTLINE_WIDTH_TO_METERS
    ));
    assert!(approx_eq(m.outline_distance_scale, 0.5));
    assert_eq!(m.cull_mode, LilToonCullMode::Back);
    assert_eq!(m.render_mode, LilToonRenderMode::Opaque);

    assert_eq!(
        res.textures.base_color,
        Some(TextureImportRef::Name("avatar_body_albedo.png".into()))
    );
    assert_eq!(
        res.textures.normal,
        Some(TextureImportRef::Name("avatar_body_normal.png".into()))
    );
    assert_eq!(
        res.textures.shadow_mask,
        Some(TextureImportRef::Name("shadow_mask.png".into()))
    );
    assert_eq!(
        res.textures.matcap,
        Some(TextureImportRef::Name("hair_matcap.png".into()))
    );
    assert_eq!(
        res.textures.emission,
        Some(TextureImportRef::Name("eye_emission.png".into()))
    );
    assert_eq!(
        res.textures.outline_width_mask,
        Some(TextureImportRef::Name("outline_mask.png".into()))
    );

    let uniform = res.to_toon_uniform();
    assert_eq!(uniform.matcap_color[3], MATCAP_BLEND_SCREEN);
    assert_eq!(uniform.alpha_outline_params[1], TOON_RENDER_MODE_OPAQUE);
}

#[test]
fn unity_liltoon_cutout_and_transparent_presets_and_cull_mapping() -> Result<(), LilToonImportError>
{
    let cutout_json = r#"{
        "name": "AvatarHairCutout",
        "properties": {
            "_TransparentMode": 1,
            "_Cutoff": 0.45,
            "_Cull": 0,
            "_AlphaMask": "hair_alpha.png",
            "_AlphaMaskMode": 1,
            "_UseMatCap": 1,
            "_MatCapBlendMode": 3,
            "_MatCapTex": "hair_spec_matcap.png"
        }
    }"#;
    let cutout = map_liltoon_json(cutout_json, &ImportBudget::default())?;
    assert_all_field_entries_valid(&cutout);
    assert_eq!(cutout.material_name.as_deref(), Some("AvatarHairCutout"));
    assert_eq!(cutout.material.render_mode, LilToonRenderMode::Cutout);
    assert_eq!(cutout.material.cull_mode, LilToonCullMode::Off);
    assert!(approx_eq(cutout.material.alpha_cutoff, 0.45));
    assert_eq!(cutout.material.matcap_blend_mode, MatCapBlendMode::Multiply);
    assert_eq!(
        cutout.textures.alpha_mask,
        Some(TextureImportRef::Name("hair_alpha.png".into()))
    );
    assert_eq!(
        cutout.to_toon_uniform().alpha_outline_params[1],
        TOON_RENDER_MODE_CUTOUT
    );
    assert_eq!(
        cutout.to_toon_uniform().matcap_color[3],
        MATCAP_BLEND_MULTIPLY
    );

    let trans_json = r#"{
        "_ShaderName": "lilToonTransparentOutline",
        "_Cull": 1,
        "_Color": [1.0, 1.0, 1.0, 0.4]
    }"#;
    let trans = map_liltoon_json(trans_json, &ImportBudget::default())?;
    assert_all_field_entries_valid(&trans);
    assert_eq!(trans.material.render_mode, LilToonRenderMode::Transparent);
    assert_eq!(trans.material.cull_mode, LilToonCullMode::Front);
    assert!(approx_eq(trans.material.base_color[3], 0.4));
    assert!(trans.material.outline_width > 0.0);
    assert_eq!(
        trans.to_toon_uniform().alpha_outline_params[1],
        TOON_RENDER_MODE_TRANSPARENT
    );
    Ok(())
}

#[test]
fn unity_liltoon_toggles_disable_features_deterministically() {
    let mut props = LilToonPropertyMap::new();
    props.insert("_UseShadow".into(), LilToonImportValue::Int(0));
    props.insert("_ShadowStrength".into(), LilToonImportValue::Float(1.0));
    props.insert(
        "_Shadow2ndColor".into(),
        LilToonImportValue::Vec4([0.3, 0.3, 0.3, 0.9]),
    );
    props.insert("_UseRim".into(), LilToonImportValue::Int(0));
    props.insert("_RimStrength".into(), LilToonImportValue::Float(2.0));
    props.insert("_UseMatCap".into(), LilToonImportValue::Int(0));
    props.insert("_MatCapBlend".into(), LilToonImportValue::Float(1.5));
    props.insert(
        "_MatCapTex".into(),
        LilToonImportValue::Text("mc.png".into()),
    );
    props.insert("_UseEmission".into(), LilToonImportValue::Int(0));
    props.insert(
        "_EmissionColor".into(),
        LilToonImportValue::Vec4([4.0, 4.0, 4.0, 1.0]),
    );
    props.insert(
        "_EmissionMap".into(),
        LilToonImportValue::Text("em.png".into()),
    );
    props.insert("_UseOutline".into(), LilToonImportValue::Int(0));
    props.insert("_OutlineWidth".into(), LilToonImportValue::Float(5.0));
    props.insert("_UseBumpMap".into(), LilToonImportValue::Int(0));
    props.insert("_BumpMap".into(), LilToonImportValue::Text("n.png".into()));

    let res = map_liltoon_properties(&props, &ImportBudget::default());
    assert_all_field_entries_valid(&res);
    assert_eq!(res.material.shadow_strength, 0.0);
    assert_eq!(res.material.shadow_2nd_strength, 0.0);
    assert_eq!(res.material.rim_strength, 0.0);
    assert_eq!(res.material.matcap_strength, 0.0);
    assert_eq!(res.material.emissive_rgba, [0.0, 0.0, 0.0, 0.0]);
    assert_eq!(res.material.outline_width, 0.0);
    assert_eq!(res.material.normal_scale, 0.0);
    assert_eq!(res.textures.matcap, None);
    assert_eq!(res.textures.emission, None);
    assert_eq!(res.textures.normal, None);
}

#[test]
fn vrm_1_0_mtoon_fixture_maps_to_liltoon_contract() -> Result<(), LilToonImportError> {
    let mtoon_json = r#"{
        "name": "VrmFaceMToon",
        "pbrMetallicRoughness": {
            "baseColorFactor": [1.0, 0.92, 0.88, 1.0],
            "baseColorTexture": { "index": 0 }
        },
        "normalTexture": { "index": 1, "scale": 0.8 },
        "emissiveFactor": [0.2, 0.1, 0.05],
        "emissiveTexture": { "index": 2 },
        "alphaMode": "MASK",
        "alphaCutoff": 0.35,
        "doubleSided": true,
        "extensions": {
            "KHR_materials_emissive_strength": { "emissiveStrength": 3.0 },
            "VRMC_materials_mtoon": {
                "specVersion": "1.0",
                "shadeColorFactor": [0.85, 0.65, 0.62],
                "shadingShiftFactor": -0.2,
                "shadingToonyFactor": 0.85,
                "giEqualizationFactor": 0.7,
                "matcapFactor": [1.0, 0.95, 0.9],
                "matcapTexture": { "index": 3 },
                "parametricRimColorFactor": [0.5, 0.6, 0.9],
                "parametricRimFresnelPowerFactor": 4.5,
                "parametricRimLiftFactor": 0.15,
                "rimLightingMixFactor": 0.4,
                "outlineWidthMode": "worldCoordinates",
                "outlineWidthFactor": 0.004,
                "outlineWidthMultiplyTexture": { "index": 4 },
                "outlineColorFactor": [0.15, 0.1, 0.12],
                "outlineLightingMixFactor": 0.6
            }
        }
    }"#;

    let res = map_vrm_mtoon_json(mtoon_json, &ImportBudget::default())?;
    assert_all_field_entries_valid(&res);
    assert_eq!(res.source_kind, ImportSourceKind::VrmMToon10);
    assert_eq!(res.material_name.as_deref(), Some("VrmFaceMToon"));
    assert!(res.diagnostics.warnings.is_empty());

    let m = res.material;
    assert_eq!(m.base_color, [1.0, 0.92, 0.88, 1.0]);
    assert!(approx_eq(m.normal_scale, 0.8));
    assert_eq!(m.emissive_rgba, [0.2, 0.1, 0.05, 3.0]);
    assert_eq!(m.render_mode, LilToonRenderMode::Cutout);
    assert!(approx_eq(m.alpha_cutoff, 0.35));
    assert_eq!(m.cull_mode, LilToonCullMode::Off);
    assert_eq!(m.shadow_color, [0.85, 0.65, 0.62, 1.0]);
    assert!(approx_eq(m.shadow_border, 0.2)); // -(-0.2)
    assert!(approx_eq(m.shadow_blur, 0.15)); // 1.0 - 0.85
    assert!(approx_eq(m.ambient_strength, 0.7));
    assert_eq!(m.matcap_blend_mode, MatCapBlendMode::Add);
    assert!(approx_eq(m.matcap_strength, 1.0));
    assert!(approx_eq(m.rim_strength, 1.0));
    assert!(approx_eq(m.rim_power, 4.5));
    assert!(approx_eq(m.rim_border, 0.15));
    assert!(approx_eq(m.rim_shade_strength, 0.4));
    assert!(approx_eq(m.outline_width, 0.004));
    assert!(approx_eq(m.outline_distance_scale, 0.0));
    assert!(approx_eq(m.outline_base_color_mix, 0.6));

    assert_eq!(
        res.textures.base_color,
        Some(TextureImportRef::GltfTextureIndex(0))
    );
    assert_eq!(
        res.textures.normal,
        Some(TextureImportRef::GltfTextureIndex(1))
    );
    assert_eq!(
        res.textures.emission,
        Some(TextureImportRef::GltfTextureIndex(2))
    );
    assert_eq!(
        res.textures.matcap,
        Some(TextureImportRef::GltfTextureIndex(3))
    );
    assert_eq!(
        res.textures.outline_width_mask,
        Some(TextureImportRef::GltfTextureIndex(4))
    );
    Ok(())
}

#[test]
fn adversarial_non_finite_negative_unknown_and_missing_textures_fail_closed() {
    let mut props = LilToonPropertyMap::new();
    props.insert(
        "_Color".into(),
        LilToonImportValue::Vec4([f32::NAN, f32::INFINITY, -2.0, f32::NEG_INFINITY]),
    );
    props.insert("_MainTex".into(), LilToonImportValue::Null);
    props.insert("_BumpMap".into(), LilToonImportValue::Text("   ".into()));
    props.insert("_ShadowBlur".into(), LilToonImportValue::Float(0.0));
    props.insert("_ShadowBorder".into(), LilToonImportValue::Float(f32::NAN));
    props.insert("_LightMinLimit".into(), LilToonImportValue::Float(0.8));
    props.insert("_LightMaxLimit".into(), LilToonImportValue::Float(0.2));
    props.insert("_UseRim".into(), LilToonImportValue::Bool(true));
    props.insert("_RimFresnelPower".into(), LilToonImportValue::Float(-5.0));
    props.insert("_UseEmission".into(), LilToonImportValue::Bool(true));
    props.insert(
        "_EmissionColor".into(),
        LilToonImportValue::Vec4([99999.0, -3.0, f32::INFINITY, 1.0]),
    );
    props.insert("_UseOutline".into(), LilToonImportValue::Bool(true));
    props.insert("_OutlineWidth".into(), LilToonImportValue::Float(-10.0));
    props.insert("_Cull".into(), LilToonImportValue::Int(99));
    props.insert("_MatCapBlendMode".into(), LilToonImportValue::Int(77));
    props.insert("_TransparentMode".into(), LilToonImportValue::Int(42));
    props.insert("_UseFur".into(), LilToonImportValue::Bool(true));
    props.insert(
        "_AudioLinkMask".into(),
        LilToonImportValue::Text("al.png".into()),
    );
    props.insert(
        "_CompletelyUnknownProp".into(),
        LilToonImportValue::Float(1.0),
    );

    let res = map_liltoon_properties(&props, &ImportBudget::default());
    assert_all_field_entries_valid(&res);

    assert_eq!(res.textures.base_color, None);
    assert_eq!(res.textures.normal, None);
    assert!(approx_eq(res.material.shadow_blur, LILTOON_MIN_SHADOW_BLUR));
    assert!(approx_eq(res.material.rim_power, LILTOON_MIN_RIM_POWER));
    assert!(approx_eq(res.material.outline_width, 0.0));
    assert!(res.material.light_max_limit >= res.material.light_min_limit);
    assert!(approx_eq(res.material.emissive_rgba[0], MAX_EMISSIVE));
    assert!(approx_eq(res.material.emissive_rgba[1], 0.0));
    assert_eq!(res.material.cull_mode, LilToonCullMode::Back);
    assert_eq!(res.material.matcap_blend_mode, MatCapBlendMode::Add);
    assert_eq!(res.material.render_mode, LilToonRenderMode::Opaque);

    assert!(!res.diagnostics.clamps.is_empty());
    assert!(res
        .diagnostics
        .unsupported_keys
        .iter()
        .any(|k| k == "_UseFur"));
    assert!(res
        .diagnostics
        .unsupported_keys
        .iter()
        .any(|k| k == "_AudioLinkMask"));
    assert!(res
        .diagnostics
        .unsupported_keys
        .iter()
        .any(|k| k == "_CompletelyUnknownProp"));
    assert!(res
        .diagnostics
        .warnings
        .iter()
        .any(|w| w.kind == ImportWarningKind::MissingTexture));
    assert!(res
        .diagnostics
        .warnings
        .iter()
        .any(|w| w.kind == ImportWarningKind::UnknownEnumValue));
}

#[test]
fn oversized_json_deep_nesting_and_huge_outline_enforced_by_budget() {
    let tiny = ImportBudget {
        max_json_bytes: 32,
        max_json_depth: 4,
        max_properties: 8,
        max_materials: 2,
        max_diagnostics: 2,
    };

    let big = format!("{{\"_Color\":\"{}\"}}", "a".repeat(64));
    assert!(matches!(
        map_liltoon_json(&big, &tiny),
        Err(LilToonImportError::InputTooLarge { .. })
    ));

    let deep = "{\"a\":{\"b\":{\"c\":{\"d\":{\"e\":1}}}}}";
    assert!(matches!(
        map_liltoon_json(
            deep,
            &ImportBudget {
                max_json_bytes: 1024,
                ..tiny
            }
        ),
        Err(LilToonImportError::NestingTooDeep { .. })
    ));

    let many_mats = r#"{"materials":[{},{},{}]}"#;
    assert!(matches!(
        extract_materials_from_gltf_json(
            many_mats,
            &ImportBudget {
                max_json_bytes: 1024,
                ..tiny
            }
        ),
        Err(LilToonImportError::TooManyMaterials {
            count: 3,
            max_materials: 2
        })
    ));

    let mut huge_outline = LilToonPropertyMap::new();
    huge_outline.insert("_UseOutline".into(), LilToonImportValue::Bool(true));
    huge_outline.insert("_OutlineWidth".into(), LilToonImportValue::Float(500.0));
    let res = map_liltoon_properties(&huge_outline, &ImportBudget::default());
    assert_all_field_entries_valid(&res);
    assert!(approx_eq(
        res.material.outline_width,
        LILTOON_MAX_OUTLINE_WIDTH
    ));
}

#[test]
fn gltf_document_extracts_mtoon_liltoon_extras_and_pbr_fallback() -> Result<(), LilToonImportError>
{
    let doc = r#"{
        "asset": { "version": "2.0" },
        "materials": [
            {
                "name": "MToonMat",
                "extensions": {
                    "VRMC_materials_mtoon": {
                        "specVersion": "1.0",
                        "shadeColorFactor": [0.5, 0.5, 0.7]
                    }
                }
            },
            {
                "name": "LilExtrasMat",
                "extras": {
                    "lilToon": {
                        "_Color": [0.8, 0.7, 0.6, 1.0],
                        "_TransparentMode": 1,
                        "_Cutoff": 0.6
                    }
                }
            },
            {
                "name": "PlainPbr",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [0.2, 0.4, 0.6, 1.0],
                    "baseColorTexture": { "index": 0 }
                },
                "extensions": { "KHR_materials_unlit": {} }
            }
        ]
    }"#;

    let mats = extract_materials_from_gltf_json(doc, &ImportBudget::default())?;
    assert_eq!(mats.len(), 3);
    assert_eq!(mats[0].source_kind, ImportSourceKind::VrmMToon10);
    assert_eq!(mats[1].source_kind, ImportSourceKind::UnityLilToon);
    assert_eq!(mats[1].material.render_mode, LilToonRenderMode::Cutout);
    assert_eq!(mats[2].source_kind, ImportSourceKind::GltfPbrFallback);
    assert!(approx_eq(mats[2].material.as_unlit, 1.0));
    assert_eq!(mats[2].material.shadow_strength, 0.0);
    for m in &mats {
        assert_all_field_entries_valid(m);
    }
    Ok(())
}

#[test]
fn review_regressions_emissive_zero_malformed_materials_and_edge_cases(
) -> Result<(), LilToonImportError> {
    // 1. KHR_materials_emissive_strength <= 0 must zero out emission (not fall back to 1.0x).
    let zero_emissive = r#"{
        "emissiveFactor": [1.0, 0.5, 0.25],
        "extensions": {
            "KHR_materials_emissive_strength": { "emissiveStrength": 0.0 }
        }
    }"#;
    let res = map_vrm_mtoon_json(zero_emissive, &ImportBudget::default())?;
    assert_all_field_entries_valid(&res);
    assert_eq!(res.material.emissive_rgba, [0.0, 0.0, 0.0, 0.0]);
    assert_eq!(res.to_toon_uniform().emissive_factor, [0.0, 0.0, 0.0, 0.0]);

    let neg_emissive = r#"{
        "emissiveFactor": [1.0, 1.0, 1.0],
        "extensions": {
            "KHR_materials_emissive_strength": { "emissiveStrength": -2.0 }
        }
    }"#;
    let res_neg = map_vrm_mtoon_json(neg_emissive, &ImportBudget::default())?;
    assert_all_field_entries_valid(&res_neg);
    assert_eq!(res_neg.material.emissive_rgba, [0.0, 0.0, 0.0, 0.0]);
    assert_eq!(
        res_neg.to_toon_uniform().emissive_factor,
        [0.0, 0.0, 0.0, 0.0]
    );

    // 2. Non-array materials or non-object material elements must fail closed.
    assert!(matches!(
        extract_materials_from_gltf_json(r#"{"materials": "bad"}"#, &ImportBudget::default()),
        Err(LilToonImportError::InvalidJson { .. })
    ));
    assert!(matches!(
        extract_materials_from_gltf_json(r#"{"materials": [{}, 123]}"#, &ImportBudget::default()),
        Err(LilToonImportError::InvalidJson { .. })
    ));

    // 3. Explicit _SpecularStrength = 0.0 respected under _UseReflection = true, and f32::MAX border clamps to +1.0.
    let mut props = LilToonPropertyMap::new();
    props.insert("_UseReflection".into(), LilToonImportValue::Bool(true));
    props.insert("_SpecularStrength".into(), LilToonImportValue::Float(0.0));
    props.insert("_ShadowBorder".into(), LilToonImportValue::Float(f32::MAX));
    props.insert(
        "_Shadow2ndBorder".into(),
        LilToonImportValue::Float(f32::MAX),
    );
    let edge = map_liltoon_properties(&props, &ImportBudget::default());
    assert_all_field_entries_valid(&edge);
    assert_eq!(edge.material.specular_strength, 0.0);
    assert!(approx_eq(edge.material.shadow_border, 1.0));
    assert!(approx_eq(edge.material.shadow_2nd_border, 1.0));

    // 4. MToon outlineWidthMode="none" clears outline_width_mask, and type mismatches emit warnings.
    let mtoon_edge = r#"{
        "pbrMetallicRoughness": {
            "baseColorFactor": "invalid",
            "baseColorTexture": {}
        },
        "extensions": {
            "VRMC_materials_mtoon": {
                "specVersion": 1,
                "outlineWidthMode": "none",
                "outlineWidthFactor": 0.05,
                "outlineWidthMultiplyTexture": { "index": 2 },
                "shadingToonyFactor": "bad"
            }
        }
    }"#;
    let mres = map_vrm_mtoon_json(mtoon_edge, &ImportBudget::default())?;
    assert_all_field_entries_valid(&mres);
    assert_eq!(mres.material.outline_width, 0.0);
    assert_eq!(mres.textures.outline_width_mask, None);
    assert!(mres
        .diagnostics
        .warnings
        .iter()
        .any(|w| w.kind == ImportWarningKind::TypeMismatch));
    assert!(mres
        .diagnostics
        .warnings
        .iter()
        .any(|w| w.kind == ImportWarningKind::MissingTexture));
    Ok(())
}
