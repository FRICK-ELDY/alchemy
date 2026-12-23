//! Room capability gate enforcement (`EDIT_SCENE` / `OPERATE_INSPECTOR`) for edit ops (s-887).
//!
//! Guarantees:
//! - Every edit op requires [`alchemy_protocol::sim_capability::EDIT_SCENE`].
//! - Any op spawning, mutating, attaching/detaching/toggling, or despawning a `SceneInspector`
//!   or `NodeBrowser` component or Slot additionally requires
//!   [`alchemy_protocol::sim_capability::OPERATE_INSPECTOR`].
//! - Missing capability bits fail closed (`false`), decoupling future room permission models
//!   from individual op appliers.
//!
//! Non-guarantees: role-to-capability resolution (lives in `alchemy_protocol::sim_capability`).

use alchemy_protocol::edit_field_id as fid;
use alchemy_protocol::sim_capability::{has_all, EDIT_SCENE, OPERATE_INSPECTOR};
use alchemy_shared_sim::ComponentKind;

use super::super::*;

fn is_shared_panel_kind(kind: ComponentKind) -> bool {
    matches!(
        kind,
        ComponentKind::SceneInspector | ComponentKind::NodeBrowser
    )
}

fn entity_has_scene_inspector(led: &LiveEditLedger, entity_id: u32) -> bool {
    entity_id != 0
        && led
            .store()
            .entity_components(entity_id)
            .any(|c| c.attached && is_shared_panel_kind(c.kind))
}

fn subtree_has_scene_inspector(led: &LiveEditLedger, root_entity_id: u32) -> bool {
    if root_entity_id == 0 {
        return false;
    }
    if entity_has_scene_inspector(led, root_entity_id) {
        return true;
    }
    led.subtree_entity_ids(root_entity_id)
        .into_iter()
        .any(|eid| entity_has_scene_inspector(led, eid))
}

fn is_scene_inspector_field(field_id: u32) -> bool {
    matches!(
        field_id,
        fid::SCENE_INSPECTOR_ROOT_ENTITY
            | fid::SCENE_INSPECTOR_SELECTED_ENTITY
            | fid::NODE_BROWSER_DOMAIN
            | fid::NODE_BROWSER_CATEGORY_HASH
    )
}

/// True when `op` creates, mutates, or removes a `SceneInspector` or `NodeBrowser` component or Slot (s-887 / s-1059).
pub(in super::super) fn op_requires_inspector_capability_locked(
    op: &OpKind,
    led: &LiveEditLedger,
) -> bool {
    let inspector_kind = ComponentKind::SceneInspector.as_u16() as u32;
    let node_browser_kind = ComponentKind::NodeBrowser.as_u16() as u32;
    let is_panel_kind_u32 = |k: u32| k == inspector_kind || k == node_browser_kind;
    match op {
        OpKind::Spawn(_) | OpKind::Save => false,
        OpKind::Despawn(eid) => subtree_has_scene_inspector(led, *eid),
        OpKind::Reparent(r) => {
            subtree_has_scene_inspector(led, r.child_entity_id)
                || entity_has_scene_inspector(led, r.new_parent_entity_id)
        }
        OpKind::SetFieldsPos(fs) => fs
            .iter()
            .any(|f| entity_has_scene_inspector(led, f.entity_id)),
        OpKind::SetField(f) => {
            if is_scene_inspector_field(f.field_id) {
                return true;
            }
            if f.component_id > 0 {
                return led.component_owner_and_kind(f.component_id).is_some_and(
                    |(owner, kind)| {
                        is_shared_panel_kind(kind) || entity_has_scene_inspector(led, owner)
                    },
                );
            }
            entity_has_scene_inspector(led, f.entity_id)
        }
        OpKind::AttachComponent(a) => {
            is_panel_kind_u32(a.component_kind) || entity_has_scene_inspector(led, a.entity_id)
        }
        OpKind::DetachComponent(d) => {
            led.component_owner_and_kind(d.component_id)
                .is_some_and(|(owner, kind)| {
                    is_shared_panel_kind(kind) || entity_has_scene_inspector(led, owner)
                })
        }
        OpKind::SetComponentEnabled(e) => {
            led.component_owner_and_kind(e.component_id)
                .is_some_and(|(owner, kind)| {
                    is_shared_panel_kind(kind) || entity_has_scene_inspector(led, owner)
                })
        }
        OpKind::Duplicate(d) => subtree_has_scene_inspector(led, d.source_entity_id),
        OpKind::CreateNode(c) => entity_has_scene_inspector(led, c.parent_entity_id),
        OpKind::RestoreFromTrash(r) => {
            subtree_has_scene_inspector(led, r.entity_id)
                || entity_has_scene_inspector(led, r.restore_parent_entity_id)
        }
        OpKind::SpawnPrefab(p) => {
            entity_has_scene_inspector(led, p.parent_entity_id)
                || p.components
                    .iter()
                    .any(|c| is_panel_kind_u32(c.component_kind))
        }
        OpKind::Batch(subs) => subs.iter().any(|sub| match sub {
            BatchSubOp::SetField(f) => {
                op_requires_inspector_capability_locked(&OpKind::SetField(f.clone()), led)
            }
            BatchSubOp::Reparent(r) => {
                op_requires_inspector_capability_locked(&OpKind::Reparent(*r), led)
            }
            BatchSubOp::AttachComponent(a) => {
                op_requires_inspector_capability_locked(&OpKind::AttachComponent(*a), led)
            }
            BatchSubOp::DetachComponent(d) => {
                op_requires_inspector_capability_locked(&OpKind::DetachComponent(*d), led)
            }
            BatchSubOp::SetComponentEnabled(e) => {
                op_requires_inspector_capability_locked(&OpKind::SetComponentEnabled(*e), led)
            }
            BatchSubOp::Despawn(eid) => {
                op_requires_inspector_capability_locked(&OpKind::Despawn(*eid), led)
            }
            BatchSubOp::CreateNode(c) => {
                op_requires_inspector_capability_locked(&OpKind::CreateNode(c.clone()), led)
            }
        }),
    }
}

/// Fail-closed check verifying that `edit_caps` satisfies all capability bits required by `op` (s-887).
pub(in super::super) fn edit_caps_allow_op_locked(
    edit_caps: u32,
    op: &OpKind,
    led: &LiveEditLedger,
) -> bool {
    let required = if op_requires_inspector_capability_locked(op, led) {
        EDIT_SCENE | OPERATE_INSPECTOR
    } else {
        EDIT_SCENE
    };
    has_all(edit_caps, required)
}
