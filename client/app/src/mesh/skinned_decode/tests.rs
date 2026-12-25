use alchemy_client_core::avatar_import::{
    AvatarImportSourceKind, AvatarStructureClassification, HumanoidBone, NonAvatarReason,
    MAX_AVATAR_JOINTS, MAX_AVATAR_MORPH_TARGETS, MAX_AVATAR_SKELETON_DEPTH,
};
use alchemy_client_core::liltoon_import::ImportSourceKind;
use anyhow::{anyhow, Result};

use crate::asset_decode_budget::AssetDecodeBudget;

use super::test_fixtures::{
    build_skinned_glb_and_bin, pack_glb, standard_15_bone_nodes_json, SkinnedFixtureSpec,
};
use super::{
    load_skinned_mesh_from_glb, load_skinned_mesh_from_glb_with_budget,
    load_skinned_mesh_from_gltf_path, validate_safe_relative_gltf_uri,
};

#[test]
fn vrm1_fixture_decodes_avatar_weights_blendshapes_spring_and_mtoon() -> Result<()> {
    let ext = r#"{
        "VRMC_vrm": {
            "meta": {"name": "Vrm1Hero"},
            "humanoid": {
                "humanBones": {
                    "hips":{"node":0},"spine":{"node":1},"head":{"node":2},
                    "leftUpperArm":{"node":3},"leftLowerArm":{"node":4},"leftHand":{"node":5},
                    "rightUpperArm":{"node":6},"rightLowerArm":{"node":7},"rightHand":{"node":8},
                    "leftUpperLeg":{"node":9},"leftLowerLeg":{"node":10},"leftFoot":{"node":11},
                    "rightUpperLeg":{"node":12},"rightLowerLeg":{"node":13},"rightFoot":{"node":14}
                }
            }
        },
        "VRMC_springBone": {
            "springs": [{
                "name": "Hair",
                "joints": [{"node": 15, "stiffness": 1.0}, {"node": 16, "stiffness": 0.8}]
            }]
        }
    }"#;
    let mats = r#"[{
        "name": "FaceMToon",
        "extensions": {
            "VRMC_materials_mtoon": {
                "specVersion": "1.0",
                "shadeColorFactor": [0.8, 0.7, 0.7]
            }
        }
    }]"#;

    let (json, bin) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
        joints_per_vert: [[0, 1, 0, 0], [1, 2, 0, 0], [0, 0, 0, 0]],
        weights_per_vert: [
            [2.0, 2.0, 0.0, 0.0],
            [1.0, 3.0, 0.0, 0.0],
            [0.5, 0.0, 0.0, 0.0],
        ],
        include_skin: true,
        skin_joint_count: 15,
        morph_count: 2,
        nodes_json: standard_15_bone_nodes_json(),
        extensions_json: Some(ext),
        materials_json: Some(mats),
    });
    let mesh = load_skinned_mesh_from_glb(&pack_glb(&json, &bin))?;

    assert_eq!(mesh.classification, AvatarStructureClassification::Avatar);
    assert_eq!(mesh.skeleton.source_kind, AvatarImportSourceKind::Vrm10);
    assert_eq!(mesh.skeleton.joints.len(), 15);
    assert_eq!(mesh.skeleton.humanoid.get(HumanoidBone::Head), Some(2));
    assert_eq!(mesh.spring_bones.len(), 1);
    assert_eq!(mesh.spring_bones[0].joints.len(), 2);
    assert_eq!(mesh.blend_shapes.len(), 2);
    assert_eq!(mesh.blend_shapes[0].name.as_deref(), Some("Blend_0"));
    assert_eq!(mesh.blend_shapes[0].deltas.len(), 1);
    assert_eq!(mesh.materials.len(), 1);
    assert_eq!(mesh.materials[0].source_kind, ImportSourceKind::VrmMToon10);

    assert!((mesh.weights[0][0] - 0.5).abs() < 1e-6);
    assert!((mesh.weights[0][1] - 0.5).abs() < 1e-6);
    assert!((mesh.weights[1][0] - 0.25).abs() < 1e-6);
    assert!((mesh.weights[1][1] - 0.75).abs() < 1e-6);
    assert!((mesh.weights[2][0] - 1.0).abs() < 1e-6);
    Ok(())
}

#[test]
fn vrm0_and_generic_humanoid_and_non_avatar_box_classify_accurately() -> Result<()> {
    let vrm0_ext = r#"{
        "VRM": {
            "meta": {"title": "Vrm0Hero"},
            "humanoid": {
                "humanBones": [
                    {"bone":"hips","node":0},{"bone":"spine","node":1},{"bone":"head","node":2},
                    {"bone":"leftUpperArm","node":3},{"bone":"leftLowerArm","node":4},{"bone":"leftHand","node":5},
                    {"bone":"rightUpperArm","node":6},{"bone":"rightLowerArm","node":7},{"bone":"rightHand","node":8},
                    {"bone":"leftUpperLeg","node":9},{"bone":"leftLowerLeg","node":10},{"bone":"leftFoot","node":11},
                    {"bone":"rightUpperLeg","node":12},{"bone":"rightLowerLeg","node":13},{"bone":"rightFoot","node":14}
                ]
            },
            "secondaryAnimation": {
                "boneGroups": [{"comment":"Hair","stiffiness":1.0,"dragForce":0.4,"bones":[15]}]
            }
        }
    }"#;
    let (j0, b0) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
        joints_per_vert: [[0, 0, 0, 0]; 3],
        weights_per_vert: [[1.0, 0.0, 0.0, 0.0]; 3],
        include_skin: true,
        skin_joint_count: 15,
        morph_count: 0,
        nodes_json: standard_15_bone_nodes_json(),
        extensions_json: Some(vrm0_ext),
        materials_json: None,
    });
    let m0 = load_skinned_mesh_from_glb(&pack_glb(&j0, &b0))?;
    assert_eq!(m0.classification, AvatarStructureClassification::Avatar);
    assert_eq!(m0.skeleton.source_kind, AvatarImportSourceKind::Vrm0x);
    assert_eq!(m0.spring_bones.len(), 1);

    let liltoon_mats = r#"[{
        "name": "BodyLil",
        "extras": {"lilToon": {"_Cutoff": 0.5, "_UseOutline": 1}}
    }]"#;
    let (jg, bg) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
        joints_per_vert: [[0, 0, 0, 0]; 3],
        weights_per_vert: [[1.0, 0.0, 0.0, 0.0]; 3],
        include_skin: true,
        skin_joint_count: 15,
        morph_count: 0,
        nodes_json: standard_15_bone_nodes_json(),
        extensions_json: None,
        materials_json: Some(liltoon_mats),
    });
    let mg = load_skinned_mesh_from_glb(&pack_glb(&jg, &bg))?;
    assert_eq!(mg.classification, AvatarStructureClassification::Avatar);
    assert_eq!(
        mg.skeleton.source_kind,
        AvatarImportSourceKind::GenericGltfHeuristic
    );
    assert_eq!(mg.materials.len(), 1);
    assert_eq!(mg.materials[0].source_kind, ImportSourceKind::UnityLilToon);

    let (jb, bb) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
        joints_per_vert: [[0, 0, 0, 0]; 3],
        weights_per_vert: [[0.0, 0.0, 0.0, 0.0]; 3],
        include_skin: false,
        skin_joint_count: 0,
        morph_count: 0,
        nodes_json: r#"[{"name":"WoodenCrate"}]"#,
        extensions_json: None,
        materials_json: None,
    });
    let mb = load_skinned_mesh_from_glb(&pack_glb(&jb, &bb))?;
    match mb.classification {
        AvatarStructureClassification::NonAvatarMesh {
            has_skinned_mesh,
            missing_required_bones,
            reason,
        } => {
            assert!(!has_skinned_mesh);
            assert_eq!(reason, NonAvatarReason::MissingSkinnedMesh);
            assert_eq!(missing_required_bones.len(), 15);
        }
        AvatarStructureClassification::Avatar => panic!("crate must not classify as avatar"),
    }
    Ok(())
}

#[test]
fn adversarial_skinning_weights_joints_cycles_and_budgets_fail_closed() {
    let (j, b) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
        joints_per_vert: [[99, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0]],
        weights_per_vert: [[1.0, 0.0, 0.0, 0.0]; 3],
        include_skin: true,
        skin_joint_count: 2,
        morph_count: 0,
        nodes_json: r#"[{"name":"Hips","children":[1]},{"name":"Spine"}]"#,
        extensions_json: None,
        materials_json: None,
    });
    assert!(load_skinned_mesh_from_glb(&pack_glb(&j, &b)).is_err());

    for bad_w in [
        [f32::NAN, 1.0, 0.0, 0.0],
        [f32::INFINITY, 0.0, 0.0, 0.0],
        [-0.2, 1.2, 0.0, 0.0],
        [0.0, 0.0, 0.0, 0.0],
    ] {
        let (j, b) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
            joints_per_vert: [[0, 0, 0, 0]; 3],
            weights_per_vert: [bad_w, [1.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]],
            include_skin: true,
            skin_joint_count: 2,
            morph_count: 0,
            nodes_json: r#"[{"name":"Hips","children":[1]},{"name":"Spine"}]"#,
            extensions_json: None,
            materials_json: None,
        });
        assert!(
            load_skinned_mesh_from_glb(&pack_glb(&j, &b)).is_err(),
            "expected weight {bad_w:?} to fail closed"
        );
    }

    let (jc, bc) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
        joints_per_vert: [[0, 0, 0, 0]; 3],
        weights_per_vert: [[1.0, 0.0, 0.0, 0.0]; 3],
        include_skin: true,
        skin_joint_count: 2,
        morph_count: 0,
        nodes_json: r#"[{"children":[1]},{"children":[0]}]"#,
        extensions_json: None,
        materials_json: None,
    });
    assert!(load_skinned_mesh_from_glb(&pack_glb(&jc, &bc)).is_err());

    let deep_count = MAX_AVATAR_SKELETON_DEPTH + 2;
    let deep_nodes: Vec<String> = (0..deep_count)
        .map(|i| {
            if i + 1 < deep_count {
                format!(r#"{{"children":[{}]}}"#, i + 1)
            } else {
                "{}".to_string()
            }
        })
        .collect();
    let deep_nodes_json = format!("[{}]", deep_nodes.join(","));
    let (jd, bd) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
        joints_per_vert: [[0, 0, 0, 0]; 3],
        weights_per_vert: [[1.0, 0.0, 0.0, 0.0]; 3],
        include_skin: true,
        skin_joint_count: 2,
        morph_count: 0,
        nodes_json: &deep_nodes_json,
        extensions_json: None,
        materials_json: None,
    });
    assert!(load_skinned_mesh_from_glb(&pack_glb(&jd, &bd)).is_err());

    let too_many_joints = MAX_AVATAR_JOINTS + 1;
    let flat_nodes = format!("[{}]", vec!["{}"; too_many_joints].join(","));
    let (jj, bj) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
        joints_per_vert: [[0, 0, 0, 0]; 3],
        weights_per_vert: [[1.0, 0.0, 0.0, 0.0]; 3],
        include_skin: true,
        skin_joint_count: too_many_joints,
        morph_count: 0,
        nodes_json: &flat_nodes,
        extensions_json: None,
        materials_json: None,
    });
    assert!(load_skinned_mesh_from_glb(&pack_glb(&jj, &bj)).is_err());

    let (jm, bm) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
        joints_per_vert: [[0, 0, 0, 0]; 3],
        weights_per_vert: [[1.0, 0.0, 0.0, 0.0]; 3],
        include_skin: true,
        skin_joint_count: 2,
        morph_count: MAX_AVATAR_MORPH_TARGETS + 1,
        nodes_json: r#"[{"children":[1]},{}]"#,
        extensions_json: None,
        materials_json: None,
    });
    assert!(load_skinned_mesh_from_glb(&pack_glb(&jm, &bm)).is_err());

    // BlendShape delta expanded-byte budget enforcement
    let (jmb, bmb) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
        joints_per_vert: [[0, 0, 0, 0]; 3],
        weights_per_vert: [[1.0, 0.0, 0.0, 0.0]; 3],
        include_skin: true,
        skin_joint_count: 2,
        morph_count: 16,
        nodes_json: r#"[{"children":[1]},{}]"#,
        extensions_json: None,
        materials_json: None,
    });
    let glb_mb = pack_glb(&jmb, &bmb);
    let mut tight =
        AssetDecodeBudget::for_test(1024 * 1024, jmb.len() + bmb.len() + 32, 100, 100, 100);
    assert!(load_skinned_mesh_from_glb_with_budget(&glb_mb, &mut tight).is_err());
}

#[test]
fn gltf_external_uri_rejects_traversal_and_schemes_and_loads_safe_relative() -> Result<()> {
    for bad in [
        "../secret.bin",
        "sub/../../secret.bin",
        "/etc/passwd",
        "\\windows\\system32\\cmd.exe",
        "https://evil.example/a.bin",
        "http://evil.example/a.bin",
        "file:///etc/passwd",
        "C:\\evil.bin",
        "%2e%2e/secret.bin",
        "a%2f..%2fb.bin",
        "",
    ] {
        assert!(
            validate_safe_relative_gltf_uri(bad).is_err(),
            "URI `{bad}` must be rejected fail-closed"
        );
    }

    assert!(validate_safe_relative_gltf_uri("mesh.bin").is_ok());
    assert!(validate_safe_relative_gltf_uri("buffers/avatar.bin").is_ok());

    let unique = format!("alchemy_s1149_gltf_test_{}", std::process::id());
    let temp_dir = std::env::temp_dir().join(unique);
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir)?;

    let (json_template, bin) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
        joints_per_vert: [[0, 0, 0, 0]; 3],
        weights_per_vert: [[1.0, 0.0, 0.0, 0.0]; 3],
        include_skin: true,
        skin_joint_count: 15,
        morph_count: 0,
        nodes_json: standard_15_bone_nodes_json(),
        extensions_json: None,
        materials_json: None,
    });

    let safe_json = json_template.replace(
        &format!(r#""buffers":[{{"byteLength":{}}}]"#, bin.len()),
        &format!(
            r#""buffers":[{{"uri":"avatar.bin","byteLength":{}}}]"#,
            bin.len()
        ),
    );
    let bin_path = temp_dir.join("avatar.bin");
    let gltf_path = temp_dir.join("avatar.gltf");
    std::fs::write(&bin_path, &bin)?;
    std::fs::write(&gltf_path, &safe_json)?;

    let loaded = load_skinned_mesh_from_gltf_path(&gltf_path)?;
    assert_eq!(loaded.classification, AvatarStructureClassification::Avatar);

    let evil_json = json_template.replace(
        &format!(r#""buffers":[{{"byteLength":{}}}]"#, bin.len()),
        &format!(
            r#""buffers":[{{"uri":"../outside.bin","byteLength":{}}}]"#,
            bin.len()
        ),
    );
    let evil_gltf_path = temp_dir.join("evil.gltf");
    std::fs::write(&evil_gltf_path, &evil_json)?;
    assert!(load_skinned_mesh_from_gltf_path(&evil_gltf_path).is_err());

    #[cfg(unix)]
    {
        let outside =
            temp_dir.with_file_name(format!("alchemy_s1149_outside_{}.bin", std::process::id()));
        std::fs::write(&outside, &bin)?;
        let link_path = temp_dir.join("escape.bin");
        std::os::unix::fs::symlink(&outside, &link_path)?;
        assert!(super::resolve_safe_gltf_external_path(&temp_dir, "escape.bin").is_err());
        let _ = std::fs::remove_file(&outside);
    }

    let b = AssetDecodeBudget::standard();
    assert_eq!(b.max_avatar_joints, MAX_AVATAR_JOINTS);

    let _ = std::fs::remove_dir_all(&temp_dir);
    Ok(())
}

#[test]
fn multiple_skins_unify_shared_joints_and_remap_vertex_indices() -> Result<()> {
    let (json_template, bin) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
        joints_per_vert: [[0, 1, 0, 0]; 3],
        weights_per_vert: [[0.5, 0.5, 0.0, 0.0]; 3],
        include_skin: true,
        skin_joint_count: 15,
        morph_count: 0,
        nodes_json: standard_15_bone_nodes_json(),
        extensions_json: None,
        materials_json: None,
    });

    // Duplicate the mesh and add a second skin with reversed joint order (same 15 bones).
    let mut root: serde_json::Value = serde_json::from_str(&json_template)?;
    let mesh0 = root["meshes"][0].clone();
    root["meshes"]
        .as_array_mut()
        .ok_or_else(|| anyhow::anyhow!("meshes array missing"))?
        .push(mesh0);

    let mut skin1 = root["skins"][0].clone();
    let reversed_joints: Vec<serde_json::Value> = skin1["joints"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("joints array missing"))?
        .iter()
        .rev()
        .cloned()
        .collect();
    skin1["joints"] = serde_json::Value::Array(reversed_joints);
    root["skins"]
        .as_array_mut()
        .ok_or_else(|| anyhow::anyhow!("skins array missing"))?
        .push(skin1);

    // Attach mesh 0 -> skin 0 and mesh 1 -> skin 1 on separate nodes.
    let nodes = root["nodes"]
        .as_array_mut()
        .ok_or_else(|| anyhow::anyhow!("nodes array missing"))?;
    let has_mesh0_skin = nodes
        .iter()
        .any(|n| n.get("mesh").and_then(|v| v.as_u64()) == Some(0) && n.get("skin").is_some());
    if !has_mesh0_skin {
        nodes.push(serde_json::json!({ "name": "Mesh0", "mesh": 0, "skin": 0 }));
    }
    let mesh1_node_idx = nodes.len();
    nodes.push(serde_json::json!({ "name": "Mesh1", "mesh": 1, "skin": 1 }));
    if let Some(scene_nodes) = root
        .get_mut("scenes")
        .and_then(|s| s.get_mut(0))
        .and_then(|s0| s0.get_mut("nodes"))
        .and_then(|n| n.as_array_mut())
    {
        scene_nodes.push(serde_json::json!(mesh1_node_idx));
    }

    let multi_json = serde_json::to_string(&root)?;
    let glb = pack_glb(&multi_json, &bin);
    let loaded = load_skinned_mesh_from_glb(&glb)?;

    assert_eq!(loaded.classification, AvatarStructureClassification::Avatar);
    // Both skins share the same 15 (node, identity-IBM) joints -> deduplicated to 15.
    assert_eq!(loaded.skeleton.joints.len(), 15);
    // First mesh (3 verts) uses skin 0: local [0, 1] -> unified [0, 1].
    assert_eq!(loaded.joints[0], [0, 1, 0, 0]);
    // Second mesh (3 verts) uses skin 1 (reversed): local [0, 1] -> unified [14, 13].
    assert_eq!(loaded.joints[3], [14, 13, 14, 14]);
    Ok(())
}

#[test]
fn mesh_referenced_by_two_skins_fails_closed() -> Result<()> {
    let (json_template, bin) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
        joints_per_vert: [[0, 1, 0, 0]; 3],
        weights_per_vert: [[0.5, 0.5, 0.0, 0.0]; 3],
        include_skin: true,
        skin_joint_count: 15,
        morph_count: 0,
        nodes_json: standard_15_bone_nodes_json(),
        extensions_json: None,
        materials_json: None,
    });

    // Two nodes bind the SAME mesh to different skins -> ambiguous, must reject.
    let mut root: serde_json::Value = serde_json::from_str(&json_template)?;
    let skin1 = root["skins"]
        .get(0)
        .cloned()
        .ok_or_else(|| anyhow!("skins[0] missing"))?;
    root["skins"]
        .as_array_mut()
        .ok_or_else(|| anyhow!("skins array missing"))?
        .push(skin1);
    root["nodes"]
        .as_array_mut()
        .ok_or_else(|| anyhow!("nodes array missing"))?
        .extend([
            serde_json::json!({ "name": "Bind0", "mesh": 0, "skin": 0 }),
            serde_json::json!({ "name": "Conflict", "mesh": 0, "skin": 1 }),
        ]);

    let glb = pack_glb(&serde_json::to_string(&root)?, &bin);
    let err = match load_skinned_mesh_from_glb(&glb) {
        Err(e) => e.to_string(),
        Ok(_) => return Err(anyhow!("expected multi-skin mesh conflict to fail closed")),
    };
    assert!(
        err.contains("multiple skins"),
        "expected mesh/skin conflict detail, got: {err}"
    );
    Ok(())
}

#[test]
fn alchemy_avatar_v1_glb_integrates_liltoon_physbone_rig_and_ma_toggles() -> Result<()> {
    let ext = r#"{
        "ALCHEMY_avatar": {
            "schema_version": 1,
            "title": "MA Integration Avatar",
            "humanoid": {
                "eye_height_m": 1.48,
                "humanBones": {
                    "hips": 0, "spine": 1, "chest": 2, "neck": 3, "head": 4,
                    "leftUpperArm": 5, "leftLowerArm": 6, "leftHand": 7,
                    "rightUpperArm": 8, "rightLowerArm": 9, "rightHand": 10,
                    "leftUpperLeg": 11, "leftLowerLeg": 12, "leftFoot": 13,
                    "rightUpperLeg": 14, "rightLowerLeg": 15, "rightFoot": 16
                }
            },
            "liltoon_materials": {
                "0": {
                    "name": "Body_lilToon",
                    "properties": {
                        "_Color": [1.0, 0.95, 0.9, 1.0],
                        "_UseShadow": 1,
                        "_ShadowBorder": 0.45,
                        "_UseOutline": 1,
                        "_OutlineWidth": 0.04
                    }
                }
            },
            "secondary_chains": [
                {
                    "name": "Hair_PhysBone",
                    "root_node": 4,
                    "anchor_kind": "head",
                    "nodes": [4],
                    "stiffness": 0.9,
                    "damping": 0.35,
                    "gravity": 0.3,
                    "gravity_dir": [0.0, -1.0, 0.0],
                    "limit_angle": 45.0
                }
            ],
            "expressions": [
                {
                    "id": 10,
                    "name": "Smile_MA",
                    "exclusive_group": 1,
                    "default_active": true,
                    "override_blink": "block",
                    "override_mouth": "none",
                    "morph_bindings": [{ "target_name": "Blend_0", "weight": 0.85 }],
                    "submesh_toggles": [{ "submesh_index": 0, "visible": false }]
                }
            ]
        }
    }"#;
    let nodes_17 = r#"[
        {"name":"Hips","children":[1,11,14]},
        {"name":"Spine","children":[2]},
        {"name":"Chest","children":[3,5,8]},
        {"name":"Neck","children":[4]},
        {"name":"Head","translation":[0,0.12,0]},
        {"name":"LeftUpperArm","children":[6]},
        {"name":"LeftLowerArm","children":[7]},
        {"name":"LeftHand"},
        {"name":"RightUpperArm","children":[9]},
        {"name":"RightLowerArm","children":[10]},
        {"name":"RightHand"},
        {"name":"LeftUpperLeg","children":[12]},
        {"name":"LeftLowerLeg","children":[13]},
        {"name":"LeftFoot"},
        {"name":"RightUpperLeg","children":[15]},
        {"name":"RightLowerLeg","children":[16]},
        {"name":"RightFoot"}
    ]"#;
    let (json, bin) = build_skinned_glb_and_bin(&SkinnedFixtureSpec {
        joints_per_vert: [[0, 0, 0, 0]; 3],
        weights_per_vert: [[1.0, 0.0, 0.0, 0.0]; 3],
        include_skin: true,
        skin_joint_count: 17,
        morph_count: 1,
        nodes_json: nodes_17,
        extensions_json: Some(ext),
        materials_json: Some(r#"[{"name":"Body_lilToon"}]"#),
    });
    let glb = pack_glb(&json, &bin);
    let mesh = load_skinned_mesh_from_glb(&glb)?;

    assert_eq!(mesh.classification, AvatarStructureClassification::Avatar);
    assert_eq!(
        mesh.skeleton.source_kind,
        AvatarImportSourceKind::AlchemyAvatar
    );
    assert_eq!(mesh.materials.len(), 1);
    assert_eq!(
        mesh.materials[0].source_kind,
        ImportSourceKind::UnityLilToon
    );
    assert!(mesh.materials[0].material.outline_width > 0.0);

    // PhysBone -> avatar_rig secondary rig
    assert_eq!(mesh.spring_bones.len(), 1);
    let (rig, bindings) = crate::scene::avatar_rig::build_secondary_bone_rig_and_bindings(
        &mesh.skeleton,
        &mesh.spring_bones,
    );
    assert!(rig.bone_count() >= 2);
    assert_eq!(bindings.len(), 1);

    // MA Expression -> AvatarExpressionPool
    assert_eq!(mesh.alchemy_expressions.len(), 1);
    let resolved = crate::scene::avatar_expression::resolve_alchemy_ma_toggles(
        &mesh.alchemy_expressions,
        &mesh.blend_shapes,
        mesh.submeshes.len(),
    );
    assert_eq!(resolved.len(), 1);
    let mut pool = crate::scene::avatar_expression::AvatarExpressionPool::new();
    assert!(pool.register_avatar(42, &mesh.blend_shapes));
    let defs: Vec<_> = resolved.iter().map(|(d, _)| d.clone()).collect();
    pool.register_ma_toggles(42, &defs);
    assert!(pool.set_ma_toggle_state(42, 10, crate::scene::avatar_expression::ToggleState::Active));

    let mut weights = [0.0f32; MAX_AVATAR_MORPH_TARGETS];
    let hidden_mask = pool.step_and_write(
        42,
        crate::voice::control::AudioLevelSnapshot::default(),
        0.016,
        &mut weights,
    );
    assert!((weights[0] - 0.85).abs() < 1e-4);
    assert_eq!(hidden_mask & 1, 1, "submesh 0 must be hidden by MA toggle");
    Ok(())
}
