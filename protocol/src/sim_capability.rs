//! Role → capability mapping (x002a / D4) and single room edit / inspector permission gate (s-887).
//!
//! Guarantees:
//! - Room Token `role` maps to a bitset via [`caps_for_role`]; existing `"guest"` / `"host"`
//!   default assignments (`INTENT_*`, `HTTP_*`) remain unchanged.
//! - Intent path uses `INTENT_*` bits; world HTTP uses `HTTP_*` bits (enforced by world-server
//!   via `role == "host"` plus `cnf.spk` PoP · x0081, matching this table — Elixir cannot import
//!   this crate).
//! - Edit-lane and shared `SceneInspector` operation authorization share a single fail-closed
//!   decision boundary ([`RoomEditContext`] → [`resolve_edit_auth_tier`] /
//!   [`edit_caps_for_context`] / [`can_edit_scene`] / [`can_operate_inspector`]) so client UI
//!   and `host-server` ACL stay aligned without scattering role string checks across callers.
//! - Empty `sub`, unknown roles, or missing host/owner bindings fail closed (`None` / `0` / `false`).
//!
//! Non-guarantees:
//! - Room permission system body (role management UI, fine-grained JWT `caps` claims, dynamic
//!   mid-session role change protocol without re-bind — caps freeze at Intent bind).
//! - Cryptographic JWT signature verification (performed by `RoomTokenVerifier` / world-server).
//! - Caps on Presence wire or invite ACL.
//!
//! PROTOCOL_PIN is unchanged by this module alone — wire JSON / PoP are x0081.

use crate::input_buttons;
use crate::InputEvent;

/// Apply move Intent to Presence overlay / Rapier.
pub const INTENT_MOVE: u32 = 1 << 0;
/// Grab button + aim / grab_entity_id.
pub const INTENT_GRAB: u32 = 1 << 1;
/// Explicit leave → Presence reclaim.
pub const INTENT_LEAVE: u32 = 1 << 2;

/// `GET …/scene` (world HTTP; host Room Token).
pub const HTTP_SCENE: u32 = 1 << 8;
/// `POST …/host_keys` HostAttestation.
pub const HTTP_ATTEST: u32 = 1 << 9;
/// `POST …/manifest_seal`.
pub const HTTP_SEAL: u32 = 1 << 10;

/// Edit-lane mutation capability (`…/edit` proposals · s-887).
pub const EDIT_SCENE: u32 = 1 << 16;
/// Shared `SceneInspector` operation capability (spawn/close/select/edit · s-887).
pub const OPERATE_INSPECTOR: u32 = 1 << 17;

const INTENT_MASK: u32 = INTENT_MOVE | INTENT_GRAB | INTENT_LEAVE;

/// Edit-lane authorization tier resolved by [`resolve_edit_auth_tier`] (s-887).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditAuthTier {
    /// Active compute host (`role == "host"` matching `expected_host_sub`) or room owner
    /// (`sub == owner_sub`). May edit locked entities and toggle `SCENE_FLAG_LOCKED`.
    Privileged,
    /// Co-Editor (`role == "editor"` or listed in the room's Co-Editor allowlist).
    /// May edit unlocked entities; fail-closed rejected on `SCENE_FLAG_LOCKED` entities.
    CoEditor,
}

/// Inputs to the single room-level edit / inspector permission gate (s-887).
///
/// Future room permission systems replace or extend [`resolve_edit_auth_tier`] /
/// [`edit_caps_for_context`] in one place so client UI (`can_operate_inspector`) and
/// `host-server` edit ACL (`can_edit_scene` / `edit_caps_for_context`) stay synchronized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoomEditContext<'a> {
    /// Bound Room Token `role` (`"host"`, `"editor"`, `"guest"`, ...).
    pub role: &'a str,
    /// Authenticated session `sub` (empty / whitespace fails closed).
    pub sub: &'a str,
    /// Expected active compute host `sub` (`None` fails closed for the `"host"` role path).
    pub expected_host_sub: Option<&'a str>,
    /// Room owner `sub` when known (`None` fails closed for the owner path).
    pub owner_sub: Option<&'a str>,
    /// True when `sub` is explicitly granted Co-Editor status in the room.
    pub is_co_editor: bool,
}

/// Resolve the room edit authorization tier from [`RoomEditContext`] (fail-closed · s-887).
pub fn resolve_edit_auth_tier(ctx: &RoomEditContext<'_>) -> Option<EditAuthTier> {
    let sub = ctx.sub.trim();
    // Reject blank or padded JWT `sub` strictly (fail-closed); `expected_host_sub` / `owner_sub`
    // come from external metadata/env and retain trim-and-non-empty matching for host compatibility.
    if sub.is_empty() || sub != ctx.sub {
        return None;
    }
    let host_ok = ctx.role == "host"
        && ctx
            .expected_host_sub
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some_and(|expected| expected == sub);
    let owner_ok = ctx
        .owner_sub
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|owner| owner == sub);
    if host_ok || owner_ok {
        return Some(EditAuthTier::Privileged);
    }
    if ctx.role == "editor" || ctx.is_co_editor {
        return Some(EditAuthTier::CoEditor);
    }
    None
}

/// Resolve room edit & inspector capability bits (`EDIT_SCENE` / `OPERATE_INSPECTOR` · s-887).
pub fn edit_caps_for_context(ctx: &RoomEditContext<'_>) -> u32 {
    match resolve_edit_auth_tier(ctx) {
        Some(EditAuthTier::Privileged | EditAuthTier::CoEditor) => EDIT_SCENE | OPERATE_INSPECTOR,
        None => 0,
    }
}

/// True when `ctx` is authorized to submit `…/edit` scene mutations (s-887).
pub fn can_edit_scene(ctx: &RoomEditContext<'_>) -> bool {
    has_all(edit_caps_for_context(ctx), EDIT_SCENE)
}

/// True when `ctx` is authorized to operate shared `SceneInspector` panels (s-887).
pub fn can_operate_inspector(ctx: &RoomEditContext<'_>) -> bool {
    has_all(edit_caps_for_context(ctx), OPERATE_INSPECTOR)
}

/// Full capability bitset for a Room Token `role`.
pub fn caps_for_role(role: &str) -> u32 {
    match role {
        "guest" => INTENT_MOVE | INTENT_GRAB | INTENT_LEAVE,
        "host" => INTENT_MOVE | INTENT_GRAB | INTENT_LEAVE | HTTP_SCENE | HTTP_ATTEST | HTTP_SEAL,
        _ => 0,
    }
}

/// Intent-path subset stored on host SessionBinding.
pub fn intent_caps_for_role(role: &str) -> u32 {
    caps_for_role(role) & INTENT_MASK
}

/// True when every bit in `required` is set in `caps`.
pub fn has_all(caps: u32, required: u32) -> bool {
    caps & required == required
}

/// True when any bit in `bits` is set in `caps`.
pub fn has_any(caps: u32, bits: u32) -> bool {
    caps & bits != 0
}

/// Zero / clear Intent fields the session is not allowed to exercise.
pub fn mask_intent(caps: u32, event: &mut InputEvent) {
    if !has_all(caps, INTENT_MOVE) {
        event.move_x = 0.0;
        event.move_y = 0.0;
        event.move_z = 0.0;
    }
    if !has_all(caps, INTENT_GRAB) {
        event.buttons &= !input_buttons::GRAB;
        event.grab_entity_id = 0;
        event.aim_x = 0.0;
        event.aim_y = 0.0;
        event.aim_z = 0.0;
        // Release velocities are Grab-adjacent (x00af); clear with the same gate.
        event.release_vx = 0.0;
        event.release_vy = 0.0;
        event.release_vz = 0.0;
        event.release_wx = 0.0;
        event.release_wy = 0.0;
        event.release_wz = 0.0;
        event.grab_rot_x = 0.0;
        event.grab_rot_y = 0.0;
        event.grab_rot_z = 0.0;
        event.grab_rot_w = 0.0;
    }
    if !has_all(caps, INTENT_LEAVE) {
        event.leave = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_has_intent_not_http() {
        let c = caps_for_role("guest");
        assert!(has_all(c, INTENT_MOVE | INTENT_GRAB | INTENT_LEAVE));
        assert!(!has_any(c, HTTP_SCENE | HTTP_ATTEST | HTTP_SEAL));
        assert_eq!(intent_caps_for_role("guest"), c);
        assert_eq!(c, INTENT_MOVE | INTENT_GRAB | INTENT_LEAVE);
    }

    #[test]
    fn host_has_intent_and_http() {
        let c = caps_for_role("host");
        assert!(has_all(c, INTENT_MOVE | INTENT_GRAB | INTENT_LEAVE));
        assert!(has_all(c, HTTP_SCENE | HTTP_ATTEST | HTTP_SEAL));
        assert_eq!(
            intent_caps_for_role("host"),
            INTENT_MOVE | INTENT_GRAB | INTENT_LEAVE
        );
    }

    #[test]
    fn unknown_role_is_empty() {
        assert_eq!(caps_for_role("admin"), 0);
        assert_eq!(intent_caps_for_role(""), 0);
    }

    #[test]
    fn mask_clears_disallowed_fields() {
        let mut event = InputEvent {
            room_token: String::new(),
            client_time_ms: 0,
            move_x: 1.0,
            move_y: 0.5,
            move_z: -1.0,
            buttons: input_buttons::GRAB | input_buttons::PRIMARY,
            grab_entity_id: 14,
            aim_x: 0.0,
            aim_y: 1.0,
            aim_z: 0.0,
            leave: true,
            session_pub: vec![],
            intent_seq: 1,
            intent_sig: vec![],
            ..Default::default()
        };
        event.release_vx = 3.0;
        event.release_wy = 1.0;
        event.grab_rot_y = 0.707;
        event.grab_rot_w = 0.707;
        mask_intent(INTENT_MOVE, &mut event);
        assert!((event.move_x - 1.0).abs() < f32::EPSILON);
        assert_eq!(event.buttons & input_buttons::GRAB, 0);
        assert_eq!(
            event.buttons & input_buttons::PRIMARY,
            input_buttons::PRIMARY
        );
        assert_eq!(event.grab_entity_id, 0);
        assert_eq!(event.release_vx, 0.0);
        assert_eq!(event.release_wy, 0.0);
        assert_eq!(event.grab_rot_y, 0.0);
        assert_eq!(event.grab_rot_w, 0.0);
        assert!(!event.leave);

        event.leave = true;
        mask_intent(INTENT_LEAVE, &mut event);
        assert!(event.leave);
        assert!((event.move_x).abs() < f32::EPSILON);
    }

    #[test]
    fn room_edit_gate_authorizes_privileged_and_co_editor_and_denies_view_only_guest() {
        let host_ctx = RoomEditContext {
            role: "host",
            sub: "u-host",
            expected_host_sub: Some("u-host"),
            owner_sub: Some("u-owner"),
            is_co_editor: false,
        };
        assert_eq!(
            resolve_edit_auth_tier(&host_ctx),
            Some(EditAuthTier::Privileged)
        );
        assert!(can_edit_scene(&host_ctx));
        assert!(can_operate_inspector(&host_ctx));
        assert_eq!(
            edit_caps_for_context(&host_ctx),
            EDIT_SCENE | OPERATE_INSPECTOR
        );

        // Host role with mismatched or missing expected_host_sub fails closed.
        let wrong_host = RoomEditContext {
            expected_host_sub: Some("u-other"),
            ..host_ctx
        };
        assert_eq!(resolve_edit_auth_tier(&wrong_host), None);
        assert!(!can_edit_scene(&wrong_host));
        assert!(!can_operate_inspector(&wrong_host));

        let missing_host = RoomEditContext {
            expected_host_sub: None,
            ..host_ctx
        };
        assert_eq!(resolve_edit_auth_tier(&missing_host), None);
        assert!(!can_operate_inspector(&missing_host));

        // Room owner bound as guest gets Privileged edit + inspector capabilities.
        let owner_guest = RoomEditContext {
            role: "guest",
            sub: "u-owner",
            expected_host_sub: Some("u-host"),
            owner_sub: Some("u-owner"),
            is_co_editor: false,
        };
        assert_eq!(
            resolve_edit_auth_tier(&owner_guest),
            Some(EditAuthTier::Privileged)
        );
        assert!(can_edit_scene(&owner_guest));
        assert!(can_operate_inspector(&owner_guest));

        // Editor role and explicit Co-Editor allowlist both map to CoEditor.
        let editor_role = RoomEditContext {
            role: "editor",
            sub: "u-ed",
            expected_host_sub: Some("u-host"),
            owner_sub: Some("u-owner"),
            is_co_editor: false,
        };
        assert_eq!(
            resolve_edit_auth_tier(&editor_role),
            Some(EditAuthTier::CoEditor)
        );
        assert!(can_operate_inspector(&editor_role));

        let co_editor_guest = RoomEditContext {
            role: "guest",
            sub: "u-co",
            expected_host_sub: Some("u-host"),
            owner_sub: Some("u-owner"),
            is_co_editor: true,
        };
        assert_eq!(
            resolve_edit_auth_tier(&co_editor_guest),
            Some(EditAuthTier::CoEditor)
        );
        assert!(can_operate_inspector(&co_editor_guest));

        // View-only guest, empty sub, padded sub, and unknown role fail closed.
        for denied in [
            RoomEditContext {
                role: "guest",
                sub: "u-viewer",
                expected_host_sub: Some("u-host"),
                owner_sub: Some("u-owner"),
                is_co_editor: false,
            },
            RoomEditContext {
                role: "host",
                sub: "",
                expected_host_sub: Some(""),
                owner_sub: Some(""),
                is_co_editor: true,
            },
            RoomEditContext {
                role: "editor",
                sub: " u-ed ",
                expected_host_sub: None,
                owner_sub: None,
                is_co_editor: true,
            },
            RoomEditContext {
                role: "admin",
                sub: "u-admin",
                expected_host_sub: Some("u-host"),
                owner_sub: Some("u-owner"),
                is_co_editor: false,
            },
        ] {
            assert_eq!(resolve_edit_auth_tier(&denied), None);
            assert_eq!(edit_caps_for_context(&denied), 0);
            assert!(!can_edit_scene(&denied));
            assert!(!can_operate_inspector(&denied));
        }

        // Existing default caps_for_role("guest" / "host") remain unchanged.
        assert!(!has_any(
            caps_for_role("guest"),
            EDIT_SCENE | OPERATE_INSPECTOR
        ));
        assert!(!has_any(
            caps_for_role("host"),
            EDIT_SCENE | OPERATE_INSPECTOR
        ));
    }
}
