//! Default room scene mirror of Elixir `World.DemoScene` (x0030 / x0079 / s-773 / s-808 / s-810).
//!
//! Guarantees:
//! - [`demo_scene_entries`] mirrors `World.DemoScene.build()["entries"]` bit-for-bit so the
//!   shared ManifestSeal BLAKE3 vector in [`alchemy_protocol::demo_scene_vector`] stays identical.
//! - The 10 demo boxes (`entity_id = 10..=19`) carry `half_extent = 0.0, flags = 0` on
//!   `SceneEntry`; shape, material, collider, grab, and AVBD rigid-body dynamics are authored
//!   via first-class components mirrored by [`seed_demo_scene_components`].
//! - Entity `20` ([`DEMO_LIGHT_ENTITY_ID`]) is a transform-only node carrying the primary
//!   Directional `Light` component (`component_id = 2001`), whose world rotation drives
//!   `FrameLights` sun direction.
//! - Entity `21` ([`DEMO_FLOOR_ENTITY_ID`]) is a procedural `QuadMesh` ground plane (`40m × 40m`,
//!   `QuadMesh` + `Material` + `MeshRenderer`, s-812) replacing the legacy hardcoded `SceneGpu` floor.
//!
//! Non-guarantees:
//! - Runtime edits after room create, or migration of previously persisted rooms.
//!
//! Color literals use `f32` (not `f64 as f32`) so they match the
//! JSON → `manifest-seal-hash` path that world uses for the shared vector.

use alchemy_protocol::{
    edit_field_id, normalize_scene_entry_trs, SceneEntry, ENTITY_QUAT_IDENTITY, ENTITY_SCALE_ONE,
    USER_ROOT_ENTITY_FIRST,
};

use crate::scene_store::{
    ComponentKind, CrdtOp, OpTimestamp, PropValue, RigidBodyMotionType, SceneStore,
};
use crate::DEFAULT_BOX_HALF_EXTENT;

/// Coin / primary mesh entity id in DemoScene.
pub const DEMO_MESH_ENTITY_ID: u32 = 1;

/// First grabbable box entity id; boxes are `DEMO_BOX_ENTITY_BASE + 0..8` → 10..=18.
pub const DEMO_BOX_ENTITY_BASE: u32 = 10;

/// Primary Directional Light entity id in DemoScene (s-810).
pub const DEMO_LIGHT_ENTITY_ID: u32 = 20;

/// Procedural ground QuadMesh entity id in DemoScene (s-812).
pub const DEMO_FLOOR_ENTITY_ID: u32 = 21;

/// Default ground QuadMesh full width & depth in meters (`40m × 40m` → `[-20, +20]` · s-812).
pub const DEMO_FLOOR_SPAN_M: f32 = 40.0;

/// Coin blake3 hex used by DemoScene (assets fixture).
pub const DEMO_COIN_BLAKE3: &str =
    "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";

/// 45° yaw (xyzw) for center grabbable box.
///
/// Do **not** paste Elixir `@yaw45_*` decimals — Jason→serde differs by 1 ULP.
/// Regen prints paste-ready lines via `demo-scene-vector-yaw-bits`
/// (`mix run world-server/scripts/regen_demo_scene_vector.exs`).
const YAW45_QY: f64 = f64::from_bits(0x3fd8_7de2_a6ae_a963);
const YAW45_QW: f64 = f64::from_bits(0x3fed_906b_cf32_8d47);

/// Default Directional Light rotation (xyzw): rotates `+Y` onto `normalize(0.45, 0.85, 0.35)`,
/// matching `WorldLightsUniform::default().dir_direction` (s-810).
const LIGHT_QX: f64 = f64::from_bits(0x3fc6_e088_68a4_0425);
const LIGHT_QZ: f64 = f64::from_bits(0xbfcd_69d3_f440_979d);
const LIGHT_QW: f64 = f64::from_bits(0x3fee_9d30_6b8c_5c5c);

/// Rust mirror of `World.DemoScene.build()["entries"]` (x0027 / x002c / x004d / x0079).
///
/// Guarantees: entity ids, poses, TRS, tints, coin blake3, grabbable flags match Elixir.
/// Non-guarantees: UGC scenes; runtime edits after room create.
pub fn demo_scene_entries() -> Vec<SceneEntry> {
    let coin = {
        let mut e = SceneEntry {
            entity_id: DEMO_MESH_ENTITY_ID,
            blake3: DEMO_COIN_BLAKE3.into(),
            x: 0.0,
            y: 5.0,
            z: 0.0,
            half_extent: 0.0,
            flags: 0,
            r: 0.2,
            g: 0.9,
            b: 0.4,
            a: 1.0,
            qx: ENTITY_QUAT_IDENTITY[0],
            qy: ENTITY_QUAT_IDENTITY[1],
            qz: ENTITY_QUAT_IDENTITY[2],
            qw: ENTITY_QUAT_IDENTITY[3],
            sx: ENTITY_SCALE_ONE[0],
            sy: ENTITY_SCALE_ONE[1],
            sz: ENTITY_SCALE_ONE[2],
            parent_entity_id: 0,
        };
        normalize_scene_entry_trs(&mut e);
        e
    };

    // Spawn/color pairs — keep order identical to `World.DemoScene` `@user_roots`.
    let roots = [
        ((0.0, 1.6, 6.0), (0.4_f32, 0.7_f32, 1.0_f32)),
        ((1.5, 1.6, 6.0), (1.0_f32, 0.55_f32, 0.25_f32)),
        ((-1.5, 1.6, 6.0), (0.45_f32, 0.9_f32, 0.5_f32)),
        ((3.0, 1.6, 6.0), (0.9_f32, 0.45_f32, 0.85_f32)),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, ((x, y, z), (r, g, b)))| {
        let mut e = SceneEntry {
            entity_id: USER_ROOT_ENTITY_FIRST + i as u32,
            blake3: String::new(),
            x,
            y,
            z,
            half_extent: 0.0,
            flags: 0,
            r,
            g,
            b,
            a: 1.0,
            qx: ENTITY_QUAT_IDENTITY[0],
            qy: ENTITY_QUAT_IDENTITY[1],
            qz: ENTITY_QUAT_IDENTITY[2],
            qw: ENTITY_QUAT_IDENTITY[3],
            sx: ENTITY_SCALE_ONE[0],
            sy: ENTITY_SCALE_ONE[1],
            sz: ENTITY_SCALE_ONE[2],
            parent_entity_id: 0,
        };
        normalize_scene_entry_trs(&mut e);
        e
    });

    // f32 palette — must match Jason/serde f32 parse of DemoScene floats (x0079).
    let palette: [(f32, f32, f32); 9] = [
        (0.90, 0.35, 0.30),
        (0.90, 0.60, 0.20),
        (0.85, 0.80, 0.25),
        (0.35, 0.75, 0.35),
        (0.25, 0.70, 0.75),
        (0.30, 0.45, 0.90),
        (0.55, 0.35, 0.85),
        (0.85, 0.35, 0.70),
        (0.70, 0.70, 0.75),
    ];
    let boxes = palette.into_iter().enumerate().map(|(i, (r, g, b))| {
        let row = (i / 3) as f64;
        let col = (i % 3) as f64;
        let (qx, qy, qz, qw, sx, sy, sz) = if i == 4 {
            (0.0, YAW45_QY, 0.0, YAW45_QW, 1.5, 1.0, 1.0)
        } else {
            (
                ENTITY_QUAT_IDENTITY[0],
                ENTITY_QUAT_IDENTITY[1],
                ENTITY_QUAT_IDENTITY[2],
                ENTITY_QUAT_IDENTITY[3],
                ENTITY_SCALE_ONE[0],
                ENTITY_SCALE_ONE[1],
                ENTITY_SCALE_ONE[2],
            )
        };
        let mut e = SceneEntry {
            entity_id: DEMO_BOX_ENTITY_BASE + i as u32,
            blake3: String::new(),
            x: (col - 1.0) * 0.8,
            y: f64::from(DEFAULT_BOX_HALF_EXTENT),
            z: 3.5 + (row - 1.0) * 0.8,
            half_extent: 0.0,
            flags: 0,
            r,
            g,
            b,
            a: 1.0,
            qx,
            qy,
            qz,
            qw,
            sx,
            sy,
            sz,
            parent_entity_id: 0,
        };
        normalize_scene_entry_trs(&mut e);
        e
    });

    // Static (non-physics / non-grabbable) procedural box for Inspector POS + Undo/Redo verification.
    let static_box = {
        let mut e = SceneEntry {
            entity_id: DEMO_BOX_ENTITY_BASE + 9,
            blake3: String::new(),
            x: 1.8,
            y: f64::from(DEFAULT_BOX_HALF_EXTENT),
            z: 3.5,
            half_extent: 0.0,
            flags: 0,
            r: 0.85,
            g: 0.85,
            b: 0.90,
            a: 1.0,
            qx: ENTITY_QUAT_IDENTITY[0],
            qy: ENTITY_QUAT_IDENTITY[1],
            qz: ENTITY_QUAT_IDENTITY[2],
            qw: ENTITY_QUAT_IDENTITY[3],
            sx: ENTITY_SCALE_ONE[0],
            sy: ENTITY_SCALE_ONE[1],
            sz: ENTITY_SCALE_ONE[2],
            parent_entity_id: 0,
        };
        normalize_scene_entry_trs(&mut e);
        e
    };

    // Primary Directional Light entity (s-810): rotation controls FrameLights dir_direction.
    let light = {
        let mut e = SceneEntry {
            entity_id: DEMO_LIGHT_ENTITY_ID,
            blake3: String::new(),
            x: 0.0,
            y: 6.0,
            z: 0.0,
            half_extent: 0.0,
            flags: 0,
            r: 1.0,
            g: 0.98,
            b: 0.94,
            a: 1.0,
            qx: LIGHT_QX,
            qy: 0.0,
            qz: LIGHT_QZ,
            qw: LIGHT_QW,
            sx: ENTITY_SCALE_ONE[0],
            sy: ENTITY_SCALE_ONE[1],
            sz: ENTITY_SCALE_ONE[2],
            parent_entity_id: 0,
        };
        normalize_scene_entry_trs(&mut e);
        e
    };

    // Procedural ground QuadMesh entity (s-812): replaces hardcoded SceneGpu floor.
    let floor = {
        let mut e = SceneEntry {
            entity_id: DEMO_FLOOR_ENTITY_ID,
            blake3: String::new(),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            half_extent: 0.0,
            flags: 0,
            r: 0.22,
            g: 0.24,
            b: 0.28,
            a: 1.0,
            qx: ENTITY_QUAT_IDENTITY[0],
            qy: ENTITY_QUAT_IDENTITY[1],
            qz: ENTITY_QUAT_IDENTITY[2],
            qw: ENTITY_QUAT_IDENTITY[3],
            sx: ENTITY_SCALE_ONE[0],
            sy: ENTITY_SCALE_ONE[1],
            sz: ENTITY_SCALE_ONE[2],
            parent_entity_id: 0,
        };
        normalize_scene_entry_trs(&mut e);
        e
    };

    std::iter::once(coin)
        .chain(roots)
        .chain(boxes)
        .chain(std::iter::once(static_box))
        .chain(std::iter::once(light))
        .chain(std::iter::once(floor))
        .collect()
}

/// Seed the 10 procedural demo box components and the primary Directional Light component
/// into `store` (mirror of `World.DemoScene` · s-808 / s-810).
///
/// Guarantees:
/// - Attaches `ObjectRoot`, `BoxMesh`, `Material`, `MeshRenderer` (explicit refs), and `BoxCollider`
///   to live box entities `10..=19` using deterministic `component_id = entity_id * 100 + slot`.
/// - Additionally attaches `Grabbable` and `RigidBody` (`Dynamic`, `mass = 1.0`) to the 3x3 grid
///   (`10..=18`); entity `19` remains a static procedural box.
/// - Attaches Directional `Light` (`component_id = 2001`, `LIGHT_KIND = 1`, default sun color)
///   to live [`DEMO_LIGHT_ENTITY_ID`] (`20`).
/// - Skips any entity id that is not currently live in `store`.
///
/// Non-guarantees:
/// - Does not create nodes in `store` (callers must seed `demo_scene_entries()` nodes first).
pub fn seed_demo_scene_components(store: &mut SceneStore) {
    let half = [DEFAULT_BOX_HALF_EXTENT; 3];
    let mut seq = 1u64;
    let mut next_ts = || {
        let ts = OpTimestamp::new(seq, 0);
        seq += 1;
        ts
    };

    for eid in DEMO_BOX_ENTITY_BASE..=(DEMO_BOX_ENTITY_BASE + 9) {
        if !store.is_live(eid) {
            continue;
        }
        let base = u64::from(eid) * 100;
        let object_root_cid = base + 1;
        let box_mesh_cid = base + 2;
        let material_cid = base + 3;
        let mesh_renderer_cid = base + 4;
        let box_collider_cid = base + 5;

        let mut common = vec![
            CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: object_root_cid,
                owner: eid,
                kind: ComponentKind::ObjectRoot,
            },
            CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: box_mesh_cid,
                owner: eid,
                kind: ComponentKind::BoxMesh,
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: box_mesh_cid,
                prop_key: edit_field_id::BOX_MESH_SIZE,
                value: PropValue::F32x3(half),
            },
            CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: material_cid,
                owner: eid,
                kind: ComponentKind::Material,
            },
            CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: mesh_renderer_cid,
                owner: eid,
                kind: ComponentKind::MeshRenderer,
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: mesh_renderer_cid,
                prop_key: edit_field_id::MESH_RENDERER_MESH,
                value: PropValue::ComponentRef(box_mesh_cid),
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: mesh_renderer_cid,
                prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
                value: PropValue::ComponentRef(material_cid),
            },
            CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: box_collider_cid,
                owner: eid,
                kind: ComponentKind::BoxCollider,
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: box_collider_cid,
                prop_key: edit_field_id::BOX_COLLIDER_SIZE,
                value: PropValue::F32x3(half),
            },
        ];

        if eid <= DEMO_BOX_ENTITY_BASE + 8 {
            let grabbable_cid = base + 6;
            let rigid_body_cid = base + 7;
            common.push(CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: grabbable_cid,
                owner: eid,
                kind: ComponentKind::Grabbable,
            });
            common.push(CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: rigid_body_cid,
                owner: eid,
                kind: ComponentKind::RigidBody,
            });
            common.push(CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: rigid_body_cid,
                prop_key: edit_field_id::RIGID_BODY_MOTION_TYPE,
                value: PropValue::U32(RigidBodyMotionType::Dynamic.as_u32()),
            });
            common.push(CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: rigid_body_cid,
                prop_key: edit_field_id::RIGID_BODY_MASS,
                value: PropValue::F32(1.0),
            });
        }

        for op in common {
            let _ = store.apply(op);
        }
    }

    if store.is_live(DEMO_LIGHT_ENTITY_ID) {
        let light_cid = u64::from(DEMO_LIGHT_ENTITY_ID) * 100 + 1;
        for op in [
            CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: light_cid,
                owner: DEMO_LIGHT_ENTITY_ID,
                kind: ComponentKind::Light,
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: light_cid,
                prop_key: edit_field_id::LIGHT_KIND,
                value: PropValue::U32(1),
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: light_cid,
                prop_key: edit_field_id::LIGHT_COLOR_RGBA,
                value: PropValue::F32x4([1.0, 0.98, 0.94, 1.15]),
            },
        ] {
            let _ = store.apply(op);
        }
    }

    if store.is_live(DEMO_FLOOR_ENTITY_ID) {
        let base = u64::from(DEMO_FLOOR_ENTITY_ID) * 100;
        let quad_mesh_cid = base + 1;
        let material_cid = base + 2;
        let mesh_renderer_cid = base + 3;
        for op in [
            CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: quad_mesh_cid,
                owner: DEMO_FLOOR_ENTITY_ID,
                kind: ComponentKind::QuadMesh,
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: quad_mesh_cid,
                prop_key: edit_field_id::QUAD_MESH_WIDTH,
                value: PropValue::F32(DEMO_FLOOR_SPAN_M),
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: quad_mesh_cid,
                prop_key: edit_field_id::QUAD_MESH_DEPTH,
                value: PropValue::F32(DEMO_FLOOR_SPAN_M),
            },
            CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: material_cid,
                owner: DEMO_FLOOR_ENTITY_ID,
                kind: ComponentKind::Material,
            },
            CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: mesh_renderer_cid,
                owner: DEMO_FLOOR_ENTITY_ID,
                kind: ComponentKind::MeshRenderer,
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: mesh_renderer_cid,
                prop_key: edit_field_id::MESH_RENDERER_MESH,
                value: PropValue::ComponentRef(quad_mesh_cid),
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: mesh_renderer_cid,
                prop_key: edit_field_id::MESH_RENDERER_MATERIAL,
                value: PropValue::ComponentRef(material_cid),
            },
        ] {
            let _ = store.apply(op);
        }
    }
}

#[cfg(test)]
mod tests {
    use alchemy_protocol::demo_scene_vector::{
        demo_scene_vector_manifest, DEMO_SCENE_VECTOR_BLAKE3,
    };
    use alchemy_protocol::wire_crypto::manifest_seal_blake3_hex;

    use super::demo_scene_entries;

    #[test]
    fn demo_scene_seal_matches_shared_vector() {
        let manifest = demo_scene_vector_manifest(demo_scene_entries());
        let got = manifest_seal_blake3_hex(&manifest);
        assert_eq!(
            got, DEMO_SCENE_VECTOR_BLAKE3,
            "Rust DemoScene mirror drifted from protocol vector / Elixir SSoT (x0079)"
        );
    }

    #[test]
    fn demo_scene_components_project_ten_procedural_boxes_with_3x3_rigid_bodies() {
        use crate::scene_store::{
            entity_component_grabbable, entity_projected_draw_half_extent, entity_rigid_body_view,
            RigidBodyMotionType, SceneStore,
        };

        let entries = demo_scene_entries();
        let mut store = SceneStore::new();
        for e in &entries {
            let parent = (e.parent_entity_id != 0).then_some(e.parent_entity_id);
            assert!(store.seed_node(e.entity_id, parent));
        }
        super::seed_demo_scene_components(&mut store);

        for eid in 10u32..=19 {
            let he = entity_projected_draw_half_extent(&store, eid)
                .expect("procedural box must resolve explicit MeshRenderer draw half_extent");
            assert!((he - 0.25).abs() < 1e-6);
            if eid <= 18 {
                assert!(entity_component_grabbable(&store, eid));
                let rb = entity_rigid_body_view(&store, eid)
                    .expect("3x3 box must have Dynamic RigidBody");
                assert_eq!(rb.motion_type, RigidBodyMotionType::Dynamic);
                assert!((rb.mass - 1.0).abs() < 1e-6);
            } else {
                assert!(!entity_component_grabbable(&store, eid));
                assert!(entity_rigid_body_view(&store, eid).is_none());
            }
        }

        let light = store
            .component(u64::from(super::DEMO_LIGHT_ENTITY_ID) * 100 + 1)
            .expect("default room must attach a Light component to DEMO_LIGHT_ENTITY_ID");
        assert_eq!(light.owner, super::DEMO_LIGHT_ENTITY_ID);
        assert_eq!(light.kind, crate::scene_store::ComponentKind::Light);
        assert_eq!(
            light.property(alchemy_protocol::edit_field_id::LIGHT_KIND),
            Some(&crate::scene_store::PropValue::U32(1))
        );
        assert_eq!(
            light.property(alchemy_protocol::edit_field_id::LIGHT_COLOR_RGBA),
            Some(&crate::scene_store::PropValue::F32x4([
                1.0, 0.98, 0.94, 1.15
            ]))
        );

        let floor_mesh =
            crate::scene_store::entity_projected_draw_mesh(&store, super::DEMO_FLOOR_ENTITY_ID);
        assert_eq!(
            floor_mesh,
            Some(crate::scene_store::MeshAssetView::Quad {
                width: super::DEMO_FLOOR_SPAN_M,
                depth: super::DEMO_FLOOR_SPAN_M,
            })
        );
        assert!(!entity_component_grabbable(
            &store,
            super::DEMO_FLOOR_ENTITY_ID
        ));
        assert!(entity_rigid_body_view(&store, super::DEMO_FLOOR_ENTITY_ID).is_none());
    }
}
