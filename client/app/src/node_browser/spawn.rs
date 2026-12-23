//! Shared `NodeBrowser` spatial panel `EditSpawnPrefab` builder and Zenoh publisher (s-1059).
//!
//! Guarantees:
//! - Atomic single-node `EditSpawnPrefab` attaching `ObjectRoot` + `BoxCollider` + `Canvas`
//!   (with `UI_CANVAS_COLLIDER` bound to the local `BoxCollider` component ID) + `Grabbable` +
//!   `NodeBrowser` (`ComponentKind::NodeBrowser = 41`), matching `SceneInspector` (`s-886`).
//! - Fail-closed rejection (`None`) on non-finite pose/dimensions or invalid domain discriminants.
//!
//! Non-guarantees:
//! - Room capability enforcement on the server (enforced by `host-server` via `OPERATE_INSPECTOR`).

use alchemy_protocol::{
    edit_field_id as fid, node_browser_domain, EditSpawnPrefab, PrefabSpawnComponent,
    PrefabSpawnNode, PrefabSpawnProp,
};
use alchemy_shared_sim::{
    prop_value_to_spawn_proto, ComponentKind, NodeDomain, PropValue, SceneStore,
};
use anyhow::{anyhow, Result};
use glam::{Quat, Vec3};

use crate::inventory::publish_edit_proposal;
use crate::scene::SharedState;

/// Default display name for a shared `NodeBrowser` Slot node.
pub const NODE_BROWSER_SLOT_NAME: &str = "NodeBrowser";
/// Default physical panel width in meters.
pub const NODE_BROWSER_DEFAULT_WIDTH_M: f32 = 0.72;
/// Default physical panel height in meters.
pub const NODE_BROWSER_DEFAULT_HEIGHT_M: f32 = 0.54;
/// Default canvas pixel width.
pub const NODE_BROWSER_DEFAULT_RES_X: f32 = 720.0;
/// Default canvas pixel height.
pub const NODE_BROWSER_DEFAULT_RES_Y: f32 = 540.0;

const LOCAL_EID_ROOT: u32 = 1;
const LOCAL_CID_OBJECT_ROOT: u64 = 1;
const LOCAL_CID_BOX_COLLIDER: u64 = 2;
const LOCAL_CID_CANVAS: u64 = 3;
const LOCAL_CID_GRABBABLE: u64 = 4;
const LOCAL_CID_NODE_BROWSER: u64 = 5;
const INITIAL_COLLIDER_THIN_Z: f32 = 0.02;

/// Build an atomic [`EditSpawnPrefab`] for a shared `NodeBrowser` Slot (`ObjectRoot` +
/// `BoxCollider` + `Canvas` driving `BoxCollider` + `Grabbable` + `NodeBrowser` · s-1059).
///
/// Returns `None` fail-closed when pose or dimensions are non-finite / degenerate.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn build_shared_node_browser_prefab(
    pos: Vec3,
    rot: Quat,
    width_m: f32,
    height_m: f32,
    res_x: f32,
    res_y: f32,
    domain: NodeDomain,
    category_hash: u32,
) -> Option<EditSpawnPrefab> {
    let domain_u32 = domain as u32;
    if !node_browser_domain::is_valid(domain_u32)
        || !pos.is_finite()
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
                PropValue::Bytes(NODE_BROWSER_SLOT_NAME.as_bytes().to_vec()),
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
            local_component_id: LOCAL_CID_NODE_BROWSER,
            owner_local_id: LOCAL_EID_ROOT,
            component_kind: ComponentKind::NodeBrowser.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(fid::NODE_BROWSER_DOMAIN, PropValue::U32(domain_u32)),
                prop(
                    fid::NODE_BROWSER_CATEGORY_HASH,
                    PropValue::U32(category_hash),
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

/// Sign and publish an [`EditSpawnPrefab`] on `…/edit` (shared `NodeBrowser` panel or `FluxTool`
/// spatial `FormulaNode` spawn).
pub fn publish_spawn_shared_node_browser(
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

/// Build and publish a signed `EditSpawnPrefab` for a shared `NodeBrowser` Slot.
pub fn spawn_shared_node_browser(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    pos: Vec3,
    rot: Quat,
    domain: NodeDomain,
    category_hash: u32,
) -> Result<u64> {
    let prefab = build_shared_node_browser_prefab(
        pos,
        rot,
        NODE_BROWSER_DEFAULT_WIDTH_M,
        NODE_BROWSER_DEFAULT_HEIGHT_M,
        NODE_BROWSER_DEFAULT_RES_X,
        NODE_BROWSER_DEFAULT_RES_Y,
        domain,
        category_hash,
    )
    .ok_or_else(|| anyhow!("invalid shared NodeBrowser pose or dimensions"))?;
    publish_spawn_shared_node_browser(shared, zenoh, prefab)
}

/// Find the lowest live, active entity ID carrying an attached & enabled `ComponentKind::NodeBrowser`.
#[must_use]
pub fn find_live_node_browser_slot(scene: &SceneStore) -> Option<u32> {
    let mut best: Option<u32> = None;
    for &cid in scene.component_ids_of_kind(ComponentKind::NodeBrowser) {
        let Some(comp) = scene.component(cid) else {
            continue;
        };
        if !comp.attached || !comp.enabled || !scene.is_live(comp.owner) {
            continue;
        }
        if matches!(
            scene.property(comp.owner, fid::NODE_ACTIVE),
            Some(PropValue::Bool(false))
        ) {
            continue;
        }
        best = Some(match best {
            Some(prev) => prev.min(comp.owner),
            None => comp.owner,
        });
    }
    best
}
