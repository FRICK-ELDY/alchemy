//! Contract & adversarial fail-closed tests for `ALCHEMY_avatar` v1 extension (s-1156).
//!
//! Uses the single shared test vector JSON consumed by both `tools/unity-alchemy-exporter/`
//! and `client/client-core/src/avatar_import/`.

use alchemy_shared_sim::avatar_rig::{AvatarAnchorKind, AvatarRigBuffer};

use super::super::{
    parse_avatar_metadata_from_gltf_json, populate_avatar_rig_buffer, AlchemyOverrideMode,
    AvatarImportBudget, AvatarImportError, AvatarImportSourceKind, AvatarImportWarningKind,
    HumanoidBone, ALCHEMY_AVATAR_SCHEMA_VERSION, MAX_ALCHEMY_EXPRESSIONS, MAX_EYE_HEIGHT_M,
};

const MA_SAMPLE_AVATAR_V1_JSON: &str = include_str!(
    "../../../../../tools/unity-alchemy-exporter/TestVectors/ma_sample_avatar_v1.json"
);

#[test]
fn shared_test_vector_decodes_humanoid_liltoon_physbone_and_ma_expressions(
) -> Result<(), AvatarImportError> {
    let summary = parse_avatar_metadata_from_gltf_json(
        MA_SAMPLE_AVATAR_V1_JSON,
        true,
        &AvatarImportBudget::default(),
    )?;

    assert_eq!(summary.source_kind, AvatarImportSourceKind::AlchemyAvatar);
    assert_eq!(summary.title.as_deref(), Some("MA Sample Avatar"));
    assert!(summary.classification.is_avatar());
    assert_eq!(summary.humanoid_bones.get(HumanoidBone::Hips), Some(0));
    assert_eq!(summary.humanoid_bones.get(HumanoidBone::Head), Some(4));

    let Some(ext) = summary.alchemy_extension.as_ref() else {
        panic!("ALCHEMY_avatar v1 extension must be present");
    };
    assert_eq!(ext.schema_version, ALCHEMY_AVATAR_SCHEMA_VERSION);
    assert_eq!(ext.eye_height_m, Some(1.48));

    assert_eq!(ext.liltoon_materials.len(), 2);
    let Some(body_mat) = ext.liltoon_materials.get(&0) else {
        panic!("material 0 must exist");
    };
    assert!(body_mat.material.is_valid());
    assert!(body_mat.material.outline_width > 0.0);
    let Some(jacket_mat) = ext.liltoon_materials.get(&1) else {
        panic!("material 1 must exist");
    };
    assert!(jacket_mat.material.is_valid());
    assert!(
        !jacket_mat.diagnostics.warnings.is_empty(),
        "unsupported _UseAudioLink must record a diagnostic warning"
    );

    assert_eq!(summary.spring_bones.len(), 1);
    let chain = &summary.spring_bones[0];
    assert_eq!(chain.name.as_deref(), Some("HairBack_PhysBone"));
    assert_eq!(chain.anchor_kind, AvatarAnchorKind::Head);
    assert_eq!(chain.joints.len(), 2);
    assert_eq!(chain.joints[0].parent_in_chain, None);
    assert_eq!(chain.joints[1].parent_in_chain, Some(0));

    let rest_positions = vec![[0.0, 1.0, 0.0]; summary.node_count];
    let mut rig = AvatarRigBuffer::with_capacity(16);
    let pushed = populate_avatar_rig_buffer(&summary.spring_bones, &rest_positions, &mut rig);
    assert_eq!(pushed, 2);

    assert_eq!(ext.expressions.len(), 2);
    assert_eq!(ext.expressions[0].id, 1);
    assert_eq!(ext.expressions[0].exclusive_group, Some(1));
    assert_eq!(
        ext.expressions[0].override_blink,
        AlchemyOverrideMode::Block
    );
    assert_eq!(
        ext.expressions[0].override_mouth,
        AlchemyOverrideMode::Blend
    );
    assert_eq!(ext.expressions[0].morph_bindings.len(), 1);
    assert_eq!(ext.expressions[0].morph_bindings[0].target_name, "happy");

    assert_eq!(ext.expressions[1].id, 2);
    assert!(ext.expressions[1].default_active);
    assert_eq!(ext.expressions[1].submesh_toggles.len(), 1);
    assert_eq!(ext.expressions[1].submesh_toggles[0].submesh_index, 1);
    assert!(!ext.expressions[1].submesh_toggles[0].visible);

    assert_eq!(ext.exporter_warnings.len(), 1);
    Ok(())
}

#[test]
fn preserves_branching_physbone_tree_parents_in_explicit_nodes() -> Result<(), AvatarImportError> {
    let branching = r#"{
        "nodes": [
            {"name": "Head", "children": [1]},
            {"name": "HairRoot", "children": [2, 3]},
            {"name": "HairLeft", "translation": [-0.1, -0.1, 0.0]},
            {"name": "HairRight", "translation": [0.1, -0.1, 0.0]}
        ],
        "extensions": {
            "ALCHEMY_avatar": {
                "schema_version": 1,
                "humanoid": {"humanBones": {"head": 0}},
                "secondary_chains": [{
                    "name": "TwinHair",
                    "root_node": 1,
                    "anchor_kind": "head",
                    "nodes": [1, 2, 3]
                }]
            }
        }
    }"#;
    let summary =
        parse_avatar_metadata_from_gltf_json(branching, true, &AvatarImportBudget::default())?;
    let chain = &summary.spring_bones[0];
    assert_eq!(chain.joints.len(), 3);
    assert_eq!(chain.joints[0].parent_in_chain, None);
    assert_eq!(chain.joints[1].parent_in_chain, Some(0));
    assert_eq!(
        chain.joints[2].parent_in_chain,
        Some(0),
        "second branch must attach to HairRoot (0), not HairLeft (1)"
    );
    Ok(())
}

#[test]
fn rejects_unknown_missing_or_non_object_schema_version_fail_closed() {
    let unknown_ver = r#"{
        "nodes": [{"name": "Hips"}],
        "extensions": {
            "ALCHEMY_avatar": {
                "schema_version": 99,
                "humanoid": {"humanBones": {"hips": 0}}
            }
        }
    }"#;
    assert_eq!(
        parse_avatar_metadata_from_gltf_json(unknown_ver, true, &AvatarImportBudget::default()),
        Err(AvatarImportError::UnsupportedAlchemySchemaVersion { found: Some(99) })
    );

    let missing_ver = r#"{
        "nodes": [{"name": "Hips"}],
        "extensions": {
            "ALCHEMY_avatar": {
                "humanoid": {"humanBones": {"hips": 0}}
            }
        }
    }"#;
    assert_eq!(
        parse_avatar_metadata_from_gltf_json(missing_ver, true, &AvatarImportBudget::default()),
        Err(AvatarImportError::UnsupportedAlchemySchemaVersion { found: None })
    );

    let non_object = r#"{
        "nodes": [{"name": "Hips"}],
        "extensions": { "ALCHEMY_avatar": null }
    }"#;
    assert_eq!(
        parse_avatar_metadata_from_gltf_json(non_object, true, &AvatarImportBudget::default()),
        Err(AvatarImportError::UnsupportedAlchemySchemaVersion { found: None })
    );
}

#[test]
fn clamps_extreme_eye_height_and_spring_params_and_truncates_excess_expressions(
) -> Result<(), AvatarImportError> {
    let mut exprs = Vec::new();
    for i in 0..(MAX_ALCHEMY_EXPRESSIONS + 10) {
        exprs.push(format!(
            r#"{{"id": {i}, "name": "Toggle_{i}", "morph_bindings": [{{"target_name": "happy", "weight": 999.0}}], "submesh_toggles": [{{"submesh_index": 999, "visible": false}}]}}"#
        ));
    }
    let json = format!(
        r#"{{
        "nodes": [{{"name": "Hips", "children": [1]}}, {{"name": "Hair", "translation": [0.0, -0.1, 0.0]}}],
        "extensions": {{
            "ALCHEMY_avatar": {{
                "schema_version": 1,
                "humanoid": {{"eye_height_m": 1234.0, "humanBones": {{"hips": 0}}}},
                "secondary_chains": [{{
                    "name": "Extreme",
                    "root_node": 1,
                    "stiffness": 9999.0,
                    "damping": -5.0,
                    "gravity": 1e30,
                    "limit_angle": 999.0
                }}],
                "expressions": [{}]
            }}
        }}
    }}"#,
        exprs.join(",")
    );

    let summary =
        parse_avatar_metadata_from_gltf_json(&json, true, &AvatarImportBudget::default())?;
    let Some(ext) = summary.alchemy_extension.as_ref() else {
        panic!("extension must be present");
    };
    assert_eq!(ext.eye_height_m, Some(MAX_EYE_HEIGHT_M));
    assert_eq!(ext.expressions.len(), MAX_ALCHEMY_EXPRESSIONS);
    assert_eq!(ext.expressions[0].morph_bindings[0].weight, 1.0);
    assert!(
        ext.expressions[0].submesh_toggles.is_empty(),
        "out-of-range submesh_index >= 64 must be dropped fail-closed"
    );

    let joint = &summary.spring_bones[0].joints[0];
    assert!(joint.stiffness.is_finite() && joint.stiffness <= 4.0);
    assert!(joint.damping.is_finite() && joint.damping >= 0.0);
    assert!(joint.gravity_power.is_finite() && joint.gravity_power <= 4.0);
    assert!(summary
        .diagnostics
        .warnings
        .iter()
        .any(|w| w.kind == AvatarImportWarningKind::NonFiniteSpringParam));
    Ok(())
}

#[test]
fn rejects_cyclic_skeleton_with_alchemy_avatar_extension_fail_closed() {
    let cyclic = r#"{
        "nodes": [
            {"name": "A", "children": [1]},
            {"name": "B", "children": [0]}
        ],
        "extensions": {
            "ALCHEMY_avatar": {
                "schema_version": 1,
                "humanoid": {"humanBones": {"hips": 0}}
            }
        }
    }"#;
    let err = parse_avatar_metadata_from_gltf_json(cyclic, true, &AvatarImportBudget::default());
    assert!(matches!(
        err,
        Err(AvatarImportError::SkeletonCycleDetected { .. })
    ));
}
