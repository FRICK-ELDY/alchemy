//! Owner-only avatar ownership and wear ACL (`AvatarRoot = 46` / `AvatarWearer = 47`, s-1148).
//!
//! Guarantees:
//! - `SpawnPrefab` containing `AvatarRoot`: requires every `AvatarRoot` component to declare a
//!   single valid non-empty `AVATAR_OWNER_SUB` equal to `editor_sub` (even for `Privileged`).
//!   `SpawnPrefab` containing volatile `AvatarWearer` is always rejected fail-closed.
//! - `AvatarRoot` mutations:
//!   - `SetField(AVATAR_OWNER_SUB)` is restricted to `Privileged` actors.
//!   - `SetField(AVATAR_ASSET_URI / AVATAR_EYE_HEIGHT_M / AVATAR_SCHEMA_VERSION)`,
//!     `DetachComponent`, and `SetComponentEnabled` require `owner_sub == editor_sub` or
//!     `Privileged`; additionally `SetField(AVATAR_ASSET_URI)` only allows `blake3` digests
//!     already referenced by a live enabled `AvatarRoot` owned by `editor_sub` (prevents
//!     hijacking another user's avatar blob via `SetField`).
//!   - `AttachComponent(AvatarRoot)` is restricted to `Privileged` and rejects duplicate
//!     `AvatarRoot` attachment on an entity that already holds one (prevents min-`ComponentId`
//!     shadowing).
//! - `AvatarWearer` mutations (`AttachComponent`, `DetachComponent`, `SetComponentEnabled`,
//!   `SetField`, including atomic `Batch` swaps in [`batch`]):
//!   - Target entity must equal the caller's live `Presence`-assigned `user_root`
//!     (`actor_user_root == Some(owner)`), enforced even for `Privileged`.
//!   - Non-zero `AVATAR_WEARER_SOURCE_NODE` must point to a live enabled `AvatarRoot` whose
//!     `AVATAR_OWNER_SUB == editor_sub`.
//!   - Non-empty `AVATAR_WEARER_ASSET_URI` must reference a `blake3` owned by a live enabled
//!     `AvatarRoot` with `AVATAR_OWNER_SUB == editor_sub` (unsigned `pending_asset_tickets`
//!     are NEVER trusted for live wear), and when paired with a non-zero `source_node` must
//!     match that `AvatarRoot`'s `blake3`.
//!
//! Non-guarantees:
//! - Direct inventory wear without a live `AvatarRoot` via cryptographically verified tickets
//!   (deferred to s-1155).
//! - Automatic `AvatarWearer` cleanup on `Presence` slot release / reclaim (deferred to s-1155).

mod batch;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod wear_flow_tests;

use std::collections::HashSet;

use alchemy_protocol::prefab_spawn_prop::Value as PrefabPropVal;
use alchemy_protocol::{
    decode_asset_uri, decode_avatar_owner_sub, decode_entity_ref, edit_field_id, parse_asset_uri,
    AssetUriRef, EditSetField, EditSpawnPrefab,
};
use alchemy_shared_sim::{
    entity_avatar_root_owner_sub, entity_avatar_root_view, ComponentKind, PropValue, SceneStore,
};

use super::super::commit::OpKind;
use crate::live_edit::LiveEditLedger;

pub(in crate::edit) use batch::batch_sub_op_blocked_by_avatar_acl_locked;

pub(super) const AVATAR_ROOT_KIND_U32: u32 = ComponentKind::AvatarRoot.as_u16() as u32;
pub(super) const AVATAR_WEARER_KIND_U32: u32 = ComponentKind::AvatarWearer.as_u16() as u32;

/// Zero-allocation case-insensitive comparison between a 32-byte BLAKE3 digest and a 64-hex str.
pub(super) fn blake3_matches_hex(digest: &[u8; 32], hex_str: &str) -> bool {
    let bytes = hex_str.as_bytes();
    if bytes.len() != 64 {
        return false;
    }
    let hex_val = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    for (i, &byte) in digest.iter().enumerate() {
        let (Some(hi), Some(lo)) = (hex_val(bytes[i * 2]), hex_val(bytes[i * 2 + 1])) else {
            return false;
        };
        if ((hi << 4) | lo) != byte {
            return false;
        }
    }
    true
}

/// True when any live, enabled [`ComponentKind::AvatarRoot`] owned by `editor_sub` currently
/// references `blake3_hex` (case-insensitive 64-hex).
pub(in crate::edit) fn owned_avatar_root_contains_blake3(
    store: &SceneStore,
    editor_sub: &str,
    blake3_hex: &str,
) -> bool {
    if editor_sub.is_empty() || blake3_hex.len() != 64 {
        return false;
    }
    store.entity_ids().iter().copied().any(|eid| {
        store.is_live(eid)
            && entity_avatar_root_owner_sub(store, eid) == Some(editor_sub)
            && entity_avatar_root_view(store, eid)
                .is_some_and(|v| blake3_matches_hex(&v.blake3, blake3_hex))
    })
}

/// True when `p` violates the `s-1148` `AvatarRoot` / `AvatarWearer` `SpawnPrefab` contract.
fn spawn_prefab_blocked_by_avatar_acl(p: &EditSpawnPrefab, editor_sub: &str) -> bool {
    let mut avatar_root_owners: HashSet<u32> = HashSet::new();
    for comp in &p.components {
        if comp.component_kind == AVATAR_WEARER_KIND_U32 {
            return true;
        }
        if comp.component_kind != AVATAR_ROOT_KIND_U32 {
            continue;
        }
        if editor_sub.is_empty() || !avatar_root_owners.insert(comp.owner_local_id) {
            return true;
        }
        let mut owner_sub_found: Option<&str> = None;
        for prop in &comp.props {
            if prop.prop_key != edit_field_id::AVATAR_OWNER_SUB {
                continue;
            }
            if owner_sub_found.is_some() {
                return true;
            }
            let Some(PrefabPropVal::BytesVal(raw)) = prop.value.as_ref() else {
                return true;
            };
            let Some(sub) = decode_avatar_owner_sub(raw) else {
                return true;
            };
            if sub.is_empty() || sub != editor_sub {
                return true;
            }
            owner_sub_found = Some(sub);
        }
        if owner_sub_found.is_none() {
            return true;
        }
    }
    false
}

/// Read `AVATAR_OWNER_SUB` directly from an attached `AvatarRoot` regardless of `rec.enabled`.
pub(super) fn raw_avatar_root_owner_sub(store: &SceneStore, cid: u64) -> Option<&str> {
    let rec = store.component(cid)?;
    if !rec.attached || rec.kind != ComponentKind::AvatarRoot || !store.is_live(rec.owner) {
        return None;
    }
    match store.component_property(cid, edit_field_id::AVATAR_OWNER_SUB)? {
        PropValue::Bytes(raw) => decode_avatar_owner_sub(raw).filter(|s| !s.is_empty()),
        _ => None,
    }
}

/// Read `AVATAR_ASSET_URI` blake3 directly from an attached `AvatarRoot` regardless of `rec.enabled`.
fn raw_avatar_root_asset_uri_blake3(store: &SceneStore, cid: u64) -> Option<String> {
    let rec = store.component(cid)?;
    if !rec.attached || rec.kind != ComponentKind::AvatarRoot || !store.is_live(rec.owner) {
        return None;
    }
    match store.component_property(cid, edit_field_id::AVATAR_ASSET_URI)? {
        PropValue::Bytes(raw) => decode_asset_uri_blake3(raw).ok().flatten(),
        _ => None,
    }
}

/// Read `AVATAR_WEARER_SOURCE_NODE` directly regardless of `rec.enabled` or `ASSET_URI` presence.
pub(super) fn raw_wearer_source_node(store: &SceneStore, cid: u64) -> u32 {
    let Some(rec) = store.component(cid) else {
        return 0;
    };
    if !rec.attached || rec.kind != ComponentKind::AvatarWearer || !store.is_live(rec.owner) {
        return 0;
    }
    match store.component_property(cid, edit_field_id::AVATAR_WEARER_SOURCE_NODE) {
        Some(PropValue::EntityRef(eid)) => *eid,
        _ => 0,
    }
}

/// Read `AVATAR_WEARER_ASSET_URI` blake3 directly regardless of `rec.enabled`.
pub(super) fn raw_wearer_asset_uri_blake3(store: &SceneStore, cid: u64) -> Option<String> {
    let rec = store.component(cid)?;
    if !rec.attached || rec.kind != ComponentKind::AvatarWearer || !store.is_live(rec.owner) {
        return None;
    }
    match store.component_property(cid, edit_field_id::AVATAR_WEARER_ASSET_URI)? {
        PropValue::Bytes(raw) => decode_asset_uri_blake3(raw).ok().flatten(),
        _ => None,
    }
}

/// True when `entity_id` is a live entity with an enabled `AvatarRoot` owned by `editor_sub`.
pub(super) fn entity_is_owned_avatar_root(
    store: &SceneStore,
    entity_id: u32,
    editor_sub: &str,
) -> bool {
    !editor_sub.is_empty()
        && entity_id != 0
        && store.is_live(entity_id)
        && entity_avatar_root_owner_sub(store, entity_id) == Some(editor_sub)
}

/// True when `entity_id` already has any attached `AvatarRoot` component (enabled or disabled).
pub(super) fn entity_has_any_attached_avatar_root(store: &SceneStore, entity_id: u32) -> bool {
    store
        .entity_components(entity_id)
        .any(|rec| rec.attached && rec.kind == ComponentKind::AvatarRoot)
}

/// True when `actor` (`editor_sub` / `is_privileged`) may mutate an existing `AvatarRoot` `cid`.
/// Checks raw `AVATAR_OWNER_SUB` regardless of `rec.enabled` so disabling one's own `AvatarRoot`
/// never locks the owner out of re-enabling or detaching it.
pub(super) fn can_mutate_avatar_root(
    store: &SceneStore,
    cid: u64,
    editor_sub: &str,
    is_privileged: bool,
) -> bool {
    if is_privileged {
        return true;
    }
    !editor_sub.is_empty() && raw_avatar_root_owner_sub(store, cid) == Some(editor_sub)
}

/// True when despawning `root_eid` (and its live descendants) would delete another user's
/// `AvatarRoot` by a non-`Privileged` actor.
pub(super) fn despawn_blocked_by_avatar_acl(
    store: &SceneStore,
    root_eid: u32,
    editor_sub: &str,
    is_privileged: bool,
) -> bool {
    if is_privileged || root_eid == 0 || !store.is_live(root_eid) {
        return false;
    }
    let mut stack = vec![root_eid];
    let mut visited = HashSet::new();
    while let Some(eid) = stack.pop() {
        if !visited.insert(eid) || !store.is_live(eid) {
            continue;
        }
        for rec in store.entity_components(eid) {
            if rec.attached
                && rec.kind == ComponentKind::AvatarRoot
                && !can_mutate_avatar_root(store, rec.id, editor_sub, false)
            {
                return true;
            }
        }
        for &child in store.children_of(Some(eid)) {
            stack.push(child);
        }
    }
    false
}

/// Parse an `alch://` asset URI payload into `Ok(None)` (empty) or `Ok(Some(lowercase_blake3))`.
pub(super) fn decode_asset_uri_blake3(raw: &[u8]) -> Result<Option<String>, ()> {
    let Some(canonical) = decode_asset_uri(raw) else {
        return Err(());
    };
    match parse_asset_uri(&canonical) {
        Ok(AssetUriRef::Empty) => Ok(None),
        Ok(AssetUriRef::Blob { blake3_hex, .. }) => Ok(Some(blake3_hex.to_ascii_lowercase())),
        Err(_) => Err(()),
    }
}

/// Validate an `AvatarRoot` `SetField` op.
pub(super) fn avatar_root_set_field_blocked(
    store: &SceneStore,
    f: &EditSetField,
    editor_sub: &str,
    is_privileged: bool,
) -> bool {
    if f.field_id == edit_field_id::AVATAR_OWNER_SUB {
        return !is_privileged;
    }
    if !can_mutate_avatar_root(store, f.component_id, editor_sub, is_privileged) {
        return true;
    }
    if f.field_id == edit_field_id::AVATAR_ASSET_URI {
        let Ok(maybe_b3) = decode_asset_uri_blake3(&f.value) else {
            return true;
        };
        if let Some(b3) = maybe_b3 {
            let same_as_current = raw_avatar_root_asset_uri_blake3(store, f.component_id)
                .is_some_and(|cur| cur.eq_ignore_ascii_case(&b3));
            if !same_as_current && !owned_avatar_root_contains_blake3(store, editor_sub, &b3) {
                return true;
            }
        }
    }
    false
}

/// Check final `(source_node, asset_uri_blake3)` consistency for an `AvatarWearer` component.
pub(super) fn wearer_final_state_blocked(
    store: &SceneStore,
    editor_sub: &str,
    source_node: u32,
    uri_blake3: Option<&str>,
) -> bool {
    if source_node != 0 {
        if !entity_is_owned_avatar_root(store, source_node, editor_sub) {
            return true;
        }
        if let Some(b3) = uri_blake3 {
            let Some(view) = entity_avatar_root_view(store, source_node) else {
                return true;
            };
            if !blake3_matches_hex(&view.blake3, b3) {
                return true;
            }
        }
    } else if let Some(b3) = uri_blake3 {
        if !owned_avatar_root_contains_blake3(store, editor_sub, b3) {
            return true;
        }
    }
    false
}

/// Validate a standalone `AvatarWearer` `SetField` op (single-op proposal, not mid-batch).
fn avatar_wearer_set_field_blocked(
    led: &LiveEditLedger,
    f: &EditSetField,
    owner: u32,
    editor_sub: &str,
    actor_user_root: Option<u32>,
) -> bool {
    if actor_user_root != Some(owner) || editor_sub.is_empty() {
        return true;
    }
    let store = led.store();
    let current_source = raw_wearer_source_node(store, f.component_id);
    let current_uri = raw_wearer_asset_uri_blake3(store, f.component_id);
    match f.field_id {
        edit_field_id::AVATAR_WEARER_SOURCE_NODE => {
            let Some(src) = decode_entity_ref(&f.value) else {
                return true;
            };
            wearer_final_state_blocked(store, editor_sub, src, current_uri.as_deref())
        }
        edit_field_id::AVATAR_WEARER_ASSET_URI => {
            let Ok(maybe_b3) = decode_asset_uri_blake3(&f.value) else {
                return true;
            };
            wearer_final_state_blocked(store, editor_sub, current_source, maybe_b3.as_deref())
        }
        _ => false,
    }
}

/// True when `op` is blocked by the `s-1148` owner-only avatar ownership & wear ACL.
pub(in crate::edit) fn op_blocked_by_avatar_acl_locked(
    op: &OpKind,
    led: &LiveEditLedger,
    editor_sub: &str,
    is_privileged: bool,
    actor_user_root: Option<u32>,
) -> bool {
    let store = led.store();
    match op {
        OpKind::SpawnPrefab(p) => spawn_prefab_blocked_by_avatar_acl(p, editor_sub),
        OpKind::AttachComponent(a) => {
            if a.component_kind == AVATAR_WEARER_KIND_U32 {
                return actor_user_root != Some(a.entity_id);
            }
            if a.component_kind == AVATAR_ROOT_KIND_U32 {
                return !is_privileged || entity_has_any_attached_avatar_root(store, a.entity_id);
            }
            false
        }
        OpKind::DetachComponent(d) => match led.component_owner_and_kind(d.component_id) {
            Some((owner, ComponentKind::AvatarWearer)) => actor_user_root != Some(owner),
            Some((_, ComponentKind::AvatarRoot)) => {
                !can_mutate_avatar_root(store, d.component_id, editor_sub, is_privileged)
            }
            _ => false,
        },
        OpKind::SetComponentEnabled(e) => match led.component_owner_and_kind(e.component_id) {
            Some((owner, ComponentKind::AvatarWearer)) => {
                if actor_user_root != Some(owner) {
                    return true;
                }
                if e.enabled {
                    let src = raw_wearer_source_node(store, e.component_id);
                    let uri = raw_wearer_asset_uri_blake3(store, e.component_id);
                    return wearer_final_state_blocked(store, editor_sub, src, uri.as_deref());
                }
                false
            }
            Some((_, ComponentKind::AvatarRoot)) => {
                !can_mutate_avatar_root(store, e.component_id, editor_sub, is_privileged)
            }
            _ => false,
        },
        OpKind::SetField(f) => {
            if f.component_id == 0 {
                return f.field_id == edit_field_id::AVATAR_OWNER_SUB && !is_privileged;
            }
            match led.component_owner_and_kind(f.component_id) {
                Some((_, ComponentKind::AvatarRoot)) => {
                    avatar_root_set_field_blocked(store, f, editor_sub, is_privileged)
                }
                Some((owner, ComponentKind::AvatarWearer)) => {
                    avatar_wearer_set_field_blocked(led, f, owner, editor_sub, actor_user_root)
                }
                _ => f.field_id == edit_field_id::AVATAR_OWNER_SUB && !is_privileged,
            }
        }
        OpKind::Batch(items) => batch::batch_blocked_by_avatar_acl_locked(
            items,
            led,
            editor_sub,
            is_privileged,
            actor_user_root,
        ),
        OpKind::Despawn(eid) => {
            despawn_blocked_by_avatar_acl(store, *eid, editor_sub, is_privileged)
        }
        OpKind::Duplicate(d) => {
            despawn_blocked_by_avatar_acl(store, d.source_entity_id, editor_sub, is_privileged)
        }
        OpKind::Spawn(_)
        | OpKind::Reparent(_)
        | OpKind::SetFieldsPos(_)
        | OpKind::Save
        | OpKind::CreateNode(_)
        | OpKind::RestoreFromTrash(_) => false,
    }
}
