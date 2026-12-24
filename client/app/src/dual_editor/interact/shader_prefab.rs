//! `EditSpawnPrefab` builders for `FluxTool` Shader pull-spawn (`Const`) and `Texture2D`
//! `HeldRefGrab` -> `ParamTexture` spatial drop (s-1063).

#![forbid(unsafe_code)]

use alchemy_protocol::{
    edit_field_id, EditSpawnPrefab, PrefabSpawnComponent, PrefabSpawnNode, PrefabSpawnProp,
};
use alchemy_shared_sim::shader_ast::{
    ShaderOp, ShaderPullSpawnPlan, ShaderTextureRefSpawnSpec, ShaderValueType,
};
use alchemy_shared_sim::{
    prop_value_to_spawn_proto, ComponentKind, EntityId, PropValue, SceneStore,
};
use glam::Vec3;

use super::commands::is_entity_or_ancestor_locked;
use super::prefab::read_entity_pos;
use super::PendingPullWireConnect;

/// Build Phase A `EditSpawnPrefab` + Phase B [`PendingPullWireConnect`] for pulling a typed
/// `ShaderNode(Const)` from a `ShaderNode` input port (s-1063).
pub fn build_shader_pull_const_prefab(
    store: &SceneStore,
    plan: &ShaderPullSpawnPlan,
    world_pos: Vec3,
    read_only: bool,
) -> Option<(EditSpawnPrefab, PendingPullWireConnect)> {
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
        .any(|c| c.attached && c.kind == ComponentKind::ShaderRoot);
    if !has_root {
        return None;
    }
    let local_pos = world_pos - read_entity_pos(store, plan.root_entity_id);
    if !local_pos.is_finite() {
        return None;
    }
    let prop =
        |key: u32, val: PropValue| -> PrefabSpawnProp { prop_value_to_spawn_proto(key, &val) };
    let comp_props = vec![
        prop(
            edit_field_id::SHADER_NODE_OP,
            PropValue::U32(ShaderOp::Const as u32),
        ),
        prop(
            edit_field_id::SHADER_NODE_VALUE_TYPE,
            PropValue::U32(plan.value_type as u32),
        ),
        prop(
            edit_field_id::SHADER_NODE_CONST_F32X4,
            PropValue::F32x4(plan.default_const),
        ),
    ];
    let prefab =
        build_single_child_shader_prefab(plan.root_entity_id, local_pos, "Const", comp_props);
    let pending = PendingPullWireConnect {
        local_component_id: 1,
        target_entity_id: plan.target_entity_id,
        target_component_id: plan.target_component_id,
        field_id: plan.field_id,
    };
    Some((prefab, pending))
}

/// Build an atomic `EditSpawnPrefab` spawning a `ShaderNode(ParamTexture)` under a live unlocked
/// `ShaderRoot` from a grabbed `Texture2D` component reference (s-1063).
///
/// Fails closed if `packing_root_entity_id` is absent, locked, or not a `ShaderRoot`.
pub fn build_shader_param_texture_spawn_prefab(
    store: &SceneStore,
    spec: &ShaderTextureRefSpawnSpec,
    world_pos: Vec3,
    packing_root_entity_id: Option<EntityId>,
    read_only: bool,
) -> Option<EditSpawnPrefab> {
    if read_only || !world_pos.is_finite() {
        return None;
    }
    let root_eid = packing_root_entity_id.filter(|&eid| {
        eid != 0
            && store.is_live(eid)
            && store
                .entity_components(eid)
                .any(|c| c.attached && c.kind == ComponentKind::ShaderRoot)
    })?;
    if is_entity_or_ancestor_locked(store, root_eid) {
        return None;
    }
    let local_pos = world_pos - read_entity_pos(store, root_eid);
    if !local_pos.is_finite() {
        return None;
    }
    let prop =
        |key: u32, val: PropValue| -> PrefabSpawnProp { prop_value_to_spawn_proto(key, &val) };
    let comp_props = vec![
        prop(
            edit_field_id::SHADER_NODE_OP,
            PropValue::U32(ShaderOp::ParamTexture as u32),
        ),
        prop(
            edit_field_id::SHADER_NODE_VALUE_TYPE,
            PropValue::U32(ShaderValueType::Texture2D as u32),
        ),
        prop(
            edit_field_id::SHADER_NODE_TEXTURE_REF,
            PropValue::ComponentRef(spec.texture_component_id),
        ),
    ];
    Some(build_single_child_shader_prefab(
        root_eid, local_pos, "MainTex", comp_props,
    ))
}

fn build_single_child_shader_prefab(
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
    let shader_node_comp = PrefabSpawnComponent {
        local_component_id: 1,
        owner_local_id: 1,
        component_kind: ComponentKind::ShaderNode.as_u16() as u32,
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
        components: vec![shader_node_comp],
        spawn_ticket: String::new(),
        new_root_entity_id: 0,
        entity_remap: Vec::new(),
        component_remap: Vec::new(),
    }
}
