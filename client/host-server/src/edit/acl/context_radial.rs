//! Shared Context Radial owner-only ACL (`ContextRadialRoot` · s-888).
//!
//! Guarantees:
//! - Fail-closed on ancestor cycle/overflow or missing `EDIT_SCOPE_OWNER_SUB` on a
//!   `ContextRadialRoot`.
//! - Host and world owner (`Privileged`) are blocked from operating on another user's
//!   `ContextRadialRoot` subtree (only `Despawn` is permitted for moderation / ghost cleanup).
//! - Non-privileged `CoEditor` may set `EDIT_SCOPE_OWNER_SUB == editor_sub` only on the
//!   root Slot of a `SpawnPrefab` that attaches an enabled `ContextRadialRoot`.
//!
//! Non-guarantees: regular S22 subtree ACL or protection locks (see `subtree_lock`).

use super::super::*;

/// True when a `SpawnPrefab` obeys the s-888 `ContextRadialRoot` / `EDIT_SCOPE_OWNER_SUB` rules:
/// - `ContextRadialRoot` may only appear once, enabled, on the prefab root (`root_local_entity_id`).
/// - Whenever `ContextRadialRoot` is present, the root MUST also set a single valid
///   `EDIT_SCOPE_OWNER_SUB` (non-empty, trimmed UTF-8, no control chars); it must equal `editor_sub`.
/// - Without `ContextRadialRoot`, `Privileged` actors keep existing S22 zone semantics while
///   `CoEditor` actors are forbidden from setting `EDIT_SCOPE_OWNER_SUB` on any node.
pub(super) fn spawn_prefab_allowed_context_radial_scope(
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
pub(in super::super) fn op_blocked_by_context_radial_acl_locked(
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
pub(in super::super) fn batch_sub_op_blocked_by_context_radial_acl_locked(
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
