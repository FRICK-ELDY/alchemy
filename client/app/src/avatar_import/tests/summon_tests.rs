//! Positive avatar summon (`.vrm`/`.glb`/`.gltf`) and non-avatar rejection tests (s-1153).

use std::sync::atomic::Ordering;

use alchemy_protocol::prefab_spawn_prop::Value as PrefabPropVal;
use alchemy_protocol::{edit_field_id as fid, AVATAR_SCHEMA_VERSION_V1};
use alchemy_shared_sim::ComponentKind;
use anyhow::{anyhow, Result};
use glam::Vec3;

use crate::asset_decode_budget::AssetDecodeBudget;

use super::super::pipeline::{
    prepare_and_classify_avatar_drop, upload_and_build_avatar_prefab, AvatarImportFence,
    AvatarImportPrepareError,
};
use super::super::pose::compute_avatar_summon_pose;
use super::fixtures::{
    build_humanoid_avatar_json_and_bin, minimal_1x1_png, pack_glb_bytes, setup_verified_shared,
    spawn_mock_assets_server, TempTestDir,
};

#[test]
fn s1153_vrm_and_glb_avatar_prepare_upload_and_summon_prefab() -> Result<()> {
    let dir = TempTestDir::new("vrm_glb")?;
    let (json, bin) = build_humanoid_avatar_json_and_bin(true, false, None, None);
    let glb = pack_glb_bytes(&json, &bin);
    let expected_blake3 = blake3::hash(&glb).to_hex().to_string();

    for ext in ["vrm", "glb"] {
        let file_path = dir.path().join(format!("MyAvatar.{ext}"));
        std::fs::write(&file_path, &glb)?;

        let mut budget = AssetDecodeBudget::standard();
        let prepared = prepare_and_classify_avatar_drop(&file_path, &mut budget)?;
        assert_eq!(prepared.blake3, expected_blake3);
        assert_eq!(prepared.display_name, "MyAvatar");

        let (assets_url, hits, server) = spawn_mock_assets_server(
            expected_blake3.clone(),
            "ticket-v1-signed".to_string(),
            201,
            None,
        )?;
        let shared = setup_verified_shared(&assets_url);
        let fence = AvatarImportFence::capture(&shared);
        let Some((pos, rot)) =
            compute_avatar_summon_pose(Vec3::new(1.0, 1.6, 2.0), Vec3::new(0.0, -0.3, -1.0), 0.0)
        else {
            return Err(anyhow!("expected valid summon pose"));
        };
        assert!((pos.x - 1.0).abs() < 1e-4);
        assert!(pos.y.abs() < 1e-4, "must ground at floor_y");
        assert!((pos.z - 0.5).abs() < 1e-4, "must place 1.5m ahead along -Z");

        let prefab = upload_and_build_avatar_prefab(
            &shared,
            fence,
            &assets_url,
            "eyJ.super.secret.jwt.token",
            "room-demo",
            "user-alice-123",
            pos,
            rot,
            &prepared,
        )?;
        let _ = server.join();
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert_eq!(prefab.spawn_ticket, "ticket-v1-signed");
        assert_eq!(prefab.nodes.len(), 1);
        assert_eq!(prefab.nodes[0].blake3, "");

        let avatar_comp = prefab
            .components
            .iter()
            .find(|c| c.component_kind == ComponentKind::AvatarRoot.as_u16() as u32)
            .ok_or_else(|| anyhow!("missing AvatarRoot component"))?;
        let owner_prop = avatar_comp
            .props
            .iter()
            .find(|p| p.prop_key == fid::AVATAR_OWNER_SUB)
            .ok_or_else(|| anyhow!("missing AVATAR_OWNER_SUB"))?;
        assert_eq!(
            owner_prop.value,
            Some(PrefabPropVal::BytesVal(b"user-alice-123".to_vec()))
        );
        let uri_prop = avatar_comp
            .props
            .iter()
            .find(|p| p.prop_key == fid::AVATAR_ASSET_URI)
            .ok_or_else(|| anyhow!("missing AVATAR_ASSET_URI"))?;
        assert_eq!(
            uri_prop.value,
            Some(PrefabPropVal::BytesVal(
                format!("alch:///blob/{expected_blake3}").into_bytes()
            ))
        );
        let ver_prop = avatar_comp
            .props
            .iter()
            .find(|p| p.prop_key == fid::AVATAR_SCHEMA_VERSION)
            .ok_or_else(|| anyhow!("missing AVATAR_SCHEMA_VERSION"))?;
        assert_eq!(
            ver_prop.value,
            Some(PrefabPropVal::U32Val(AVATAR_SCHEMA_VERSION_V1))
        );

        let kinds: Vec<u32> = prefab.components.iter().map(|c| c.component_kind).collect();
        assert!(kinds.contains(&(ComponentKind::ObjectRoot.as_u16() as u32)));
        assert!(kinds.contains(&(ComponentKind::BoxCollider.as_u16() as u32)));
        assert!(kinds.contains(&(ComponentKind::Grabbable.as_u16() as u32)));
        assert!(kinds.contains(&(ComponentKind::LilToonMaterial.as_u16() as u32)));
    }
    Ok(())
}

#[test]
fn s1153_gltf_packs_external_bin_and_png_into_self_contained_glb_and_summons() -> Result<()> {
    let dir = TempTestDir::new("gltf_pack")?;
    let (json, bin) =
        build_humanoid_avatar_json_and_bin(true, false, Some("mesh.bin"), Some("tex.png"));
    std::fs::write(dir.path().join("mesh.bin"), &bin)?;
    std::fs::write(dir.path().join("tex.png"), minimal_1x1_png()?)?;
    let gltf_path = dir.path().join("sample.gltf");
    std::fs::write(&gltf_path, json.as_bytes())?;

    let mut budget = AssetDecodeBudget::standard();
    let prepared = prepare_and_classify_avatar_drop(&gltf_path, &mut budget)?;
    assert_eq!(&prepared.normalized_glb[0..4], b"glTF");
    assert_eq!(prepared.blake3.len(), 64);
    assert!(prepared.mesh.classification.is_avatar());
    Ok(())
}

#[test]
fn s1153_non_avatar_glb_is_rejected_without_avatar_summon() -> Result<()> {
    let dir = TempTestDir::new("non_avatar")?;

    let (json_static, bin_static) = build_humanoid_avatar_json_and_bin(false, false, None, None);
    let static_path = dir.path().join("crate.glb");
    std::fs::write(&static_path, pack_glb_bytes(&json_static, &bin_static))?;
    let mut budget = AssetDecodeBudget::standard();
    let err = match prepare_and_classify_avatar_drop(&static_path, &mut budget) {
        Err(e) => e,
        Ok(_) => return Err(anyhow!("static mesh must not classify as avatar")),
    };
    match err {
        AvatarImportPrepareError::NonAvatar(msg) => {
            assert!(msg.contains("SkinnedMesh"), "unexpected msg: {msg}");
        }
        other => return Err(anyhow!("expected NonAvatar, got {other:?}")),
    }

    let (json_partial, bin_partial) = build_humanoid_avatar_json_and_bin(true, true, None, None);
    let partial_path = dir.path().join("partial.glb");
    std::fs::write(&partial_path, pack_glb_bytes(&json_partial, &bin_partial))?;
    let mut budget2 = AssetDecodeBudget::standard();
    let err2 = match prepare_and_classify_avatar_drop(&partial_path, &mut budget2) {
        Err(e) => e,
        Ok(_) => return Err(anyhow!("partial skeleton must not classify as avatar")),
    };
    match err2 {
        AvatarImportPrepareError::NonAvatar(msg) => {
            assert!(msg.contains("missing bones"), "unexpected msg: {msg}");
            assert!(msg.contains("head"), "should list missing head bone: {msg}");
        }
        other => return Err(anyhow!("expected NonAvatar, got {other:?}")),
    }
    Ok(())
}
