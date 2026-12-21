//! Client-side permission gate bridge for shared `SceneInspector` panels (s-887).
//!
//! Guarantees:
//! - Single client UI decision point ([`can_operate_shared_inspector`]) delegating strictly
//!   to [`alchemy_protocol::sim_capability::can_operate_inspector`] so callers never scatter
//!   role string checks across UI code.
//! - Offline / pre-login sessions (not joined to any room) remain operable as local fallback.
//! - Connected room sessions fail closed (view-only) whenever the room token / role / owner
//!   context lacks `OPERATE_INSPECTOR`.
//!
//! Non-guarantees:
//! - Authoritative enforcement (always enforced fail-closed by `host-server` `edit/` ACL).
//! - Cryptographic JWT verification (unverified role extraction is a soft UI gate only).

use alchemy_protocol::sim_capability::{can_operate_inspector, RoomEditContext};

use crate::inventory::room_token_role_unverified;
use crate::scene::SharedState;

use super::sync::can_spawn_shared_inspector;

/// True when the local session is allowed to operate shared `SceneInspector` panels (s-887).
///
/// - When offline (no active room edit session and not joined), returns `true` so the local
///   personal Spatial Lens fallback remains usable.
/// - When connected to a room, extracts `(role, sub, expected_host_sub, owner_sub)` from
///   `SharedState::auth` and delegates exclusively to
///   [`alchemy_protocol::sim_capability::can_operate_inspector`] (fail-closed on missing or
///   unauthorized tokens).
pub fn can_operate_shared_inspector(shared: &SharedState) -> bool {
    let connected_bus = can_spawn_shared_inspector(shared);
    let Ok(auth) = shared.auth.lock() else {
        // Lock poisoned: fail closed when connected, local fallback when offline.
        return !connected_bus;
    };
    if !connected_bus && !auth.is_joined() && auth.host_room_token.is_none() {
        return true;
    }
    let sub = auth.local_sub.as_deref().unwrap_or("");
    let (role_owned, expected_host_sub) = if let Some(host_tok) = auth.host_room_token.as_deref() {
        match room_token_role_unverified(host_tok) {
            Some(r) => (r, Some(sub)),
            None => (String::new(), None),
        }
    } else if let Some(room_tok) = auth.room_token.as_deref() {
        (
            room_token_role_unverified(room_tok).unwrap_or_default(),
            None,
        )
    } else {
        (String::new(), None)
    };
    let ctx = RoomEditContext {
        role: role_owned.as_str(),
        sub,
        expected_host_sub,
        owner_sub: auth.room_owner_sub.as_deref(),
        is_co_editor: false,
    };
    can_operate_inspector(&ctx)
}
