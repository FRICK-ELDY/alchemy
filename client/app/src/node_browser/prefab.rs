//! Spatial `FormulaNode` prefab builder for `FluxTool` Primary spawn from `NodeBrowser` (s-1059).
//!
//! Guarantees:
//! - Fail-closed authorization gate: emits `None` (zero ops) when `read_only`, missing
//!   [`EDIT_SCENE`], or [`SCENE_FLAG_LOCKED`] is set.
//! - Rejects non-finite world positions and non-Formula catalog entries (`Shader` until s-1063).
//! - When `packing_root_entity_id` references a live `FormulaRoot` Slot, builds a single-node
//!   `EditSpawnPrefab` parented directly under that `FormulaRoot`.
//! - Otherwise, atomically builds a 2-node `EditSpawnPrefab` creating an Unpacked `FormulaRoot`
//!   (`FORMULA_ROOT_UNPACKED = true`, `FORMULA_ROOT_ENABLED = true`) plus the initial `FormulaNode`
//!   child Slot in one server transaction.
//!
//! Non-guarantees:
//! - Auto-wiring ports or spawning Input/Display nodes from port drags (see s-1060).
//! - Inverse parent rotation/scale compensation when spawning under a rotated/scaled `FormulaRoot`
//!   (local offset uses direct translation delta relative to `FormulaRoot`'s `POS_X/Y/Z`).

use alchemy_protocol::{
    edit_field_id as fid,
    sim_capability::{has_all, EDIT_SCENE},
    EditSpawnPrefab, PrefabSpawnComponent, PrefabSpawnNode, PrefabSpawnProp, SCENE_FLAG_LOCKED,
};
use alchemy_shared_sim::{
    prop_value_to_spawn_proto, ComponentKind, NodeCatalogEntry, NodePayloadSpec, PropValue,
    SceneStore,
};
use glam::Vec3;

/// Authorization and lock state required to spawn a spatial `FormulaNode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeSpawnAuthContext {
    pub read_only: bool,
    pub edit_caps: u32,
    pub scene_flags: u32,
}

impl NodeSpawnAuthContext {
    /// Fail-closed gate: requires writable session, `EDIT_SCENE`, and unlocked target flags.
    #[inline]
    #[must_use]
    pub fn can_spawn_formula_node(&self) -> bool {
        !self.read_only
            && has_all(self.edit_caps, EDIT_SCENE)
            && (self.scene_flags & SCENE_FLAG_LOCKED) == 0
    }
}

fn is_entity_or_ancestor_locked(scene: &SceneStore, entity_id: u32) -> bool {
    let mut cur = entity_id;
    for _ in 0..64 {
        if cur == 0 {
            return false;
        }
        if matches!(
            scene.property(cur, fid::FLAGS),
            Some(PropValue::U32(flags)) if (flags & SCENE_FLAG_LOCKED) != 0
        ) {
            return true;
        }
        match scene.parent(cur) {
            Some(p) if p == cur => return true,
            Some(p) => cur = p,
            None => return false,
        }
    }
    true
}

/// Build an atomic [`EditSpawnPrefab`] to spawn `entry` at `world_pos` via `FluxTool` Primary.
///
/// - If `packing_root_entity_id` is a live `FormulaRoot` Slot, spawns 1 child Slot under it.
/// - Otherwise, spawns a new Unpacked `FormulaRoot` Slot + 1 child `FormulaNode` Slot atomically.
/// - Returns `None` fail-closed on unauthorized context, locked flags, non-finite coordinates, or
///   non-Formula entries.
#[must_use]
pub fn build_formula_node_spawn_prefab(
    scene: &SceneStore,
    entry: &NodeCatalogEntry,
    world_pos: Vec3,
    packing_root_entity_id: Option<u32>,
    auth: NodeSpawnAuthContext,
) -> Option<EditSpawnPrefab> {
    if !auth.can_spawn_formula_node() || !world_pos.is_finite() {
        return None;
    }
    let NodePayloadSpec::Formula {
        op,
        default_value_type,
    } = entry.payload
    else {
        return None;
    };

    let prop =
        |key: u32, val: PropValue| -> PrefabSpawnProp { prop_value_to_spawn_proto(key, &val) };

    let valid_root = packing_root_entity_id.filter(|&eid| {
        eid != 0
            && scene.is_live(eid)
            && scene
                .entity_components(eid)
                .any(|c| c.attached && c.kind == ComponentKind::FormulaRoot)
    });

    if let Some(root_eid) = valid_root {
        if is_entity_or_ancestor_locked(scene, root_eid) {
            return None;
        }
        let read_axis = |key: u32| match scene.property(root_eid, key) {
            Some(PropValue::F32(v)) if v.is_finite() => *v,
            _ => 0.0,
        };
        let root_pos = Vec3::new(
            read_axis(fid::POS_X),
            read_axis(fid::POS_Y),
            read_axis(fid::POS_Z),
        );
        let local_pos = world_pos - root_pos;
        if !local_pos.is_finite() {
            return None;
        }
        let child_node = PrefabSpawnNode {
            local_entity_id: 1,
            parent_local_id: 0,
            blake3: String::new(),
            x: f64::from(local_pos.x),
            y: f64::from(local_pos.y),
            z: f64::from(local_pos.z),
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            props: vec![
                prop(
                    fid::NODE_NAME,
                    PropValue::Bytes(entry.display_name.as_bytes().to_vec()),
                ),
                prop(fid::NODE_ACTIVE, PropValue::Bool(true)),
            ],
        };
        let formula_node_comp = PrefabSpawnComponent {
            local_component_id: 1,
            owner_local_id: 1,
            component_kind: ComponentKind::FormulaNode.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(fid::FORMULA_NODE_OP, PropValue::U32(op as u32)),
                prop(
                    fid::FORMULA_NODE_VALUE_TYPE,
                    PropValue::U32(default_value_type as u32),
                ),
            ],
        };
        return Some(EditSpawnPrefab {
            parent_entity_id: root_eid,
            root_local_entity_id: 1,
            offset_x: 0.0,
            offset_y: 0.0,
            offset_z: 0.0,
            nodes: vec![child_node],
            components: vec![formula_node_comp],
            spawn_ticket: String::new(),
            new_root_entity_id: 0,
            entity_remap: Vec::new(),
            component_remap: Vec::new(),
        });
    }

    // No valid Packing Root: atomically spawn an Unpacked FormulaRoot + first FormulaNode child.
    let root_node = PrefabSpawnNode {
        local_entity_id: 1,
        parent_local_id: 0,
        blake3: String::new(),
        x: f64::from(world_pos.x),
        y: f64::from(world_pos.y),
        z: f64::from(world_pos.z),
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        props: vec![
            prop(fid::NODE_NAME, PropValue::Bytes(b"FormulaRoot".to_vec())),
            prop(fid::NODE_ACTIVE, PropValue::Bool(true)),
        ],
    };
    let child_node = PrefabSpawnNode {
        local_entity_id: 2,
        parent_local_id: 1,
        blake3: String::new(),
        x: 0.0,
        y: 0.0,
        z: 0.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        props: vec![
            prop(
                fid::NODE_NAME,
                PropValue::Bytes(entry.display_name.as_bytes().to_vec()),
            ),
            prop(fid::NODE_ACTIVE, PropValue::Bool(true)),
        ],
    };
    let components = vec![
        PrefabSpawnComponent {
            local_component_id: 1,
            owner_local_id: 1,
            component_kind: ComponentKind::FormulaRoot.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(fid::FORMULA_ROOT_UNPACKED, PropValue::Bool(true)),
                prop(fid::FORMULA_ROOT_ENABLED, PropValue::Bool(true)),
                prop(fid::FORMULA_ROOT_SCHEMA_VERSION, PropValue::U32(1)),
            ],
        },
        PrefabSpawnComponent {
            local_component_id: 2,
            owner_local_id: 2,
            component_kind: ComponentKind::FormulaNode.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(fid::FORMULA_NODE_OP, PropValue::U32(op as u32)),
                prop(
                    fid::FORMULA_NODE_VALUE_TYPE,
                    PropValue::U32(default_value_type as u32),
                ),
            ],
        },
    ];

    Some(EditSpawnPrefab {
        parent_entity_id: 0,
        root_local_entity_id: 1,
        offset_x: 0.0,
        offset_y: 0.0,
        offset_z: 0.0,
        nodes: vec![root_node, child_node],
        components,
        spawn_ticket: String::new(),
        new_root_entity_id: 0,
        entity_remap: Vec::new(),
        component_remap: Vec::new(),
    })
}
