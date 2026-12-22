//! Official/Custom endpoint expansion, loopback/LAN vs remote cleartext classification, and connection profiles.

use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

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

/// Max Recent rows shown on Step1 (WidgetId slot count). Layout also clips to
/// remaining body height above the Federation footer (no Step1 scroll yet).
pub const RECENT_PROFILE_UI_SLOTS: usize = 4;
/// Soft cap on persisted `profiles[]` (oldest `last_used` pruned on upsert).
pub const RECENT_PROFILE_STORE_CAP: usize = 32;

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

/// Persisted Step1 Recent row (x0128 / s-965). Identity is primarily Auth URL,
/// bound to a confirmed `operator_id` once observed via `GET /api/v1/auth/me`.
///
/// Guarantees: display name + four endpoints + optional confirmed operator metadata only.
/// Legacy JSON without `confirmed_operator_id` deserializes cleanly as unconfirmed (`None`)
/// and is never auto-migrated or merged by display name or email.
/// Never carries refresh / vault secrets (those stay on [`super::OnboardingPrefs`] / OS vault).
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
    /// Confirmed `operator_id` from `GET /api/v1/auth/me` (s-965). `None` = unconfirmed.
    #[serde(default)]
    pub confirmed_operator_id: Option<String>,
    /// Confirmed `handle_domain` (ASCII lowercase) from `GET /api/v1/auth/me` (s-965).
    #[serde(default)]
    pub confirmed_handle_domain: Option<String>,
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
        crate::api::refresh_vault::normalize_auth_url(&self.auth_url) == OFFICIAL_AUTH_URL
    }

    /// True when this profile has a non-empty confirmed `operator_id` (s-965).
    pub fn is_operator_confirmed(&self) -> bool {
        self.confirmed_operator_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    }

    /// Bind confirmed operator metadata after a matching `GET /api/v1/auth/me` response.
    pub fn bind_confirmed_operator(&mut self, operator_id: &str, handle_domain: &str) {
        let op_id = operator_id.trim();
        if op_id.is_empty() {
            return;
        }
        self.confirmed_operator_id = Some(op_id.to_string());
        let domain = handle_domain.trim().to_ascii_lowercase();
        self.confirmed_handle_domain = (!domain.is_empty()).then_some(domain);
    }

    /// Clear confirmed operator metadata (explicit user reset after mismatch).
    pub fn clear_confirmed_operator(&mut self) {
        self.confirmed_operator_id = None;
        self.confirmed_handle_domain = None;
    }
}

/// Stable profile id from Auth URL (primary key for Recent upsert).
pub fn profile_id_for_auth_url(auth_url: &str) -> String {
    format!(
        "auth:{}",
        crate::api::refresh_vault::normalize_auth_url(auth_url)
    )
}

/// Human label for a Custom connection (host / Auth URL). Official → FRICK public name.
pub fn display_name_for_connection(custom_host: &str, ep: &Endpoints) -> String {
    if crate::api::refresh_vault::normalize_auth_url(&ep.auth_url) == OFFICIAL_AUTH_URL {
        return FRICK_PUBLIC_DISPLAY_NAME.to_string();
    }
    let host = custom_host.trim();
    if !host.is_empty() {
        return host.to_string();
    }
    ep.auth_url.trim().to_string()
}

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
pub(super) fn split_authority(authority: &str) -> (String, Option<&str>) {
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
