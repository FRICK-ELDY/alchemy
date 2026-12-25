use alchemy_shared_sim::avatar_rig::{AvatarAnchorKind, AvatarRigBuffer};

use super::{
    classify_avatar_structure, match_generic_humanoid_bone_name,
    parse_avatar_metadata_from_gltf_json, populate_avatar_rig_buffer, AvatarImportBudget,
    AvatarImportDiagnostics, AvatarImportError, AvatarImportSourceKind, AvatarImportWarningKind,
    AvatarStructureClassification, HumanoidBone, HumanoidBoneMap, NonAvatarReason,
    ALL_HUMANOID_BONES, HUMANOID_BONE_COUNT, REQUIRED_HUMANOID_BONES,
};

fn build_required_nodes_json(extra_nodes: &[&str]) -> String {
    let mut nodes = vec![
        r#"{"name":"Hips","children":[1,9,12]}"#.to_string(),
        r#"{"name":"Spine","children":[2,3,6]}"#.to_string(),
        r#"{"name":"Head","children":[]}"#.to_string(),
        r#"{"name":"LeftUpperArm","children":[4]}"#.to_string(),
        r#"{"name":"LeftLowerArm","children":[5]}"#.to_string(),
        r#"{"name":"LeftHand","children":[]}"#.to_string(),
        r#"{"name":"RightUpperArm","children":[7]}"#.to_string(),
        r#"{"name":"RightLowerArm","children":[8]}"#.to_string(),
        r#"{"name":"RightHand","children":[]}"#.to_string(),
        r#"{"name":"LeftUpperLeg","children":[10]}"#.to_string(),
        r#"{"name":"LeftLowerLeg","children":[11]}"#.to_string(),
        r#"{"name":"LeftFoot","children":[]}"#.to_string(),
        r#"{"name":"RightUpperLeg","children":[13]}"#.to_string(),
        r#"{"name":"RightLowerLeg","children":[14]}"#.to_string(),
        r#"{"name":"RightFoot","children":[]}"#.to_string(),
    ];
    for extra in extra_nodes {
        nodes.push((*extra).to_string());
    }
    format!("[{}]", nodes.join(","))
}

fn build_vrm1_human_bones_json() -> &'static str {
    r#"{
        "hips": {"node": 0},
        "spine": {"node": 1},
        "head": {"node": 2},
        "leftUpperArm": {"node": 3},
        "leftLowerArm": {"node": 4},
        "leftHand": {"node": 5},
        "rightUpperArm": {"node": 6},
        "rightLowerArm": {"node": 7},
        "rightHand": {"node": 8},
        "leftUpperLeg": {"node": 9},
        "leftLowerLeg": {"node": 10},
        "leftFoot": {"node": 11},
        "rightUpperLeg": {"node": 12},
        "rightLowerLeg": {"node": 13},
        "rightFoot": {"node": 14}
    }"#
}

#[test]
fn humanoid_bone_taxonomy_has_55_unique_bones_and_vrm1_roundtrip() {
    assert_eq!(ALL_HUMANOID_BONES.len(), HUMANOID_BONE_COUNT);
    assert_eq!(HUMANOID_BONE_COUNT, 55);
    assert_eq!(REQUIRED_HUMANOID_BONES.len(), 15);

    for (expected_idx, &bone) in ALL_HUMANOID_BONES.iter().enumerate() {
        assert_eq!(bone.index(), expected_idx);
        let name = bone.as_vrm1_name();
        assert_eq!(HumanoidBone::from_vrm1_name(name), Some(bone));
    }

    // VRM 0.x thumb shift mapping
    assert_eq!(
        HumanoidBone::from_vrm0_name("leftThumbProximal"),
        Some(HumanoidBone::LeftThumbMetacarpal)
    );
    assert_eq!(
        HumanoidBone::from_vrm0_name("leftThumbIntermediate"),
        Some(HumanoidBone::LeftThumbProximal)
    );
    assert_eq!(
        HumanoidBone::from_vrm0_name("rightThumbProximal"),
        Some(HumanoidBone::RightThumbMetacarpal)
    );
    assert_eq!(
        HumanoidBone::from_vrm0_name("rightThumbIntermediate"),
        Some(HumanoidBone::RightThumbProximal)
    );
}

#[test]
fn vrm1_avatar_and_spring_bone_parse_and_populate_rig_buffer() -> Result<(), AvatarImportError> {
    let nodes_json = r#"[
            {"name":"Hips","children":[1,9,12]},
            {"name":"Spine","children":[2,3,6]},
            {"name":"Head","children":[15]},
            {"name":"LeftUpperArm","children":[4]},
            {"name":"LeftLowerArm","children":[5]},
            {"name":"LeftHand"},
            {"name":"RightUpperArm","children":[7]},
            {"name":"RightLowerArm","children":[8]},
            {"name":"RightHand"},
            {"name":"LeftUpperLeg","children":[10]},
            {"name":"LeftLowerLeg","children":[11]},
            {"name":"LeftFoot"},
            {"name":"RightUpperLeg","children":[13]},
            {"name":"RightLowerLeg","children":[14]},
            {"name":"RightFoot"},
            {"name":"HairRoot","translation":[0.0,-0.1,0.0],"children":[16]},
            {"name":"HairTip","translation":[0.0,-0.12,0.0]}
        ]"#;
    let doc = format!(
        r#"{{
            "nodes": {nodes_json},
            "extensions": {{
                "VRMC_vrm": {{
                    "meta": {{"name": "TestVrm1"}},
                    "humanoid": {{"humanBones": {}}}
                }},
                "VRMC_springBone": {{
                    "springs": [{{
                        "name": "HairStrand",
                        "joints": [
                            {{"node": 15, "stiffness": 1.2, "dragForce": 0.35, "gravityPower": 0.5, "gravityDir": [0, -1, 0]}},
                            {{"node": 16, "stiffness": 0.8, "dragForce": 0.4}}
                        ]
                    }}]
                }}
            }}
        }}"#,
        build_vrm1_human_bones_json()
    );

    let summary = parse_avatar_metadata_from_gltf_json(&doc, true, &AvatarImportBudget::default())?;
    assert_eq!(summary.source_kind, AvatarImportSourceKind::Vrm10);
    assert_eq!(summary.title.as_deref(), Some("TestVrm1"));
    assert_eq!(
        summary.classification,
        AvatarStructureClassification::Avatar
    );
    assert_eq!(summary.humanoid_bones.len(), 15);
    assert_eq!(summary.spring_bones.len(), 1);
    assert_eq!(summary.spring_bones[0].anchor_kind, AvatarAnchorKind::Head);
    assert_eq!(summary.spring_bones[0].anchor_node_index, Some(2));
    assert_eq!(summary.spring_bones[0].joints.len(), 2);

    let rest_world = vec![[0.0, 1.5, 0.0]; 17];
    let mut rig = AvatarRigBuffer::with_capacity(8);
    let pushed = populate_avatar_rig_buffer(&summary.spring_bones, &rest_world, &mut rig);
    assert_eq!(pushed, 2);
    assert_eq!(rig.bone_count(), 3); // 1 pinned anchor + 2 secondary bones
    Ok(())
}

#[test]
fn vrm0_avatar_and_secondary_animation_parse_cleanly() -> Result<(), AvatarImportError> {
    let nodes_json = r#"[
            {"name":"n0","children":[1,9,12]},
            {"name":"n1","children":[2,3,6]},
            {"name":"n2","children":[15]},
            {"name":"n3","children":[4]},
            {"name":"n4","children":[5]},
            {"name":"n5"},
            {"name":"n6","children":[7]},
            {"name":"n7","children":[8]},
            {"name":"n8"},
            {"name":"n9","children":[10]},
            {"name":"n10","children":[11]},
            {"name":"n11"},
            {"name":"n12","children":[13]},
            {"name":"n13","children":[14]},
            {"name":"n14"},
            {"name":"Hair0","translation":[0.0,-0.08,0.0],"children":[16]},
            {"name":"Hair1","translation":[0.0,-0.08,0.0]}
        ]"#;
    let doc = format!(
        r#"{{
            "nodes": {nodes_json},
            "extensions": {{
                "VRM": {{
                    "meta": {{"title": "LegacyVrm0"}},
                    "humanoid": {{
                        "humanBones": [
                            {{"bone":"hips","node":0}},
                            {{"bone":"spine","node":1}},
                            {{"bone":"head","node":2}},
                            {{"bone":"leftUpperArm","node":3}},
                            {{"bone":"leftLowerArm","node":4}},
                            {{"bone":"leftHand","node":5}},
                            {{"bone":"rightUpperArm","node":6}},
                            {{"bone":"rightLowerArm","node":7}},
                            {{"bone":"rightHand","node":8}},
                            {{"bone":"leftUpperLeg","node":9}},
                            {{"bone":"leftLowerLeg","node":10}},
                            {{"bone":"leftFoot","node":11}},
                            {{"bone":"rightUpperLeg","node":12}},
                            {{"bone":"rightLowerLeg","node":13}},
                            {{"bone":"rightFoot","node":14}}
                        ]
                    }},
                    "secondaryAnimation": {{
                        "boneGroups": [{{
                            "comment": "Ponytail",
                            "stiffiness": 1.5,
                            "dragForce": 0.4,
                            "gravityPower": 0.2,
                            "gravityDir": {{"x":0,"y":-1,"z":0}},
                            "bones": [15]
                        }}]
                    }}
                }}
            }}
        }}"#
    );

    let summary = parse_avatar_metadata_from_gltf_json(&doc, true, &AvatarImportBudget::default())?;
    assert_eq!(summary.source_kind, AvatarImportSourceKind::Vrm0x);
    assert_eq!(summary.title.as_deref(), Some("LegacyVrm0"));
    assert_eq!(
        summary.classification,
        AvatarStructureClassification::Avatar
    );
    assert_eq!(summary.spring_bones.len(), 1);
    assert_eq!(summary.spring_bones[0].joints.len(), 2);
    assert_eq!(summary.spring_bones[0].anchor_kind, AvatarAnchorKind::Head);
    Ok(())
}

#[test]
fn generic_gltf_mixamo_names_classify_as_avatar_and_missing_skin_rejects(
) -> Result<(), AvatarImportError> {
    assert_eq!(
        match_generic_humanoid_bone_name("mixamorig:LeftForeArm"),
        Some(HumanoidBone::LeftLowerArm)
    );
    assert_eq!(
        match_generic_humanoid_bone_name("J_Bip_R_UpperLeg"),
        Some(HumanoidBone::RightUpperLeg)
    );
    assert_eq!(match_generic_humanoid_bone_name("RandomPropCube"), None);

    let doc = format!(r#"{{"nodes": {}}}"#, build_required_nodes_json(&[]));
    let as_avatar =
        parse_avatar_metadata_from_gltf_json(&doc, true, &AvatarImportBudget::default())?;
    assert_eq!(
        as_avatar.source_kind,
        AvatarImportSourceKind::GenericGltfHeuristic
    );
    assert_eq!(
        as_avatar.classification,
        AvatarStructureClassification::Avatar
    );

    let without_skin =
        parse_avatar_metadata_from_gltf_json(&doc, false, &AvatarImportBudget::default())?;
    assert_eq!(
        without_skin.classification,
        AvatarStructureClassification::NonAvatarMesh {
            has_skinned_mesh: false,
            missing_required_bones: Vec::new(),
            reason: NonAvatarReason::MissingSkinnedMesh,
        }
    );
    Ok(())
}

#[test]
fn missing_required_bones_and_duplicate_nodes_classify_non_avatar() {
    let mut map = HumanoidBoneMap::new();
    map.insert(HumanoidBone::Hips, 0);
    map.insert(HumanoidBone::Spine, 1);
    let parents = vec![None, Some(0)];
    let mut diag = AvatarImportDiagnostics::default();

    let cls = classify_avatar_structure(true, 2, &parents, 64, &map, &mut diag, 256);
    match cls {
        AvatarStructureClassification::NonAvatarMesh {
            has_skinned_mesh,
            missing_required_bones,
            reason,
        } => {
            assert!(has_skinned_mesh);
            assert_eq!(reason, NonAvatarReason::MissingRequiredHumanoidBones);
            assert_eq!(missing_required_bones.len(), 13);
            assert!(missing_required_bones.contains(&HumanoidBone::Head));
        }
        AvatarStructureClassification::Avatar => panic!("expected NonAvatarMesh"),
    }

    // Duplicate node assignment for all 15 required bones
    let mut dup_map = HumanoidBoneMap::new();
    for bone in REQUIRED_HUMANOID_BONES {
        dup_map.insert(bone, 0);
    }
    let mut diag2 = AvatarImportDiagnostics::default();
    let cls2 = classify_avatar_structure(true, 2, &parents, 64, &dup_map, &mut diag2, 256);
    assert_eq!(
        cls2,
        AvatarStructureClassification::NonAvatarMesh {
            has_skinned_mesh: true,
            missing_required_bones: Vec::new(),
            reason: NonAvatarReason::DuplicateRequiredBoneNodes,
        }
    );
}

#[test]
fn cyclic_hierarchy_and_depth_exceeded_fail_closed() {
    let cyclic = r#"{"nodes":[{"children":[1]},{"children":[0]}]}"#;
    let err = parse_avatar_metadata_from_gltf_json(cyclic, true, &AvatarImportBudget::default());
    assert!(matches!(
        err,
        Err(AvatarImportError::SkeletonCycleDetected { .. })
    ));

    // Depth 5 chain with max_skeleton_depth = 3 -> SkeletonDepthExceeded
    let deep = r#"{"nodes":[
        {"children":[1]},{"children":[2]},{"children":[3]},{"children":[4]},{"children":[]}
    ]}"#;
    let tight = AvatarImportBudget {
        max_skeleton_depth: 3,
        ..AvatarImportBudget::default()
    };
    let err2 = parse_avatar_metadata_from_gltf_json(deep, true, &tight);
    assert!(matches!(
        err2,
        Err(AvatarImportError::SkeletonDepthExceeded {
            depth: 4,
            max_depth: 3
        })
    ));
}

#[test]
fn spring_bone_budget_overflow_truncates_fail_closed_with_diagnostic(
) -> Result<(), AvatarImportError> {
    let doc = r#"{
        "nodes": [
            {"name":"n0","children":[1]},
            {"name":"n1","children":[2]},
            {"name":"n2","children":[3]},
            {"name":"n3"}
        ],
        "extensions": {
            "VRMC_springBone": {
                "springs": [{
                    "name": "LongChain",
                    "joints": [
                        {"node": 0, "stiffness": 1.0},
                        {"node": 1, "stiffness": 1.0},
                        {"node": 2, "stiffness": 1.0},
                        {"node": 3, "stiffness": 1.0}
                    ]
                }]
            }
        }
    }"#;
    let budget = AvatarImportBudget {
        max_spring_bones: 2,
        ..AvatarImportBudget::default()
    };
    let summary = parse_avatar_metadata_from_gltf_json(doc, false, &budget)?;
    assert_eq!(summary.spring_bones.len(), 1);
    assert_eq!(summary.spring_bones[0].joints.len(), 2);
    assert_eq!(summary.diagnostics.truncated_spring_bones, 2);
    assert!(summary
        .diagnostics
        .warnings
        .iter()
        .any(|w| w.kind == AvatarImportWarningKind::SpringBoneBudgetTruncated));
    Ok(())
}

#[test]
fn duplicate_humanoid_bone_key_keeps_first_and_records_warning() -> Result<(), AvatarImportError> {
    let doc = r#"{
        "nodes": [{"name":"a"},{"name":"b"}],
        "extensions": {
            "VRM": {
                "humanoid": {
                    "humanBones": [
                        {"bone":"hips","node":0},
                        {"bone":"hips","node":1}
                    ]
                }
            }
        }
    }"#;
    let summary = parse_avatar_metadata_from_gltf_json(doc, false, &AvatarImportBudget::default())?;
    assert_eq!(summary.humanoid_bones.get(HumanoidBone::Hips), Some(0));
    assert!(summary
        .diagnostics
        .warnings
        .iter()
        .any(|w| w.kind == AvatarImportWarningKind::DuplicateBoneNode));
    Ok(())
}
