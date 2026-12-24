//! Atomic `EditSpawnPrefab` builder, FormulaRoot resolution, and Zenoh publisher for the
//! cyan-cone Flux Tool (s-1058).
//!
//! Guarantees:
//! - Constructs a single-node `FluxTool` Slot using `ConeMesh` + `ConeCollider` + cyan `Material`
//!   + explicit `MeshRenderer` `ComponentRef`s + `ObjectRoot` + `Grabbable`
//!   + `ComponentKind::FluxTool` marker component.
//! - Orients cone local `+Y` (apex / tip) toward the caller's forward direction.
//! - Rejects non-finite or degenerate poses fail-closed (`None`).
//! - Resolves `FormulaRoot` packing targets deterministically with bounded ancestor traversal.
//!
//! Non-guarantees:
//! - Legacy markerless prefab identification (FluxTool is marker-only fail-closed).
//! - Persistence across room saves or multi-slot child hierarchies.

use alchemy_protocol::{
    edit_field_id as fid, EditSpawnPrefab, PrefabSpawnComponent, PrefabSpawnNode, PrefabSpawnProp,
    SCENE_FLAG_LOCKED,
};
use alchemy_shared_sim::{prop_value_to_spawn_proto, ComponentKind, PropValue, SceneStore};
use anyhow::{anyhow, Result};
use glam::{Quat, Vec3};

use crate::inventory::publish_edit_proposal;
use crate::scene::SharedState;
use crate::tools::ToolEquipState;

/// Canonical display name for a Flux Tool Slot node (`s-1058`).
pub const FLUX_TOOL_SLOT_NAME: &str = "FluxTool";

/// Base radius of the Flux Tool cone mesh and collider (meters).
pub const FLUX_TOOL_CONE_RADIUS_M: f32 = 0.045;
/// Full height of the Flux Tool cone mesh and collider (meters; apex `+Y`, base `-Y`).
pub const FLUX_TOOL_CONE_HEIGHT_M: f32 = 0.22;
/// `ConeMesh` tessellation preset (`1 = Medium`, 24 sides).
pub const FLUX_TOOL_CONE_SIDES_PRESET: u32 = 1;
/// ProtoFlux-inspired cyan albedo RGBA applied via `COLOR_RGBA` + `Material`.
pub const FLUX_TOOL_COLOR_CYAN: [f32; 4] = [0.10, 0.85, 1.0, 1.0];
/// Subtle cyan emissive tint so the tool tip stays legible in dark rooms.
pub const FLUX_TOOL_EMISSIVE_CYAN: [f32; 4] = [0.04, 0.22, 0.28, 1.0];
/// Spawn distance in front of the viewer eye when equipping in a Live room (meters).
pub const FLUX_TOOL_SPAWN_DISTANCE_M: f32 = 0.85;

/// Bounded ancestor walk depth when locating an enclosing `FormulaRoot`.
const MAX_ANCESTOR_HOPS: usize = 64;

const LOCAL_EID_ROOT: u32 = 1;
const LOCAL_CID_OBJECT_ROOT: u64 = 1;
const LOCAL_CID_GRABBABLE: u64 = 2;
const LOCAL_CID_CONE_MESH: u64 = 3;
const LOCAL_CID_MATERIAL: u64 = 4;
const LOCAL_CID_MESH_RENDERER: u64 = 5;
const LOCAL_CID_CONE_COLLIDER: u64 = 6;
const LOCAL_CID_FLUX_TOOL: u64 = 7;

/// Compute a world-space spawn `(position, rotation)` in front of `(origin, forward)` with
/// the cone's `+Y` tip pointing along `forward` (s-1058).
pub fn compute_flux_tool_spawn_pose(origin: Vec3, forward: Vec3) -> (Vec3, Quat) {
    let mut fwd = forward.normalize_or_zero();
    if fwd.length_squared() < 1e-8 {
        fwd = Vec3::NEG_Z;
    }
    let pos = origin + fwd * FLUX_TOOL_SPAWN_DISTANCE_M;
    let rot = if fwd.dot(Vec3::NEG_Y) > 0.9999 {
        Quat::from_rotation_x(std::f32::consts::PI)
    } else {
        Quat::from_rotation_arc(Vec3::Y, fwd).normalize()
    };
    (pos, rot)
}

/// Build an atomic [`EditSpawnPrefab`] for the cyan-cone Flux Tool (`ObjectRoot` + `Grabbable`
/// + `ConeMesh` + cyan `Material` + `MeshRenderer` + `ConeCollider` + `FluxTool` marker · s-1058).
///
/// Returns `None` fail-closed when `pos` or `rot` is non-finite or degenerate.
pub fn build_flux_tool_prefab(pos: Vec3, rot: Quat) -> Option<EditSpawnPrefab> {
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
                PropValue::Bytes(FLUX_TOOL_SLOT_NAME.as_bytes().to_vec()),
            ),
            prop(fid::NODE_ACTIVE, PropValue::Bool(true)),
            prop(fid::COLOR_RGBA, PropValue::F32x4(FLUX_TOOL_COLOR_CYAN)),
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
                    PropValue::F32(FLUX_TOOL_CONE_RADIUS_M),
                ),
                prop(
                    fid::CONE_MESH_HEIGHT,
                    PropValue::F32(FLUX_TOOL_CONE_HEIGHT_M),
                ),
                prop(
                    fid::CONE_MESH_SIDES,
                    PropValue::U32(FLUX_TOOL_CONE_SIDES_PRESET),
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
                prop(fid::MATERIAL_ROUGHNESS, PropValue::F32(0.30)),
                prop(
                    fid::MATERIAL_EMISSIVE_RGBA,
                    PropValue::F32x4(FLUX_TOOL_EMISSIVE_CYAN),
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
                    PropValue::F32(FLUX_TOOL_CONE_RADIUS_M),
                ),
                prop(
                    fid::CONE_COLLIDER_HEIGHT,
                    PropValue::F32(FLUX_TOOL_CONE_HEIGHT_M),
                ),
                prop(fid::CONE_COLLIDER_OFFSET, PropValue::F32x3([0.0, 0.0, 0.0])),
            ],
        },
        PrefabSpawnComponent {
            local_component_id: LOCAL_CID_FLUX_TOOL,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::FluxTool.as_u16() as u32,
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

/// Find the live `FormulaRoot` entity for `entity_id` (checking `entity_id` itself and its
/// ancestors up to [`MAX_ANCESTOR_HOPS`]; fails closed with `None` if absent).
#[cfg(test)]
pub fn resolve_formula_root_for_entity(scene: &SceneStore, entity_id: u32) -> Option<u32> {
    let mut cur = Some(entity_id);
    for _ in 0..MAX_ANCESTOR_HOPS {
        let eid = cur?;
        if eid == 0 || !scene.is_live(eid) {
            return None;
        }
        let has_formula_root = scene
            .entity_components(eid)
            .any(|c| c.attached && c.kind == ComponentKind::FormulaRoot);
        if has_formula_root {
            return Some(eid);
        }
        cur = scene.parent(eid);
    }
    None
}

/// Returns `true` when `entity_id` or any live ancestor (up to [`MAX_ANCESTOR_HOPS`]) has
/// `SCENE_FLAG_LOCKED` set; fails closed (`true`) if the ancestor chain exceeds the hop cap (s-1058).
fn is_flux_entity_or_ancestor_locked(scene: &SceneStore, entity_id: u32) -> bool {
    if entity_id == 0 || !scene.is_live(entity_id) {
        return false;
    }
    let mut cur = entity_id;
    for _ in 0..MAX_ANCESTOR_HOPS {
        if matches!(
            scene.property(cur, fid::FLAGS),
            Some(PropValue::U32(flags)) if (flags & SCENE_FLAG_LOCKED) != 0
        ) {
            return true;
        }
        let Some(parent) = scene.parent(cur) else {
            return false;
        };
        if parent == 0 || parent == cur || !scene.is_live(parent) {
            return false;
        }
        cur = parent;
    }
    // Fail-closed: exceeded MAX_ANCESTOR_HOPS without reaching root.
    true
}

/// Returns `true` iff `entity_id` is a live, unlocked spatial node carrying an
/// attached `ComponentKind::FormulaNode` or `ComponentKind::ShaderNode` component (s-1058 / s-1063).
///
/// Guarantees: non-node world entities, dead entities, and locked nodes
/// (or nodes under a locked `FormulaRoot` / `ShaderRoot` / ancestor) are rejected fail-closed.
pub fn is_live_deletable_flux_node(scene: &SceneStore, entity_id: u32) -> bool {
    if entity_id == 0 || !scene.is_live(entity_id) {
        return false;
    }
    let has_flux_node = scene.entity_components(entity_id).any(|c| {
        c.attached
            && matches!(
                c.kind,
                ComponentKind::FormulaNode | ComponentKind::ShaderNode
            )
    });
    has_flux_node && !is_flux_entity_or_ancestor_locked(scene, entity_id)
}

/// Find the live `FormulaRoot` or `ShaderRoot` entity for `entity_id` (checking `entity_id`
/// itself and its ancestors up to [`MAX_ANCESTOR_HOPS`]; fails closed with `None` if absent).
pub fn resolve_flux_root_for_entity(scene: &SceneStore, entity_id: u32) -> Option<u32> {
    let mut cur = Some(entity_id);
    for _ in 0..MAX_ANCESTOR_HOPS {
        let eid = cur?;
        if eid == 0 || !scene.is_live(eid) {
            return None;
        }
        let has_root = scene.entity_components(eid).any(|c| {
            c.attached
                && matches!(
                    c.kind,
                    ComponentKind::FormulaRoot | ComponentKind::ShaderRoot
                )
        });
        if has_root {
            return Some(eid);
        }
        cur = scene.parent(eid);
    }
    None
}

/// Resolve the active unlocked `FormulaRoot` / `ShaderRoot` target for Flux Tool `Pack / Unpack`:
/// prefers `packing_root_entity_id`, falling back to `selected_node_id` (s-1058 / s-1063).
pub fn resolve_flux_pack_target(scene: &SceneStore, tools: &ToolEquipState) -> Option<u32> {
    if let Some(root) = tools
        .flux_packing_root()
        .and_then(|eid| resolve_flux_root_for_entity(scene, eid))
        .filter(|&root| !is_flux_entity_or_ancestor_locked(scene, root))
    {
        return Some(root);
    }
    tools
        .flux_selected_node()
        .and_then(|eid| resolve_flux_root_for_entity(scene, eid))
        .filter(|&root| !is_flux_entity_or_ancestor_locked(scene, root))
}

/// Sign and publish an [`EditSpawnPrefab`] for the cyan-cone Flux Tool on `…/edit` (s-1058).
pub fn publish_spawn_flux_tool(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    pos: Vec3,
    rot: Quat,
) -> Result<u64> {
    let prefab =
        build_flux_tool_prefab(pos, rot).ok_or_else(|| anyhow!("invalid FluxTool spawn pose"))?;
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
