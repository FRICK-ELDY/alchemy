//! Formula / Dual-AST Ring 1 ACL gate and last-writer author tracking (s-940).
//!
//! Guarantees:
//! - Evaluates Dual-AST Ring 1 mutations against the same ACLs as human `EditProposal`s:
//!   `ContextRadialRoot` owner-only ACL (s-888, enforced even for `Privileged`), protection lock
//!   (`SCENE_FLAG_LOCKED` on self/ancestors · S9), subtree partial ACL (`EDIT_SCOPE_OWNER_SUB` · S22),
//!   and SoftLease exclusion (`soft_lease_allows` · S14).
//! - Defense-in-depth at the Ring 1 boundary: rejects `ComponentRole::Logic` self/cross-logic
//!   writes, `ContextRadialRoot` marker mutations, and `FLAGS` / `EDIT_SCOPE_OWNER_SUB` writes.
//! - Fail-closed on unrecorded sources: defaults to non-privileged with empty `editor_sub`;
//!   S22 `EDIT_SCOPE_OWNER_SUB` fallback applies **only** to S22 subtree checks and never
//!   grants `ContextRadialRoot` owner proof (only an explicit `logic_author` or the source's
//!   own `effective_context_radial_owner` may satisfy s-888).
//! - Tracks the last-writer actor identity on `FormulaRoot` / `Logic` entities atomically under
//!   the same `LiveEditLedger` lock as the `SceneStore` mutation (including `Despawn` and
//!   `Reparent` extraction of child `FormulaNode`s) so Co-Editor mutations downgrade a
//!   `Privileged`-authored Formula without TOCTOU windows, and rolls back on barrier failure.
//!
//! Non-guarantees:
//! - Ring 2 volatile overrides or allowed ComponentKind/field-band schemas.
//! - Persistence of `logic_authors` across room restart, Save reload, or Planned/Crash Handover
//!   (session-local memory only; unrecorded sources fail closed to non-privileged fallback).

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{ComponentKind, ComponentRole};

use super::subtree_lock::{entity_is_protection_locked, subtree_acl_allows};
use crate::live_edit::{LiveEditLedger, LogicAuthor, LogicAuthorUndo};

/// True when a Dual-AST Ring 1 effect originating from `source_entity_id` (`FormulaRoot` or
/// legacy `Logic` owner entity; `0` when unknown) is permitted to mutate `target_eid` under the
/// same ACL gates as human `EditProposal`s (s-940).
pub(crate) fn logic_ring1_target_allowed(
    led: &LiveEditLedger,
    source_entity_id: u32,
    target_eid: u32,
    target_component_kind: Option<ComponentKind>,
    target_field_id: Option<u32>,
) -> bool {
    if target_eid == 0 || !led.contains_entity(target_eid) {
        return false;
    }
    if source_entity_id != 0 && !led.contains_entity(source_entity_id) {
        return false;
    }
    if let Some(kind) = target_component_kind {
        if kind == ComponentKind::ContextRadialRoot
            || kind.role() == ComponentRole::Logic
            || kind.role() == ComponentRole::Avatar
        {
            return false;
        }
    }
    if matches!(
        target_field_id,
        Some(
            edit_field_id::FLAGS
                | edit_field_id::EDIT_SCOPE_OWNER_SUB
                | edit_field_id::AVATAR_OWNER_SUB
        )
    ) {
        return false;
    }

    let store = led.store();
    // Separate `radial_editor_sub` (s-888 owner proof) from `scope_editor_sub` (S22 zone ACL)
    // so an unrecorded FormulaRoot placed in an S22 zone (e.g. after handover) cannot inherit
    // the zone owner's identity to cross into that user's `ContextRadialRoot`.
    let (radial_editor_sub, scope_editor_sub, is_privileged): (&str, &str, bool) =
        if source_entity_id != 0 {
            if let Some(author) = led.logic_author(source_entity_id) {
                (
                    author.editor_sub.as_str(),
                    author.editor_sub.as_str(),
                    author.is_privileged,
                )
            } else {
                let radial_owner = match store.effective_context_radial_owner(source_entity_id) {
                    Ok(owner) => owner,
                    Err(_) => return false,
                };
                let scope_owner = match store.effective_edit_scope_owner(source_entity_id) {
                    Ok(owner) => owner,
                    Err(_) => return false,
                };
                (
                    radial_owner.unwrap_or(""),
                    radial_owner.or(scope_owner).unwrap_or(""),
                    false,
                )
            }
        } else {
            ("", "", false)
        };

    // 1) s-888 ContextRadialRoot owner-only ACL (applies even to Privileged actors).
    match store.effective_context_radial_owner(target_eid) {
        Ok(None) => {}
        Ok(Some(owner)) => {
            if radial_editor_sub.is_empty() || owner != radial_editor_sub {
                return false;
            }
        }
        Err(_) => return false,
    }

    // 2) S9 protection lock + S22 subtree partial ACL (enforced for non-privileged sources).
    if !is_privileged {
        if entity_is_protection_locked(led, target_eid) {
            return false;
        }
        if !subtree_acl_allows(store, target_eid, scope_editor_sub, false) {
            return false;
        }
    }

    // 3) S14 SoftLease exclusion (enforced for all actors; empty sub maps to actor_id 0 which
    //    is blocked by any active peer lease because `actor_id_from_sub` is always non-zero).
    let actor_id = if scope_editor_sub.is_empty() {
        0
    } else {
        alchemy_shared_sim::actor_id_from_sub(scope_editor_sub)
    };
    led.soft_lease_allows(target_eid, actor_id).is_ok()
}

fn has_logic_root_component(led: &LiveEditLedger, eid: u32) -> bool {
    eid != 0
        && led
            .store()
            .entity_components(eid)
            .any(|c| matches!(c.kind, ComponentKind::FormulaRoot | ComponentKind::Logic))
}

fn has_formula_root_component(led: &LiveEditLedger, eid: u32) -> bool {
    eid != 0
        && led
            .store()
            .entity_components(eid)
            .any(|c| c.kind == ComponentKind::FormulaRoot)
}

/// Resolve the `FormulaRoot` / `Logic` owner entity affected by a component mutation, if any.
///
/// Must be called under the same `LiveEditLedger` lock as the mutation (before `DetachComponent`,
/// or before/after `AttachComponent` / `SetComponentEnabled` / `SetComponentField`).
pub(in super::super) fn logic_author_target_for_component(
    led: &LiveEditLedger,
    component_id: u64,
) -> Option<u32> {
    let comp = led.store().component(component_id)?;
    match comp.kind {
        ComponentKind::FormulaRoot | ComponentKind::Logic => Some(comp.owner),
        ComponentKind::FormulaNode => {
            let parent = led.parent_of(comp.owner);
            has_formula_root_component(led, parent).then_some(parent)
        }
        _ => None,
    }
}

/// Atomically record `author` for a component mutation under the current ledger lock (s-940).
pub(in super::super) fn record_logic_author_for_component_target(
    led: &mut LiveEditLedger,
    target_root: Option<u32>,
    author: Option<&LogicAuthor>,
) {
    if let (Some(eid), Some(author)) = (target_root, author) {
        led.set_logic_author(eid, author.editor_sub.clone(), author.is_privileged);
    }
}

/// Atomically apply `author` for a `Reparent` mutation under the current ledger lock,
/// returning a per-op LIFO undo log when `collect_undo` is true (s-940).
pub(in super::super) fn record_logic_author_for_reparent(
    led: &mut LiveEditLedger,
    child_eid: u32,
    prev_parent: u32,
    new_parent: u32,
    author: Option<&LogicAuthor>,
    collect_undo: bool,
) -> LogicAuthorUndo {
    let mut undo = LogicAuthorUndo::new();
    let Some(author) = author else {
        return undo;
    };
    let mut targets = [0u32; 3];
    let mut len = 0usize;
    let mut push = |eid: u32| {
        if eid != 0 && !targets[..len].contains(&eid) {
            targets[len] = eid;
            len += 1;
        }
    };
    if has_formula_root_component(led, prev_parent) {
        push(prev_parent);
    }
    if has_logic_root_component(led, child_eid) {
        push(child_eid);
    }
    if has_formula_root_component(led, new_parent) {
        push(new_parent);
    }
    for &eid in &targets[..len] {
        led.apply_logic_author_with_undo(
            eid,
            author.editor_sub.clone(),
            author.is_privileged,
            collect_undo.then_some(&mut undo),
        );
    }
    undo
}

/// Atomically apply `author` for `CreateNode` under a `FormulaRoot` (s-940).
pub(in super::super) fn record_logic_author_for_create_node(
    led: &mut LiveEditLedger,
    parent_eid: u32,
    author: Option<&LogicAuthor>,
    collect_undo: bool,
) -> LogicAuthorUndo {
    let mut undo = LogicAuthorUndo::new();
    let Some(author) = author else {
        return undo;
    };
    if has_formula_root_component(led, parent_eid) {
        led.apply_logic_author_with_undo(
            parent_eid,
            author.editor_sub.clone(),
            author.is_privileged,
            collect_undo.then_some(&mut undo),
        );
    }
    undo
}

/// Atomically apply `author` for `RestoreFromTrash` (s-940).
pub(in super::super) fn record_logic_author_for_restore(
    led: &mut LiveEditLedger,
    entity_id: u32,
    restore_parent: u32,
    author: Option<&LogicAuthor>,
    collect_undo: bool,
) -> LogicAuthorUndo {
    let mut undo = LogicAuthorUndo::new();
    let Some(author) = author else {
        return undo;
    };
    if has_logic_root_component(led, entity_id) {
        led.apply_logic_author_with_undo(
            entity_id,
            author.editor_sub.clone(),
            author.is_privileged,
            collect_undo.then_some(&mut undo),
        );
    }
    if restore_parent != entity_id && has_formula_root_component(led, restore_parent) {
        led.apply_logic_author_with_undo(
            restore_parent,
            author.editor_sub.clone(),
            author.is_privileged,
            collect_undo.then_some(&mut undo),
        );
    }
    undo
}

/// Atomically apply `author` for `Duplicate` / `SpawnPrefab` remapped entities (s-940).
pub(in super::super) fn record_logic_author_for_remap(
    led: &mut LiveEditLedger,
    parent_eid: u32,
    entity_map: &[(u32, u32)],
    author: Option<&LogicAuthor>,
    collect_undo: bool,
) -> LogicAuthorUndo {
    let mut undo = LogicAuthorUndo::new();
    let Some(author) = author else {
        return undo;
    };
    let mut updated = Vec::new();
    let mut mark = |led: &mut LiveEditLedger, undo: &mut LogicAuthorUndo, eid: u32| {
        if eid != 0 && !updated.contains(&eid) {
            updated.push(eid);
            led.apply_logic_author_with_undo(
                eid,
                author.editor_sub.clone(),
                author.is_privileged,
                collect_undo.then_some(undo),
            );
        }
    };
    if has_formula_root_component(led, parent_eid) {
        mark(led, &mut undo, parent_eid);
    }
    for &(_, new_eid) in entity_map {
        if has_logic_root_component(led, new_eid) {
            mark(led, &mut undo, new_eid);
        }
        let parent = led.parent_of(new_eid);
        if has_formula_root_component(led, parent) {
            mark(led, &mut undo, parent);
        }
    }
    undo
}

/// Resolve the parent `FormulaRoot` entity whose `logic_author` must be updated when `entity_id`
/// is despawned (must be called under the same `LiveEditLedger` lock immediately before
/// `note_live_despawn`, and applied only if `note_live_despawn` succeeds · s-940).
pub(crate) fn despawn_logic_author_root(led: &LiveEditLedger, entity_id: u32) -> Option<u32> {
    let parent = led.parent_of(entity_id);
    has_formula_root_component(led, parent).then_some(parent)
}
