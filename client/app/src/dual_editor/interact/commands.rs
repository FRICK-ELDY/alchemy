//! Command builders and lock checks for DualEditor spatial edits (s-914 / s-1060).

#![forbid(unsafe_code)]

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{edit_field_id, hash_f64, EditOp, EditSetField, SCENE_FLAG_LOCKED};
use alchemy_shared_sim::shader_ast::ShaderGraph;
use alchemy_shared_sim::{ComponentKind, EntityId, PropValue, SceneStore};

use super::{DualEditorCommand, NODE_MOVE_POS_EPS};

/// Build a Pack / Unpack toggle command for `root_entity_id` (`FormulaRoot` or `ShaderRoot`, s-914 / s-1052).
///
/// Prefers `FormulaRoot` when both exist on the same entity; falls back to `ShaderRoot` otherwise.
/// Returns `None` fail-closed when `read_only`, entity is locked, or no live `FormulaRoot` / `ShaderRoot` exists.
pub fn build_toggle_pack_unpack_command(
    store: &SceneStore,
    root_entity_id: EntityId,
    read_only: bool,
) -> Option<DualEditorCommand> {
    if read_only || root_entity_id == 0 || !store.is_live(root_entity_id) {
        return None;
    }
    if is_entity_or_ancestor_locked(store, root_entity_id) {
        return None;
    }
    if let Some(root_comp) = store
        .entity_components(root_entity_id)
        .find(|c| c.kind == ComponentKind::FormulaRoot && c.attached)
    {
        let current = matches!(
            root_comp.property(edit_field_id::FORMULA_ROOT_UNPACKED),
            Some(PropValue::Bool(true))
        );
        return Some(DualEditorCommand::SetComponentField {
            entity_id: root_entity_id,
            component_id: root_comp.id,
            field_id: edit_field_id::FORMULA_ROOT_UNPACKED,
            value: PropValue::Bool(!current),
        });
    }
    build_toggle_shader_pack_unpack_command(store, root_entity_id, read_only)
}

/// Build a Pack / Unpack (`SHADER_ROOT_UNPACKED`) toggle command for a `ShaderRoot` (s-1052).
fn build_toggle_shader_pack_unpack_command(
    store: &SceneStore,
    root_entity_id: EntityId,
    read_only: bool,
) -> Option<DualEditorCommand> {
    if read_only || root_entity_id == 0 || !store.is_live(root_entity_id) {
        return None;
    }
    if is_entity_or_ancestor_locked(store, root_entity_id) {
        return None;
    }
    let root_comp = store
        .entity_components(root_entity_id)
        .find(|c| c.kind == ComponentKind::ShaderRoot && c.attached)?;
    let current = matches!(
        root_comp.property(edit_field_id::SHADER_ROOT_UNPACKED),
        Some(PropValue::Bool(true))
    );
    Some(DualEditorCommand::SetComponentField {
        entity_id: root_entity_id,
        component_id: root_comp.id,
        field_id: edit_field_id::SHADER_ROOT_UNPACKED,
        value: PropValue::Bool(!current),
    })
}

/// Build a 1-`EditProposal` POS batch (at most 3 world-space `EditSetField` ops for `POS_X/Y/Z` with 32B CAS).
pub fn build_node_move_pos_batch_ops(
    entity_id: EntityId,
    before_world_pos: [f64; 3],
    after_world_pos: [f64; 3],
) -> Vec<EditOp> {
    if entity_id == 0 {
        return Vec::new();
    }
    let fields = [
        edit_field_id::POS_X,
        edit_field_id::POS_Y,
        edit_field_id::POS_Z,
    ];
    let mut ops = Vec::with_capacity(3);
    for (axis, &field_id) in fields.iter().enumerate() {
        let before = before_world_pos[axis];
        let after = after_world_pos[axis];
        if !before.is_finite() || !after.is_finite() || (after - before).abs() <= NODE_MOVE_POS_EPS
        {
            continue;
        }
        ops.push(EditOp {
            op: Some(Op::SetField(EditSetField {
                entity_id,
                field_id,
                value: alchemy_protocol::encode_f64(after).to_vec(),
                expected_value_hash: hash_f64(before).to_vec(),
                component_id: 0,
            })),
        });
    }
    ops
}

/// Build an atomic 1-`EditProposal` 2-op batch (`EditBatch`) updating two fields on the same
/// component (e.g. `FORMULA_NODE_IMPULSE_IN_SLOT` + `FORMULA_NODE_IMPULSE_IN`; s-1057).
pub fn build_component_field_pair_batch_ops(
    entity_id: EntityId,
    component_id: alchemy_shared_sim::ComponentId,
    first: (u32, &PropValue),
    second: (u32, &PropValue),
) -> Option<Vec<EditOp>> {
    if entity_id == 0 || component_id == 0 {
        return None;
    }
    let mut ops = Vec::with_capacity(2);
    for (field_id, val) in [first, second] {
        let spec = alchemy_shared_sim::lookup_field_spec(field_id)?;
        let encoded = spec.encode(val)?;
        ops.push(EditOp {
            op: Some(Op::SetField(EditSetField {
                entity_id,
                field_id,
                value: encoded,
                expected_value_hash: Vec::new(),
                component_id,
            })),
        });
    }
    Some(ops)
}

#[inline]
pub(super) fn is_entity_locked(store: &SceneStore, entity_id: EntityId) -> bool {
    matches!(
        store.property(entity_id, edit_field_id::FLAGS),
        Some(PropValue::U32(flags)) if (flags & SCENE_FLAG_LOCKED) != 0
    )
}

pub(super) fn is_entity_or_ancestor_locked(store: &SceneStore, entity_id: EntityId) -> bool {
    let mut cur = entity_id;
    for _ in 0..64 {
        if cur == 0 {
            return false;
        }
        if is_entity_locked(store, cur) {
            return true;
        }
        match store.parent(cur) {
            Some(p) if p == cur => return true,
            Some(p) => cur = p,
            None => return false,
        }
    }
    true
}

/// Extract the [`ShaderGraph`] owned by `root_entity_id` (first live enabled attached `ShaderRoot`).
pub(super) fn shader_graph_for_root(
    store: &SceneStore,
    root_entity_id: EntityId,
) -> Option<ShaderGraph> {
    if root_entity_id == 0 || !store.is_live(root_entity_id) {
        return None;
    }
    let root_comp = store
        .entity_components(root_entity_id)
        .find(|c| c.kind == ComponentKind::ShaderRoot && c.attached && c.enabled)?;
    ShaderGraph::from_scene_store(store, root_comp.id)
}
