//! `EditSpawnPrefab` builders for `FluxTool` pull-spawn (`Const` / `Display`) and
//! `HeldRefGrab` spatial drop (`ReadComponentField` / `DriveField` / `SetField`) (s-1060).

#![forbid(unsafe_code)]

use alchemy_protocol::{
    edit_field_id, EditSpawnPrefab, PrefabSpawnComponent, PrefabSpawnNode, PrefabSpawnProp,
};
use alchemy_shared_sim::dual_ast::{
    FormulaOp, FormulaPullSpawnKind, FormulaPullSpawnPlan, FormulaPullWireTarget,
    FormulaRefNodeSpawnSpec, FormulaValue,
};
use alchemy_shared_sim::{
    prop_value_to_spawn_proto, ComponentKind, EntityId, PropValue, SceneStore,
};
use glam::Vec3;

use super::commands::is_entity_or_ancestor_locked;
use super::PendingPullWireConnect;

/// Build an `EditSpawnPrefab` (and optional Phase B wiring record) for a port pull-spawn plan (s-1060).
///
/// - `OutputDisplay`: 1-step atomic `EditSpawnPrefab` under `plan.root_entity_id` with
///   `FORMULA_NODE_IN_A` pre-bound to `source_component_id`.
/// - `InputConst`: Phase A `EditSpawnPrefab` under `plan.root_entity_id` with typed default value,
///   returning `Some(PendingPullWireConnect)` so Phase B binds the anchor's input port on commit.
pub fn build_pull_spawn_prefab(
    store: &SceneStore,
    plan: &FormulaPullSpawnPlan,
    world_pos: Vec3,
    read_only: bool,
) -> Option<(EditSpawnPrefab, Option<PendingPullWireConnect>)> {
    if read_only
        || !world_pos.is_finite()
        || plan.root_entity_id == 0
        || !store.is_live(plan.root_entity_id)
        || is_entity_or_ancestor_locked(store, plan.root_entity_id)
    {
        return None;
    }
    let has_root = store
        .entity_components(plan.root_entity_id)
        .any(|c| c.attached && c.kind == ComponentKind::FormulaRoot);
    if !has_root {
        return None;
    }

    let local_pos = world_pos - read_entity_pos(store, plan.root_entity_id);
    if !local_pos.is_finite() {
        return None;
    }

    let prop =
        |key: u32, val: PropValue| -> PrefabSpawnProp { prop_value_to_spawn_proto(key, &val) };

    let (display_name, mut comp_props, pending_wire) = match (plan.kind, plan.wire) {
        (
            FormulaPullSpawnKind::InputConst {
                value_type,
                default_value,
            },
            FormulaPullWireTarget::ConnectNewAsSource {
                target_entity_id,
                target_component_id,
                field_id,
            },
        ) => {
            let mut props = vec![
                prop(
                    edit_field_id::FORMULA_NODE_OP,
                    PropValue::U32(FormulaOp::Const as u32),
                ),
                prop(
                    edit_field_id::FORMULA_NODE_VALUE_TYPE,
                    PropValue::U32(value_type as u32),
                ),
            ];
            append_const_value_props(&mut props, default_value);
            (
                "Const",
                props,
                Some(PendingPullWireConnect {
                    local_component_id: 1,
                    target_entity_id,
                    target_component_id,
                    field_id,
                }),
            )
        }
        (
            FormulaPullSpawnKind::OutputDisplay { value_type },
            FormulaPullWireTarget::ConnectExistingAsSource {
                source_component_id,
            },
        ) => {
            let props = vec![
                prop(
                    edit_field_id::FORMULA_NODE_OP,
                    PropValue::U32(FormulaOp::Display as u32),
                ),
                prop(
                    edit_field_id::FORMULA_NODE_VALUE_TYPE,
                    PropValue::U32(value_type as u32),
                ),
                prop(
                    edit_field_id::FORMULA_NODE_IN_A,
                    PropValue::ComponentRef(source_component_id),
                ),
            ];
            ("Display", props, None)
        }
        _ => return None,
    };

    comp_props.shrink_to_fit();
    let prefab =
        build_single_child_formula_prefab(plan.root_entity_id, local_pos, display_name, comp_props);
    Some((prefab, pending_wire))
}

/// Build an atomic `EditSpawnPrefab` for a `HeldRefGrab` Source / Drive / Write node (s-1060).
///
/// - When `packing_root_entity_id` is a live unlocked `FormulaRoot`, spawns 1 child Slot under it.
/// - Otherwise atomically spawns an Unpacked `FormulaRoot` + 1 child `FormulaNode`.
pub fn build_ref_node_spawn_prefab(
    store: &SceneStore,
    spec: &FormulaRefNodeSpawnSpec,
    world_pos: Vec3,
    packing_root_entity_id: Option<EntityId>,
    read_only: bool,
) -> Option<EditSpawnPrefab> {
    if read_only || !world_pos.is_finite() {
        return None;
    }
    let prop =
        |key: u32, val: PropValue| -> PrefabSpawnProp { prop_value_to_spawn_proto(key, &val) };

    let mut comp_props = vec![
        prop(
            edit_field_id::FORMULA_NODE_OP,
            PropValue::U32(spec.op as u32),
        ),
        prop(
            edit_field_id::FORMULA_NODE_VALUE_TYPE,
            PropValue::U32(spec.value_type as u32),
        ),
        prop(
            edit_field_id::FORMULA_NODE_FIELD_CHANNEL,
            PropValue::U32(spec.field_channel as u32),
        ),
    ];
    match spec.op {
        FormulaOp::ReadComponentField => {
            comp_props.push(prop(
                edit_field_id::FORMULA_NODE_IN_A,
                PropValue::ComponentRef(spec.target_component_id),
            ));
            comp_props.push(prop(
                edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID,
                PropValue::U32(spec.field_id),
            ));
        }
        FormulaOp::DriveField | FormulaOp::SetField => {
            comp_props.push(prop(
                edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
                PropValue::ComponentRef(spec.target_component_id),
            ));
            comp_props.push(prop(
                edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
                PropValue::U32(spec.field_id),
            ));
        }
        _ => return None,
    }

    let valid_root = packing_root_entity_id.filter(|&eid| {
        eid != 0
            && store.is_live(eid)
            && store
                .entity_components(eid)
                .any(|c| c.attached && c.kind == ComponentKind::FormulaRoot)
    });

    if let Some(root_eid) = valid_root {
        if is_entity_or_ancestor_locked(store, root_eid) {
            return None;
        }
        let local_pos = world_pos - read_entity_pos(store, root_eid);
        if !local_pos.is_finite() {
            return None;
        }
        return Some(build_single_child_formula_prefab(
            root_eid,
            local_pos,
            spec.display_name,
            comp_props,
        ));
    }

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
            prop(
                edit_field_id::NODE_NAME,
                PropValue::Bytes(b"FormulaRoot".to_vec()),
            ),
            prop(edit_field_id::NODE_ACTIVE, PropValue::Bool(true)),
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
                edit_field_id::NODE_NAME,
                PropValue::Bytes(spec.display_name.as_bytes().to_vec()),
            ),
            prop(edit_field_id::NODE_ACTIVE, PropValue::Bool(true)),
        ],
    };
    let components = vec![
        PrefabSpawnComponent {
            local_component_id: 1,
            owner_local_id: 1,
            component_kind: ComponentKind::FormulaRoot.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(edit_field_id::FORMULA_ROOT_UNPACKED, PropValue::Bool(true)),
                prop(edit_field_id::FORMULA_ROOT_ENABLED, PropValue::Bool(true)),
                prop(
                    edit_field_id::FORMULA_ROOT_SCHEMA_VERSION,
                    PropValue::U32(1),
                ),
            ],
        },
        PrefabSpawnComponent {
            local_component_id: 2,
            owner_local_id: 2,
            component_kind: ComponentKind::FormulaNode.as_u16() as u32,
            enabled: true,
            props: comp_props,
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

fn build_single_child_formula_prefab(
    parent_root_eid: EntityId,
    local_pos: Vec3,
    display_name: &str,
    comp_props: Vec<PrefabSpawnProp>,
) -> EditSpawnPrefab {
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
                edit_field_id::NODE_NAME,
                PropValue::Bytes(display_name.as_bytes().to_vec()),
            ),
            prop(edit_field_id::NODE_ACTIVE, PropValue::Bool(true)),
        ],
    };
    let formula_node_comp = PrefabSpawnComponent {
        local_component_id: 1,
        owner_local_id: 1,
        component_kind: ComponentKind::FormulaNode.as_u16() as u32,
        enabled: true,
        props: comp_props,
    };
    EditSpawnPrefab {
        parent_entity_id: parent_root_eid,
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
    }
}

fn append_const_value_props(props: &mut Vec<PrefabSpawnProp>, val: FormulaValue) {
    let prop =
        |key: u32, val: PropValue| -> PrefabSpawnProp { prop_value_to_spawn_proto(key, &val) };
    match val {
        FormulaValue::Bool(b) => props.push(prop(
            edit_field_id::FORMULA_NODE_CONST_U32,
            PropValue::U32(u32::from(b)),
        )),
        FormulaValue::I32(i) => props.push(prop(
            edit_field_id::FORMULA_NODE_CONST_U32,
            PropValue::U32(i as u32),
        )),
        FormulaValue::F32(f) => props.push(prop(
            edit_field_id::FORMULA_NODE_CONST_F32X4,
            PropValue::F32x4([f, 0.0, 0.0, 0.0]),
        )),
        FormulaValue::Vec3(v) => props.push(prop(
            edit_field_id::FORMULA_NODE_CONST_F32X4,
            PropValue::F32x4([v[0], v[1], v[2], 0.0]),
        )),
        FormulaValue::Quat(q) => props.push(prop(
            edit_field_id::FORMULA_NODE_CONST_F32X4,
            PropValue::F32x4(q),
        )),
        FormulaValue::EntityRef(eid) => props.push(prop(
            edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
            PropValue::EntityRef(eid),
        )),
        FormulaValue::ComponentRef(cid) => props.push(prop(
            edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
            PropValue::ComponentRef(cid),
        )),
    }
}

pub(super) fn read_entity_pos(store: &SceneStore, entity_id: EntityId) -> Vec3 {
    let read_axis = |key: u32| match store.property(entity_id, key) {
        Some(PropValue::F32(v)) if v.is_finite() => *v,
        _ => 0.0,
    };
    Vec3::new(
        read_axis(edit_field_id::POS_X),
        read_axis(edit_field_id::POS_Y),
        read_axis(edit_field_id::POS_Z),
    )
}
