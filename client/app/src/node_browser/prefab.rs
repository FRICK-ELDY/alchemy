//! Spatial `FormulaNode` / `ShaderNode` prefab builder for `FluxTool` Primary spawn from
//! `NodeBrowser` (s-1059 / s-1063).
//!
//! Guarantees:
//! - Fail-closed authorization gate: emits `None` (zero ops) when `read_only`, missing
//!   [`EDIT_SCENE`], or [`SCENE_FLAG_LOCKED`] is set.
//! - Rejects non-finite world positions and cross-domain mismatches (`Shader` into `FormulaRoot`
//!   or `Formula` into `ShaderRoot`) fail-closed.
//! - For `Formula` entries: spawns 1 child `FormulaNode` Slot under a live `FormulaRoot` Packing
//!   Root, or atomically creates an Unpacked `FormulaRoot` + initial `FormulaNode` when no
//!   Packing Root is set.
//! - For `Shader` entries: spawns 1 child `ShaderNode` Slot under a live unlocked `ShaderRoot`
//!   Packing Root only (never auto-creates a new `ShaderRoot`).
//!
//! Non-guarantees:
//! - Auto-wiring ports or spawning Input/Display nodes from port drags (see `dual_editor/interact/`).
//! - Inverse parent rotation/scale compensation when spawning under a rotated/scaled root
//!   (local offset uses direct translation delta relative to the root's `POS_X/Y/Z`).

use alchemy_protocol::{
    edit_field_id as fid,
    sim_capability::{has_all, EDIT_SCENE},
    EditSpawnPrefab, PrefabSpawnComponent, PrefabSpawnNode, PrefabSpawnProp, SCENE_FLAG_LOCKED,
};
use alchemy_shared_sim::shader_ast::default_shader_const_f32x4;
use alchemy_shared_sim::{
    prop_value_to_spawn_proto, ComponentKind, NodeCatalogEntry, NodePayloadSpec, PropValue,
    SceneStore, ShaderOp, ShaderValueType,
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

/// Build an atomic [`EditSpawnPrefab`] to spawn a Formula or Shader catalog `entry` at `world_pos`
/// via `FluxTool` Primary (s-1059 / s-1063).
///
/// - Formula entries: spawns under `packing_root_entity_id` (`FormulaRoot`), or atomically creates
///   a new Unpacked `FormulaRoot` + child `FormulaNode` when `packing_root_entity_id` is `None`.
///   Fails closed if `packing_root_entity_id` is a `ShaderRoot` (domain mismatch).
/// - Shader entries: spawns 1 child `ShaderNode` Slot under a live unlocked `ShaderRoot`
///   `packing_root_entity_id` only; fails closed on `None` or domain mismatch (`FormulaRoot`).
#[must_use]
pub fn build_node_spawn_prefab(
    scene: &SceneStore,
    entry: &NodeCatalogEntry,
    world_pos: Vec3,
    packing_root_entity_id: Option<u32>,
    auth: NodeSpawnAuthContext,
) -> Option<EditSpawnPrefab> {
    if !auth.can_spawn_formula_node() || !world_pos.is_finite() {
        return None;
    }
    match entry.payload {
        NodePayloadSpec::Formula { .. } => {
            build_formula_node_spawn_prefab(scene, entry, world_pos, packing_root_entity_id, auth)
        }
        NodePayloadSpec::Shader {
            op,
            default_value_type,
        } => build_shader_node_spawn_prefab(
            scene,
            entry.display_name,
            op,
            default_value_type,
            world_pos,
            packing_root_entity_id,
        ),
    }
}

fn build_shader_node_spawn_prefab(
    scene: &SceneStore,
    display_name: &str,
    op: ShaderOp,
    default_value_type: ShaderValueType,
    world_pos: Vec3,
    packing_root_entity_id: Option<u32>,
) -> Option<EditSpawnPrefab> {
    let root_eid = packing_root_entity_id.filter(|&eid| {
        eid != 0
            && scene.is_live(eid)
            && scene
                .entity_components(eid)
                .any(|c| c.attached && c.kind == ComponentKind::ShaderRoot)
    })?;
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
    let prop =
        |key: u32, val: PropValue| -> PrefabSpawnProp { prop_value_to_spawn_proto(key, &val) };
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
                PropValue::Bytes(display_name.as_bytes().to_vec()),
            ),
            prop(fid::NODE_ACTIVE, PropValue::Bool(true)),
        ],
    };
    let mut comp_props = vec![
        prop(fid::SHADER_NODE_OP, PropValue::U32(op as u32)),
        prop(
            fid::SHADER_NODE_VALUE_TYPE,
            PropValue::U32(default_value_type as u32),
        ),
    ];
    if op == ShaderOp::Const || op.is_value_param() {
        comp_props.push(prop(
            fid::SHADER_NODE_CONST_F32X4,
            PropValue::F32x4(default_shader_const_f32x4(default_value_type)),
        ));
    }
    if op.is_value_param() {
        comp_props.push(prop(
            fid::SHADER_NODE_PARAM_RANGE,
            PropValue::F32x4([0.0, 1.0, 0.0, 0.0]),
        ));
    }
    let shader_node_comp = PrefabSpawnComponent {
        local_component_id: 1,
        owner_local_id: 1,
        component_kind: ComponentKind::ShaderNode.as_u16() as u32,
        enabled: true,
        props: comp_props,
    };
    Some(EditSpawnPrefab {
        parent_entity_id: root_eid,
        root_local_entity_id: 1,
        offset_x: 0.0,
        offset_y: 0.0,
        offset_z: 0.0,
        nodes: vec![child_node],
        components: vec![shader_node_comp],
        spawn_ticket: String::new(),
        new_root_entity_id: 0,
        entity_remap: Vec::new(),
        component_remap: Vec::new(),
    })
}

/// Build an atomic [`EditSpawnPrefab`] to spawn a Formula `entry` at `world_pos` via `FluxTool` Primary.
///
/// - If `packing_root_entity_id` is a live `FormulaRoot` Slot, spawns 1 child Slot under it.
/// - If `packing_root_entity_id` is a `ShaderRoot` without `FormulaRoot`, fails closed (`None`).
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

    if let Some(eid) = packing_root_entity_id.filter(|&eid| eid != 0 && scene.is_live(eid)) {
        let has_formula = scene
            .entity_components(eid)
            .any(|c| c.attached && c.kind == ComponentKind::FormulaRoot);
        let has_shader = scene
            .entity_components(eid)
            .any(|c| c.attached && c.kind == ComponentKind::ShaderRoot);
        if !has_formula && has_shader {
            return None;
        }
    }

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
