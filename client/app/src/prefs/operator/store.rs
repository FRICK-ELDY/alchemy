//! Persisted [`OnboardingPrefs`] JSON I/O, atomic RMW lock, Recent profile history, and boot endpoints.

use crate::api::refresh_vault::normalize_auth_url;
#[cfg(test)]
use crate::api::refresh_vault::RefreshVault;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use super::binding::{ConfirmedOperatorRecord, OperatorMismatchRecord};
use super::endpoints::{
    display_name_for_connection, endpoints_for, profile_id_for_auth_url, ConnectionProfile,
    Endpoints, OperatorKind, CUSTOM_DEFAULT_HOST, OFFICIAL_AUTH_URL, RECENT_PROFILE_STORE_CAP,
};
use super::resume::LastRoomRef;
use super::vault_sync::bump_remember_clear_epoch;
use std::collections::BTreeMap;

/// In-process lock for prefs load/modify/save so soft-refresh cannot resurrect
/// remember-me over a concurrent clear (x00cf).
static PREFS_IO_LOCK: Mutex<()> = Mutex::new(());

pub(super) fn prefs_io_lock() -> MutexGuard<'static, ()> {
    PREFS_IO_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Aligns with auth-server `refresh_token_inactivity_days: 7`.
pub const SESSION_MAX_AGE_SECS: u64 = 7 * 24 * 60 * 60;

/// Supported display locales for the Gateway onboarding screens (s-988).
///
/// Persisted locally in `onboarding.json` without network I/O or connection changes.
/// Unknown or legacy locale codes deserialize safely to [`GatewayLocale::Ja`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum GatewayLocale {
    #[default]
    Ja,
    En,
}

impl GatewayLocale {
    /// Toggle between Japanese and English.
    #[inline]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Ja => Self::En,
            Self::En => Self::Ja,
        }
    }

    /// Compact button label shown on the locale toggle control.
    #[inline]
    pub const fn button_label(self) -> &'static str {
        match self {
            Self::Ja => "JA",
            Self::En => "EN",
        }
    }

    /// Canonical BCP-47 short code written to local prefs.
    #[inline]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Ja => "ja",
            Self::En => "en",
        }
    }

    /// Parse a locale code with safe fallback to [`Self::Ja`] for unsupported/empty tags.
    pub fn from_code(raw: &str) -> Self {
        let trimmed = raw.trim();
        let primary = trimmed.split(['-', '_']).next().unwrap_or_default();
        if primary.eq_ignore_ascii_case("en") {
            Self::En
        } else {
            Self::Ja
        }
    }
}

fn deserialize_gateway_locale<'de, D>(deserializer: D) -> Result<GatewayLocale, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: Option<String> = Option::deserialize(deserializer)?;
    Ok(raw
        .as_deref()
        .map(GatewayLocale::from_code)
        .unwrap_or_default())
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OnboardingPrefs {
    pub operator_chosen: bool,
    pub operator: OperatorKind,
    pub custom_host: String,
    /// When true and operator is Custom, Connect uses stored Endpoints instead of
    /// [`super::expand_custom`] (x0127 Advanced individual mode).
    #[serde(default)]
    pub custom_endpoints_manual: bool,
    pub auth_url: String,
    pub world_url: String,
    pub assets_url: String,
    pub zenoh_connect: String,
    /// OS vault entry id (`alchemy.refresh` / keyring username). Secret body is not here.
    #[serde(default)]
    pub refresh_vault_key: Option<String>,
    /// Legacy plaintext refresh (pre-x00cf). Deserialize only — never written back.
    #[serde(default, skip_serializing)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    /// Unix seconds of last successful login/register/refresh restore.
    #[serde(default)]
    pub last_login_at: Option<u64>,
    /// Local host mode (HostSupervisor / Organizing). Distinct from [`OperatorKind`].
    /// Default off — Participation-only until enabled in Settings.
    #[serde(default)]
    pub server_operator: bool,
    /// Show Desktop 3D idle controls hint HUD after 3s of inactivity (issue #361).
    /// Default on; XR mode ignores this setting.
    #[serde(default = "default_true")]
    pub show_desktop_hud_help: bool,
    /// Reduce motion / skip sequential animations in pre-auth garden and UI (s-987).
    /// Default off; persisted locally without network I/O or endpoint changes.
    #[serde(default)]
    pub reduced_motion: bool,
    /// Lightweight display mode for constrained GPUs / low-power presentation (s-987).
    /// Default off; persisted locally without network I/O or endpoint changes.
    #[serde(default)]
    pub lightweight_display: bool,
    /// Show diagnostic FPS readout in top-bar HUD (s-987).
    /// Default off so diagnostic metrics stay hidden unless explicitly enabled.
    #[serde(default)]
    pub show_fps_hud: bool,
    /// Selected UI language for Gateway onboarding screens (s-988).
    /// Default JA; persisted locally without network I/O or endpoint changes.
    #[serde(default, deserialize_with = "deserialize_gateway_locale")]
    pub locale: GatewayLocale,
    /// Recent connection profiles (x0128). Current selection remains the top-level
    /// Endpoints fields (x0127); this array is history only.
    #[serde(default)]
    pub profiles: Vec<ConnectionProfile>,
    /// Confirmed `operator_id` for the currently active `auth_url` (s-965). `None` = unconfirmed.
    #[serde(default)]
    pub confirmed_operator_id: Option<String>,
    /// Confirmed `handle_domain` (ASCII lowercase) for the active `auth_url` (s-965).
    #[serde(default)]
    pub confirmed_handle_domain: Option<String>,
    /// Confirmed `operator_id` for [`OFFICIAL_AUTH_URL`] (which is not stored in `profiles[]`).
    #[serde(default)]
    pub official_confirmed_operator_id: Option<String>,
    /// Confirmed `handle_domain` for [`OFFICIAL_AUTH_URL`].
    #[serde(default)]
    pub official_confirmed_handle_domain: Option<String>,
    /// Normalized `auth_url` that the stored remember-me credential is bound to (s-965).
    #[serde(default)]
    pub remembered_auth_url: Option<String>,
    /// Confirmed `operator_id` that the stored remember-me credential is bound to (s-965).
    #[serde(default)]
    pub remembered_operator_id: Option<String>,
    /// Legacy single mismatch record (kept for backward deserialization; new writes use
    /// [`Self::operator_mismatches`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator_mismatch: Option<OperatorMismatchRecord>,
    /// Per-`auth_url` mismatch halt records so multiple endpoints never clobber one another (s-965).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operator_mismatches: Vec<OperatorMismatchRecord>,
    /// Per-`auth_url` confirmed operator map (covers env-only URLs and evicted Recent rows · s-965).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub confirmed_operators: BTreeMap<String, ConfirmedOperatorRecord>,
    /// Per-member `(operator_id, user_id)` last entered room reference (s-990).
    /// Keyed by `v1:blake3(operator_id \0 user_id)`; stores no credentials or Room Tokens.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub last_rooms: BTreeMap<String, LastRoomRef>,
}

impl Default for OnboardingPrefs {
    fn default() -> Self {
        let ep = Endpoints::custom_localhost();
        Self {
            operator_chosen: false,
            operator: OperatorKind::Official,
            custom_host: CUSTOM_DEFAULT_HOST.into(),
            custom_endpoints_manual: false,
            auth_url: ep.auth_url,
            world_url: ep.world_url,
            assets_url: ep.assets_url,
            zenoh_connect: ep.zenoh_connect,
            refresh_vault_key: None,
            refresh_token: None,
            username: None,
            last_login_at: None,
            server_operator: false,
            show_desktop_hud_help: true,
            reduced_motion: false,
            lightweight_display: false,
            show_fps_hud: false,
            locale: GatewayLocale::default(),
            profiles: Vec::new(),
            confirmed_operator_id: None,
            confirmed_handle_domain: None,
            official_confirmed_operator_id: None,
            official_confirmed_handle_domain: None,
            remembered_auth_url: None,
            remembered_operator_id: None,
            operator_mismatch: None,
            operator_mismatches: Vec::new(),
            confirmed_operators: BTreeMap::new(),
            last_rooms: BTreeMap::new(),
        }
    }
}

impl OnboardingPrefs {
    pub fn endpoints(&self) -> Endpoints {
        Endpoints {
            auth_url: self.auth_url.clone(),
            world_url: self.world_url.clone(),
            assets_url: self.assets_url.clone(),
            zenoh_connect: self.zenoh_connect.clone(),
        }
    }

    /// Resolve the Connect bundle for the current prefs selection (x0127).
    pub fn resolved_endpoints(&self) -> Endpoints {
        endpoints_for(
            self.operator,
            &self.custom_host,
            self.custom_endpoints_manual,
            &self.endpoints(),
        )
    }

    pub fn apply_endpoints(&mut self, ep: &Endpoints) {
        self.auth_url = ep.auth_url.clone();
        self.world_url = ep.world_url.clone();
        self.assets_url = ep.assets_url.clone();
        self.zenoh_connect = ep.zenoh_connect.clone();
    }

    /// Clear remember-me + username fields. Returns the prior vault key (delete **outside**
    /// the prefs IO lock). Does not touch the OS vault itself.
    ///
    /// Remember-clear epoch advances only when durable remember-me material was
    /// present (vault key or legacy plaintext) so a no-op logout cannot orphan a
    /// concurrent [`super::persist_remember_me_for_binding`].
    pub fn clear_session_fields(&mut self) -> Option<String> {
        if self.refresh_vault_key.is_some() || self.refresh_token.is_some() {
            bump_remember_clear_epoch();
        }
        let key = self.refresh_vault_key.take();
        self.refresh_token = None;
        self.username = None;
        self.last_login_at = None;
        self.remembered_auth_url = None;
        self.remembered_operator_id = None;
        key
    }

    /// Clear fields then delete vault (vault I/O outside prefs lock when possible).
    #[cfg(test)]
    pub fn clear_session_with_vault(&mut self, vault: &dyn RefreshVault) {
        if let Some(key) = self.clear_session_fields() {
            if let Err(err) = vault.delete(&key) {
                log::warn!("refresh vault delete failed ({err}); prefs key cleared anyway");
            }
        }
    }

    pub fn session_still_valid(&self, now_secs: u64) -> bool {
        match self.last_login_at {
            Some(at) => now_secs.saturating_sub(at) <= SESSION_MAX_AGE_SECS,
            None => false,
        }
    }

    /// True when remember-me restore may attempt vault (or legacy plaintext migrate).
    pub fn has_remembered_refresh(&self) -> bool {
        self.refresh_vault_key.is_some() || self.refresh_token.is_some()
    }

    /// Recent rows for Step1: newest first, FRICK public preset excluded (always drawn separately).
    pub fn recent_profiles(&self) -> Vec<ConnectionProfile> {
        let mut rows: Vec<ConnectionProfile> = self
            .profiles
            .iter()
            .filter(|p| !p.is_frick_public())
            .cloned()
            .collect();
        rows.sort_by(|a, b| b.last_used.cmp(&a.last_used).then_with(|| a.id.cmp(&b.id)));
        rows
    }

    /// Upsert a Custom connection into Recent by Auth URL. Official / FRICK public is skipped
    /// (preset row covers it). Does not touch refresh secrets.
    pub fn upsert_recent_profile(&mut self, display_name: String, ep: &Endpoints) {
        let auth = ep.auth_url.trim();
        let norm_auth = normalize_auth_url(auth);
        if norm_auth.is_empty() || norm_auth == OFFICIAL_AUTH_URL {
            return;
        }
        let id = profile_id_for_auth_url(auth);
        let now = now_unix_secs();
        let name = if display_name.trim().is_empty() {
            display_name_for_connection("", ep)
        } else {
            display_name.trim().to_string()
        };
        let normalized = Endpoints {
            auth_url: auth.to_string(),
            world_url: ep.world_url.trim().to_string(),
            assets_url: ep.assets_url.trim().to_string(),
            zenoh_connect: ep.zenoh_connect.trim().to_string(),
        };
        if let Some(existing) = self
            .profiles
            .iter_mut()
            .find(|p| p.id == id || normalize_auth_url(&p.auth_url) == normalize_auth_url(auth))
        {
            existing.id = id;
            // Recent Connect sets custom_host=auth_url; do not clobber a shorter label.
            if name != auth {
                existing.display_name = name;
            }
            existing.apply_endpoints(&normalized);
            existing.last_used = now;
            self.prune_recent_profiles();
            return;
        }
        self.profiles.push(ConnectionProfile {
            id,
            display_name: name,
            auth_url: normalized.auth_url,
            world_url: normalized.world_url,
            assets_url: normalized.assets_url,
            zenoh_connect: normalized.zenoh_connect,
            last_used: now,
            confirmed_operator_id: None,
            confirmed_handle_domain: None,
        });
        self.prune_recent_profiles();
    }

    /// Keep at most [`RECENT_PROFILE_STORE_CAP`] profiles (drop oldest `last_used`).
    fn prune_recent_profiles(&mut self) {
        if self.profiles.len() <= RECENT_PROFILE_STORE_CAP {
            return;
        }
        self.profiles
            .sort_by(|a, b| b.last_used.cmp(&a.last_used).then_with(|| a.id.cmp(&b.id)));
        self.profiles.truncate(RECENT_PROFILE_STORE_CAP);
    }

    /// Remove a Recent profile by id. Returns true when something was removed.
    pub fn remove_profile_by_id(&mut self, id: &str) -> bool {
        let before = self.profiles.len();
        self.profiles.retain(|p| p.id != id);
        self.profiles.len() != before
    }
}

/// Atomic load → mutate → save under the prefs IO lock (remember-me clear vs soft-refresh).
pub fn update_prefs<R>(f: impl FnOnce(&mut OnboardingPrefs) -> R) -> R {
    let _g = prefs_io_lock();
    let mut prefs = load_unlocked();
    let out = f(&mut prefs);
    save_unlocked(&prefs);
    out
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn prefs_path() -> PathBuf {
    super::super::path::file("onboarding.json", "alchemy_onboarding.json")
}

pub(super) fn load_unlocked() -> OnboardingPrefs {
    let path = prefs_path();
    match fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
        Err(_) => OnboardingPrefs::default(),
    }
}

pub(super) fn save_unlocked(prefs: &OnboardingPrefs) {
    let path = prefs_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match serde_json::to_string_pretty(prefs) {
        Ok(raw) => {
            if let Err(err) = fs::write(&path, raw) {
                log::warn!("onboarding prefs save failed: {err}");
            }
        }
        Err(err) => log::warn!("onboarding prefs encode failed: {err}"),
    }
}

pub fn load() -> OnboardingPrefs {
    let _g = prefs_io_lock();
    load_unlocked()
}

pub fn save(prefs: &OnboardingPrefs) {
    let _g = prefs_io_lock();
    save_unlocked(prefs);
}

/// Resolve boot endpoints: process env wins per-field, else saved operator, else localhost.
///
/// Note: UI `ApplyOperatorEndpoints` later overrides SharedState and process env
/// (`AUTH_URL` / `WORLD_URL` / `ASSETS_URL` / `ZENOH_CONNECT`) so Official/Custom
/// selection is not stuck on a boot-time localhost env. A Running host-server must
/// be restarted to pick up the new URLs.
pub fn boot_endpoints(prefs: &OnboardingPrefs) -> Endpoints {
    let env_auth = std::env::var("AUTH_URL").ok();
    let env_world = std::env::var("WORLD_URL").ok();
    let env_assets = std::env::var("ASSETS_URL").ok();
    let env_zenoh = std::env::var("ZENOH_CONNECT").ok();
    if env_auth.is_some() || env_world.is_some() || env_assets.is_some() || env_zenoh.is_some() {
        let fallback = if prefs.operator_chosen {
            // Honor Custom individual mode / expand_custom (x0127).
            prefs.resolved_endpoints()
        } else {
            Endpoints::custom_localhost()
        };
        return Endpoints {
            auth_url: env_auth.unwrap_or(fallback.auth_url),
            world_url: env_world.unwrap_or(fallback.world_url),
            assets_url: env_assets.unwrap_or(fallback.assets_url),
            zenoh_connect: env_zenoh.unwrap_or(fallback.zenoh_connect),
        };
    }
    if prefs.operator_chosen {
        prefs.resolved_endpoints()
    } else {
        Endpoints::custom_localhost()
    }
}
