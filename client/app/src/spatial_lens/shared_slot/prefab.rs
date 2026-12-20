//! Initial spawn pose calculation, `EditSpawnPrefab` builder, and Zenoh publisher for shared
//! `SceneInspector` Slots (s-886).
//!
//! Guarantees:
//! - Horizon-locked initial pose in front of `(origin, forward)` with minimum working distance.
//! - Atomic single-node `EditSpawnPrefab` attaching `ObjectRoot` + `BoxCollider` + `Canvas`
//!   (with `UI_CANVAS_COLLIDER` bound to the local `BoxCollider` component ID so projection-level
//!   drive locks `Offset` and `Size` automatically) + `Grabbable` + `SceneInspector`.
//! - Fail-closed rejection (`None`) on non-finite pose/dimensions.
//!
//! Non-guarantees:
//! - Multi-node subtrees or offline persistence (disconnected sessions stay on local Lens).

use alchemy_protocol::{
    edit_field_id as fid, EditSpawnPrefab, PrefabSpawnComponent, PrefabSpawnNode, PrefabSpawnProp,
};
use alchemy_shared_sim::{prop_value_to_spawn_proto, ComponentKind, PropValue};
use anyhow::{anyhow, Result};
use glam::{Quat, Vec3};

use crate::inventory::publish_edit_proposal;
use crate::scene::SharedState;

/// Default display name for a shared `SceneInspector` Slot node.
pub const SCENE_INSPECTOR_SLOT_NAME: &str = "SceneInspector";

const LOCAL_EID_ROOT: u32 = 1;
const LOCAL_CID_OBJECT_ROOT: u64 = 1;
const LOCAL_CID_BOX_COLLIDER: u64 = 2;
const LOCAL_CID_CANVAS: u64 = 3;
const LOCAL_CID_GRABBABLE: u64 = 4;
const LOCAL_CID_SCENE_INSPECTOR: u64 = 5;

/// Thin Z half-extent (meters) for the initial `BoxCollider` before Canvas drive projects it.
const INITIAL_COLLIDER_THIN_Z: f32 = 0.02;

/// Compute the initial horizon-locked `(position, rotation)` `distance_m` in front of an arbitrary
/// `(origin, forward)` ray (s-886).
///
/// Local `−Z` points away from the viewer; local `+Z` faces the viewer (matches Dash & Lens).
pub fn compute_spawn_pose_in_front_of_ray(
    origin: Vec3,
    forward: Vec3,
    distance_m: f32,
) -> (Vec3, Quat) {
    let mut fwd = forward.normalize_or_zero();
    if fwd.length_squared() < 1e-8 {
        fwd = Vec3::NEG_Z;
    }
    let yaw = fwd.x.atan2(-fwd.z);
    let pos = origin + fwd * distance_m.max(0.4);
    let rot = crate::world_hit::horizon_locked_orient(fwd, yaw);
    (pos, rot)
}

/// Build an atomic [`EditSpawnPrefab`] for a shared `SceneInspector` Slot (`ObjectRoot` +
/// `BoxCollider` + `Canvas` driving `BoxCollider` + `Grabbable` + `SceneInspector` · s-886).
///
/// Returns `None` fail-closed when pose or dimensions are non-finite / degenerate.
pub fn build_shared_scene_inspector_prefab(
    pos: Vec3,
    rot: Quat,
    width_m: f32,
    height_m: f32,
    res_x: f32,
    res_y: f32,
) -> Option<EditSpawnPrefab> {
    if !pos.is_finite()
        || !rot.is_finite()
        || rot.length_squared() <= 1e-8
        || !width_m.is_finite()
        || !height_m.is_finite()
        || !res_x.is_finite()
        || !res_y.is_finite()
    {
        return None;
    }
    let rot = rot.normalize();
    let width_m = width_m.clamp(0.05, 20.0);
    let height_m = height_m.clamp(0.05, 20.0);
    let res_x = res_x.clamp(64.0, 4096.0);
    let res_y = res_y.clamp(64.0, 4096.0);

    let prop =
        |key: u32, val: PropValue| -> PrefabSpawnProp { prop_value_to_spawn_proto(key, &val) };

    let root_node = PrefabSpawnNode {
        local_entity_id: LOCAL_EID_ROOT,
        parent_local_id: 0,
        blake3: String::new(),
        x: f64::from(pos.x),
        y: f64::from(pos.y),
        z: f64::from(pos.z),
        qx: f64::from(rot.x),
        qy: f64::from(rot.y),
        qz: f64::from(rot.z),
        qw: f64::from(rot.w),
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        props: vec![
            prop(
                fid::NODE_NAME,
                PropValue::Bytes(SCENE_INSPECTOR_SLOT_NAME.as_bytes().to_vec()),
            ),
            prop(fid::NODE_ACTIVE, PropValue::Bool(true)),
        ],
    };

    let components = vec![
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_OBJECT_ROOT,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::ObjectRoot.as_u16() as u32,
            enabled: true,
            props: Vec::new(),
        },
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_BOX_COLLIDER,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::BoxCollider.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(
                    fid::BOX_COLLIDER_SIZE,
                    PropValue::F32x3([
                        (width_m * 0.5).max(0.025),
                        (height_m * 0.5).max(0.025),
                        INITIAL_COLLIDER_THIN_Z,
                    ]),
                ),
                prop(fid::BOX_COLLIDER_OFFSET, PropValue::F32x3([0.0, 0.0, 0.0])),
            ],
        },
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_CANVAS,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::Canvas.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(fid::UI_CANVAS_WIDTH_M, PropValue::F32(width_m)),
                prop(fid::UI_CANVAS_HEIGHT_M, PropValue::F32(height_m)),
                prop(fid::UI_CANVAS_RES_X, PropValue::F32(res_x)),
                prop(fid::UI_CANVAS_RES_Y, PropValue::F32(res_y)),
                prop(fid::UI_CANVAS_INTERACTABLE, PropValue::Bool(true)),
                prop(
                    fid::UI_CANVAS_COLLIDER,
                    PropValue::ComponentRef(LOCAL_CID_BOX_COLLIDER),
                ),
            ],
        },
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_GRABBABLE,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::Grabbable.as_u16() as u32,
            enabled: true,
            props: vec![prop(fid::GRABBABLE_SCALABLE, PropValue::Bool(true))],
        },
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_SCENE_INSPECTOR,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::SceneInspector.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(fid::SCENE_INSPECTOR_ROOT_ENTITY, PropValue::EntityRef(0)),
                prop(
                    fid::SCENE_INSPECTOR_SELECTED_ENTITY,
                    PropValue::EntityRef(0),
                ),
            ],
        },
    ];

    Some(EditSpawnPrefab {
        parent_entity_id: 0,
        root_local_entity_id: LOCAL_EID_ROOT,
        offset_x: 0.0,
        offset_y: 0.0,
        offset_z: 0.0,
        nodes: vec![root_node],
        components,
        spawn_ticket: String::new(),
        new_root_entity_id: 0,
        entity_remap: Vec::new(),
        component_remap: Vec::new(),
    })
}

/// Sign and publish an [`EditSpawnPrefab`] for a shared `SceneInspector` Slot on `…/edit` (s-886).
pub fn publish_spawn_shared_scene_inspector(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    prefab: EditSpawnPrefab,
) -> Result<u64> {
    let Some(wire_cap) = shared.wire_cap() else {
        return Err(anyhow!("no wire_cap"));
    };
    let Some((room_key, room_key_epoch)) = shared.live_room_aead() else {
        return Err(anyhow!("room_key missing"));
    };
    let room_id = shared.get_room_id();
    let proposal = {
        let Ok(mut gate) = shared.intent_session.lock() else {
            return Err(anyhow!("intent_session lock failed"));
        };
        let Some(intent) = gate.as_mut() else {
            return Err(anyhow!("Intent session required"));
        };
        let base_scene_rev = shared
            .last_edit_scene_rev
            .lock()
            .ok()
            .and_then(|g| *g)
            .unwrap_or(0);
        intent.sign_edit_spawn_prefab(room_id.as_ref(), base_scene_rev, prefab)
    };
    let op_id = proposal.op_id;
    publish_edit_proposal(
        zenoh,
        room_id.as_ref(),
        &wire_cap,
        &room_key,
        room_key_epoch,
        &proposal,
    )?;
    Ok(op_id)
}

/// Build and publish a signed `EditSpawnPrefab` for a shared `SceneInspector` Slot (s-886).
#[allow(clippy::too_many_arguments)]
pub fn spawn_shared_scene_inspector(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    pos: Vec3,
    rot: Quat,
    width_m: f32,
    height_m: f32,
    res_x: f32,
    res_y: f32,
) -> Result<u64> {
    let prefab = build_shared_scene_inspector_prefab(pos, rot, width_m, height_m, res_x, res_y)
        .ok_or_else(|| anyhow!("invalid shared SceneInspector pose or dimensions"))?;
    publish_spawn_shared_scene_inspector(shared, zenoh, prefab)
}
