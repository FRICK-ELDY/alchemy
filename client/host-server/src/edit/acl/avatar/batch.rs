//! Atomic `Batch` avatar ACL validation (`AvatarRoot` / `AvatarWearer`, s-1148).
//!
//! Evaluates final `(source_node, asset_uri)` consistency across the entire batch so an owner
//! can swap from Avatar A to Avatar B (or clear `source_node = 0`) in one atomic `Batch` in any
//! field order, while rejecting mismatched or unauthorized final states fail-closed.

use std::collections::{HashMap, HashSet};

use alchemy_protocol::{decode_entity_ref, edit_field_id};
use alchemy_shared_sim::ComponentKind;

use super::super::super::commit::BatchSubOp;
use super::{
    avatar_root_set_field_blocked, can_mutate_avatar_root, decode_asset_uri_blake3,
    despawn_blocked_by_avatar_acl, entity_has_any_attached_avatar_root,
    entity_is_owned_avatar_root, owned_avatar_root_contains_blake3, raw_wearer_asset_uri_blake3,
    raw_wearer_source_node, wearer_final_state_blocked, AVATAR_ROOT_KIND_U32,
    AVATAR_WEARER_KIND_U32,
};
use crate::live_edit::LiveEditLedger;

/// Per-step avatar ACL check during atomic `Batch` execution (after whole-batch final-state ACL).
pub(in crate::edit) fn batch_sub_op_blocked_by_avatar_acl_locked(
    sub_op: &BatchSubOp,
    led: &LiveEditLedger,
    editor_sub: &str,
    is_privileged: bool,
    actor_user_root: Option<u32>,
) -> bool {
    let store = led.store();
    match sub_op {
        BatchSubOp::AttachComponent(a) => {
            if a.component_kind == AVATAR_WEARER_KIND_U32 {
                return actor_user_root != Some(a.entity_id);
            }
            if a.component_kind == AVATAR_ROOT_KIND_U32 {
                return !is_privileged || entity_has_any_attached_avatar_root(store, a.entity_id);
            }
            false
        }
        BatchSubOp::DetachComponent(d) => match led.component_owner_and_kind(d.component_id) {
            Some((owner, ComponentKind::AvatarWearer)) => actor_user_root != Some(owner),
            Some((_, ComponentKind::AvatarRoot)) => {
                !can_mutate_avatar_root(store, d.component_id, editor_sub, is_privileged)
            }
            _ => false,
        },
        BatchSubOp::SetComponentEnabled(e) => match led.component_owner_and_kind(e.component_id) {
            Some((owner, ComponentKind::AvatarWearer)) => actor_user_root != Some(owner),
            Some((_, ComponentKind::AvatarRoot)) => {
                !can_mutate_avatar_root(store, e.component_id, editor_sub, is_privileged)
            }
            _ => false,
        },
        BatchSubOp::SetField(f) => {
            if f.component_id == 0 {
                return f.field_id == edit_field_id::AVATAR_OWNER_SUB && !is_privileged;
            }
            match led.component_owner_and_kind(f.component_id) {
                Some((_, ComponentKind::AvatarRoot)) => {
                    avatar_root_set_field_blocked(store, f, editor_sub, is_privileged)
                }
                Some((owner, ComponentKind::AvatarWearer)) => {
                    if actor_user_root != Some(owner) || editor_sub.is_empty() {
                        return true;
                    }
                    match f.field_id {
                        edit_field_id::AVATAR_WEARER_SOURCE_NODE => {
                            let Some(src) = decode_entity_ref(&f.value) else {
                                return true;
                            };
                            src != 0 && !entity_is_owned_avatar_root(store, src, editor_sub)
                        }
                        edit_field_id::AVATAR_WEARER_ASSET_URI => {
                            let Ok(maybe_b3) = decode_asset_uri_blake3(&f.value) else {
                                return true;
                            };
                            maybe_b3.is_some_and(|b3| {
                                !owned_avatar_root_contains_blake3(store, editor_sub, &b3)
                            })
                        }
                        _ => false,
                    }
                }
                _ => f.field_id == edit_field_id::AVATAR_OWNER_SUB && !is_privileged,
            }
        }
        BatchSubOp::Despawn(eid) => {
            despawn_blocked_by_avatar_acl(store, *eid, editor_sub, is_privileged)
        }
        BatchSubOp::Reparent(_) | BatchSubOp::CreateNode(_) => false,
    }
}

/// Whole-batch pre-check that validates every sub-op AND final `(source_node, asset_uri)`
/// consistency on every touched `AvatarWearer` component (enables atomic 1-batch avatar swap).
pub(super) fn batch_blocked_by_avatar_acl_locked(
    items: &[BatchSubOp],
    led: &LiveEditLedger,
    editor_sub: &str,
    is_privileged: bool,
    actor_user_root: Option<u32>,
) -> bool {
    let store = led.store();
    let mut staged_wearer_owners: HashMap<u64, u32> = HashMap::new();
    let mut staged_sources: HashMap<u64, u32> = HashMap::new();
    let mut staged_uris: HashMap<u64, Option<String>> = HashMap::new();
    let mut touched_wearers: HashSet<u64> = HashSet::new();

    for sub_op in items {
        match sub_op {
            BatchSubOp::AttachComponent(a) => {
                if a.component_kind == AVATAR_WEARER_KIND_U32 {
                    if actor_user_root != Some(a.entity_id) {
                        return true;
                    }
                    staged_wearer_owners.insert(a.component_id, a.entity_id);
                    staged_sources.insert(a.component_id, 0);
                    staged_uris.insert(a.component_id, None);
                } else if a.component_kind == AVATAR_ROOT_KIND_U32
                    && (!is_privileged || entity_has_any_attached_avatar_root(store, a.entity_id))
                {
                    return true;
                }
            }
            BatchSubOp::DetachComponent(d) => {
                let owner_kind = staged_wearer_owners
                    .get(&d.component_id)
                    .copied()
                    .map(|o| (o, ComponentKind::AvatarWearer))
                    .or_else(|| led.component_owner_and_kind(d.component_id));
                match owner_kind {
                    Some((owner, ComponentKind::AvatarWearer)) => {
                        if actor_user_root != Some(owner) {
                            return true;
                        }
                        staged_wearer_owners.remove(&d.component_id);
                        staged_sources.remove(&d.component_id);
                        staged_uris.remove(&d.component_id);
                        touched_wearers.remove(&d.component_id);
                    }
                    Some((_, ComponentKind::AvatarRoot))
                        if !can_mutate_avatar_root(
                            store,
                            d.component_id,
                            editor_sub,
                            is_privileged,
                        ) =>
                    {
                        return true;
                    }
                    _ => {}
                }
            }
            BatchSubOp::SetComponentEnabled(e) => {
                let owner_kind = staged_wearer_owners
                    .get(&e.component_id)
                    .copied()
                    .map(|o| (o, ComponentKind::AvatarWearer))
                    .or_else(|| led.component_owner_and_kind(e.component_id));
                match owner_kind {
                    Some((owner, ComponentKind::AvatarWearer)) => {
                        if actor_user_root != Some(owner) {
                            return true;
                        }
                        if e.enabled {
                            touched_wearers.insert(e.component_id);
                        }
                    }
                    Some((_, ComponentKind::AvatarRoot))
                        if !can_mutate_avatar_root(
                            store,
                            e.component_id,
                            editor_sub,
                            is_privileged,
                        ) =>
                    {
                        return true;
                    }
                    _ => {}
                }
            }
            BatchSubOp::SetField(f) => {
                if f.component_id == 0 {
                    if f.field_id == edit_field_id::AVATAR_OWNER_SUB && !is_privileged {
                        return true;
                    }
                    continue;
                }
                let owner_kind = staged_wearer_owners
                    .get(&f.component_id)
                    .copied()
                    .map(|o| (o, ComponentKind::AvatarWearer))
                    .or_else(|| led.component_owner_and_kind(f.component_id));
                match owner_kind {
                    Some((_, ComponentKind::AvatarRoot)) => {
                        if avatar_root_set_field_blocked(store, f, editor_sub, is_privileged) {
                            return true;
                        }
                    }
                    Some((owner, ComponentKind::AvatarWearer)) => {
                        if actor_user_root != Some(owner) || editor_sub.is_empty() {
                            return true;
                        }
                        match f.field_id {
                            edit_field_id::AVATAR_WEARER_SOURCE_NODE => {
                                let Some(src) = decode_entity_ref(&f.value) else {
                                    return true;
                                };
                                staged_sources.insert(f.component_id, src);
                                touched_wearers.insert(f.component_id);
                            }
                            edit_field_id::AVATAR_WEARER_ASSET_URI => {
                                let Ok(maybe_b3) = decode_asset_uri_blake3(&f.value) else {
                                    return true;
                                };
                                staged_uris.insert(f.component_id, maybe_b3);
                                touched_wearers.insert(f.component_id);
                            }
                            _ => {}
                        }
                    }
                    _ => {
                        if f.field_id == edit_field_id::AVATAR_OWNER_SUB && !is_privileged {
                            return true;
                        }
                    }
                }
            }
            BatchSubOp::Despawn(eid) => {
                if despawn_blocked_by_avatar_acl(store, *eid, editor_sub, is_privileged) {
                    return true;
                }
            }
            BatchSubOp::Reparent(_) | BatchSubOp::CreateNode(_) => {}
        }
    }

    for cid in touched_wearers {
        let final_source = staged_sources
            .get(&cid)
            .copied()
            .unwrap_or_else(|| raw_wearer_source_node(store, cid));
        let final_uri = if let Some(u) = staged_uris.get(&cid) {
            u.clone()
        } else {
            raw_wearer_asset_uri_blake3(store, cid)
        };
        if wearer_final_state_blocked(store, editor_sub, final_source, final_uri.as_deref()) {
            return true;
        }
    }
    false
}
