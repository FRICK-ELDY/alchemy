//! Component seeding for the default demo world (`seed_demo_scene_components`).
//!
//! Guarantees:
//! - Mirrors `World.DemoScene` component attachments byte-for-byte with deterministic
//!   `component_id = entity_id * 100 + slot` identifiers for boxes `10..=19`, light `20`,
//!   floor `21`, and standing planar mirror `22`.
//! - Skips any entity id not currently live in `store`.
//!
//! Non-guarantees:
//! - Does not create nodes in `store` (callers must seed `demo_scene_entries()` nodes first).

use alchemy_protocol::edit_field_id;

use crate::scene_store::{
    ComponentKind, CrdtOp, OpTimestamp, PropValue, RigidBodyMotionType, SceneStore,
    PLANAR_MIRROR_DEFAULT_LAYER_MODE, PLANAR_MIRROR_DEFAULT_MAX_DISTANCE,
    PLANAR_MIRROR_DEFAULT_RESOLUTION_SCALE,
};
use crate::DEFAULT_BOX_HALF_EXTENT;

use super::{
    DEMO_BOX_ENTITY_BASE, DEMO_FLOOR_ENTITY_ID, DEMO_FLOOR_SPAN_M, DEMO_LIGHT_ENTITY_ID,
    DEMO_MIRROR_ENTITY_ID, DEMO_MIRROR_HEIGHT_M, DEMO_MIRROR_WIDTH_M,
};

/// Seed the 10 procedural demo box components, Directional Light, Floor, and standing
/// PlanarMirror components into `store` (mirror of `World.DemoScene` · s-808 / s-810 / s-812).
///
/// Guarantees:
/// - Attaches `ObjectRoot`, `BoxMesh`, `Material`, `MeshRenderer` (explicit refs), and `BoxCollider`
///   to live box entities `10..=19` using deterministic `component_id = entity_id * 100 + slot`.
/// - Additionally attaches `Grabbable` and `RigidBody` (`Dynamic`, `mass = 1.0`) to the 3x3 grid
///   (`10..=18`); entity `19` remains a static procedural box.
/// - Attaches Directional `Light` (`component_id = 2001`, `LIGHT_KIND = 1`, default sun color)
///   to live [`DEMO_LIGHT_ENTITY_ID`] (`20`), procedural `QuadMesh` floor to [`DEMO_FLOOR_ENTITY_ID`]
///   (`21`), and standing `QuadMesh` + `PlanarMirror` to [`DEMO_MIRROR_ENTITY_ID`] (`22`).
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

    if store.is_live(DEMO_MIRROR_ENTITY_ID) {
        let base = u64::from(DEMO_MIRROR_ENTITY_ID) * 100;
        let quad_mesh_cid = base + 1;
        let material_cid = base + 2;
        let mesh_renderer_cid = base + 3;
        let planar_mirror_cid = base + 4;
        for op in [
            CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: quad_mesh_cid,
                owner: DEMO_MIRROR_ENTITY_ID,
                kind: ComponentKind::QuadMesh,
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: quad_mesh_cid,
                prop_key: edit_field_id::QUAD_MESH_WIDTH,
                value: PropValue::F32(DEMO_MIRROR_WIDTH_M),
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: quad_mesh_cid,
                prop_key: edit_field_id::QUAD_MESH_DEPTH,
                value: PropValue::F32(DEMO_MIRROR_HEIGHT_M),
            },
            CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: material_cid,
                owner: DEMO_MIRROR_ENTITY_ID,
                kind: ComponentKind::Material,
            },
            CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: mesh_renderer_cid,
                owner: DEMO_MIRROR_ENTITY_ID,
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
            CrdtOp::AttachComponent {
                ts: next_ts(),
                component_id: planar_mirror_cid,
                owner: DEMO_MIRROR_ENTITY_ID,
                kind: ComponentKind::PlanarMirror,
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: planar_mirror_cid,
                prop_key: edit_field_id::PLANAR_MIRROR_MAX_DISTANCE,
                value: PropValue::F32(PLANAR_MIRROR_DEFAULT_MAX_DISTANCE),
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: planar_mirror_cid,
                prop_key: edit_field_id::PLANAR_MIRROR_RESOLUTION_SCALE,
                value: PropValue::F32(PLANAR_MIRROR_DEFAULT_RESOLUTION_SCALE),
            },
            CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: planar_mirror_cid,
                prop_key: edit_field_id::PLANAR_MIRROR_LAYER_MODE,
                value: PropValue::U32(PLANAR_MIRROR_DEFAULT_LAYER_MODE),
            },
        ] {
            let _ = store.apply(op);
        }
    }
}
