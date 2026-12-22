//! Operator / onboarding prefs and client-side operator state isolation (s-965).
//!
//! # Client Local State Inventory & Isolation Boundary (s-965)
//!
//! | State | Storage | Isolation Key / Scope | Switch / Logout / Mismatch Policy |
//! |:---|:---|:---|:---|
//! | Connection profiles (`profiles[]`) | `onboarding.json` | Normalized `auth_url` + optional `confirmed_operator_id` | Legacy rows without `operator_id` stay unconfirmed (`None`); never auto-merged by display name / email. |
//! | Active selection & Remember Me pointer | `onboarding.json` | `(remembered_auth_url, remembered_operator_id)` | Cleared on logout / operator switch / mismatch halt. Boot auto-restore requires exact `auth_url` match and no mismatch halt. |
//! | Refresh token secret | OS keychain (`RefreshVault`) | `v2:blake3(auth_url \0 operator_id \0 username)` | Same username on A/B uses distinct slots; deleted on logout / switch / mismatch halt. |
//! | Own profile (`home_logged_in_as`, `home_affiliation`) | RAM (`DashState`) | Session (`auth_work_epoch`, `user_id`) | Cleared immediately on logout / switch; stale `/me` responses dropped. |
//! | Recent rooms / Worlds catalog / Inventory / Room state | RAM (`DashState`, `SharedState`) | Active session + `(world_url, room_id)` | Cleared on logout / switch / mismatch so same `room_id` on A vs B never leaks catalog, owner_sub, or mirror rows. |
//! | Last entered room reference (`last_rooms`) | `onboarding.json` | `v1:blake3(operator_id \0 user_id)` + `world_url` | Written only after confirmed `/me` + successful room bind; re-verified against live catalog before Home resume (s-990). |
//! | Permission caches (`viewer_age_tier`, `room_owner_sub`, `tos_reconsent`, `world_jwks`) | RAM | Session / `world_url` | Reset fail-closed (`Minor`, `None`) on logout / switch; `world_jwks` retargeted on `world_url` change. |
//! | Persistent voice blocks | `voice_blocks.json` (`by_member`) | `(operator_id, account_sub)` | Applied only after `/me` confirms `operator_id`; legacy `by_account` is never auto-migrated. |
//! | Voice policy / Mute / Safe Mode / ReportFlow / FriendCache | RAM (`VoiceRuntime`) | Active session | `VoiceRuntime::on_sign_out()` clears RAM on logout / switch / mismatch. |
//! | Interaction laser / HUD help / `server_operator` | `laser.json` / `onboarding.json` | Device-local UI preference | Not bound to operator identity (no credentials or remote data). |
//!
//! Guarantees:
//! - OFFICIAL vs CUSTOM endpoint expansion; Custom Advanced individual mode
//!   (`custom_endpoints_manual` + stored Endpoints); Recent connection profiles
//!   (`profiles[]`: display name + 4 endpoints + optional confirmed `operator_id` /
//!   `handle_domain`, Auth-URL keyed, no refresh secrets — x0128 / s-965).
//! - Post-hoc `operator_id` mismatch detection via `/me` halts automatic credential
//!   resend (`operator_mismatches` persisted, Remember Me + vault entry cleared) and
//!   never silently overwrites the saved `operator_id` or re-links old data.
//! - Custom scheme-less input never defaults to plaintext for a remote host: only
//!   loopback / LAN hosts keep `http` / `tcp`; everything else expands to `https` / `tls`
//!   ([`expand_custom`]). Explicit remote `http://` / `tcp/` is detectable via
//!   [`endpoint_is_cleartext_remote`].
//!
//! Non-guarantees:
//! - Pre-connect HTTP probe itself (lives in `crate::api::operator`, s-966).
//! - Server-side visitor ACL isolation (P2+); Federation directory; DNS-based locality;
//!   vault availability on headless systems (falls back to session-only).
//!
//! Security note (x00cf / P1-6): refresh token body lives in the OS vault via
//! `api::refresh_vault`. Legacy plaintext `refresh_token` is deserialize-only and stripped
//! on load/migrate. Vault failure → session-only (no plaintext left on disk).

mod binding;
mod endpoints;
mod resume;
mod store;
#[cfg(test)]
mod tests;
mod vault_sync;

pub use binding::OperatorBindingCheck;
pub use endpoints::{
    display_name_for_connection, endpoint_is_cleartext_remote, endpoints_for, expand_custom,
    ConnectionProfile, Endpoints, OperatorKind, CUSTOM_DEFAULT_HOST, FRICK_PUBLIC_DISPLAY_HOST,
    FRICK_PUBLIC_DISPLAY_NAME, RECENT_PROFILE_UI_SLOTS,
};
pub use store::{
    boot_endpoints, load, now_unix_secs, save, update_prefs, GatewayLocale, OnboardingPrefs,
};
#[cfg(test)]
pub use vault_sync::scrub_missing_refresh_secret;
pub use vault_sync::{
    clear_remember_me_fields, clear_session_rmw, delete_refresh_vault_key,
    halt_auto_resend_on_mismatch, load_refresh_secret, migrate_legacy_refresh,
    persist_remember_me_for_binding, rebind_remember_me_operator,
    sync_rotated_refresh_for_auth_url,
};

#[cfg(test)]
pub use endpoints::{host_is_loopback_or_lan, profile_id_for_auth_url};
#[cfg(test)]
pub use store::SESSION_MAX_AGE_SECS;
#[cfg(test)]
pub(crate) use tests::prefs_env_lock_for_tests;
#[cfg(test)]
pub(crate) use vault_sync::{persist_remember_me, sync_rotated_refresh};
