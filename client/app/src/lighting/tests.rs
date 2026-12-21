use super::*;

#[test]
fn gpu_light_structs_match_wgsl_alignment_and_size() {
    // WorldLightsUniform: 6 × vec4 (96 bytes), 4-byte Rust align, 16-byte field offsets.
    assert_eq!(std::mem::size_of::<WorldLightsUniform>(), 96);
    assert_eq!(std::mem::offset_of!(WorldLightsUniform, ambient_sky), 0);
    assert_eq!(
        std::mem::offset_of!(WorldLightsUniform, ambient_equator),
        16
    );
    assert_eq!(std::mem::offset_of!(WorldLightsUniform, ambient_ground), 32);
    assert_eq!(std::mem::offset_of!(WorldLightsUniform, dir_direction), 48);
    assert_eq!(
        std::mem::offset_of!(WorldLightsUniform, dir_color_intensity),
        64
    );
    assert_eq!(std::mem::offset_of!(WorldLightsUniform, params), 80);

    // GpuPunctualLight: 4 × vec4 (64 bytes), 16-byte field offsets.
    assert_eq!(std::mem::size_of::<GpuPunctualLight>(), 64);
    assert_eq!(std::mem::offset_of!(GpuPunctualLight, pos_range), 0);
    assert_eq!(std::mem::offset_of!(GpuPunctualLight, color_intensity), 16);
    assert_eq!(std::mem::offset_of!(GpuPunctualLight, dir_inner_cos), 32);
    assert_eq!(std::mem::offset_of!(GpuPunctualLight, params), 48);
}

#[test]
fn packer_truncates_deterministically_at_max_punctual_lights() {
    let mut packer = FrameLightsPacker::new_default();
    for i in 0..MAX_PUNCTUAL_LIGHTS {
        let ok = packer.push_punctual(GpuPunctualLight {
            pos_range: [i as f32, 1.0, 0.0, 5.0],
            color_intensity: [1.0, 1.0, 1.0, 2.0],
            ..Default::default()
        });
        assert!(ok, "slot {i} should fit");
    }
    // Overflow must return false and keep count pinned at MAX_PUNCTUAL_LIGHTS.
    let overflow = packer.push_punctual(GpuPunctualLight {
        pos_range: [99.0, 0.0, 0.0, 5.0],
        ..Default::default()
    });
    assert!(!overflow);
    assert_eq!(packer.punctual_count(), MAX_PUNCTUAL_LIGHTS);
    assert_eq!(packer.world().params[1], MAX_PUNCTUAL_LIGHTS as u32);
    assert!((packer.punctual_buffer_slice()[0].pos_range[0] - 0.0).abs() < 1e-6);

    packer.reset_punctual();
    assert_eq!(packer.punctual_count(), 0);
    assert_eq!(packer.world().params[1], 0);
}

#[test]
fn punctual_light_sanitizes_non_finite_and_invalid_ranges() {
    let bad = GpuPunctualLight {
        pos_range: [f32::NAN, 1.0, f32::INFINITY, -5.0],
        color_intensity: [-1.0, f32::NAN, 0.5, -2.0],
        dir_inner_cos: [0.0, 0.0, 0.0, 0.8],
        params: [LIGHT_KIND_SPOT, 0.95, f32::NAN, 0.0], // outer > inner clamped to inner
    }
    .sanitized();
    assert_eq!(bad.pos_range[0], 0.0);
    assert!(bad.pos_range[3] > 0.0);
    assert_eq!(bad.color_intensity[0], 0.0);
    assert_eq!(bad.color_intensity[1], 0.0);
    assert_eq!(bad.color_intensity[3], 0.0);
    assert!((bad.dir_inner_cos[1] - (-1.0)).abs() < 1e-6); // fallback -Y
    assert!((bad.params[1] - 0.8).abs() < 1e-6); // outer <= inner
    assert_eq!(bad.params[2], -1.0);
}

#[test]
fn pack_from_frame_collects_deterministically_caps_at_32_and_skips_disabled() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};
    use std::sync::Arc;

    let mut store = SceneStore::new();
    let mut clock = 1u64;
    // Entity 1: Directional light (kind = 1) + Disabled Point light (should be skipped).
    store.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(clock, 1),
        node: 1,
        parent: None,
    });
    clock += 1;
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(clock, 1),
        component_id: 100,
        owner: 1,
        kind: ComponentKind::Light,
    });
    clock += 1;
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(clock, 1),
        component_id: 100,
        prop_key: edit_field_id::LIGHT_KIND,
        value: PropValue::U32(1),
    });
    clock += 1;
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(clock, 1),
        component_id: 100,
        prop_key: edit_field_id::LIGHT_COLOR_RGBA,
        value: PropValue::F32x4([0.5, 0.6, 0.7, 2.5]),
    });
    clock += 1;
    // Disabled Point light on Entity 1
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(clock, 1),
        component_id: 101,
        owner: 1,
        kind: ComponentKind::Light,
    });
    clock += 1;
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(clock, 1),
        component_id: 101,
        prop_key: edit_field_id::LIGHT_KIND,
        value: PropValue::U32(2),
    });
    clock += 1;
    store.apply_sparse(CrdtOp::SetComponentEnabled {
        ts: OpTimestamp::new(clock, 1),
        component_id: 101,
        enabled: false,
    });
    clock += 1;

    // Add 40 Point lights across entities 2..=41 -> should deterministically cap at 32.
    for eid in 2u32..=41 {
        store.apply_sparse(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(clock, 1),
            node: eid,
            parent: None,
        });
        clock += 1;
        let cid = 1000 + u64::from(eid);
        store.apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(clock, 1),
            component_id: cid,
            owner: eid,
            kind: ComponentKind::Light,
        });
        clock += 1;
        store.apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(clock, 1),
            component_id: cid,
            prop_key: edit_field_id::LIGHT_KIND,
            value: PropValue::U32(2),
        });
        clock += 1;
        store.apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(clock, 1),
            component_id: cid,
            prop_key: edit_field_id::LIGHT_RANGE,
            value: PropValue::F32(eid as f32),
        });
        clock += 1;
    }

    let frame = crate::spatial_lens::FrameViewPair::new(None, Arc::new(store));
    let mut packer = FrameLightsPacker::new_default();
    packer.pack_from_frame(&frame);

    assert_eq!(packer.punctual_count(), MAX_PUNCTUAL_LIGHTS);
    assert_eq!(packer.world().params[1], MAX_PUNCTUAL_LIGHTS as u32);
    assert_eq!(packer.world().dir_color_intensity, [0.5, 0.6, 0.7, 2.5]);
    // First punctual light is from entity 2 (range = 2.0), last is from entity 33 (range = 33.0).
    assert_eq!(packer.punctual_buffer_slice()[0].pos_range[3], 2.0);
    assert_eq!(
        packer.punctual_buffer_slice()[MAX_PUNCTUAL_LIGHTS - 1].pos_range[3],
        33.0
    );
}

#[test]
fn s17_pack_from_frame_scans_only_light_components_on_5000_entities() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};
    use std::sync::Arc;

    let mut store = SceneStore::new();
    for eid in 1..=5_000u32 {
        assert!(store.seed_node(eid, None));
        if eid <= 8 {
            let cid = 10_000 + u64::from(eid);
            store.apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(1, 1),
                component_id: cid,
                owner: eid,
                kind: ComponentKind::Light,
            });
            store.apply_sparse(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(2, 1),
                component_id: cid,
                prop_key: edit_field_id::LIGHT_KIND,
                value: PropValue::U32(2),
            });
        }
    }

    let frame = crate::spatial_lens::FrameViewPair::new(None, Arc::new(store));
    let mut packer = FrameLightsPacker::new_default();
    packer.pack_from_frame(&frame);

    assert_eq!(
        packer.last_scanned_components(),
        8,
        "S17 DoD: pack_from_frame must scan only 8 Light components in a 5,000-entity scene"
    );
    assert_eq!(packer.punctual_count(), 8);
}

#[test]
fn s24_volatile_light_intensity_override_applies_without_mutating_scene() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};
    use std::collections::HashMap;
    use std::sync::Arc;

    let mut store = SceneStore::new();
    assert!(store.seed_node(1, None));
    store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(1, 1),
        component_id: 77,
        owner: 1,
        kind: ComponentKind::Light,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(2, 1),
        component_id: 77,
        prop_key: edit_field_id::LIGHT_KIND,
        value: PropValue::U32(1),
    });
    let rev_before = store.mutation_rev();
    let frame = crate::spatial_lens::FrameViewPair::new(None, Arc::new(store));

    let mut overrides = HashMap::new();
    overrides.insert(77u64, 3.25f32);
    let mut packer = FrameLightsPacker::new_default();
    packer.pack_from_frame_with_overrides(&frame, Some(&overrides));

    assert!((packer.world().dir_color_intensity[3] - 3.25).abs() < 1e-5);
    assert_eq!(frame.scene.mutation_rev(), rev_before);
}

#[test]
fn s810_default_room_light_entity_matches_default_sun_and_tracks_rotation() {
    use crate::sync::epoch_view::build_display_frame_with_alpha;
    use alchemy_shared_sim::demo::{
        demo_scene_entries, seed_demo_scene_components, DEMO_LIGHT_ENTITY_ID,
    };
    use alchemy_shared_sim::{EpochFaces, EpochSheet, SceneStore, WorldTransformf64};
    use std::sync::Arc;

    let entries = demo_scene_entries();
    let mut store = SceneStore::new();
    for e in &entries {
        let parent = (e.parent_entity_id != 0).then_some(e.parent_entity_id);
        assert!(store.seed_node(e.entity_id, parent));
    }
    seed_demo_scene_components(&mut store);
    let store = Arc::new(store);

    let light_entry = entries
        .iter()
        .find(|e| e.entity_id == DEMO_LIGHT_ENTITY_ID)
        .expect("DemoScene must contain DEMO_LIGHT_ENTITY_ID");

    let make_frame = |rot: [f32; 4]| {
        let mut sheet = EpochSheet::with_capacity(DEMO_LIGHT_ENTITY_ID as usize + 1);
        sheet.ensure_len_append(DEMO_LIGHT_ENTITY_ID as usize + 1);
        sheet
            .write_fixed_slot(
                DEMO_LIGHT_ENTITY_ID,
                alchemy_shared_sim::ReadinessMask(
                    alchemy_shared_sim::ReadinessMask::ALLOCATED
                        | alchemy_shared_sim::ReadinessMask::TRANSFORM,
                ),
                WorldTransformf64 {
                    position: [light_entry.x, light_entry.y, light_entry.z],
                    rotation: rot,
                    scale: [1.0, 1.0, 1.0],
                    ..Default::default()
                },
                alchemy_shared_sim::ColliderShape::default(),
            )
            .expect("write light slot");
        sheet.set_active(DEMO_LIGHT_ENTITY_ID, true);
        sheet.owner_scope[DEMO_LIGHT_ENTITY_ID as usize] = DEMO_LIGHT_ENTITY_ID;
        let sheet = Arc::new(sheet);
        let faces = Arc::new(EpochFaces {
            prev: Arc::clone(&sheet),
            curr: sheet,
            published_at_ns: 0,
        });
        let display = build_display_frame_with_alpha(faces, 1.0);
        crate::spatial_lens::FrameViewPair::new(Some(display), Arc::clone(&store))
    };

    // 1) Initial DemoScene rotation matches WorldLightsUniform::default().dir_direction & color.
    let init_rot = [
        light_entry.qx as f32,
        light_entry.qy as f32,
        light_entry.qz as f32,
        light_entry.qw as f32,
    ];
    let mut packer = FrameLightsPacker::new_default();
    packer.pack_from_frame(&make_frame(init_rot));
    let default_world = WorldLightsUniform::default();
    for (i, (got, expected)) in packer
        .world()
        .dir_direction
        .iter()
        .zip(default_world.dir_direction.iter())
        .take(3)
        .enumerate()
    {
        assert!(
            (got - expected).abs() < 1e-5,
            "initial light dir[{i}] mismatch: got={got} expected={expected}",
        );
    }
    for (got, expected) in packer
        .world()
        .dir_color_intensity
        .iter()
        .zip(default_world.dir_color_intensity.iter())
    {
        assert!((got - expected).abs() < 1e-5);
    }

    // 2) Rotating entity 20 by 90° around Z rotates +Y to -X.
    let rot_z90 = glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    packer.pack_from_frame(&make_frame(rot_z90.to_array()));
    assert!((packer.world().dir_direction[0] - (-1.0)).abs() < 1e-5);
    assert!(packer.world().dir_direction[1].abs() < 1e-5);
    assert!(packer.world().dir_direction[2].abs() < 1e-5);
}
