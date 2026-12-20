//! Operator / onboarding prefs (system_ui Step1–3 shell).
//!
//! Guarantees: OFFICIAL vs CUSTOM endpoint expansion; Custom Advanced individual
//! mode (`custom_endpoints_manual` + stored Endpoints); Recent connection
//! profiles (`profiles[]`: display name + 4 endpoints, Auth-URL keyed, no
//! refresh secrets — x0128); Settings Connection profile reads/writes the same
//! prefs (x0129); disk prefs for operator choice, optional `refresh_vault_key`
//! (OS vault id only), last_login_at (7-day gate); no secrets in logs; prefs
//! JSON never serializes refresh secret (x00cf).
//! Custom scheme-less input never defaults to plaintext for a remote host: only loopback / LAN
//! hosts keep `http` / `tcp`; everything else expands to `https` / `tls`
//! ([`expand_custom`]). Explicit remote `http://` / `tcp/` is detectable via the pure
//! [`endpoint_is_cleartext_remote`] so the UI can require confirmation.
//! Non-guarantees: Federation directory; DNS-based locality (a hostname resolving to a
//! private address is still "remote"); profile JSON / deep-link paste;
//! host-server env sync; vault availability (headless → session-only); Custom
//! inventing auth./world. subdomains (Official-only layout).
//!
//! Security note (x00cf / P1-6): refresh token body lives in the OS vault via
//! `api::refresh_vault`. Legacy plaintext `refresh_token` is deserialize-only and stripped
//! on load/migrate. Vault failure → session-only (no plaintext left on disk).

mod endpoints;
mod store;
#[cfg(test)]
mod tests;
mod vault_sync;

pub use endpoints::{
    display_name_for_connection, endpoint_is_cleartext_remote, endpoints_for, expand_custom,
    ConnectionProfile, Endpoints, OperatorKind, CUSTOM_DEFAULT_HOST, FRICK_PUBLIC_DISPLAY_HOST,
    FRICK_PUBLIC_DISPLAY_NAME, RECENT_PROFILE_UI_SLOTS,
};
pub use store::{boot_endpoints, load, now_unix_secs, save, update_prefs, OnboardingPrefs};
pub use vault_sync::{
    clear_remember_me_fields, clear_session_rmw, delete_refresh_vault_key, load_refresh_secret,
    migrate_legacy_refresh, persist_remember_me, scrub_missing_refresh_secret,
    sync_rotated_refresh,
};

#[cfg(test)]
pub use endpoints::{host_is_loopback_or_lan, profile_id_for_auth_url};
#[cfg(test)]
pub use store::SESSION_MAX_AGE_SECS;
#[cfg(test)]
pub(crate) use tests::prefs_env_lock_for_tests;
