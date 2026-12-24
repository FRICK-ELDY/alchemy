//! Tests for `LilToonMaterial` `RenderMode`, `CullMode`, `AlphaCutoff`, `Outline*`,
//! `OutlineWidthMaskTex`, and `PendingEditOverlay` / `InspectorDraft` dirty sync (s-1046).

use alchemy_client_core::pending_edits::{PendingEditOp, PendingEditOverlay};
use alchemy_protocol::{
    edit_field_id, liltoon_cull_mode, liltoon_render_mode, texture_color_space,
};
use alchemy_shared_sim::{
    ComponentKind, CrdtOp, LilToonCullMode, LilToonRenderMode, OpTimestamp, PropValue, SceneStore,
    TextureColorSpace,
};

use super::{EntityMaterialSlot, MaterialTableCpu, TextureCacheKey};

fn spawn_mesh_renderer_with_lil_toon() -> SceneStore {
    let mut store = SceneStore::new();
    let ts = OpTimestamp::new(1, 1);
    for node in [1, 2] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                node,
                parent: None,
                ts,
            })
            .is_success());
    }
    for (owner, component_id, kind) in [
        (2, 3901, ComponentKind::LilToonMaterial),
        (1, 100, ComponentKind::MeshRenderer),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner,
                component_id,
                kind,
                ts,
            })
            .is_success());
    }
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
fn lil_toon_render_mode_cull_mode_alpha_cutoff_outline_and_mask_sync() {
    let mut store = spawn_mesh_renderer_with_lil_toon();
    let ts = OpTimestamp::new(2, 1);
    for (prop_key, value) in [
        (
            edit_field_id::LILTOON_RENDER_MODE,
            PropValue::U32(liltoon_render_mode::CUTOUT),
        ),
        (
            edit_field_id::LILTOON_CULL_MODE,
            PropValue::U32(liltoon_cull_mode::OFF),
        ),
        (edit_field_id::LILTOON_ALPHA_CUTOFF, PropValue::F32(0.35)),
        (
            edit_field_id::LILTOON_OUTLINE_COLOR,
            PropValue::F32x4([0.2, 0.1, 0.4, 1.0]),
        ),
        (edit_field_id::LILTOON_OUTLINE_WIDTH, PropValue::F32(0.0)),
        (
            edit_field_id::LILTOON_OUTLINE_DISTANCE_SCALE,
            PropValue::F32(0.75),
        ),
        (
            edit_field_id::LILTOON_OUTLINE_BASE_COLOR_MIX,
            PropValue::F32(0.5),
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
        panic!("expected Toon slot for LilToonMaterial");
    };
    let u = table.toon_slots()[slot as usize];
    assert_eq!(u.outline_color, [0.2, 0.1, 0.4, 0.0]);
    assert_eq!(
        u.alpha_outline_params,
        [0.35, super::TOON_RENDER_MODE_CUTOUT, 0.75, 0.5]
    );
    let variant = table.resolve_entity_toon_variant(1);
    assert_eq!(variant.render_mode, LilToonRenderMode::Cutout);
    assert_eq!(variant.cull_mode, LilToonCullMode::Off);
    assert_eq!(table.resolve_entity_toon_outline_width(1), 0.0);

    // Valid OutlineWidthMaskTex Texture2D resolves as Linear; wrong-role ComponentRef fails closed.
    let ts_tex = OpTimestamp::new(3, 1);
    let uri = format!(
        "alch:///blob/{}",
        alchemy_protocol::encode_blake3_hex_32(&[0x77; 32])
    )
    .into_bytes();
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 2,
            component_id: 3701,
            kind: ComponentKind::Texture2D,
            ts: ts_tex,
        })
        .is_success());
    for (cid, key, val) in [
        (
            3701,
            edit_field_id::TEXTURE_2D_ASSET_URI,
            PropValue::Bytes(uri),
        ),
        (
            3701,
            edit_field_id::TEXTURE_2D_COLOR_SPACE,
            PropValue::U32(texture_color_space::LINEAR),
        ),
        (
            3901,
            edit_field_id::LILTOON_OUTLINE_WIDTH_MASK_TEX,
            PropValue::ComponentRef(3701),
        ),
    ] {
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: key,
                value: val,
                ts: ts_tex,
            })
            .is_success());
    }
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(
        table.resolve_entity_toon_textures(1).outline_width_mask,
        Some(TextureCacheKey::new([0x77; 32], TextureColorSpace::Linear))
    );

    let ts_bad = OpTimestamp::new(4, 1);
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 3901,
            prop_key: edit_field_id::LILTOON_OUTLINE_WIDTH_MASK_TEX,
            value: PropValue::ComponentRef(100),
            ts: ts_bad,
        })
        .is_success());
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(
        table.resolve_entity_toon_textures(1).outline_width_mask,
        None
    );

    // PendingEditOverlay + InspectorDraft::Scalar dirty detection updates variant & outline width live.
    let mut pending = PendingEditOverlay::default();
    pending.push(
        91,
        PendingEditOp::SetComponentField {
            entity_id: 2,
            component_id: 3901,
            field_id: edit_field_id::LILTOON_RENDER_MODE,
            value: PropValue::U32(liltoon_render_mode::TRANSPARENT),
        },
    );
    assert!(table.sync_from_scene(&store, Some(&pending), None));
    assert_eq!(
        table.resolve_entity_toon_variant(1).render_mode,
        LilToonRenderMode::Transparent
    );
    assert!(!table.sync_from_scene(&store, Some(&pending), None));

    let draft = crate::spatial_lens::frame_view::InspectorDraft::Scalar {
        entity_id: 2,
        component_id: Some(3901),
        field_id: edit_field_id::LILTOON_OUTLINE_WIDTH,
        sub_slot: 0,
        binding: 0,
        start_u: 0.0,
        base_value: 0.0,
        current_value: 0.025,
    };
    assert!(table.sync_from_scene(&store, Some(&pending), Some(&draft)));
    assert!((table.resolve_entity_toon_outline_width(1) - 0.025).abs() < 1e-6);
}
