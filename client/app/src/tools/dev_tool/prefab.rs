//! Atomic `EditSpawnPrefab` builder and Zenoh publisher for the yellow-cone Dev Tool (s-701 / s-933).
//!
//! Guarantees:
//! - Constructs a single-node `DevTool` Slot using s-926 `ConeMesh` + `ConeCollider` + yellow
//!   `Material` + explicit `MeshRenderer` `ComponentRef`s + `ObjectRoot` + `Grabbable`.
//! - Orients cone local `+Y` (apex / tip) toward the caller's forward direction.
//! - Rejects non-finite or degenerate poses fail-closed (`None`).
//! - Provides backward-compatibility lookup (`is_legacy_dev_tool_entity`) for markerless
//!   legacy `DevTool` prefabs (s-701 / s-936).
//!
//! Non-guarantees:
//! - Persistence across room saves or multi-slot child hierarchies.

use alchemy_protocol::{
    edit_field_id as fid, EditSpawnPrefab, PrefabSpawnComponent, PrefabSpawnNode, PrefabSpawnProp,
};
use alchemy_shared_sim::{prop_value_to_spawn_proto, ComponentKind, PropValue, SceneStore};
use anyhow::{anyhow, Result};
use glam::{Quat, Vec3};

use crate::inventory::publish_edit_proposal;
use crate::scene::SharedState;

/// Canonical display name for a Dev Tool Slot node (`s-701`).
pub const DEV_TOOL_SLOT_NAME: &str = "DevTool";

/// Base radius of the Dev Tool cone mesh and collider (meters).
pub const DEV_TOOL_CONE_RADIUS_M: f32 = 0.045;
/// Full height of the Dev Tool cone mesh and collider (meters; apex `+Y`, base `-Y`).
pub const DEV_TOOL_CONE_HEIGHT_M: f32 = 0.22;
/// `ConeMesh` tessellation preset (`1 = Medium`, 24 sides).
pub const DEV_TOOL_CONE_SIDES_PRESET: u32 = 1;
/// Resonite-inspired yellow albedo RGBA applied via `COLOR_RGBA` + `Material`.
pub const DEV_TOOL_COLOR_YELLOW: [f32; 4] = [1.0, 0.85, 0.10, 1.0];
/// Subtle warm yellow emissive tint so the tool tip stays legible in dark rooms.
pub const DEV_TOOL_EMISSIVE_YELLOW: [f32; 4] = [0.22, 0.18, 0.02, 1.0];
/// Spawn distance in front of the viewer eye when equipping in a Live room (meters).
pub const DEV_TOOL_SPAWN_DISTANCE_M: f32 = 0.85;

const LOCAL_EID_ROOT: u32 = 1;
const LOCAL_CID_OBJECT_ROOT: u64 = 1;
const LOCAL_CID_GRABBABLE: u64 = 2;
const LOCAL_CID_CONE_MESH: u64 = 3;
const LOCAL_CID_MATERIAL: u64 = 4;
const LOCAL_CID_MESH_RENDERER: u64 = 5;
const LOCAL_CID_CONE_COLLIDER: u64 = 6;
const LOCAL_CID_DEV_TOOL: u64 = 7;

/// Compute a world-space spawn `(position, rotation)` in front of `(origin, forward)` with
/// the cone's `+Y` tip pointing along `forward` (s-701).
pub fn compute_dev_tool_spawn_pose(origin: Vec3, forward: Vec3) -> (Vec3, Quat) {
    let mut fwd = forward.normalize_or_zero();
    if fwd.length_squared() < 1e-8 {
        fwd = Vec3::NEG_Z;
    }
    let pos = origin + fwd * DEV_TOOL_SPAWN_DISTANCE_M;
    // ConeMesh apex is +Y, base is -Y (s-926). Point +Y toward `fwd`.
    let rot = if fwd.dot(Vec3::NEG_Y) > 0.9999 {
        Quat::from_rotation_x(std::f32::consts::PI)
    } else {
        Quat::from_rotation_arc(Vec3::Y, fwd).normalize()
    };
    (pos, rot)
}

/// Build an atomic [`EditSpawnPrefab`] for the yellow-cone Dev Tool (`ObjectRoot` + `Grabbable`
/// + `ConeMesh` + yellow `Material` + `MeshRenderer` + `ConeCollider` · s-701).
///
/// Returns `None` fail-closed when `pos` or `rot` is non-finite or degenerate.
pub fn build_dev_tool_prefab(pos: Vec3, rot: Quat) -> Option<EditSpawnPrefab> {
    if !pos.is_finite() || !rot.is_finite() || rot.length_squared() <= 1e-8 {
        return None;
    }
    let rot = rot.normalize();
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
                PropValue::Bytes(DEV_TOOL_SLOT_NAME.as_bytes().to_vec()),
            ),
            prop(fid::NODE_ACTIVE, PropValue::Bool(true)),
            prop(fid::COLOR_RGBA, PropValue::F32x4(DEV_TOOL_COLOR_YELLOW)),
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
            local_component_id: LOCAL_CID_GRABBABLE,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::Grabbable.as_u16() as u32,
            enabled: true,
            props: vec![prop(fid::GRABBABLE_SCALABLE, PropValue::Bool(true))],
        },
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_CONE_MESH,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::ConeMesh.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(
                    fid::CONE_MESH_RADIUS,
                    PropValue::F32(DEV_TOOL_CONE_RADIUS_M),
                ),
                prop(
                    fid::CONE_MESH_HEIGHT,
                    PropValue::F32(DEV_TOOL_CONE_HEIGHT_M),
                ),
                prop(
                    fid::CONE_MESH_SIDES,
                    PropValue::U32(DEV_TOOL_CONE_SIDES_PRESET),
                ),
            ],
        },
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_MATERIAL,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::Material.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(fid::MATERIAL_SHADER, PropValue::U32(0)),
                prop(fid::MATERIAL_METALLIC, PropValue::F32(0.15)),
                prop(fid::MATERIAL_ROUGHNESS, PropValue::F32(0.35)),
                prop(
                    fid::MATERIAL_EMISSIVE_RGBA,
                    PropValue::F32x4(DEV_TOOL_EMISSIVE_YELLOW),
                ),
            ],
        },
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_MESH_RENDERER,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::MeshRenderer.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(
                    fid::MESH_RENDERER_MESH,
                    PropValue::ComponentRef(LOCAL_CID_CONE_MESH),
                ),
                prop(
                    fid::MESH_RENDERER_MATERIAL,
                    PropValue::ComponentRef(LOCAL_CID_MATERIAL),
                ),
            ],
        },
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_CONE_COLLIDER,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::ConeCollider.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(
                    fid::CONE_COLLIDER_RADIUS,
                    PropValue::F32(DEV_TOOL_CONE_RADIUS_M),
                ),
                prop(
                    fid::CONE_COLLIDER_HEIGHT,
                    PropValue::F32(DEV_TOOL_CONE_HEIGHT_M),
                ),
                prop(fid::CONE_COLLIDER_OFFSET, PropValue::F32x3([0.0, 0.0, 0.0])),
            ],
        },
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_DEV_TOOL,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::DevTool.as_u16() as u32,
            enabled: true,
            props: Vec::new(),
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

/// Backward-compatibility matcher for legacy `DevTool` prefabs spawned before the
/// [`ComponentKind::DevTool`] marker component was introduced (s-701 / s-936).
///
/// Requires a live Slot named `"DevTool"` carrying attached & enabled `ConeMesh` +
/// `ConeCollider` + `MeshRenderer`. Callers should prefer [`crate::tools::identify_common_tool_entity`]
/// which checks the marker component first and falls back here only when no marker is attached.
pub fn is_legacy_dev_tool_entity(scene: &SceneStore, entity_id: u32) -> bool {
    if !scene.is_live(entity_id) {
        return false;
    }
    let is_named = matches!(
        scene.property(entity_id, fid::NODE_NAME),
        Some(PropValue::Bytes(bytes)) if bytes.as_slice() == DEV_TOOL_SLOT_NAME.as_bytes()
    );
    if !is_named {
        return false;
    }
    let mut has_cone_mesh = false;
    let mut has_cone_collider = false;
    let mut has_renderer = false;
    for c in scene.entity_components(entity_id) {
        if !c.attached || !c.enabled {
            continue;
        }
        match c.kind {
            ComponentKind::ConeMesh => has_cone_mesh = true,
            ComponentKind::ConeCollider => has_cone_collider = true,
            ComponentKind::MeshRenderer => has_renderer = true,
            _ => {}
        }
    }
    has_cone_mesh && has_cone_collider && has_renderer
}

/// Find the lowest-ID live markerless legacy `DevTool` entity in `scene` strictly below
/// `upper_bound` (s-701 / s-936 fallback; skips entities carrying a [`ComponentKind::DevTool`]
/// marker so marker-backed entities are never double-scanned).
pub fn find_live_legacy_dev_tool_entity(
    scene: &SceneStore,
    upper_bound: Option<u32>,
) -> Option<u32> {
    let mut best = upper_bound;
    let mut found: Option<u32> = None;
    for &cid in scene.component_ids_of_kind(ComponentKind::ConeMesh) {
        let Some(comp) = scene.component(cid) else {
            continue;
        };
        if !comp.attached || !comp.enabled {
            continue;
        }
        let eid = comp.owner;
        if best.is_some_and(|prev| eid >= prev) {
            continue;
        }
        let has_marker = scene
            .entity_components(eid)
            .any(|c| c.attached && c.kind == ComponentKind::DevTool);
        if has_marker {
            continue;
        }
        if is_legacy_dev_tool_entity(scene, eid) {
            best = Some(eid);
            found = Some(eid);
        }
    }
    found
}

/// Sign and publish an [`EditSpawnPrefab`] for the yellow-cone Dev Tool on `…/edit` (s-701).
pub fn publish_spawn_dev_tool(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    pos: Vec3,
    rot: Quat,
) -> Result<u64> {
    let prefab =
        build_dev_tool_prefab(pos, rot).ok_or_else(|| anyhow!("invalid DevTool spawn pose"))?;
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
