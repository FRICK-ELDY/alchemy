//! Subtree partial ACL (`EDIT_SCOPE_OWNER_SUB`), shared Context Radial owner-only ACL
//! (`ContextRadialRoot` · s-888), and protection-lock checks for edit ops.
//!
//! Guarantees:
//! - Fail-closed on ancestor cycle/overflow or missing `EDIT_SCOPE_OWNER_SUB` on a
//!   `ContextRadialRoot`.
//! - Host and world owner (`Privileged`) override regular S22 subtree scopes, but are
//!   fail-closed blocked from operating on another user's `ContextRadialRoot` subtree
//!   (only `Despawn` is permitted for moderation / ghost cleanup).
//! - Non-privileged `CoEditor` may set `EDIT_SCOPE_OWNER_SUB == editor_sub` only on the
//!   root Slot of a `SpawnPrefab` that attaches an enabled `ContextRadialRoot`.
//! - Protection-locked entities reject structural and field mutations.
//!
//! Non-guarantees: session signature verification or SoftLease arbitration.

use super::*;

/// True when `editor_sub` is permitted to edit `entity_id` under subtree partial ACL (S22).
///
/// Host / world owner (`is_host_or_owner = true`) overrides regular S22 scopes (call
/// [`op_blocked_by_context_radial_acl_locked`] for `ContextRadialRoot` owner-only enforcement).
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

/// True when a `SpawnPrefab` obeys the s-888 `ContextRadialRoot` / `EDIT_SCOPE_OWNER_SUB` rules:
/// - `ContextRadialRoot` may only appear once, enabled, on the prefab root (`root_local_entity_id`).
/// - Whenever `ContextRadialRoot` is present, the root MUST also set a single valid
///   `EDIT_SCOPE_OWNER_SUB` (non-empty, trimmed UTF-8, no control chars); for `CoEditor`, it must
///   equal `editor_sub`.
/// - Without `ContextRadialRoot`, `Privileged` actors keep existing S22 zone semantics while
///   `CoEditor` actors are forbidden from setting `EDIT_SCOPE_OWNER_SUB` on any node.
fn spawn_prefab_allowed_context_radial_scope(
    p: &alchemy_protocol::EditSpawnPrefab,
    editor_sub: &str,
    is_privileged: bool,
) -> bool {
    let root_kind = alchemy_shared_sim::ComponentKind::ContextRadialRoot.as_u16() as u32;
    let mut saw_root_marker = false;
    for comp in &p.components {
        if comp.component_kind != root_kind {
            continue;
        }
        if comp.owner_local_id != p.root_local_entity_id || !comp.enabled || saw_root_marker {
            return false;
        }
        saw_root_marker = true;
    }

    if !saw_root_marker && is_privileged {
        return true;
    }

    let mut saw_root_owner = false;
    for node in &p.nodes {
        for prop in &node.props {
            if prop.prop_key != alchemy_protocol::edit_field_id::EDIT_SCOPE_OWNER_SUB {
                continue;
            }
            if node.local_entity_id != p.root_local_entity_id || saw_root_owner {
                return false;
            }
            let Some(alchemy_protocol::prefab_spawn_prop::Value::BytesVal(raw)) =
                prop.value.as_ref()
            else {
                return false;
            };
            let Ok(owner) = core::str::from_utf8(raw) else {
                return false;
            };
            if owner.is_empty() || owner.trim() != owner || owner.chars().any(char::is_control) {
                return false;
            }
            if editor_sub.is_empty() || owner != editor_sub {
                return false;
            }
            saw_root_owner = true;
        }
    }

    if saw_root_marker {
        saw_root_owner
    } else {
        !saw_root_owner
    }
}

/// True when `op` targets a `ContextRadialRoot` subtree not owned by `editor_sub` (s-888 Plan A).
///
/// Even `Privileged` (Host / world owner) is blocked from mutating or operating on another
/// user's `ContextRadialRoot` subtree; only `Despawn` is allowed for `Privileged` to support
/// moderation and ghost cleanup. Regular S22 zones (without `ContextRadialRoot`) are unaffected.
pub(super) fn op_blocked_by_context_radial_acl_locked(
    op: &OpKind,
    led: &LiveEditLedger,
    editor_sub: &str,
    is_privileged: bool,
) -> bool {
    let in_context_radial = |eid: u32| -> bool {
        eid != 0 && !matches!(led.store().effective_context_radial_owner(eid), Ok(None))
    };
    let blocked_entity = |eid: u32| -> bool {
        if eid == 0 {
            return false;
        }
        match led.store().effective_context_radial_owner(eid) {
            Ok(None) => false,
            Ok(Some(owner)) => owner != editor_sub,
            Err(_) => true,
        }
    };
    match op {
        OpKind::Spawn(_) | OpKind::Save => false,
        OpKind::Despawn(eid) => {
            if is_privileged {
                false
            } else {
                blocked_entity(*eid)
            }
        }
        OpKind::Reparent(r) => {
            let cur_parent = led.parent_of(r.child_entity_id);
            // Never allow pulling an external entity into a ContextRadialRoot subtree
            // (even by the radial's owner), which would hijack shared world entities out
            // of Privileged edit/rescue reach.
            let pull_into_radial =
                in_context_radial(r.new_parent_entity_id) && !in_context_radial(r.child_entity_id);
            pull_into_radial
                || blocked_entity(r.child_entity_id)
                || blocked_entity(cur_parent)
                || blocked_entity(r.new_parent_entity_id)
        }
        OpKind::SetFieldsPos(fs) => fs.iter().any(|f| blocked_entity(f.entity_id)),
        OpKind::SetField(f) => {
            if f.component_id == 0
                && f.field_id == alchemy_protocol::edit_field_id::EDIT_SCOPE_OWNER_SUB
                && in_context_radial(f.entity_id)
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
        OpKind::AttachComponent(a) => {
            a.component_kind == alchemy_shared_sim::ComponentKind::ContextRadialRoot.as_u16() as u32
                || blocked_entity(a.entity_id)
        }
        OpKind::DetachComponent(d) => {
            led.component_owner_and_kind(d.component_id)
                .is_some_and(|(owner, kind)| {
                    kind == alchemy_shared_sim::ComponentKind::ContextRadialRoot
                        || blocked_entity(owner)
                })
        }
        OpKind::SetComponentEnabled(e) => {
            led.component_owner_and_kind(e.component_id)
                .is_some_and(|(owner, kind)| {
                    kind == alchemy_shared_sim::ComponentKind::ContextRadialRoot
                        || blocked_entity(owner)
                })
        }
        OpKind::Duplicate(d) => {
            let parent = led.parent_of(d.source_entity_id);
            blocked_entity(d.source_entity_id) || blocked_entity(parent)
        }
        OpKind::CreateNode(c) => blocked_entity(c.parent_entity_id),
        OpKind::RestoreFromTrash(r) => {
            in_context_radial(r.restore_parent_entity_id)
                || blocked_entity(r.entity_id)
                || blocked_entity(r.restore_parent_entity_id)
        }
        OpKind::SpawnPrefab(p) => {
            let spawning_inside_radial = in_context_radial(p.parent_entity_id);
            let has_nested_radial_or_scope = spawning_inside_radial
                && (p.components.iter().any(|c| {
                    c.component_kind
                        == alchemy_shared_sim::ComponentKind::ContextRadialRoot.as_u16() as u32
                }) || p.nodes.iter().any(|n| {
                    n.props.iter().any(|pr| {
                        pr.prop_key == alchemy_protocol::edit_field_id::EDIT_SCOPE_OWNER_SUB
                    })
                }));
            blocked_entity(p.parent_entity_id)
                || has_nested_radial_or_scope
                || !spawn_prefab_allowed_context_radial_scope(p, editor_sub, is_privileged)
        }
        OpKind::Batch(subs) => {
            let has_create_node = subs
                .iter()
                .any(|sub| matches!(sub, BatchSubOp::CreateNode(_)));
            subs.iter().any(|sub| {
                if has_create_node {
                    match sub {
                        BatchSubOp::Reparent(r)
                            if r.new_parent_entity_id != 0
                                && !led.contains_entity(r.new_parent_entity_id) =>
                        {
                            return true;
                        }
                        BatchSubOp::SetField(f)
                            if f.component_id == 0
                                && f.field_id
                                    == alchemy_protocol::edit_field_id::EDIT_SCOPE_OWNER_SUB
                                && !led.contains_entity(f.entity_id) =>
                        {
                            return true;
                        }
                        _ => {}
                    }
                }
                batch_sub_op_blocked_by_context_radial_acl_locked(
                    sub,
                    led,
                    editor_sub,
                    is_privileged,
                )
            })
        }
    }
}

/// Evaluate `ContextRadialRoot` owner-only ACL for a single [`BatchSubOp`] against the
/// current ledger state (shared by the pre-check gate and per-step `apply_batch` check).
pub(super) fn batch_sub_op_blocked_by_context_radial_acl_locked(
    sub: &BatchSubOp,
    led: &LiveEditLedger,
    editor_sub: &str,
    is_privileged: bool,
) -> bool {
    match sub {
        BatchSubOp::SetField(f) => op_blocked_by_context_radial_acl_locked(
            &OpKind::SetField(f.clone()),
            led,
            editor_sub,
            is_privileged,
        ),
        BatchSubOp::Reparent(r) => op_blocked_by_context_radial_acl_locked(
            &OpKind::Reparent(*r),
            led,
            editor_sub,
            is_privileged,
        ),
        BatchSubOp::AttachComponent(a) => op_blocked_by_context_radial_acl_locked(
            &OpKind::AttachComponent(*a),
            led,
            editor_sub,
            is_privileged,
        ),
        BatchSubOp::DetachComponent(d) => op_blocked_by_context_radial_acl_locked(
            &OpKind::DetachComponent(*d),
            led,
            editor_sub,
            is_privileged,
        ),
        BatchSubOp::SetComponentEnabled(e) => op_blocked_by_context_radial_acl_locked(
            &OpKind::SetComponentEnabled(*e),
            led,
            editor_sub,
            is_privileged,
        ),
        BatchSubOp::Despawn(eid) => op_blocked_by_context_radial_acl_locked(
            &OpKind::Despawn(*eid),
            led,
            editor_sub,
            is_privileged,
        ),
        BatchSubOp::CreateNode(c) => op_blocked_by_context_radial_acl_locked(
            &OpKind::CreateNode(c.clone()),
            led,
            editor_sub,
            is_privileged,
        ),
    }
}

/// True when a non-privileged Co-Editor op violates subtree partial ACL (`EDIT_SCOPE_OWNER_SUB` · S22).
#[cfg(test)]
pub(super) fn op_blocked_by_subtree_acl(
    op: &OpKind,
    live_edit: &SharedLiveEdit,
    editor_sub: &str,
) -> Result<bool> {
    let led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    Ok(op_blocked_by_subtree_acl_locked(op, &led, editor_sub))
}

pub(super) fn op_blocked_by_subtree_acl_locked(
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
pub(super) fn op_blocked_by_protection_lock(
    op: &OpKind,
    live_edit: &SharedLiveEdit,
) -> Result<bool> {
    let led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let blocked = op_blocked_by_protection_lock_locked(op, &led);
    Ok(blocked)
}

pub(super) fn op_blocked_by_protection_lock_locked(op: &OpKind, led: &LiveEditLedger) -> bool {
    let is_locked = |eid: u32| -> bool {
        led.flags_of(eid)
            .is_some_and(alchemy_protocol::scene_entry_locked)
    };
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
