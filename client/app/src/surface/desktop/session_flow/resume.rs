//! Operator- and member-scoped Home resume persistence and live-catalog reconciliation (s-990).
//!
//! Guarantees:
//! - Records the last-entered room reference **only** after room-bus bind succeeds, for a
//!   confirmed `(operator_id, user_id)` member whose `user_id` matches the active auth gate
//!   and whose endpoint is not halted by an operator mismatch.
//! - Reconciles the persisted reference against the current live `WorldsCatalogState::Ready`
//!   room list before surfacing `home_resume_room` on Home / MainHub (and XR `WorldsMirror`).
//! - Never triggers an automatic Join on boot, login, restore, or catalog refresh.
//! - Never persists credentials, access/refresh tokens, or Room Tokens.
//!
//! Non-guarantees:
//! - Server-side history sync or optimistic resume without live catalog verification.

use crate::api::auth::AffiliationState;
use crate::prefs::operator::{self, now_unix_secs, OnboardingPrefs};
use crate::scene::SharedState;
use crate::system_ui::{SystemUi, WorldsCatalogState};

/// Pure reconciliation of a saved `(operator_id, user_id)` last room against the live catalog.
///
/// Returns `Some(room_id)` strictly when:
/// 1. `affiliation` is [`AffiliationState::Confirmed`],
/// 2. `auth_url` is not halted by an operator mismatch,
/// 3. `catalog_state == WorldsCatalogState::Ready`,
/// 4. a saved `LastRoomRef` exists for `(operator_id, user_id)` with matching `world_url`, and
/// 5. that `room_id` is present in `catalog_rooms`.
pub(super) fn resolve_resume_room(
    prefs: &OnboardingPrefs,
    affiliation: &AffiliationState,
    auth_url: &str,
    world_url: &str,
    catalog_state: WorldsCatalogState,
    catalog_rooms: &[(String, String, String, String)],
) -> Option<String> {
    let (op_id, user_id) = affiliation.confirmed_member_scope()?;
    if prefs.is_auto_resend_blocked_for(auth_url) {
        return None;
    }
    if catalog_state != WorldsCatalogState::Ready {
        return None;
    }
    let saved = prefs.last_room_for_member(op_id, user_id, world_url)?;
    catalog_rooms
        .iter()
        .find(|(id, ..)| id == &saved.room_id)
        .map(|(id, ..)| id.clone())
}

/// Re-evaluate `ui.state.room.home_resume_room` from persisted prefs and the live catalog.
pub(super) fn refresh_home_resume_room(ui: &mut SystemUi, shared: &SharedState) {
    if ui.state.connection.home_logged_in_as.is_none() {
        ui.state.room.home_resume_room = None;
        return;
    }
    let prefs = operator::load();
    let auth_url = shared.get_auth_url();
    let world_url = shared.get_world_url();
    ui.state.room.home_resume_room = resolve_resume_room(
        &prefs,
        &ui.state.connection.home_affiliation,
        &auth_url,
        &world_url,
        ui.state.room.worlds_catalog_state,
        &ui.state.room.worlds_rooms,
    );
}

/// Persist the minimal last-entered room reference after room-bus bind succeeds (s-990).
///
/// Refuses to write when affiliation is unconfirmed/mismatched, when `shared.auth.user_id`
/// does not match the confirmed member, when `auth_url` is mismatch-halted, or when
/// `room_id` / `world_url` is empty.
pub(super) fn record_last_entered_room(ui: &SystemUi, shared: &SharedState, room_id: &str) -> bool {
    let Some((op_id, aff_user_id)) = ui
        .state
        .connection
        .home_affiliation
        .confirmed_member_scope()
    else {
        return false;
    };
    let active_user_id = shared.auth.lock().ok().and_then(|g| g.user_id.clone());
    if active_user_id.as_deref() != Some(aff_user_id) {
        return false;
    }
    let room = room_id.trim();
    if room.is_empty() {
        return false;
    }
    let auth_url = shared.get_auth_url();
    let world_url = shared.get_world_url();
    let now = now_unix_secs();
    operator::update_prefs(|prefs| {
        if prefs.is_auto_resend_blocked_for(&auth_url) {
            return false;
        }
        prefs.record_last_room(op_id, aff_user_id, &world_url, room, now)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::auth::{AffiliatedMember, AffiliationBadge, MemberId, OperatorIdentity};
    use crate::api::refresh_vault::MemoryRefreshVault;
    use crate::prefs::operator::{self, prefs_env_lock_for_tests, Endpoints};
    use crate::surface::desktop::session_flow::affiliation_fetch::apply_affiliation_with_isolation;
    use crate::surface::desktop::session_flow::auth_actions::clear_operator_runtime_caches;
    use crate::surface::desktop::support::publish_worlds_mirror_from_ui;
    use std::path::PathBuf;
    use std::sync::Arc;

    struct TempPrefsDir {
        dir: PathBuf,
        prev_xdg: Option<String>,
        prev_app: Option<String>,
    }

    impl TempPrefsDir {
        fn new(tag: &str) -> Result<Self, String> {
            let dir = std::env::temp_dir().join(format!(
                "alchemy-s990-resume-{tag}-{}-{}",
                std::process::id(),
                now_unix_secs()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir failed: {e}"))?;
            let prev_xdg = std::env::var("XDG_CONFIG_HOME").ok();
            let prev_app = std::env::var("APPDATA").ok();
            let s = dir.to_string_lossy().to_string();
            std::env::set_var("XDG_CONFIG_HOME", &s);
            std::env::set_var("APPDATA", &s);
            Ok(Self {
                dir,
                prev_xdg,
                prev_app,
            })
        }
    }

    impl Drop for TempPrefsDir {
        fn drop(&mut self) {
            match &self.prev_xdg {
                Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
            match &self.prev_app {
                Some(v) => std::env::set_var("APPDATA", v),
                None => std::env::remove_var("APPDATA"),
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn confirmed_affiliation(
        op_id: &str,
        user_id: &str,
        username: &str,
        domain: &str,
    ) -> Result<AffiliationState, String> {
        let operator = OperatorIdentity::new(op_id, "Lab", domain)
            .ok_or_else(|| "invalid operator".to_string())?;
        let member_id =
            MemberId::new(op_id, user_id).ok_or_else(|| "invalid member_id".to_string())?;
        Ok(AffiliationState::Confirmed(AffiliatedMember {
            member_id,
            username: username.into(),
            operator,
            badge: AffiliationBadge::Lab,
        }))
    }

    fn set_active_user(shared: &SharedState, user_id: Option<&str>) {
        if let Ok(mut gate) = shared.auth.lock() {
            gate.user_id = user_id.map(str::to_string);
            gate.access_token = user_id.map(|_| "jwt-secret-access-token".to_string());
            gate.room_token = user_id.map(|_| "room-secret-token".to_string());
        }
    }

    fn row(room_id: &str) -> (String, String, String, String) {
        (
            room_id.into(),
            "public".into(),
            "joinable".into(),
            "owner-1".into(),
        )
    }

    #[test]
    fn s990_record_and_reconcile_across_operators_users_rooms_and_logout() -> Result<(), String> {
        let _guard = prefs_env_lock_for_tests();
        let _tmp = TempPrefsDir::new("isolation")?;

        let op_a = "11111111-1111-4111-8111-111111111111";
        let op_b = "22222222-2222-4222-8222-222222222222";
        let user_alice = "44444444-4444-4444-8444-444444444444";
        let user_bob = "55555555-5555-4555-8555-555555555555";

        let ep_a = Endpoints {
            auth_url: "https://auth.a.example".into(),
            world_url: "https://world.a.example".into(),
            assets_url: "https://assets.a.example".into(),
            zenoh_connect: "tls/relay.a.example:7447".into(),
        };
        let ep_b = Endpoints {
            auth_url: "https://auth.b.example".into(),
            world_url: "https://world.b.example".into(),
            assets_url: "https://assets.b.example".into(),
            zenoh_connect: "tls/relay.b.example:7447".into(),
        };

        let shared = Arc::new(SharedState::new_for_test());
        shared.apply_endpoints(&ep_a);
        set_active_user(&shared, Some(user_alice));

        let mut ui = SystemUi::new();
        ui.state.connection.home_logged_in_as = Some("alice".into());

        // 1. Unconfirmed affiliation must NOT persist last room.
        ui.state.connection.home_affiliation = AffiliationState::Unconfirmed {
            endpoint: ep_a.auth_url.clone(),
        };
        assert!(!record_last_entered_room(&ui, &shared, "plaza"));

        // 2. Confirmed affiliation persists minimal room reference (no tokens/secrets on disk).
        let aff_a_alice = confirmed_affiliation(op_a, user_alice, "alice", "a.example")?;
        ui.state.connection.home_affiliation = aff_a_alice.clone();
        assert!(record_last_entered_room(&ui, &shared, "plaza"));

        let saved_json = serde_json::to_string(&operator::load())
            .map_err(|e| format!("serialize prefs failed: {e}"))?;
        assert!(saved_json.contains("\"plaza\""));
        assert!(!saved_json.contains("jwt-secret-access-token"));
        assert!(!saved_json.contains("room-secret-token"));
        assert!(!saved_json.contains(user_alice));

        // 3. Revisit on Operator A as Alice: visible in Ready catalog -> shown.
        ui.state.room.worlds_catalog_state = WorldsCatalogState::Ready;
        ui.state.room.worlds_rooms = vec![row("plaza"), row("studio")];
        refresh_home_resume_room(&mut ui, &shared);
        assert_eq!(ui.state.room.home_resume_room.as_deref(), Some("plaza"));

        // 4. Deleted or permission-lost room (absent from current catalog) -> hidden.
        ui.state.room.worlds_rooms = vec![row("studio")];
        refresh_home_resume_room(&mut ui, &shared);
        assert!(ui.state.room.home_resume_room.is_none());

        // 5. Catalog Loading / Failed / AuthExpired -> hidden even if stale rows exist.
        ui.state.room.worlds_rooms = vec![row("plaza")];
        for state in [
            WorldsCatalogState::Idle,
            WorldsCatalogState::Loading,
            WorldsCatalogState::Failed,
            WorldsCatalogState::AuthExpired,
        ] {
            ui.state.room.worlds_catalog_state = state;
            refresh_home_resume_room(&mut ui, &shared);
            assert!(ui.state.room.home_resume_room.is_none());
        }

        // 6. Different operator (Operator B) with SAME username, SAME user_id, and SAME room name
        //    -> must NOT leak Operator A's resume history.
        shared.apply_endpoints(&ep_b);
        ui.state.connection.home_affiliation =
            confirmed_affiliation(op_b, user_alice, "alice", "b.example")?;
        ui.state.room.worlds_catalog_state = WorldsCatalogState::Ready;
        ui.state.room.worlds_rooms = vec![row("plaza")];
        refresh_home_resume_room(&mut ui, &shared);
        assert!(ui.state.room.home_resume_room.is_none());

        // 7. Same operator (Operator A), different user (Bob) -> must NOT leak Alice's history.
        shared.apply_endpoints(&ep_a);
        ui.state.connection.home_affiliation =
            confirmed_affiliation(op_a, user_bob, "bob", "a.example")?;
        refresh_home_resume_room(&mut ui, &shared);
        assert!(ui.state.room.home_resume_room.is_none());

        // 8. Unconfirmed / Pending affiliation on Operator A -> must NOT show history.
        ui.state.connection.home_affiliation = AffiliationState::Unconfirmed {
            endpoint: ep_a.auth_url.clone(),
        };
        refresh_home_resume_room(&mut ui, &shared);
        assert!(ui.state.room.home_resume_room.is_none());

        // 9. Late `/me` confirmation after catalog already Ready populates resume and mirrors to XR.
        let vault = MemoryRefreshVault::default();
        apply_affiliation_with_isolation(&mut ui, &shared, &ep_a.auth_url, aff_a_alice, &vault);
        assert_eq!(ui.state.room.home_resume_room.as_deref(), Some("plaza"));
        let mut xr = SystemUi::new();
        assert!(xr.pull_worlds_mirror(&shared));
        assert_eq!(xr.state.room.home_resume_room.as_deref(), Some("plaza"));

        // 10. Logout (`clear_operator_runtime_caches`) clears resume in Desktop RAM and XR mirror.
        clear_operator_runtime_caches(&mut ui, &shared);
        publish_worlds_mirror_from_ui(&ui, &shared);
        assert!(ui.state.room.home_resume_room.is_none());
        assert!(xr.pull_worlds_mirror(&shared));
        assert!(xr.state.room.home_resume_room.is_none());

        // 11. Operator mismatch halt blocks both recording and reconciling last room.
        operator::halt_auto_resend_on_mismatch(
            &ep_a.auth_url,
            op_a,
            op_b,
            Some("b.example"),
            &vault,
        );
        ui.state.connection.home_logged_in_as = Some("alice".into());
        ui.state.connection.home_affiliation =
            confirmed_affiliation(op_a, user_alice, "alice", "a.example")?;
        ui.state.room.worlds_catalog_state = WorldsCatalogState::Ready;
        ui.state.room.worlds_rooms = vec![row("plaza"), row("studio")];
        assert!(!record_last_entered_room(&ui, &shared, "studio"));
        assert_eq!(
            operator::load()
                .last_room_for_member(op_a, user_alice, &ep_a.world_url)
                .map(|r| r.room_id.as_str()),
            Some("plaza")
        );
        refresh_home_resume_room(&mut ui, &shared);
        assert!(ui.state.room.home_resume_room.is_none());

        Ok(())
    }
}
