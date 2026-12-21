//! Subtree partial ACL (`EDIT_SCOPE_OWNER_SUB` · S22) and protection-lock checks (`SCENE_FLAG_LOCKED` · S9).
//!
//! Guarantees:
//! - Fail-closed on ancestor cycle/overflow when walking `EDIT_SCOPE_OWNER_SUB`.
//! - Non-privileged `CoEditor` ops targeting `SCENE_FLAG_LOCKED` entities or attempting
//!   privileged-only mutations (`Save`, toggling `SCENE_FLAG_LOCKED`) are rejected.
//!
//! Non-guarantees: `ContextRadialRoot` owner-only ACL (see `context_radial`) or capability bits
//! (see `inspector`).

use super::super::*;
use super::context_radial::spawn_prefab_allowed_context_radial_scope;

/// True when `editor_sub` is permitted to edit `entity_id` under subtree partial ACL (S22).
///
/// Host / world owner (`is_host_or_owner = true`) overrides regular S22 scopes (call
/// [`super::op_blocked_by_context_radial_acl_locked`] for `ContextRadialRoot` owner-only enforcement).
/// For Co-Editors, walks ancestors up to `MAX_PARENT_HOPS` and requires the nearest
/// `EDIT_SCOPE_OWNER_SUB` (if any) to match `editor_sub` (fail-closed on cycle/overflow).
pub fn subtree_acl_allows(
    store: &alchemy_shared_sim::SceneStore,
    entity_id: u32,
    editor_sub: &str,
    is_host_or_owner: bool,
) -> bool {
    if is_host_or_owner {
        return true;
    }
    match store.effective_edit_scope_owner(entity_id) {
        Ok(None) => true,
        Ok(Some(owner_sub)) => owner_sub == editor_sub,
        Err(_) => false,
    }
}

/// True when a non-privileged Co-Editor op violates subtree partial ACL (`EDIT_SCOPE_OWNER_SUB` · S22).
#[cfg(test)]
pub(in super::super) fn op_blocked_by_subtree_acl(
    op: &OpKind,
    live_edit: &SharedLiveEdit,
    editor_sub: &str,
) -> Result<bool> {
    let led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    Ok(op_blocked_by_subtree_acl_locked(op, &led, editor_sub))
}

pub(in super::super) fn op_blocked_by_subtree_acl_locked(
    op: &OpKind,
    led: &LiveEditLedger,
    editor_sub: &str,
) -> bool {
    let blocked_entity =
        |eid: u32| -> bool { eid != 0 && !subtree_acl_allows(led.store(), eid, editor_sub, false) };
    match op {
        OpKind::Spawn(_) | OpKind::Save => false,
        OpKind::Despawn(eid) => blocked_entity(*eid),
        OpKind::Reparent(r) => {
            let cur_parent = led.parent_of(r.child_entity_id);
            blocked_entity(r.child_entity_id)
                || blocked_entity(cur_parent)
                || blocked_entity(r.new_parent_entity_id)
        }
        OpKind::SetFieldsPos(fs) => fs.iter().any(|f| blocked_entity(f.entity_id)),
        OpKind::SetField(f) => {
            if f.component_id == 0
                && f.field_id == alchemy_protocol::edit_field_id::EDIT_SCOPE_OWNER_SUB
            {
                return true;
            }
            if f.component_id > 0 {
                return led
                    .component_owner_and_kind(f.component_id)
                    .is_some_and(|(owner, _)| blocked_entity(owner));
            }
            blocked_entity(f.entity_id)
        }
        OpKind::AttachComponent(a) => blocked_entity(a.entity_id),
        OpKind::DetachComponent(d) => led
            .component_owner_and_kind(d.component_id)
            .is_some_and(|(owner, _)| blocked_entity(owner)),
        OpKind::SetComponentEnabled(e) => led
            .component_owner_and_kind(e.component_id)
            .is_some_and(|(owner, _)| blocked_entity(owner)),
        OpKind::Duplicate(d) => {
            let parent = led.parent_of(d.source_entity_id);
            blocked_entity(d.source_entity_id) || blocked_entity(parent)
        }
        OpKind::CreateNode(c) => blocked_entity(c.parent_entity_id),
        OpKind::RestoreFromTrash(r) => {
            blocked_entity(r.entity_id) || blocked_entity(r.restore_parent_entity_id)
        }
        OpKind::SpawnPrefab(p) => {
            blocked_entity(p.parent_entity_id)
                || !spawn_prefab_allowed_context_radial_scope(p, editor_sub, false)
        }
        OpKind::Batch(subs) => subs.iter().any(|sub| match sub {
            BatchSubOp::SetField(f) => {
                op_blocked_by_subtree_acl_locked(&OpKind::SetField(f.clone()), led, editor_sub)
            }
            BatchSubOp::Reparent(r) => {
                op_blocked_by_subtree_acl_locked(&OpKind::Reparent(*r), led, editor_sub)
            }
            BatchSubOp::AttachComponent(a) => {
                op_blocked_by_subtree_acl_locked(&OpKind::AttachComponent(*a), led, editor_sub)
            }
            BatchSubOp::DetachComponent(d) => {
                op_blocked_by_subtree_acl_locked(&OpKind::DetachComponent(*d), led, editor_sub)
            }
            BatchSubOp::SetComponentEnabled(e) => {
                op_blocked_by_subtree_acl_locked(&OpKind::SetComponentEnabled(*e), led, editor_sub)
            }
            BatchSubOp::Despawn(eid) => {
                op_blocked_by_subtree_acl_locked(&OpKind::Despawn(*eid), led, editor_sub)
            }
            BatchSubOp::CreateNode(c) => {
                op_blocked_by_subtree_acl_locked(&OpKind::CreateNode(c.clone()), led, editor_sub)
            }
        }),
    }
}

/// True when a non-privileged Co-Editor op targets a `SCENE_FLAG_LOCKED` entity
/// or attempts a privileged-only action (Save / toggling `SCENE_FLAG_LOCKED` · S9).
#[cfg(test)]
pub(in super::super) fn op_blocked_by_protection_lock(
    op: &OpKind,
    live_edit: &SharedLiveEdit,
) -> Result<bool> {
    let led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let blocked = op_blocked_by_protection_lock_locked(op, &led);
    Ok(blocked)
}

/// True when `eid` or any live ancestor (up to `MAX_PARENT_HOPS`, fail-closed on cycle/overflow)
/// carries `SCENE_FLAG_LOCKED` (S9 / s-912 / s-940).
pub(super) fn entity_is_protection_locked(led: &LiveEditLedger, eid: u32) -> bool {
    let mut cur = eid;
    let mut hops = 0usize;
    while cur != 0 {
        if led
            .flags_of(cur)
            .is_some_and(alchemy_protocol::scene_entry_locked)
        {
            return true;
        }
        hops += 1;
        if hops > alchemy_shared_sim::MAX_PARENT_HOPS {
            return true;
        }
        cur = led.parent_of(cur);
    }
    false
}

pub(in super::super) fn op_blocked_by_protection_lock_locked(
    op: &OpKind,
    led: &LiveEditLedger,
) -> bool {
    // Walk self and ancestors up to MAX_PARENT_HOPS so entities nested under a
    // `SCENE_FLAG_LOCKED` ancestor (e.g. `FormulaNode` children under a locked `FormulaRoot`)
    // are protected fail-closed against non-privileged Co-Editor mutations (s-912).
    let is_locked = |eid: u32| -> bool { entity_is_protection_locked(led, eid) };
    match op {
        OpKind::Spawn(_) => false,
        OpKind::Save => true,
        OpKind::Despawn(eid) => is_locked(*eid),
        OpKind::Reparent(r) => {
            let cur_parent = led.parent_of(r.child_entity_id);
            is_locked(r.child_entity_id)
                || (cur_parent != 0 && is_locked(cur_parent))
                || (r.new_parent_entity_id != 0 && is_locked(r.new_parent_entity_id))
        }
        OpKind::SetFieldsPos(fs) => fs.iter().any(|f| is_locked(f.entity_id)),
        OpKind::AttachComponent(a) => is_locked(a.entity_id),
        OpKind::DetachComponent(d) => led
            .component_owner_and_kind(d.component_id)
            .is_some_and(|(owner, _)| is_locked(owner)),
        OpKind::SetComponentEnabled(e) => led
            .component_owner_and_kind(e.component_id)
            .is_some_and(|(owner, _)| is_locked(owner)),
        OpKind::Duplicate(d) => {
            let parent = led.parent_of(d.source_entity_id);
            led.subtree_has_locked(d.source_entity_id) || (parent != 0 && is_locked(parent))
        }
        OpKind::CreateNode(c) => {
            alchemy_protocol::scene_entry_locked(c.flags)
                || (c.parent_entity_id != 0 && is_locked(c.parent_entity_id))
        }
        OpKind::RestoreFromTrash(r) => {
            is_locked(r.entity_id)
                || (r.restore_parent_entity_id != 0 && is_locked(r.restore_parent_entity_id))
        }
        OpKind::SpawnPrefab(p) => {
            (p.parent_entity_id != 0 && is_locked(p.parent_entity_id))
                || p.nodes.iter().any(|n| {
                    n.props.iter().any(|prop| {
                        prop.prop_key == alchemy_protocol::edit_field_id::FLAGS
                            && matches!(
                                prop.value,
                                Some(alchemy_protocol::prefab_spawn_prop::Value::U32Val(f))
                                    if alchemy_protocol::scene_entry_locked(f)
                            )
                    })
                })
        }
        OpKind::Batch(items) => items.iter().any(|item| match item {
            BatchSubOp::SetField(f) => {
                op_blocked_by_protection_lock_locked(&OpKind::SetField(f.clone()), led)
            }
            BatchSubOp::Reparent(r) => {
                op_blocked_by_protection_lock_locked(&OpKind::Reparent(*r), led)
            }
            BatchSubOp::AttachComponent(a) => {
                op_blocked_by_protection_lock_locked(&OpKind::AttachComponent(*a), led)
            }
            BatchSubOp::DetachComponent(d) => {
                op_blocked_by_protection_lock_locked(&OpKind::DetachComponent(*d), led)
            }
            BatchSubOp::SetComponentEnabled(e) => {
                op_blocked_by_protection_lock_locked(&OpKind::SetComponentEnabled(*e), led)
            }
            BatchSubOp::Despawn(eid) => {
                op_blocked_by_protection_lock_locked(&OpKind::Despawn(*eid), led)
            }
            BatchSubOp::CreateNode(c) => {
                op_blocked_by_protection_lock_locked(&OpKind::CreateNode(c.clone()), led)
            }
        }),
        OpKind::SetField(f) => {
            let target_eid = if f.component_id > 0 {
                led.component_owner_and_kind(f.component_id)
                    .map(|(owner, _)| owner)
                    .unwrap_or(f.entity_id)
            } else {
                f.entity_id
            };
            if is_locked(target_eid) {
                true
            } else if f.component_id == 0 && f.field_id == alchemy_protocol::edit_field_id::FLAGS {
                alchemy_protocol::decode_flags(&f.value)
                    .is_some_and(alchemy_protocol::scene_entry_locked)
            } else {
                false
            }
        }
    }
}
