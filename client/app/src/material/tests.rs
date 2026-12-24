use super::*;

#[test]
fn material_pbs_uniform_matches_wgsl_alignment_and_size() {
    assert_eq!(std::mem::size_of::<MaterialPbsUniform>(), 48);
    assert_eq!(std::mem::size_of::<MaterialPbsUniform>() % 16, 0);
    assert_eq!(
        std::mem::offset_of!(MaterialPbsUniform, base_color_factor),
        0
    );
    assert_eq!(
        std::mem::offset_of!(MaterialPbsUniform, emissive_factor),
        16
    );
    assert_eq!(std::mem::offset_of!(MaterialPbsUniform, pbr_params), 32);
}

#[test]
fn material_pbs_sanitizes_zero_roughness_and_non_finite() {
    let dirty = MaterialPbsUniform {
        base_color_factor: [-1.0, f32::NAN, 5.0, 2.5],
        emissive_factor: [-0.5, f32::NEG_INFINITY, 1e20, 99.0],
        pbr_params: [1.5, 0.0, -0.2, f32::NAN],
    };
    let clean = dirty.sanitized();

    assert_eq!(clean.base_color_factor, [0.0, 1.0, 1.0, 1.0]);
    assert_eq!(clean.emissive_factor, [0.0, 0.0, MAX_EMISSIVE, 0.0]);
    assert_eq!(clean.pbr_params[0], 1.0); // metallic clamped to 1.0
    assert_eq!(clean.pbr_params[1], MIN_ROUGHNESS); // roughness >= 0.04
    assert_eq!(clean.pbr_params[2], 0.0); // ao clamped to 0.0
    assert_eq!(clean.pbr_params[3], 1.0); // NaN normal_scale → 1.0

    // Non-finite roughness / metallic fall back safely.
    let nan_pbr = MaterialPbsUniform {
        pbr_params: [f32::NAN, f32::INFINITY, f32::NAN, -1.0],
        ..Default::default()
    }
    .sanitized();
    assert_eq!(nan_pbr.pbr_params, [0.0, 0.5, 1.0, 0.0]);
}

#[test]
fn material_toon_uniform_matches_wgsl_alignment_and_size() {
    assert_eq!(std::mem::size_of::<MaterialToonUniform>(), 240);
    assert_eq!(std::mem::size_of::<MaterialToonUniform>() % 16, 0);
    assert_eq!(
        std::mem::offset_of!(MaterialToonUniform, base_color_factor),
        0
    );
    assert_eq!(std::mem::offset_of!(MaterialToonUniform, shade_color), 16);
    assert_eq!(std::mem::offset_of!(MaterialToonUniform, rim_color), 32);
    assert_eq!(
        std::mem::offset_of!(MaterialToonUniform, emissive_factor),
        48
    );
    assert_eq!(std::mem::offset_of!(MaterialToonUniform, outline_color), 64);
    assert_eq!(std::mem::offset_of!(MaterialToonUniform, toon_params), 80);
    assert_eq!(std::mem::offset_of!(MaterialToonUniform, matcap_color), 96);
    assert_eq!(
        std::mem::offset_of!(MaterialToonUniform, shade_2nd_color),
        112
    );
    assert_eq!(
        std::mem::offset_of!(MaterialToonUniform, shade_2nd_params),
        128
    );
    assert_eq!(
        std::mem::offset_of!(MaterialToonUniform, lighting_params),
        144
    );
    assert_eq!(std::mem::offset_of!(MaterialToonUniform, main_uv_st), 160);
    assert_eq!(std::mem::offset_of!(MaterialToonUniform, rim_params), 176);
    assert_eq!(
        std::mem::offset_of!(MaterialToonUniform, specular_color),
        192
    );
    assert_eq!(
        std::mem::offset_of!(MaterialToonUniform, specular_params),
        208
    );
    assert_eq!(
        std::mem::offset_of!(MaterialToonUniform, alpha_outline_params),
        224
    );
}

#[test]
fn material_toon_sanitizes_boundaries_and_non_finite() {
    let dirty = MaterialToonUniform {
        base_color_factor: [-1.0, f32::NAN, 3.0, 2.0],
        shade_color: [2.0, -0.5, f32::INFINITY, -1.0],
        rim_color: [-0.2, 5.0, f32::NAN, 0.0],
        emissive_factor: [-1.0, 1e12, f32::NAN, 42.0],
        outline_color: [2.0, -1.0, f32::NEG_INFINITY, 10.0],
        toon_params: [-5.0, 0.0, 99.0, -1.0],
        matcap_color: [f32::NAN, 2.0, -1.0, 7.0],
        shade_2nd_color: [-0.5, 2.5, f32::NAN, 3.0],
        shade_2nd_params: [5.0, 0.0, -0.5, 4.0],
        lighting_params: [0.8, 0.2, -1.0, 99.0],
        main_uv_st: [5000.0, -5000.0, f32::NAN, f32::INFINITY],
        rim_params: [-0.5, 0.0, 2.5, -1.0],
        specular_color: [-1.0, 2.0, f32::NAN, 99.0],
        specular_params: [2.0, 0.0, -0.5, 3.0],
        alpha_outline_params: [1.5, 9.0, -0.5, 2.0],
    };
    let clean = dirty.sanitized();

    assert_eq!(clean.base_color_factor, [0.0, 1.0, 1.0, 1.0]);
    assert_eq!(clean.shade_color, [1.0, 0.0, 0.65, 0.0]);
    assert_eq!(clean.rim_color, [0.0, 1.0, 1.0, 0.5]);
    assert_eq!(clean.emissive_factor, [0.0, MAX_EMISSIVE, 0.0, 0.0]);
    assert_eq!(clean.outline_color, [1.0, 0.0, 0.08, MAX_OUTLINE_WIDTH]);
    assert_eq!(clean.toon_params, [-1.0, MIN_SHADE_BLUR, 4.0, 0.0]);
    // Unknown MatCap blend mode (7.0) fails closed to MATCAP_BLEND_ADD (0.0).
    assert_eq!(clean.matcap_color, [1.0, 1.0, 0.0, MATCAP_BLEND_ADD]);
    assert_eq!(clean.shade_2nd_color, [0.0, 1.0, 0.42, 1.0]);
    assert_eq!(clean.shade_2nd_params, [1.0, MIN_SHADE_BLUR, 0.0, 1.0]);
    // light_max_limit (0.2) < light_min_limit (0.8) clamps up to light_min_limit (0.8);
    // normal_scale (99.0) clamps to MAX_NORMAL_SCALE (2.0).
    assert_eq!(clean.lighting_params, [0.8, 0.8, 0.0, MAX_NORMAL_SCALE]);
    assert_eq!(clean.main_uv_st, [MAX_UV_ST, -MAX_UV_ST, 0.0, 0.0]);
    assert_eq!(clean.rim_params, [0.0, MIN_SHADE_BLUR, 1.0, 0.0]);
    assert_eq!(clean.specular_color, [0.0, 1.0, 1.0, MAX_SPECULAR_STRENGTH]);
    assert_eq!(clean.specular_params, [1.0, MIN_SHADE_BLUR, 0.0, 1.0]);
    assert_eq!(
        clean.alpha_outline_params,
        [1.0, TOON_RENDER_MODE_OPAQUE, 0.0, 1.0]
    );

    // Valid MatCap blend modes (0=Add, 1=Multiply, 2=Screen) are preserved; unknown/NaN fail closed to Add.
    for (raw, expected) in [
        (MATCAP_BLEND_ADD, MATCAP_BLEND_ADD),
        (MATCAP_BLEND_MULTIPLY, MATCAP_BLEND_MULTIPLY),
        (MATCAP_BLEND_SCREEN, MATCAP_BLEND_SCREEN),
        (-1.0, MATCAP_BLEND_ADD),
        (1.5, MATCAP_BLEND_ADD),
        (3.0, MATCAP_BLEND_ADD),
        (f32::NAN, MATCAP_BLEND_ADD),
        (f32::INFINITY, MATCAP_BLEND_ADD),
    ] {
        let u = MaterialToonUniform {
            matcap_color: [1.0, 1.0, 1.0, raw],
            ..Default::default()
        }
        .sanitized();
        assert_eq!(u.matcap_color[3], expected, "matcap_blend raw={raw}");
    }

    // Valid render modes (0=Opaque, 1=Cutout, 2=Transparent) are preserved; unknown/NaN fail closed to Opaque (s-1046).
    for (raw, expected) in [
        (TOON_RENDER_MODE_OPAQUE, TOON_RENDER_MODE_OPAQUE),
        (TOON_RENDER_MODE_CUTOUT, TOON_RENDER_MODE_CUTOUT),
        (TOON_RENDER_MODE_TRANSPARENT, TOON_RENDER_MODE_TRANSPARENT),
        (-1.0, TOON_RENDER_MODE_OPAQUE),
        (1.5, TOON_RENDER_MODE_OPAQUE),
        (3.0, TOON_RENDER_MODE_OPAQUE),
        (f32::NAN, TOON_RENDER_MODE_OPAQUE),
        (f32::INFINITY, TOON_RENDER_MODE_OPAQUE),
    ] {
        let u = MaterialToonUniform {
            alpha_outline_params: [0.5, raw, 0.0, 0.0],
            ..Default::default()
        }
        .sanitized();
        assert_eq!(u.alpha_outline_params[1], expected, "render_mode raw={raw}");
    }

    // Non-finite fallbacks for all w / toon_params / s-1043 / s-1044 / s-1045 / s-1046 channels.
    let nan_toon = MaterialToonUniform {
        base_color_factor: [1.0, 1.0, 1.0, f32::NAN],
        shade_color: [0.5, 0.5, 0.5, f32::INFINITY],
        rim_color: [1.0, 1.0, 1.0, f32::NAN],
        outline_color: [0.1, 0.1, 0.1, f32::NEG_INFINITY],
        toon_params: [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN],
        shade_2nd_color: [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN],
        shade_2nd_params: [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN],
        lighting_params: [f32::NAN, MAX_LIGHT_LIMIT + 50.0, f32::NAN, f32::INFINITY],
        main_uv_st: [f32::NAN, f32::NEG_INFINITY, f32::INFINITY, f32::NAN],
        rim_params: [f32::NAN, f32::NEG_INFINITY, f32::INFINITY, f32::NAN],
        specular_color: [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN],
        specular_params: [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN],
        alpha_outline_params: [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN],
        ..Default::default()
    }
    .sanitized();
    assert_eq!(nan_toon.base_color_factor[3], 1.0);
    assert_eq!(nan_toon.shade_color[3], 1.0);
    assert_eq!(nan_toon.rim_color[3], 4.0);
    assert_eq!(nan_toon.outline_color[3], 0.0);
    assert_eq!(nan_toon.toon_params, [0.0, 0.08, 0.0, 0.0]);
    assert_eq!(nan_toon.shade_2nd_color, [0.42, 0.42, 0.42, 0.0]);
    assert_eq!(nan_toon.shade_2nd_params, [-0.25, 0.1, 0.0, 1.0]);
    assert_eq!(nan_toon.lighting_params, [0.05, MAX_LIGHT_LIMIT, 1.0, 1.0]);
    assert_eq!(nan_toon.main_uv_st, [1.0, 1.0, 0.0, 0.0]);
    assert_eq!(nan_toon.rim_params, [0.0, 1.0, 0.0, 0.0]);
    assert_eq!(nan_toon.specular_color, [1.0, 1.0, 1.0, 0.0]);
    assert_eq!(nan_toon.specular_params, [0.5, 0.1, 0.0, 1.0]);
    assert_eq!(
        nan_toon.alpha_outline_params,
        [0.5, TOON_RENDER_MODE_OPAQUE, 0.0, 0.0]
    );
}

#[test]
fn s18_per_entity_pbs_metal_and_toon_emissive_coexist_independently() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

    let mut store = SceneStore::new();
    assert!(store.seed_node(10, None));
    assert!(store.seed_node(20, None));
    assert!(store.seed_node(30, None)); // no material -> default PBS slot 0

    // Entity 10: PBS metallic sphere (high metallic, low roughness).
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(1, 1),
        component_id: 100,
        owner: 10,
        kind: ComponentKind::Material,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(2, 1),
        component_id: 100,
        prop_key: edit_field_id::MATERIAL_SHADER,
        value: PropValue::U32(0),
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(3, 1),
        component_id: 100,
        prop_key: edit_field_id::MATERIAL_METALLIC,
        value: PropValue::F32(0.95),
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(4, 1),
        component_id: 100,
        prop_key: edit_field_id::MATERIAL_ROUGHNESS,
        value: PropValue::F32(0.08),
    });

    // Entity 20: Toon emissive box (shader=1, high emissive).
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(5, 1),
        component_id: 200,
        owner: 20,
        kind: ComponentKind::Material,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(6, 1),
        component_id: 200,
        prop_key: edit_field_id::MATERIAL_SHADER,
        value: PropValue::U32(1),
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(7, 1),
        component_id: 200,
        prop_key: edit_field_id::MATERIAL_EMISSIVE_RGBA,
        value: PropValue::F32x4([0.2, 0.8, 1.0, 3.0]),
    });

    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));

    let EntityMaterialSlot::Pbs(pbs_slot) = table.resolve_entity(10) else {
        panic!("entity 10 must resolve to PBS");
    };
    assert_ne!(pbs_slot, 0);
    let pbs = table.pbs_slots()[pbs_slot as usize];
    assert!((pbs.pbr_params[0] - 0.95).abs() < 1e-5);
    assert!((pbs.pbr_params[1] - 0.08).abs() < 1e-5);

    let EntityMaterialSlot::Toon(toon_slot) = table.resolve_entity(20) else {
        panic!("entity 20 must resolve to Toon");
    };
    assert_ne!(toon_slot, 0);
    let toon = table.toon_slots()[toon_slot as usize];
    assert!((toon.emissive_factor[0] - 0.6).abs() < 1e-5);
    assert!((toon.emissive_factor[1] - 2.4).abs() < 1e-5);
    assert!((toon.emissive_factor[2] - 3.0).abs() < 1e-5);

    // Unassigned entity uses default PBS slot 0.
    assert_eq!(table.resolve_entity(30), EntityMaterialSlot::Pbs(0));
}

#[test]
fn s18_unchanged_scene_generation_skips_material_rebuild() {
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};

    let mut store = SceneStore::new();
    assert!(store.seed_node(1, None));
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(1, 1),
        component_id: 10,
        owner: 1,
        kind: ComponentKind::Material,
    });

    let mut table = MaterialTableCpu::default();
    assert!(table.sync_from_scene(&store, None, None));
    assert_eq!(table.rebuild_count(), 1);

    // Repeated calls with unchanged scene must skip rebuild & GPU upload.
    for _ in 0..10 {
        assert!(!table.sync_from_scene(&store, None, None));
    }
    assert_eq!(table.rebuild_count(), 1);
}

#[test]
fn s18_draft_and_pending_preview_apply_and_rollback_on_reject() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

    let mut store = SceneStore::new();
    assert!(store.seed_node(1, None));
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(1, 1),
        component_id: 10,
        owner: 1,
        kind: ComponentKind::Material,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(2, 1),
        component_id: 10,
        prop_key: edit_field_id::MATERIAL_METALLIC,
        value: PropValue::F32(0.1),
    });

    let mut table = MaterialTableCpu::default();
    let mut pending = alchemy_client_core::pending_edits::PendingEditOverlay::default();
    pending.push(
        99,
        alchemy_client_core::pending_edits::PendingEditOp::SetComponentField {
            entity_id: 1,
            component_id: 10,
            field_id: edit_field_id::MATERIAL_METALLIC,
            value: PropValue::F32(0.85),
        },
    );

    // Pending edit reflects immediately.
    assert!(table.sync_from_scene(&store, Some(&pending), None));
    let EntityMaterialSlot::Pbs(slot) = table.resolve_entity(1) else {
        panic!("expected PBS");
    };
    assert!((table.pbs_slots()[slot as usize].pbr_params[0] - 0.85).abs() < 1e-5);

    // Reject removes pending entry -> automatically reverts to committed 0.1.
    assert!(pending.remove(99));
    assert!(table.sync_from_scene(&store, Some(&pending), None));
    let EntityMaterialSlot::Pbs(slot2) = table.resolve_entity(1) else {
        panic!("expected PBS");
    };
    assert!((table.pbs_slots()[slot2 as usize].pbr_params[0] - 0.1).abs() < 1e-5);
}

#[test]
fn s24_volatile_emissive_override_applies_without_mutating_scene() {
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, SceneStore};
    use std::collections::HashMap;

    let mut store = SceneStore::new();
    assert!(store.seed_node(1, None));
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(1, 1),
        component_id: 10,
        owner: 1,
        kind: ComponentKind::Material,
    });
    let rev_before = store.mutation_rev();

    let mut table = MaterialTableCpu::default();
    let mut overrides = HashMap::new();
    overrides.insert(10u64, [2.0, 0.5, 0.25]);
    assert!(table.sync_from_scene_with_overrides(&store, None, None, Some((1, &overrides))));
    let EntityMaterialSlot::Pbs(slot) = table.resolve_entity(1) else {
        panic!("expected PBS");
    };
    let em = table.pbs_slots()[slot as usize].emissive_factor;
    assert!((em[0] - 2.0).abs() < 1e-5);
    assert!((em[1] - 0.5).abs() < 1e-5);
    assert!((em[2] - 0.25).abs() < 1e-5);
    assert_eq!(store.mutation_rev(), rev_before);
}
