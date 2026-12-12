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
//! `refresh_vault`. Legacy plaintext `refresh_token` is deserialize-only and stripped
//! on load/migrate. Vault failure → session-only (no plaintext left on disk).

use crate::refresh_vault::{self, RefreshVault};
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// In-process lock for prefs load/modify/save so soft-refresh cannot resurrect
/// remember-me over a concurrent clear (x00cf).
static PREFS_IO_LOCK: Mutex<()> = Mutex::new(());

/// Remember-me clear epoch handle (P1-3 / W8).
///
/// Production uses the process-wide static. Under `cfg(test)`, each test thread gets
/// its own epoch (optional reset via `RememberClearEpochGuard::install_isolated`) so
/// parallel workspace suites cannot poison epoch assertions across modules.
#[derive(Debug, Default)]
pub(crate) struct RememberClearEpoch {
    value: AtomicU64,
}

impl RememberClearEpoch {
    pub(crate) const fn new() -> Self {
        Self {
            value: AtomicU64::new(0),
        }
    }

    pub(crate) fn bump(&self) {
        self.value.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn load(&self) -> u64 {
        self.value.load(Ordering::SeqCst)
    }
}

fn prefs_io_lock() -> MutexGuard<'static, ()> {
    PREFS_IO_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn bump_remember_clear_epoch() {
    current_remember_clear_epoch(|epoch| epoch.bump());
}

fn load_remember_clear_epoch() -> u64 {
    current_remember_clear_epoch(|epoch| epoch.load())
}

#[cfg(not(test))]
fn current_remember_clear_epoch<R>(f: impl FnOnce(&RememberClearEpoch) -> R) -> R {
    static PROCESS_REMEMBER_CLEAR_EPOCH: RememberClearEpoch = RememberClearEpoch::new();
    f(&PROCESS_REMEMBER_CLEAR_EPOCH)
}

#[cfg(test)]
mod remember_clear_epoch_test_support {
    use super::RememberClearEpoch;
    use std::cell::RefCell;
    use std::sync::Arc;

    thread_local! {
        /// Default per-test-thread epoch (never the process static).
        static THREAD_EPOCH: Arc<RememberClearEpoch> = Arc::new(RememberClearEpoch::new());
        static REMEMBER_CLEAR_EPOCH_OVERRIDE: RefCell<Option<Arc<RememberClearEpoch>>> =
            const { RefCell::new(None) };
    }

    pub(super) fn with_current<R>(f: impl FnOnce(&RememberClearEpoch) -> R) -> R {
        REMEMBER_CLEAR_EPOCH_OVERRIDE.with(|cell| {
            if let Some(ref epoch) = *cell.borrow() {
                f(epoch)
            } else {
                THREAD_EPOCH.with(|epoch| f(epoch))
            }
        })
    }

    /// Reset the current test thread to a fresh epoch (restored on drop).
    #[must_use = "hold the guard for the duration of the epoch-sensitive assertions"]
    pub(crate) struct RememberClearEpochGuard {
        previous: Option<Arc<RememberClearEpoch>>,
    }

    impl RememberClearEpochGuard {
        pub(crate) fn install_isolated() -> Self {
            let previous = REMEMBER_CLEAR_EPOCH_OVERRIDE.with(|cell| cell.borrow().clone());
            let epoch = Arc::new(RememberClearEpoch::new());
            REMEMBER_CLEAR_EPOCH_OVERRIDE.with(|cell| {
                *cell.borrow_mut() = Some(epoch);
            });
            Self { previous }
        }
    }

    impl Drop for RememberClearEpochGuard {
        fn drop(&mut self) {
            REMEMBER_CLEAR_EPOCH_OVERRIDE.with(|cell| {
                *cell.borrow_mut() = self.previous.take();
            });
        }
    }
}

#[cfg(test)]
use remember_clear_epoch_test_support::RememberClearEpochGuard;

#[cfg(test)]
fn current_remember_clear_epoch<R>(f: impl FnOnce(&RememberClearEpoch) -> R) -> R {
    remember_clear_epoch_test_support::with_current(f)
}

/// Aligns with auth-server `refresh_token_inactivity_days: 7`.
pub const SESSION_MAX_AGE_SECS: u64 = 7 * 24 * 60 * 60;

pub const OFFICIAL_AUTH_URL: &str = "https://auth.frick-eldy.com";
pub const OFFICIAL_WORLD_URL: &str = "https://world.frick-eldy.com";
pub const OFFICIAL_ASSETS_URL: &str = "https://assets.frick-eldy.com";
pub const OFFICIAL_ZENOH_CONNECT: &str = "tls/relay.frick-eldy.com:7447";

/// Step1 list label for [`OperatorKind::Official`] (display only; not a protocol privilege).
pub const FRICK_PUBLIC_DISPLAY_NAME: &str = "FRICK public";
/// Address line under [`FRICK_PUBLIC_DISPLAY_NAME`] (apex host shared by `OFFICIAL_*`).
pub const FRICK_PUBLIC_DISPLAY_HOST: &str = "frick-eldy.com";

pub const CUSTOM_DEFAULT_HOST: &str = "127.0.0.1";
pub const CUSTOM_AUTH_PORT: u16 = 4002;
pub const CUSTOM_WORLD_PORT: u16 = 4003;
pub const CUSTOM_ASSETS_PORT: u16 = 4004;
pub const CUSTOM_ZENOH_PORT: u16 = 7447;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorKind {
    #[default]
    Official,
    Custom,
    /// Selectable in UI but not connectable yet.
    Federation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoints {
    pub auth_url: String,
    pub world_url: String,
    pub assets_url: String,
    pub zenoh_connect: String,
}

/// Persisted Step1 Recent row (x0128). Identity is primarily Auth URL.
///
/// Guarantees: display name + four endpoints only. Never carries refresh / vault
/// secrets (those stay on [`OnboardingPrefs`] / OS vault).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionProfile {
    pub id: String,
    pub display_name: String,
    pub auth_url: String,
    pub world_url: String,
    pub assets_url: String,
    pub zenoh_connect: String,
    /// Unix seconds of last successful Connect apply.
    #[serde(default)]
    pub last_used: u64,
}

impl ConnectionProfile {
    pub fn endpoints(&self) -> Endpoints {
        Endpoints {
            auth_url: self.auth_url.clone(),
            world_url: self.world_url.clone(),
            assets_url: self.assets_url.clone(),
            zenoh_connect: self.zenoh_connect.clone(),
        }
    }

    pub fn apply_endpoints(&mut self, ep: &Endpoints) {
        self.auth_url = ep.auth_url.clone();
        self.world_url = ep.world_url.clone();
        self.assets_url = ep.assets_url.clone();
        self.zenoh_connect = ep.zenoh_connect.clone();
    }

    /// True when this row duplicates the FRICK public preset (should not appear in Recent).
    pub fn is_frick_public(&self) -> bool {
        self.auth_url.trim() == OFFICIAL_AUTH_URL
    }
}

/// Stable profile id from Auth URL (primary key for Recent upsert).
pub fn profile_id_for_auth_url(auth_url: &str) -> String {
    format!("auth:{}", auth_url.trim())
}

/// Human label for a Custom connection (host / Auth URL). Official → FRICK public name.
pub fn display_name_for_connection(custom_host: &str, ep: &Endpoints) -> String {
    if ep.auth_url.trim() == OFFICIAL_AUTH_URL {
        return FRICK_PUBLIC_DISPLAY_NAME.to_string();
    }
    let host = custom_host.trim();
    if !host.is_empty() {
        return host.to_string();
    }
    ep.auth_url.trim().to_string()
}

/// Max Recent rows shown on Step1 (WidgetId slot count). Layout also clips to
/// remaining body height above the Federation footer (no Step1 scroll yet).
pub const RECENT_PROFILE_UI_SLOTS: usize = 4;
/// Soft cap on persisted `profiles[]` (oldest `last_used` pruned on upsert).
pub const RECENT_PROFILE_STORE_CAP: usize = 32;

impl Endpoints {
    pub fn official() -> Self {
        Self {
            auth_url: OFFICIAL_AUTH_URL.into(),
            world_url: OFFICIAL_WORLD_URL.into(),
            assets_url: OFFICIAL_ASSETS_URL.into(),
            zenoh_connect: OFFICIAL_ZENOH_CONNECT.into(),
        }
    }

    pub fn custom_localhost() -> Self {
        expand_custom(CUSTOM_DEFAULT_HOST)
    }
}

/// Split `host[:port]` (authority only: no scheme, no path).
///
/// Returns the host in URL form (IPv6 is bracketed) and the raw port text, if any.
/// Accepts `[::1]:4002`, bare `::1`, and the usual `host` / `host:port`.
fn split_authority(authority: &str) -> (String, Option<&str>) {
    // Userinfo (`@`), percent-escapes and backslashes make URL parsers disagree on where the
    // host is (`192.168.1.5%2eevil.example`, `192.168.1.5:80@evil.example`). Do not guess:
    // hand back the whole text as an unparseable host so it is never classified as local.
    if authority.contains(['@', '%', '\\']) {
        return (authority.to_string(), None);
    }
    if let Some(after_open) = authority.strip_prefix('[') {
        if let Some(close) = after_open.find(']') {
            let host = format!("[{}]", &after_open[..close]);
            let rest = &after_open[close + 1..];
            // Only nothing or `:port` may follow `]` (`[::1]evil.example` is not `[::1]`).
            return match rest.strip_prefix(':') {
                Some(port) => (host, Some(port)),
                None if rest.is_empty() => (host, None),
                None => (authority.to_string(), None),
            };
        }
    }
    if authority.matches(':').count() > 1 {
        // Unbracketed IPv6 literal: no port can be expressed.
        return (format!("[{authority}]"), None);
    }
    match authority.split_once(':') {
        Some((host, port)) => (host.to_string(), Some(port)),
        None => (authority.to_string(), None),
    }
}

fn ipv4_is_loopback_or_lan(addr: Ipv4Addr) -> bool {
    // is_private = RFC 1918; is_link_local = 169.254/16.
    addr.is_loopback() || addr.is_private() || addr.is_link_local()
}

/// True when `host` (bare or bracketed) is loopback or a LAN address, i.e. a place where
/// plain http/tcp does not cross the public internet.
///
/// Guarantees: only literal `localhost`, loopback (`127/8`, `::1`), RFC 1918, link-local
/// (`169.254/16`, `fe80::/10`) and IPv6 unique-local (`fc00::/7`) addresses return true.
/// Fail-closed: anything that is not exactly one of those literals (other hostnames,
/// `user@host`, percent-escapes, IPv6 zone ids such as `%eth0`, empty) returns false.
/// Non-guarantees: no DNS resolution — a hostname that resolves to a private address is
/// still treated as remote.
pub fn host_is_loopback_or_lan(host: &str) -> bool {
    let host = host.trim();
    // Brackets are valid only around an IPv6 literal (`[192.168.1.5]` is not a URL host).
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return inner.parse::<Ipv6Addr>().is_ok_and(ipv6_is_loopback_or_lan);
    }
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(a)) => ipv4_is_loopback_or_lan(a),
        Ok(IpAddr::V6(a)) => ipv6_is_loopback_or_lan(a),
        Err(_) => false,
    }
}

fn ipv6_is_loopback_or_lan(addr: Ipv6Addr) -> bool {
    if let Some(v4) = addr.to_ipv4_mapped() {
        return ipv4_is_loopback_or_lan(v4);
    }
    let seg0 = addr.segments()[0];
    // ::1 · link-local fe80::/10 · unique-local fc00::/7
    addr.is_loopback() || (seg0 & 0xffc0) == 0xfe80 || (seg0 & 0xfe00) == 0xfc00
}

/// Case-insensitive scheme strip (`HTTPS://` is still https).
fn strip_scheme_ci<'a>(raw: &'a str, scheme: &str) -> Option<&'a str> {
    let head = raw.get(..scheme.len())?;
    head.eq_ignore_ascii_case(scheme)
        .then(|| &raw[scheme.len()..])
}

/// Build the four endpoints for one host. `explicit_auth` is the Auth URL when the user
/// gave a non-default port; world/assets then use the sibling `CUSTOM_*` ports.
fn endpoints_from_parts(https: bool, host: &str, explicit_auth: Option<String>) -> Endpoints {
    let http_scheme = if https { "https" } else { "http" };
    let zenoh_scheme = if https { "tls" } else { "tcp" };
    let zenoh_connect = format!("{zenoh_scheme}/{host}:{CUSTOM_ZENOH_PORT}");
    if let Some(auth_url) = explicit_auth {
        return Endpoints {
            auth_url,
            world_url: format!("{http_scheme}://{host}:{CUSTOM_WORLD_PORT}"),
            assets_url: format!("{http_scheme}://{host}:{CUSTOM_ASSETS_PORT}"),
            zenoh_connect,
        };
    }
    // Host-only (or default 443/80): http keeps local-dev ports; https = same origin.
    // Custom does not invent auth./world./assets. subdomains (Official-only layout).
    if https {
        return Endpoints {
            auth_url: format!("https://{host}"),
            world_url: format!("https://{host}"),
            assets_url: format!("https://{host}"),
            zenoh_connect,
        };
    }
    Endpoints {
        auth_url: format!("http://{host}:{CUSTOM_AUTH_PORT}"),
        world_url: format!("http://{host}:{CUSTOM_WORLD_PORT}"),
        assets_url: format!("http://{host}:{CUSTOM_ASSETS_PORT}"),
        zenoh_connect,
    }
}

/// Expand CUSTOM host or Auth base URL into the four service endpoints.
///
/// Scheme-less input (`host` / `host:port`) defaults to **encrypted** `https` / `tls`
/// unless the host is loopback or LAN ([`host_is_loopback_or_lan`]); only those keep the
/// plain `http` / `tcp` local-dev default. An explicit `http://` is honored as typed —
/// the caller must gate remote cleartext with [`endpoint_is_cleartext_remote`].
pub fn expand_custom(input: &str) -> Endpoints {
    let raw = input.trim();
    if raw.is_empty() {
        return Endpoints::custom_localhost();
    }
    let scheme_rest = strip_scheme_ci(raw, "https://")
        .map(|rest| (true, rest))
        .or_else(|| strip_scheme_ci(raw, "http://").map(|rest| (false, rest)));
    if let Some((https, rest)) = scheme_rest {
        let authority = rest.split('/').next().unwrap_or(rest);
        let (host, port) = split_authority(authority);
        // :443 / :80 count as "no explicit port" (same-origin reverse-proxy style).
        let default_port = matches!((https, port), (true, Some("443")) | (false, Some("80")));
        let explicit_auth = (port.is_some() && !default_port)
            // Explicit non-default port: keep auth URL; sibling ports for world/assets.
            .then(|| raw.trim_end_matches('/').to_string());
        return endpoints_from_parts(https, &host, explicit_auth);
    }
    // Bare host or `host:port` (no scheme). Explicit port is kept on auth only;
    // world/assets/zenoh still use CUSTOM_* ports on the same host.
    let (host, port) = split_authority(raw);
    let https = !host_is_loopback_or_lan(&host);
    let http_scheme = if https { "https" } else { "http" };
    let explicit_auth = port
        .filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        // `host:443` over https is the same-origin default, like an explicit `https://host:443`.
        .filter(|p| !(https && *p == "443"))
        .map(|p| format!("{http_scheme}://{host}:{p}"));
    endpoints_from_parts(https, &host, explicit_auth)
}

/// Relay locator protocols that encrypt the link (zenoh `tls` / `quic` / `wss`).
fn zenoh_proto_is_encrypted(proto: &str) -> bool {
    ["tls", "quic", "wss"]
        .iter()
        .any(|p| proto.eq_ignore_ascii_case(p))
}

/// Host part of a zenoh locator such as `tcp/host:7447` (metadata after `#`/`?` ignored).
/// Returns `(protocol, host)`.
fn zenoh_locator_parts(locator: &str) -> Option<(&str, String)> {
    let locator = locator.split(['#', '?']).next().unwrap_or(locator);
    let (proto, addr) = locator.trim().split_once('/')?;
    let (host, _port) = split_authority(addr);
    Some((proto, host))
}

/// True when a service URL is not recognizably encrypted and not recognizably local.
fn service_url_is_cleartext_remote(url: &str) -> bool {
    let url = url.trim();
    if url.is_empty() || strip_scheme_ci(url, "https://").is_some() {
        return false;
    }
    match strip_scheme_ci(url, "http://") {
        Some(rest) => {
            let authority = rest.split('/').next().unwrap_or(rest);
            !host_is_loopback_or_lan(&split_authority(authority).0)
        }
        // `http:evil`, `http:\\evil`, `ws://…`, scheme-less: URL parsers may still read these
        // as plain http, so anything that is not clearly https is treated as cleartext.
        None => true,
    }
}

/// True when a relay locator is not recognizably encrypted and not recognizably local.
fn relay_locator_is_cleartext_remote(locator: &str) -> bool {
    if locator.trim().is_empty() {
        return false;
    }
    match zenoh_locator_parts(locator) {
        Some((proto, host)) => !zenoh_proto_is_encrypted(proto) && !host_is_loopback_or_lan(&host),
        None => true,
    }
}

/// True when connecting with `ep` could send credentials in the clear (login, `/tokens`,
/// voice reports, relay) to a host that is neither loopback nor LAN.
///
/// Guarantees: pure and **allow-list based**. Only `https://` service URLs, `tls` / `quic` /
/// `wss` relay locators, and literal loopback / LAN hosts (see [`host_is_loopback_or_lan`])
/// are accepted without confirmation; every other form (`http://` to a remote host, `tcp/` /
/// `udp/` / `ws/` relay, unknown or malformed scheme, unparseable host) is flagged. Empty
/// fields are ignored (nothing would be sent).
/// Non-guarantees: certificate trust for `https` / `tls` is the HTTP / TLS stack's job; no
/// DNS resolution.
pub fn endpoint_is_cleartext_remote(ep: &Endpoints) -> bool {
    [&ep.auth_url, &ep.world_url, &ep.assets_url]
        .into_iter()
        .any(|url| service_url_is_cleartext_remote(url))
        || relay_locator_is_cleartext_remote(&ep.zenoh_connect)
}

/// Resolve endpoints for Connect / Apply.
///
/// When `operator` is Custom and `custom_manual` is true, `manual_endpoints` is used
/// as-is (Advanced individual mode — e.g. same-origin HTTP + distinct relay).
/// Otherwise Custom uses [`expand_custom`] on `custom_host`.
pub fn endpoints_for(
    operator: OperatorKind,
    custom_host: &str,
    custom_manual: bool,
    manual_endpoints: &Endpoints,
) -> Endpoints {
    match operator {
        OperatorKind::Official => Endpoints::official(),
        OperatorKind::Custom => {
            if custom_manual {
                manual_endpoints.clone()
            } else {
                expand_custom(custom_host)
            }
        }
        // Federation is stub — fall back to official constants if somehow applied.
        OperatorKind::Federation => Endpoints::official(),
    }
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
    /// [`expand_custom`] (x0127 Advanced individual mode).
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
    /// Recent connection profiles (x0128). Current selection remains the top-level
    /// Endpoints fields (x0127); this array is history only.
    #[serde(default)]
    pub profiles: Vec<ConnectionProfile>,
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
            profiles: Vec::new(),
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
    /// concurrent [`persist_remember_me`].
    pub fn clear_session_fields(&mut self) -> Option<String> {
        if self.refresh_vault_key.is_some() || self.refresh_token.is_some() {
            bump_remember_clear_epoch();
        }
        let key = self.refresh_vault_key.take();
        self.refresh_token = None;
        self.username = None;
        self.last_login_at = None;
        key
    }

    /// Clear fields then delete vault (vault I/O outside prefs lock when possible).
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
        if auth.is_empty() || auth == OFFICIAL_AUTH_URL {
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
            .find(|p| p.id == id || p.auth_url.trim() == auth)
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

/// Move legacy plaintext `refresh_token` into `vault` and drop it from prefs.
///
/// Returns `true` if prefs were mutated (caller should `save`). On vault failure the
/// plaintext is still stripped (session-only) so it never remains on disk after save.
pub fn migrate_legacy_refresh(prefs: &mut OnboardingPrefs, vault: &dyn RefreshVault) -> bool {
    let Some(plain) = prefs.refresh_token.take() else {
        return false;
    };
    let key = prefs.refresh_vault_key.clone().unwrap_or_else(|| {
        let id = refresh_vault::key_id_for_username(prefs.username.as_deref().unwrap_or("legacy"));
        prefs.refresh_vault_key = Some(id.clone());
        id
    });
    match vault.store(&key, &plain) {
        Ok(()) => {
            log::info!("onboarding: migrated plaintext refresh_token into OS vault");
            true
        }
        Err(err) => {
            log::warn!(
                "onboarding: vault migrate failed ({err}); stripping plaintext (session-only)"
            );
            prefs.refresh_vault_key = None;
            prefs.last_login_at = None;
            true
        }
    }
}

/// Production remember-me persist: brief prefs read → vault I/O → locked prefs RMW.
///
/// If logout / remember-me OFF bumps the remember-clear epoch between `store` and the
/// prefs write, the key is **not** installed and the just-stored vault entry is deleted
/// (same orphan policy as [`sync_rotated_refresh`]).
pub fn persist_remember_me(
    username: &str,
    refresh: &str,
    vault: &dyn RefreshVault,
    mut apply_non_session: impl FnMut(&mut OnboardingPrefs),
) -> bool {
    let key = refresh_vault::key_id_for_username(username);
    let epoch = load_remember_clear_epoch();
    let old_key = {
        let _g = prefs_io_lock();
        load_unlocked().refresh_vault_key
    };
    if let Some(ref old) = old_key {
        if old.as_str() != key {
            if let Err(err) = vault.delete(old) {
                log::warn!(
                    "onboarding: prior refresh vault delete failed ({err}); continuing store"
                );
            }
        }
    }
    match vault.store(&key, refresh) {
        Ok(()) => {
            let orphaned = update_prefs(|prefs| {
                apply_non_session(prefs);
                if load_remember_clear_epoch() != epoch {
                    // Clear won the race — do not resurrect refresh_vault_key.
                    prefs.refresh_token = None;
                    prefs.username = Some(username.to_string());
                    true
                } else {
                    prefs.refresh_vault_key = Some(key.clone());
                    prefs.refresh_token = None;
                    prefs.username = Some(username.to_string());
                    prefs.last_login_at = Some(now_unix_secs());
                    false
                }
            });
            if orphaned {
                log::info!(
                    "onboarding: persist_remember_me raced past remember-me clear; deleting entry"
                );
                let _ = vault.delete(&key);
                false
            } else {
                true
            }
        }
        Err(err) => {
            log::warn!("onboarding: refresh vault store failed ({err}); session-only");
            if let Some(old) = old_key {
                let _ = vault.delete(&old);
            }
            update_prefs(|prefs| {
                apply_non_session(prefs);
                prefs.refresh_vault_key = None;
                prefs.refresh_token = None;
                prefs.username = Some(username.to_string());
                prefs.last_login_at = None;
            });
            false
        }
    }
}

/// Clear session under prefs lock; delete returned vault key **outside** the lock.
pub fn clear_session_rmw() -> Option<String> {
    update_prefs(|prefs| prefs.clear_session_fields())
}

/// Best-effort vault delete for a key taken from [`clear_session_rmw`] / field clear.
pub fn delete_refresh_vault_key(key: Option<String>, vault: &dyn RefreshVault) {
    if let Some(key) = key {
        if let Err(err) = vault.delete(&key) {
            log::warn!("refresh vault delete failed ({err}); prefs key already cleared");
        }
    }
}

/// Load refresh secret from vault, or legacy plaintext when **no** vault key exists.
///
/// If `refresh_vault_key` is set, an empty/missing vault entry is treated as absent
/// (no legacy fallback) so callers can scrub the stale key id.
pub fn load_refresh_secret(prefs: &OnboardingPrefs, vault: &dyn RefreshVault) -> Option<String> {
    if let Some(key) = prefs.refresh_vault_key.as_deref() {
        return match vault.load(key) {
            Ok(Some(secret)) if !secret.is_empty() => Some(secret),
            Ok(None) | Ok(Some(_)) => {
                log::warn!("onboarding: refresh vault key present but secret missing");
                None
            }
            Err(err) => {
                log::warn!("onboarding: refresh vault load failed ({err})");
                None
            }
        };
    }
    prefs
        .refresh_token
        .as_ref()
        .filter(|s| !s.is_empty())
        .cloned()
}

/// Drop remember-me fields (key id + last_login); keep username. No vault I/O.
///
/// Epoch bumps only when a vault key or legacy plaintext was present.
pub fn clear_remember_me_fields(prefs: &mut OnboardingPrefs) -> Option<String> {
    if prefs.refresh_vault_key.is_some() || prefs.refresh_token.is_some() {
        bump_remember_clear_epoch();
    }
    let key = prefs.refresh_vault_key.take();
    prefs.refresh_token = None;
    prefs.last_login_at = None;
    key
}

fn drop_remember_me_fields(prefs: &mut OnboardingPrefs) -> Option<String> {
    clear_remember_me_fields(prefs)
}

/// Soft-refresh rotation sync (x00cf).
///
/// Spec: current session keeps the rotated refresh in memory; vault must not keep a
/// **revoked** prior token. On store failure → drop remember-me (delete vault + clear
/// key id). On success → bump `last_login_at` only under the prefs IO lock when the
/// key id is still present (remember-me OFF / logout cannot be overwritten; a store
/// that raced past clear is deleted).
pub fn sync_rotated_refresh(refresh: &str, vault: &dyn RefreshVault) {
    let key = {
        let _g = prefs_io_lock();
        load_unlocked().refresh_vault_key
    };
    let Some(key) = key else {
        return;
    };
    // Vault I/O stays outside the prefs lock (avoid blocking UI / deadlock with test
    // vaults that touch prefs).
    match vault.store(&key, refresh) {
        Ok(()) => {
            let orphaned = {
                let _g = prefs_io_lock();
                let mut prefs = load_unlocked();
                if prefs.refresh_vault_key.as_deref() == Some(key.as_str()) {
                    prefs.last_login_at = Some(now_unix_secs());
                    save_unlocked(&prefs);
                    false
                } else {
                    true
                }
            };
            if orphaned {
                log::info!("onboarding: vault store raced past remember-me clear; deleting entry");
                let _ = vault.delete(&key);
            }
        }
        Err(err) => {
            log::warn!(
                "onboarding: refresh vault rotate failed ({err}); dropping remember-me (session continues)"
            );
            // Remove revoked prior secret outside the prefs lock.
            let _ = vault.delete(&key);
            let _g = prefs_io_lock();
            let mut prefs = load_unlocked();
            if prefs.refresh_vault_key.as_deref() == Some(key.as_str()) {
                let _ = drop_remember_me_fields(&mut prefs);
                save_unlocked(&prefs);
            }
        }
    }
}

/// Clear a stale remember-me pointer when vault secret is missing (boot scrub).
pub fn scrub_missing_refresh_secret(prefs: &mut OnboardingPrefs, vault: &dyn RefreshVault) {
    if let Some(key) = drop_remember_me_fields(prefs) {
        delete_refresh_vault_key(Some(key), vault);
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
    if let Ok(appdata) = std::env::var("APPDATA") {
        return PathBuf::from(appdata)
            .join("Alchemy")
            .join("onboarding.json");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home)
            .join(".config")
            .join("alchemy")
            .join("onboarding.json");
    }
    PathBuf::from("alchemy_onboarding.json")
}

fn load_unlocked() -> OnboardingPrefs {
    let path = prefs_path();
    match fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
        Err(_) => OnboardingPrefs::default(),
    }
}

fn save_unlocked(prefs: &OnboardingPrefs) {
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

/// In-memory vault helper for unit tests only (no epoch / disk RMW).
/// Production code must use [`persist_remember_me`].
#[cfg(test)]
fn persist_refresh_secret(
    prefs: &mut OnboardingPrefs,
    username: &str,
    refresh: &str,
    vault: &dyn RefreshVault,
) -> bool {
    let key = refresh_vault::key_id_for_username(username);
    if let Some(old_key) = prefs.refresh_vault_key.as_deref() {
        if old_key != key {
            let _ = vault.delete(old_key);
        }
    }
    match vault.store(&key, refresh) {
        Ok(()) => {
            prefs.refresh_vault_key = Some(key);
            prefs.refresh_token = None;
            prefs.username = Some(username.to_string());
            prefs.last_login_at = Some(now_unix_secs());
            true
        }
        Err(_) => {
            if let Some(old_key) = prefs.refresh_vault_key.take() {
                let _ = vault.delete(&old_key);
            }
            prefs.refresh_token = None;
            prefs.username = Some(username.to_string());
            prefs.last_login_at = None;
            false
        }
    }
}

/// Cross-module prefs path isolation for unit tests that rewrite `APPDATA` / `HOME`.
#[cfg(test)]
pub(crate) fn prefs_env_lock_for_tests() -> std::sync::MutexGuard<'static, ()> {
    tests::PREFS_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Serializes tests that rewrite `APPDATA` / `HOME` for prefs_path isolation.
    pub(super) static PREFS_ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn expand_bare_host() {
        let ep = expand_custom("127.0.0.1");
        assert_eq!(ep.auth_url, "http://127.0.0.1:4002");
        assert_eq!(ep.world_url, "http://127.0.0.1:4003");
        assert_eq!(ep.zenoh_connect, "tcp/127.0.0.1:7447");
    }

    #[test]
    fn expand_bare_host_keeps_explicit_auth_port() {
        let ep = expand_custom("192.168.1.5:9999");
        assert_eq!(ep.auth_url, "http://192.168.1.5:9999");
        assert_eq!(ep.world_url, "http://192.168.1.5:4003");
        assert_eq!(ep.zenoh_connect, "tcp/192.168.1.5:7447");
    }

    #[test]
    fn expand_bare_remote_host_defaults_to_https_not_cleartext() {
        for input in ["example.com", "203.0.113.7", "8.8.8.8", "frick-eldy.com"] {
            let ep = expand_custom(input);
            assert!(
                ep.auth_url.starts_with("https://")
                    && ep.world_url.starts_with("https://")
                    && ep.assets_url.starts_with("https://"),
                "{input}: scheme-less remote host must default to https, got {ep:?}"
            );
            assert!(
                ep.zenoh_connect.starts_with("tls/"),
                "{input}: scheme-less remote host must default to tls relay, got {ep:?}"
            );
            assert!(
                !endpoint_is_cleartext_remote(&ep),
                "{input}: default expansion must never be cleartext-remote"
            );
        }
        let ep = expand_custom("example.com");
        assert_eq!(ep.auth_url, "https://example.com");
        assert_eq!(ep.zenoh_connect, "tls/example.com:7447");
    }

    #[test]
    fn expand_bare_remote_host_with_port_keeps_port_over_https() {
        let ep = expand_custom("example.com:8443");
        assert_eq!(ep.auth_url, "https://example.com:8443");
        assert_eq!(ep.world_url, "https://example.com:4003");
        assert_eq!(ep.assets_url, "https://example.com:4004");
        assert_eq!(ep.zenoh_connect, "tls/example.com:7447");
    }

    #[test]
    fn expand_bare_local_and_lan_hosts_keep_plain_dev_default() {
        for input in [
            "localhost",
            "LOCALHOST",
            "127.0.0.1",
            "127.5.5.5",
            "10.0.0.8",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.1.10",
            "169.254.10.20",
            "::1",
            "[::1]",
            "fe80::1",
            "fd00::5",
        ] {
            let ep = expand_custom(input);
            assert!(
                ep.auth_url.starts_with("http://"),
                "{input}: loopback/LAN keeps http dev default, got {ep:?}"
            );
            assert!(
                ep.zenoh_connect.starts_with("tcp/"),
                "{input}: loopback/LAN keeps tcp relay default, got {ep:?}"
            );
            assert!(
                !endpoint_is_cleartext_remote(&ep),
                "{input}: loopback/LAN is not cleartext-remote"
            );
        }
    }

    #[test]
    fn expand_bare_ipv6_loopback_is_bracketed() {
        let ep = expand_custom("::1");
        assert_eq!(ep.auth_url, "http://[::1]:4002");
        assert_eq!(ep.zenoh_connect, "tcp/[::1]:7447");
        let ep = expand_custom("[::1]:9999");
        assert_eq!(ep.auth_url, "http://[::1]:9999");
        assert_eq!(ep.world_url, "http://[::1]:4003");
    }

    #[test]
    fn expand_non_rfc1918_neighbours_are_remote() {
        // Just outside 172.16/12, 192.168/16, 10/8 and 169.254/16; public ranges near them.
        for input in [
            "172.15.0.1",
            "172.32.0.1",
            "192.169.0.1",
            "11.0.0.1",
            "169.253.0.1",
            "100.64.0.1",
            "2001:db8::1",
        ] {
            let ep = expand_custom(input);
            assert!(
                ep.auth_url.starts_with("https://"),
                "{input}: must be treated as remote (https), got {ep:?}"
            );
            assert!(ep.zenoh_connect.starts_with("tls/"), "{input}: {ep:?}");
        }
    }

    #[test]
    fn expand_lookalike_hostnames_are_remote() {
        for input in [
            "localhost.evil.example",
            "127.0.0.1.evil.example",
            "127.0.0.1@evil.example",
            "foo.localhost.example",
        ] {
            let ep = expand_custom(input);
            assert!(
                ep.auth_url.starts_with("https://"),
                "{input}: lookalike must not get the plain default, got {ep:?}"
            );
            assert!(!endpoint_is_cleartext_remote(&ep), "{input}: {ep:?}");
        }
    }

    #[test]
    fn host_parsing_tricks_never_classify_as_local() {
        // URL parsers read these as a remote host; the LAN prefix is only userinfo / escape.
        for host in [
            "192.168.1.5%2eevil.example",
            "127.0.0.1%2eevil.example",
            "192.168.1.5:80@evil.example",
            "192.168.1.5:4002@evil.example",
            "127.0.0.1@evil.example",
            "fe80::1%eth0",
            "[192.168.1.5]",
            "[localhost]",
            "[::1]evil.example:4002",
            "[::1]evil.example",
            "192.168.1.5\\@evil.example",
            "",
            " ",
        ] {
            assert!(
                !host_is_loopback_or_lan(&split_authority(host).0),
                "{host:?} must not be local"
            );
        }
    }

    #[test]
    fn parsing_tricks_in_explicit_http_urls_are_flagged_cleartext_remote() {
        for input in [
            "http://192.168.1.5:4002@evil.example",
            "http://192.168.1.5:80@evil.example/",
            "http://127.0.0.1%2eevil.example",
            "http://192.168.1.5\\@evil.example",
            "http://[::1]evil.example:4002",
        ] {
            assert!(
                endpoint_is_cleartext_remote(&expand_custom(input)),
                "{input} must require confirmation"
            );
        }
    }

    #[test]
    fn parsing_tricks_in_bare_input_default_to_https() {
        for input in [
            "192.168.1.5%2eevil.example",
            "192.168.1.5:80@evil.example",
            "127.0.0.1@evil.example:4002",
        ] {
            let ep = expand_custom(input);
            assert!(ep.auth_url.starts_with("https://"), "{input}: got {ep:?}");
            assert!(ep.zenoh_connect.starts_with("tls/"), "{input}: {ep:?}");
            assert!(!endpoint_is_cleartext_remote(&ep), "{input}: {ep:?}");
        }
    }

    #[test]
    fn cleartext_remote_is_allow_list_based_for_service_urls() {
        let base = expand_custom("https://example.com");
        for url in [
            "http:evil.example",
            "http:/evil.example",
            "http:\\\\evil.example",
            "ws://evil.example",
            "ftp://evil.example",
            "evil.example",
            "//evil.example",
        ] {
            let mut ep = base.clone();
            ep.auth_url = url.into();
            assert!(
                endpoint_is_cleartext_remote(&ep),
                "{url} is not recognizably https/local and must be flagged"
            );
        }
        let mut ep = base.clone();
        ep.auth_url = "HTTPS://example.com".into();
        assert!(!endpoint_is_cleartext_remote(&ep));
        ep.auth_url = "https://example.com:8443/x".into();
        assert!(!endpoint_is_cleartext_remote(&ep));
    }

    #[test]
    fn cleartext_remote_is_allow_list_based_for_relay_locators() {
        let base = expand_custom("https://example.com");
        for locator in [
            "ws/relay.example.com:7447",
            "unknown/relay.example.com:7447",
            "relay.example.com:7447",
            "tcp/relay.example.com:7447#iface=eth0",
        ] {
            let mut ep = base.clone();
            ep.zenoh_connect = locator.into();
            assert!(
                endpoint_is_cleartext_remote(&ep),
                "{locator} must be flagged"
            );
        }
        for locator in [
            "tls/relay.example.com:7447",
            "TLS/relay.example.com:7447",
            "quic/relay.example.com:7447",
            "wss/relay.example.com:7447",
            "tcp/127.0.0.1:7447",
            "tcp/[::1]:7447",
            "ws/192.168.1.5:7447",
        ] {
            let mut ep = base.clone();
            ep.zenoh_connect = locator.into();
            assert!(
                !endpoint_is_cleartext_remote(&ep),
                "{locator} must not need confirmation"
            );
        }
    }

    #[test]
    fn expand_bare_remote_host_443_is_same_origin_like_explicit_https() {
        assert_eq!(
            expand_custom("example.com:443"),
            expand_custom("https://example.com:443")
        );
        assert_eq!(
            expand_custom("example.com:443").world_url,
            "https://example.com"
        );
    }

    #[test]
    fn expand_explicit_scheme_is_case_insensitive() {
        assert_eq!(
            expand_custom("HTTPS://Example.com"),
            expand_custom("https://Example.com")
        );
        assert!(expand_custom("HTTP://127.0.0.1")
            .auth_url
            .starts_with("http://"));
    }

    #[test]
    fn cleartext_remote_flags_explicit_http_to_remote_hosts() {
        let ep = expand_custom("http://example.com");
        assert_eq!(ep.auth_url, "http://example.com:4002");
        assert!(endpoint_is_cleartext_remote(&ep));
        assert!(endpoint_is_cleartext_remote(&expand_custom(
            "http://203.0.113.7:4002"
        )));
        assert!(endpoint_is_cleartext_remote(&expand_custom(
            "http://[2001:db8::1]:4002"
        )));
    }

    #[test]
    fn cleartext_remote_allows_explicit_http_to_local_and_lan() {
        for input in [
            "http://127.0.0.1",
            "http://localhost:4002",
            "http://192.168.1.5:4002",
            "http://10.1.2.3",
            "http://[::1]:4002",
        ] {
            assert!(
                !endpoint_is_cleartext_remote(&expand_custom(input)),
                "{input} should not need confirmation"
            );
        }
    }

    #[test]
    fn cleartext_remote_flags_remote_relay_even_with_https_services() {
        let mut ep = expand_custom("https://example.com");
        assert!(!endpoint_is_cleartext_remote(&ep));
        ep.zenoh_connect = "tcp/relay.example.com:7447".into();
        assert!(endpoint_is_cleartext_remote(&ep));
        ep.zenoh_connect = "udp/203.0.113.7:7447".into();
        assert!(endpoint_is_cleartext_remote(&ep));
        ep.zenoh_connect = "tcp/192.168.1.5:7447".into();
        assert!(!endpoint_is_cleartext_remote(&ep));
        ep.zenoh_connect = "tls/relay.example.com:7447".into();
        assert!(!endpoint_is_cleartext_remote(&ep));
    }

    #[test]
    fn cleartext_remote_is_false_for_official_and_default() {
        assert!(!endpoint_is_cleartext_remote(&Endpoints::official()));
        assert!(!endpoint_is_cleartext_remote(&Endpoints::custom_localhost()));
    }

    #[test]
    fn cleartext_remote_flags_mixed_manual_endpoints() {
        // Advanced individual mode: one plain remote service is enough.
        let mut ep = expand_custom("https://example.com");
        ep.assets_url = "http://assets.example.com".into();
        assert!(endpoint_is_cleartext_remote(&ep));
    }

    #[test]
    fn expand_http_auth_url() {
        let ep = expand_custom("http://192.168.1.5:4002");
        assert_eq!(ep.auth_url, "http://192.168.1.5:4002");
        assert_eq!(ep.world_url, "http://192.168.1.5:4003");
        assert_eq!(ep.zenoh_connect, "tcp/192.168.1.5:7447");
    }

    #[test]
    fn expand_https_host_omits_dev_ports() {
        let ep = expand_custom("https://example.com");
        assert_eq!(ep.auth_url, "https://example.com");
        assert_eq!(ep.world_url, "https://example.com");
        assert_eq!(ep.zenoh_connect, "tls/example.com:7447");
    }

    #[test]
    fn expand_https_443_matches_host_only() {
        let a = expand_custom("https://example.com");
        let b = expand_custom("https://example.com:443");
        assert_eq!(a, b);
    }

    #[test]
    fn endpoints_for_custom_expand_when_not_manual() {
        let ep = endpoints_for(
            OperatorKind::Custom,
            "https://example.com",
            false,
            &Endpoints {
                auth_url: "https://ignored".into(),
                world_url: "https://ignored".into(),
                assets_url: "https://ignored".into(),
                zenoh_connect: "tls/ignored:7447".into(),
            },
        );
        assert_eq!(ep, expand_custom("https://example.com"));
    }

    #[test]
    fn endpoints_for_custom_manual_keeps_relay_override() {
        // Same-origin HTTPS expand + distinct relay (x0127 completion #2).
        let mut ep = expand_custom("https://example.com");
        ep.zenoh_connect = "tls/relay.other.example:7447".into();
        let resolved = endpoints_for(OperatorKind::Custom, "https://example.com", true, &ep);
        assert_eq!(resolved.auth_url, "https://example.com");
        assert_eq!(resolved.world_url, "https://example.com");
        assert_eq!(resolved.assets_url, "https://example.com");
        assert_eq!(resolved.zenoh_connect, "tls/relay.other.example:7447");
    }

    #[test]
    fn custom_manual_prefs_round_trip_resolved_endpoints() {
        let _g = PREFS_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let dir = std::env::temp_dir().join(format!("alchemy-x0127-prefs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let prev_appdata = std::env::var_os("APPDATA");
        let prev_home = std::env::var_os("HOME");
        std::env::set_var("APPDATA", &dir);
        std::env::set_var("HOME", &dir);

        let mut ep = expand_custom("https://hub.example.com");
        ep.zenoh_connect = "tls/relay.hub.example.com:7447".into();
        let mut prefs = OnboardingPrefs {
            operator_chosen: true,
            operator: OperatorKind::Custom,
            custom_host: "https://hub.example.com".into(),
            custom_endpoints_manual: true,
            ..OnboardingPrefs::default()
        };
        prefs.apply_endpoints(&ep);
        save(&prefs);

        let loaded = load();
        assert!(loaded.custom_endpoints_manual);
        assert_eq!(loaded.custom_host, "https://hub.example.com");
        assert_eq!(loaded.resolved_endpoints(), ep);
        assert_eq!(
            endpoints_for(
                loaded.operator,
                &loaded.custom_host,
                loaded.custom_endpoints_manual,
                &loaded.endpoints(),
            ),
            ep
        );

        match prev_appdata {
            Some(v) => std::env::set_var("APPDATA", v),
            None => std::env::remove_var("APPDATA"),
        }
        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn boot_endpoints_honors_zenoh_env_alone() {
        let prev = std::env::var("ZENOH_CONNECT").ok();
        std::env::set_var("ZENOH_CONNECT", "tls/relay.example:7447");
        let ep = boot_endpoints(&OnboardingPrefs::default());
        assert_eq!(ep.zenoh_connect, "tls/relay.example:7447");
        assert_eq!(ep.auth_url, "http://127.0.0.1:4002");
        match prev {
            Some(v) => std::env::set_var("ZENOH_CONNECT", v),
            None => std::env::remove_var("ZENOH_CONNECT"),
        }
    }

    #[test]
    fn session_age_gate() {
        let mut p = OnboardingPrefs::default();
        assert!(!p.session_still_valid(1_000_000));
        p.last_login_at = Some(1_000_000);
        assert!(p.session_still_valid(1_000_000 + SESSION_MAX_AGE_SECS));
        assert!(!p.session_still_valid(1_000_000 + SESSION_MAX_AGE_SECS + 1));
    }

    #[test]
    fn official_constants() {
        let ep = Endpoints::official();
        assert!(ep.auth_url.contains("frick-eldy.com"));
        assert!(ep.zenoh_connect.starts_with("tls/"));
    }

    #[test]
    fn save_json_omits_refresh_token_field() {
        let vault = refresh_vault::MemoryRefreshVault::new();
        let mut prefs = OnboardingPrefs::default();
        assert!(persist_refresh_secret(
            &mut prefs,
            "alice",
            "rt-secret",
            &vault
        ));
        let raw = serde_json::to_string_pretty(&prefs).unwrap();
        assert!(
            !raw.contains("refresh_token"),
            "prefs must not serialize refresh_token: {raw}"
        );
        assert!(raw.contains("refresh_vault_key"));
        assert!(!raw.contains("rt-secret"));
        assert_eq!(
            load_refresh_secret(&prefs, &vault).as_deref(),
            Some("rt-secret")
        );
    }

    #[test]
    fn migrate_legacy_plaintext_into_vault() {
        let vault = refresh_vault::MemoryRefreshVault::new();
        let mut prefs = OnboardingPrefs {
            username: Some("bob".into()),
            refresh_token: Some("legacy-rt".into()),
            last_login_at: Some(1),
            ..OnboardingPrefs::default()
        };
        assert!(migrate_legacy_refresh(&mut prefs, &vault));
        assert!(prefs.refresh_token.is_none());
        assert_eq!(prefs.refresh_vault_key.as_deref(), Some("user:bob"));
        assert_eq!(
            load_refresh_secret(&prefs, &vault).as_deref(),
            Some("legacy-rt")
        );
        let raw = serde_json::to_string(&prefs).unwrap();
        assert!(!raw.contains("legacy-rt"));
        assert!(!raw.contains("\"refresh_token\""));
    }

    #[test]
    fn vault_failure_is_session_only_no_plaintext() {
        let vault = refresh_vault::UnavailableRefreshVault;
        let mut prefs = OnboardingPrefs::default();
        assert!(!persist_refresh_secret(
            &mut prefs,
            "carol",
            "rt-secret",
            &vault
        ));
        assert!(prefs.refresh_vault_key.is_none());
        assert!(prefs.refresh_token.is_none());
        assert!(prefs.last_login_at.is_none());
        assert_eq!(prefs.username.as_deref(), Some("carol"));
        let raw = serde_json::to_string(&prefs).unwrap();
        assert!(!raw.contains("rt-secret"));
    }

    #[test]
    fn migrate_vault_failure_strips_plaintext() {
        let vault = refresh_vault::UnavailableRefreshVault;
        let mut prefs = OnboardingPrefs {
            username: Some("dave".into()),
            refresh_token: Some("plain-rt".into()),
            last_login_at: Some(42),
            ..OnboardingPrefs::default()
        };
        assert!(migrate_legacy_refresh(&mut prefs, &vault));
        assert!(prefs.refresh_token.is_none());
        assert!(prefs.refresh_vault_key.is_none());
        assert!(prefs.last_login_at.is_none());
    }

    #[test]
    fn clear_session_deletes_vault_entry() {
        let vault = refresh_vault::MemoryRefreshVault::new();
        let mut prefs = OnboardingPrefs::default();
        assert!(persist_refresh_secret(
            &mut prefs,
            "erin",
            "rt-secret",
            &vault
        ));
        prefs.clear_session_with_vault(&vault);
        assert!(prefs.refresh_vault_key.is_none());
        assert_eq!(vault.load("user:erin").unwrap(), None);
    }

    #[test]
    fn persist_deletes_prior_user_vault_entry() {
        let vault = refresh_vault::MemoryRefreshVault::new();
        let mut prefs = OnboardingPrefs::default();
        assert!(persist_refresh_secret(
            &mut prefs, "olduser", "rt-old", &vault
        ));
        assert!(persist_refresh_secret(
            &mut prefs, "newuser", "rt-new", &vault
        ));
        assert_eq!(vault.load("user:olduser").unwrap(), None);
        assert_eq!(
            vault.load("user:newuser").unwrap().as_deref(),
            Some("rt-new")
        );
        assert_eq!(prefs.refresh_vault_key.as_deref(), Some("user:newuser"));
    }

    #[test]
    fn load_with_vault_key_does_not_fall_back_to_legacy() {
        let vault = refresh_vault::MemoryRefreshVault::new();
        let prefs = OnboardingPrefs {
            refresh_vault_key: Some("user:ghost".into()),
            refresh_token: Some("legacy-should-not-use".into()),
            ..OnboardingPrefs::default()
        };
        assert!(load_refresh_secret(&prefs, &vault).is_none());
    }

    #[test]
    fn clear_without_remember_me_does_not_bump_epoch() {
        let _env = PREFS_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _epoch = RememberClearEpochGuard::install_isolated();
        let before = load_remember_clear_epoch();
        let mut prefs = OnboardingPrefs::default();
        assert!(prefs.clear_session_fields().is_none());
        assert_eq!(load_remember_clear_epoch(), before);
        assert!(clear_remember_me_fields(&mut prefs).is_none());
        assert_eq!(load_remember_clear_epoch(), before);

        prefs.refresh_vault_key = Some("user:x".into());
        assert_eq!(prefs.clear_session_fields().as_deref(), Some("user:x"));
        assert_eq!(load_remember_clear_epoch(), before + 1);
    }

    #[test]
    fn persist_remember_me_deletes_orphan_when_clear_races_store() {
        let _env = PREFS_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _epoch = RememberClearEpochGuard::install_isolated();
        struct ClearOnStoreVault {
            inner: refresh_vault::MemoryRefreshVault,
        }
        impl refresh_vault::RefreshVault for ClearOnStoreVault {
            fn store(&self, key_id: &str, secret: &str) -> Result<(), refresh_vault::VaultError> {
                self.inner.store(key_id, secret)?;
                let _ = clear_session_rmw();
                Ok(())
            }
            fn load(&self, key_id: &str) -> Result<Option<String>, refresh_vault::VaultError> {
                self.inner.load(key_id)
            }
            fn delete(&self, key_id: &str) -> Result<(), refresh_vault::VaultError> {
                self.inner.delete(key_id)
            }
        }

        let vault = ClearOnStoreVault {
            inner: refresh_vault::MemoryRefreshVault::new(),
        };
        let dir = std::env::temp_dir().join(format!(
            "alchemy-prefs-persist-race-{}-kara",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let prev_appdata = std::env::var("APPDATA").ok();
        let prev_home = std::env::var("HOME").ok();
        std::env::set_var("APPDATA", &dir);
        std::env::remove_var("HOME");
        // Seed an existing key so mid-store clear bumps the isolated epoch.
        let mut seeded = OnboardingPrefs::default();
        seeded.refresh_vault_key = Some("user:kara".into());
        seeded.last_login_at = Some(1);
        save(&seeded);

        assert!(!persist_remember_me("kara", "rt-new", &vault, |_| {}));
        assert!(load().refresh_vault_key.is_none());
        assert_eq!(vault.inner.load("user:kara").unwrap(), None);

        match prev_appdata {
            Some(v) => std::env::set_var("APPDATA", v),
            None => std::env::remove_var("APPDATA"),
        }
        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unrelated_prefs_rmw_does_not_resurrect_cleared_remember_me() {
        let _env = PREFS_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _epoch = RememberClearEpochGuard::install_isolated();
        let vault = refresh_vault::MemoryRefreshVault::new();
        let mut prefs = OnboardingPrefs::default();
        assert!(persist_refresh_secret(
            &mut prefs,
            "judy",
            "rt-secret",
            &vault
        ));
        let dir = std::env::temp_dir().join(format!(
            "alchemy-prefs-unrelated-{}-judy",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let prev_appdata = std::env::var("APPDATA").ok();
        let prev_home = std::env::var("HOME").ok();
        std::env::set_var("APPDATA", &dir);
        std::env::remove_var("HOME");
        save(&prefs);

        let key = clear_session_rmw();
        delete_refresh_vault_key(key, &vault);
        assert!(load().refresh_vault_key.is_none());

        // Simulate ServerOperatorChanged / ApplyOperatorEndpoints RMW.
        update_prefs(|p| {
            p.server_operator = true;
        });
        let after = load();
        assert!(
            after.refresh_vault_key.is_none(),
            "unrelated prefs save must not resurrect remember-me"
        );
        assert!(after.server_operator);
        assert_eq!(vault.load("user:judy").unwrap(), None);

        match prev_appdata {
            Some(v) => std::env::set_var("APPDATA", v),
            None => std::env::remove_var("APPDATA"),
        }
        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scrub_missing_refresh_secret_clears_key_and_vault() {
        let vault = refresh_vault::MemoryRefreshVault::new();
        let mut prefs = OnboardingPrefs::default();
        assert!(persist_refresh_secret(
            &mut prefs,
            "ivan",
            "rt-secret",
            &vault
        ));
        // Simulate boot: key present, vault empty.
        vault.delete("user:ivan").unwrap();
        assert!(load_refresh_secret(&prefs, &vault).is_none());
        scrub_missing_refresh_secret(&mut prefs, &vault);
        assert!(prefs.refresh_vault_key.is_none());
        assert!(prefs.last_login_at.is_none());
        assert!(!prefs.has_remembered_refresh());
        assert_eq!(vault.load("user:ivan").unwrap(), None);
    }

    #[test]
    fn sync_rotated_refresh_updates_vault_and_last_login() {
        let _env = PREFS_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _epoch = RememberClearEpochGuard::install_isolated();
        let vault = refresh_vault::MemoryRefreshVault::new();
        let mut prefs = OnboardingPrefs::default();
        assert!(persist_refresh_secret(
            &mut prefs, "frank", "rt-old", &vault
        ));
        // Isolate prefs path so sync_rotated_refresh load/save does not touch real disk.
        let dir =
            std::env::temp_dir().join(format!("alchemy-prefs-test-{}-frank", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let prev_appdata = std::env::var("APPDATA").ok();
        let prev_home = std::env::var("HOME").ok();
        std::env::set_var("APPDATA", &dir);
        std::env::remove_var("HOME");
        save(&prefs);

        sync_rotated_refresh("rt-new", &vault);

        let after = load();
        assert_eq!(
            load_refresh_secret(&after, &vault).as_deref(),
            Some("rt-new")
        );
        assert!(after.last_login_at.is_some());
        assert_eq!(after.refresh_vault_key.as_deref(), Some("user:frank"));

        match prev_appdata {
            Some(v) => std::env::set_var("APPDATA", v),
            None => std::env::remove_var("APPDATA"),
        }
        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_rotated_refresh_failure_drops_remember_me() {
        let _env = PREFS_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _epoch = RememberClearEpochGuard::install_isolated();
        // Seed prefs on a temp path, then rotate against an unavailable vault.
        let mem = refresh_vault::MemoryRefreshVault::new();
        let mut prefs = OnboardingPrefs::default();
        assert!(persist_refresh_secret(&mut prefs, "gina", "rt-old", &mem));
        let dir =
            std::env::temp_dir().join(format!("alchemy-prefs-drop-{}-gina", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let prev_appdata = std::env::var("APPDATA").ok();
        let prev_home = std::env::var("HOME").ok();
        std::env::set_var("APPDATA", &dir);
        std::env::remove_var("HOME");
        save(&prefs);

        sync_rotated_refresh("rt-new", &refresh_vault::UnavailableRefreshVault);

        let after = load();
        assert!(after.refresh_vault_key.is_none());
        assert!(after.last_login_at.is_none());
        assert_eq!(after.username.as_deref(), Some("gina"));
        // Memory still had the old secret; unavailable path deletes via UnavailableRefreshVault
        // (no-op delete err ignored). Ensure prefs no longer points at it.
        assert!(!after.has_remembered_refresh());

        match prev_appdata {
            Some(v) => std::env::set_var("APPDATA", v),
            None => std::env::remove_var("APPDATA"),
        }
        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// Clears prefs during `store` to emulate logout racing soft-refresh.
    struct ClearPrefsOnStoreVault {
        inner: refresh_vault::MemoryRefreshVault,
    }

    impl refresh_vault::RefreshVault for ClearPrefsOnStoreVault {
        fn store(&self, key_id: &str, secret: &str) -> Result<(), refresh_vault::VaultError> {
            self.inner.store(key_id, secret)?;
            let mut prefs = load();
            prefs.clear_session_fields();
            prefs.username = Some("helen".into());
            save(&prefs);
            Ok(())
        }

        fn load(&self, key_id: &str) -> Result<Option<String>, refresh_vault::VaultError> {
            self.inner.load(key_id)
        }

        fn delete(&self, key_id: &str) -> Result<(), refresh_vault::VaultError> {
            self.inner.delete(key_id)
        }
    }

    #[test]
    fn sync_rotated_refresh_does_not_resurrect_cleared_remember_me() {
        let _env = PREFS_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _epoch = RememberClearEpochGuard::install_isolated();
        let vault = ClearPrefsOnStoreVault {
            inner: refresh_vault::MemoryRefreshVault::new(),
        };
        let dir =
            std::env::temp_dir().join(format!("alchemy-prefs-race-{}-helen", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let prev_appdata = std::env::var("APPDATA").ok();
        let prev_home = std::env::var("HOME").ok();
        std::env::set_var("APPDATA", &dir);
        std::env::remove_var("HOME");

        let mut prefs = OnboardingPrefs::default();
        assert!(persist_refresh_secret(
            &mut prefs,
            "helen",
            "rt-old",
            &vault.inner
        ));
        save(&prefs);

        sync_rotated_refresh("rt-new", &vault);

        let after = load();
        assert!(
            after.refresh_vault_key.is_none(),
            "cleared remember-me must not be resurrected"
        );
        assert_eq!(
            vault.inner.load("user:helen").unwrap(),
            None,
            "orphaned vault entry from raced store must be deleted"
        );

        match prev_appdata {
            Some(v) => std::env::set_var("APPDATA", v),
            None => std::env::remove_var("APPDATA"),
        }
        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recent_profile_upsert_by_auth_url_and_sort() {
        let mut prefs = OnboardingPrefs::default();
        let a = expand_custom("https://alpha.example");
        let mut b = expand_custom("https://beta.example");
        b.zenoh_connect = "tls/relay.beta.example:7447".into();
        prefs.upsert_recent_profile("alpha".into(), &a);
        prefs.upsert_recent_profile("beta".into(), &b);
        // now_unix_secs is second-granular; pin ordering for the assertion.
        for p in &mut prefs.profiles {
            p.last_used = if p.display_name == "beta" { 200 } else { 100 };
        }
        let recent = prefs.recent_profiles();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].display_name, "beta");
        assert_eq!(recent[0].zenoh_connect, "tls/relay.beta.example:7447");
        assert_eq!(recent[1].display_name, "alpha");

        // Same Auth URL upserts in place (refreshed endpoints + display name).
        let mut a2 = a.clone();
        a2.zenoh_connect = "tls/relay.alpha.example:7447".into();
        prefs.upsert_recent_profile("alpha-renamed".into(), &a2);
        let alpha = prefs
            .profiles
            .iter()
            .find(|p| p.auth_url == "https://alpha.example")
            .expect("alpha profile");
        assert_eq!(alpha.display_name, "alpha-renamed");
        assert_eq!(alpha.zenoh_connect, "tls/relay.alpha.example:7447");
        // Reconnect-style upsert (name == auth URL) must keep the human label.
        prefs.upsert_recent_profile("https://alpha.example".into(), &a2);
        let alpha = prefs
            .profiles
            .iter()
            .find(|p| p.auth_url == "https://alpha.example")
            .expect("alpha profile");
        assert_eq!(alpha.display_name, "alpha-renamed");
        assert_eq!(prefs.profiles.len(), 2);
    }

    #[test]
    fn recent_profile_skips_frick_public_and_omits_refresh_fields() {
        let mut prefs = OnboardingPrefs::default();
        prefs.upsert_recent_profile("should-skip".into(), &Endpoints::official());
        assert!(prefs.profiles.is_empty());
        assert!(prefs.recent_profiles().is_empty());

        let ep = expand_custom("https://hub.example");
        prefs.upsert_recent_profile("hub".into(), &ep);
        prefs.refresh_vault_key = Some("user:test".into());
        prefs.refresh_token = Some("rt-secret".into());
        let raw = serde_json::to_string_pretty(&prefs).unwrap();
        assert!(raw.contains("\"profiles\""));
        assert!(raw.contains("https://hub.example"));
        assert!(!raw.contains("rt-secret"));
        assert!(
            !raw.contains("\"refresh_token\""),
            "profiles path must not resurrect refresh_token serialize: {raw}"
        );
        let profile_json = serde_json::to_value(&prefs.profiles[0]).unwrap();
        assert!(profile_json.get("refresh_token").is_none());
        assert!(profile_json.get("refresh_vault_key").is_none());
    }

    #[test]
    fn recent_profile_remove_and_prefs_round_trip() {
        let _g = PREFS_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let dir = std::env::temp_dir().join(format!("alchemy-x0128-prefs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let prev_appdata = std::env::var_os("APPDATA");
        let prev_home = std::env::var_os("HOME");
        std::env::set_var("APPDATA", &dir);
        std::env::set_var("HOME", &dir);

        let mut prefs = OnboardingPrefs::default();
        let ep = expand_custom("https://keep.example");
        prefs.upsert_recent_profile("keep".into(), &ep);
        let id = prefs.profiles[0].id.clone();
        prefs.upsert_recent_profile("drop".into(), &expand_custom("https://drop.example"));
        assert!(prefs.remove_profile_by_id(&profile_id_for_auth_url("https://drop.example")));
        assert!(!prefs.remove_profile_by_id("missing"));
        save(&prefs);

        let loaded = load();
        let recent = loaded.recent_profiles();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].id, id);
        assert_eq!(recent[0].display_name, "keep");
        assert_eq!(recent[0].endpoints(), ep);

        match prev_appdata {
            Some(v) => std::env::set_var("APPDATA", v),
            None => std::env::remove_var("APPDATA"),
        }
        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn show_desktop_hud_help_defaults_true_for_legacy_json() {
        let legacy = r#"{
            "operator_chosen": true,
            "operator": "official",
            "custom_host": "127.0.0.1",
            "auth_url": "https://auth.frick-eldy.com",
            "world_url": "https://world.frick-eldy.com",
            "assets_url": "https://assets.frick-eldy.com",
            "zenoh_connect": "tls/relay.frick-eldy.com:7447"
        }"#;
        let parsed: OnboardingPrefs = serde_json::from_str(legacy).expect("legacy prefs");
        assert!(parsed.show_desktop_hud_help);

        let disabled = OnboardingPrefs {
            show_desktop_hud_help: false,
            ..OnboardingPrefs::default()
        };
        let encoded = serde_json::to_string(&disabled).expect("encode prefs");
        let round_trip: OnboardingPrefs = serde_json::from_str(&encoded).expect("decode prefs");
        assert!(!round_trip.show_desktop_hud_help);
    }
}
