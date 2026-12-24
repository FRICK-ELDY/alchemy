//! Tests for `LilToonMaterial` texture slots, `NormalScale`, `MainUvScaleOffset`, and fail-closed fallbacks (s-1044).

use alchemy_protocol::edit_field_id;
use alchemy_protocol::texture_color_space;
use alchemy_shared_sim::{
    ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore, TextureColorSpace,
};

use super::{EntityMaterialSlot, MaterialTableCpu, TextureCacheKey};

fn spawn_mesh_renderer_with_lil_toon() -> SceneStore {
    let mut store = SceneStore::new();
    let ts = OpTimestamp::new(1, 1);
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 1,
            parent: None,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 2,
            parent: None,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 2,
            component_id: 3901,
            kind: ComponentKind::LilToonMaterial,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 1,
            component_id: 100,
            kind: ComponentKind::MeshRenderer,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 100,
            prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
            value: PropValue::ComponentRef(3901),
            ts,
        })
        .is_success());
    store
}

#[test]
fn lil_toon_texture_slots_normal_scale_uv_st_and_fail_closed_fallbacks() {
    let mut store = spawn_mesh_renderer_with_lil_toon();
    let ts = OpTimestamp::new(2, 1);

    let make_uri = |byte: u8| -> Vec<u8> {
        let hex = alchemy_protocol::encode_blake3_hex_32(&[byte; 32]);
        format!("alch:///blob/{hex}").into_bytes()
    };

    // Entity 10: 5 valid Texture2D components (base, normal, shadow_mask, emission, alpha_mask)
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 10,
            parent: None,
            ts,
        })
        .is_success());
    let tex_defs = [
        (501u64, 0x11u8, texture_color_space::SRGB),
        (502, 0x22, texture_color_space::LINEAR),
        (503, 0x33, texture_color_space::LINEAR),
        (504, 0x44, texture_color_space::SRGB),
        (505, 0x55, texture_color_space::LINEAR),
    ];
    for (cid, hash_byte, cs) in tex_defs {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner: 10,
                component_id: cid,
                kind: ComponentKind::Texture2D,
                ts,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::TEXTURE_2D_ASSET_URI,
                value: PropValue::Bytes(make_uri(hash_byte)),
                ts,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::TEXTURE_2D_COLOR_SPACE,
                value: PropValue::U32(cs),
                ts,
            })
            .is_success());
    }

    for (prop_key, value) in [
        (
            edit_field_id::LILTOON_BASE_COLOR_TEX,
            PropValue::ComponentRef(501),
        ),
        (
            edit_field_id::LILTOON_NORMAL_TEX,
            PropValue::ComponentRef(502),
        ),
        (
            edit_field_id::LILTOON_SHADOW_MASK_TEX,
            PropValue::ComponentRef(503),
        ),
        (
            edit_field_id::LILTOON_EMISSION_TEX,
            PropValue::ComponentRef(504),
        ),
        (
            edit_field_id::LILTOON_ALPHA_MASK_TEX,
            PropValue::ComponentRef(505),
        ),
        (edit_field_id::LILTOON_NORMAL_SCALE, PropValue::F32(1.4)),
        (
            edit_field_id::LILTOON_MAIN_UV_SCALE_OFFSET,
            PropValue::F32x4([2.0, 3.0, 0.25, -0.5]),
        ),
    ] {
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: 3901,
                prop_key,
                value,
                ts,
            })
            .is_success());
    }

    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));

    let EntityMaterialSlot::Toon(slot) = table.resolve_entity(1) else {
        panic!("expected Toon slot");
    };
    let u = table.toon_slots()[slot as usize];
    assert!((u.lighting_params[3] - 1.4).abs() < 1e-6);
    assert_eq!(u.main_uv_st, [2.0, 3.0, 0.25, -0.5]);

    let slots = table.resolve_entity_toon_textures(1);
    assert_eq!(
        slots.base_color,
        Some(TextureCacheKey::new([0x11; 32], TextureColorSpace::Srgb))
    );
    assert_eq!(
        slots.normal,
        Some(TextureCacheKey::new([0x22; 32], TextureColorSpace::Linear))
    );
    assert_eq!(
        slots.shadow_mask,
        Some(TextureCacheKey::new([0x33; 32], TextureColorSpace::Linear))
    );
    assert_eq!(
        slots.emission,
        Some(TextureCacheKey::new([0x44; 32], TextureColorSpace::Srgb))
    );
    assert_eq!(
        slots.alpha_mask,
        Some(TextureCacheKey::new([0x55; 32], TextureColorSpace::Linear))
    );

    // Fail-closed cases:
    // (1) Disabling Normal Texture2D (502) clears only normal slot to None.
    let ts3 = OpTimestamp::new(3, 1);
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            component_id: 502,
            enabled: false,
            ts: ts3,
        })
        .is_success());
    // (2) Corrupting ShadowMask Texture2D (503) URI clears shadow_mask to None.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 503,
            prop_key: edit_field_id::TEXTURE_2D_ASSET_URI,
            value: PropValue::Bytes(b"not-an-alch-uri".to_vec()),
            ts: ts3,
        })
        .is_success());
    // (3) Wrong-role ref on EmissionTex (pointing to MeshRenderer 100) clears emission to None.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 3901,
            prop_key: edit_field_id::LILTOON_EMISSION_TEX,
            value: PropValue::ComponentRef(100),
            ts: ts3,
        })
        .is_success());
    // (4) Unsetting AlphaMaskTex (0) clears alpha_mask to None.
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 3901,
            prop_key: edit_field_id::LILTOON_ALPHA_MASK_TEX,
            value: PropValue::ComponentRef(0),
            ts: ts3,
        })
        .is_success());

    assert!(table.sync_from_scene(&store, None, None));
    let degraded = table.resolve_entity_toon_textures(1);
    assert_eq!(
        degraded.base_color,
        Some(TextureCacheKey::new([0x11; 32], TextureColorSpace::Srgb))
    );
    assert_eq!(degraded.normal, None);
    assert_eq!(degraded.shadow_mask, None);
    assert_eq!(degraded.emission, None);
    assert_eq!(degraded.alpha_mask, None);
    assert_eq!(degraded.matcap, None);
}

#[test]
fn lil_toon_rim_matcap_specular_uniform_resolution_and_matcap_tex_slot() {
    use alchemy_protocol::matcap_blend_mode;

    let mut store = spawn_mesh_renderer_with_lil_toon();
    let ts = OpTimestamp::new(2, 1);

    // Default material (new s-1045 fields unset) resolves to backwards-compatible defaults.
    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));
    let EntityMaterialSlot::Toon(slot0) = table.resolve_entity(1) else {
        panic!("expected Toon slot");
    };
    let u0 = table.toon_slots()[slot0 as usize];
    assert_eq!(u0.rim_params, [0.0, 1.0, 0.0, 0.0]);
    assert_eq!(u0.matcap_color, [1.0, 1.0, 1.0, super::MATCAP_BLEND_ADD]);
    assert_eq!(u0.specular_color, [1.0, 1.0, 1.0, 0.0]);
    assert_eq!(u0.specular_params, [0.5, 0.1, 0.0, 1.0]);
    assert_eq!(table.resolve_entity_toon_textures(1).matcap, None);

    // Attach a Texture2D for MatCapTex and edit all s-1045 rim / MatCap / specular properties.
    let hex = alchemy_protocol::encode_blake3_hex_32(&[0x66; 32]);
    let uri = format!("alch:///blob/{hex}").into_bytes();
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 10,
            parent: None,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 10,
            component_id: 506,
            kind: ComponentKind::Texture2D,
            ts,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 506,
            prop_key: edit_field_id::TEXTURE_2D_ASSET_URI,
            value: PropValue::Bytes(uri),
            ts,
        })
        .is_success());

    for (prop_key, value) in [
        (
            edit_field_id::LILTOON_RIM_COLOR,
            PropValue::F32x4([0.2, 0.6, 1.0, 1.0]),
        ),
        (edit_field_id::LILTOON_RIM_STRENGTH, PropValue::F32(1.8)),
        (edit_field_id::LILTOON_RIM_POWER, PropValue::F32(8.0)),
        (edit_field_id::LILTOON_RIM_BORDER, PropValue::F32(0.35)),
        (edit_field_id::LILTOON_RIM_BLUR, PropValue::F32(0.15)),
        (edit_field_id::LILTOON_RIM_DIR_MASK, PropValue::F32(0.8)),
        (
            edit_field_id::LILTOON_RIM_SHADE_STRENGTH,
            PropValue::F32(0.45),
        ),
        (
            edit_field_id::LILTOON_MATCAP_TEX,
            PropValue::ComponentRef(506),
        ),
        (
            edit_field_id::LILTOON_MATCAP_COLOR,
            PropValue::F32x4([0.9, 0.7, 0.5, 1.0]),
        ),
        (edit_field_id::LILTOON_MATCAP_STRENGTH, PropValue::F32(1.25)),
        (
            edit_field_id::LILTOON_MATCAP_BLEND_MODE,
            PropValue::U32(matcap_blend_mode::SCREEN),
        ),
        (
            edit_field_id::LILTOON_MATCAP_MASK_STRENGTH,
            PropValue::F32(0.6),
        ),
        (
            edit_field_id::LILTOON_SPECULAR_COLOR,
            PropValue::F32x4([1.0, 0.9, 0.75, 1.0]),
        ),
        (
            edit_field_id::LILTOON_SPECULAR_STRENGTH,
            PropValue::F32(2.2),
        ),
        (edit_field_id::LILTOON_SPECULAR_BORDER, PropValue::F32(0.7)),
        (edit_field_id::LILTOON_SPECULAR_BLUR, PropValue::F32(0.05)),
        (
            edit_field_id::LILTOON_SPECULAR_METALLIC,
            PropValue::F32(0.65),
        ),
    ] {
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: 3901,
                prop_key,
                value,
                ts,
            })
            .is_success());
    }

    assert!(table.sync_from_scene(&store, None, None));
    let EntityMaterialSlot::Toon(slot1) = table.resolve_entity(1) else {
        panic!("expected Toon slot");
    };
    let u = table.toon_slots()[slot1 as usize];
    assert_eq!(u.rim_color, [0.2, 0.6, 1.0, 8.0]);
    assert!((u.toon_params[2] - 1.8).abs() < 1e-6);
    assert!((u.toon_params[3] - 1.25).abs() < 1e-6);
    assert_eq!(u.rim_params, [0.35, 0.15, 0.8, 0.45]);
    assert_eq!(u.matcap_color, [0.9, 0.7, 0.5, super::MATCAP_BLEND_SCREEN]);
    assert_eq!(u.specular_color, [1.0, 0.9, 0.75, 2.2]);
    assert_eq!(u.specular_params, [0.7, 0.05, 0.65, 0.6]);
    assert_eq!(
        table.resolve_entity_toon_textures(1).matcap,
        Some(TextureCacheKey::new([0x66; 32], TextureColorSpace::Srgb))
    );

    // Pending edit preview on MatCap blend mode (Multiply) reflects immediately without scene mutation.
    let mut pending = alchemy_client_core::pending_edits::PendingEditOverlay::default();
    pending.push(
        77,
        alchemy_client_core::pending_edits::PendingEditOp::SetComponentField {
            entity_id: 2,
            component_id: 3901,
            field_id: edit_field_id::LILTOON_MATCAP_BLEND_MODE,
            value: PropValue::U32(matcap_blend_mode::MULTIPLY),
        },
    );
    assert!(table.sync_from_scene(&store, Some(&pending), None));
    let EntityMaterialSlot::Toon(slot2) = table.resolve_entity(1) else {
        panic!("expected Toon slot");
    };
    assert_eq!(
        table.toon_slots()[slot2 as usize].matcap_color[3],
        super::MATCAP_BLEND_MULTIPLY
    );
}
