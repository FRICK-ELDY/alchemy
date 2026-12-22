use crate::api::refresh_vault::{self, RefreshVault};
use std::fs;
use std::sync::Mutex;

use super::endpoints::split_authority;
use super::vault_sync::load_remember_clear_epoch;
use super::vault_sync::remember_clear_epoch_test_support::RememberClearEpochGuard;

/// In-memory vault helper for unit tests only (no epoch / disk RMW).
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
            prefs.remembered_auth_url = Some(refresh_vault::normalize_auth_url(&prefs.auth_url));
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
use super::*;

/// Serializes tests that rewrite `APPDATA` / `HOME` for prefs_path isolation.
static PREFS_ENV_LOCK: Mutex<()> = Mutex::new(());

/// Cross-module prefs path isolation for unit tests that rewrite `APPDATA` / `HOME`.
pub(crate) fn prefs_env_lock_for_tests() -> std::sync::MutexGuard<'static, ()> {
    PREFS_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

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
    let _env = prefs_env_lock_for_tests();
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
    let seeded = OnboardingPrefs {
        refresh_vault_key: Some("user:kara".into()),
        last_login_at: Some(1),
        ..Default::default()
    };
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
    let dir = std::env::temp_dir().join(format!("alchemy-prefs-test-{}-frank", std::process::id()));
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
    let dir = std::env::temp_dir().join(format!("alchemy-prefs-drop-{}-gina", std::process::id()));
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
    let dir = std::env::temp_dir().join(format!("alchemy-prefs-race-{}-helen", std::process::id()));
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

#[test]
fn s965_legacy_prefs_deserialize_as_unconfirmed_and_never_auto_migrate_or_auto_restore() {
    let legacy = r#"{
        "operator_chosen": true,
        "operator": "custom",
        "custom_host": "lab-a.example",
        "auth_url": "https://lab-a.example",
        "world_url": "https://lab-a.example",
        "assets_url": "https://lab-a.example",
        "zenoh_connect": "tls/lab-a.example:7447",
        "refresh_vault_key": "user:alice",
        "username": "alice",
        "last_login_at": 1700000000,
        "profiles": [
            {
                "id": "auth:https://lab-a.example",
                "display_name": "FRICK Lab A",
                "auth_url": "https://lab-a.example",
                "world_url": "https://lab-a.example",
                "assets_url": "https://lab-a.example",
                "zenoh_connect": "tls/lab-a.example:7447",
                "last_used": 100
            },
            {
                "id": "auth:https://lab-b.example",
                "display_name": "FRICK Lab A",
                "auth_url": "https://lab-b.example",
                "world_url": "https://lab-b.example",
                "assets_url": "https://lab-b.example",
                "zenoh_connect": "tls/lab-b.example:7447",
                "last_used": 90
            }
        ]
    }"#;
    let Ok(mut prefs) = serde_json::from_str::<OnboardingPrefs>(legacy) else {
        panic!("legacy prefs JSON must deserialize safely");
    };
    assert!(prefs.confirmed_operator_id.is_none());
    assert!(prefs.profiles.iter().all(|p| !p.is_operator_confirmed()));
    // Legacy prefs without `remembered_auth_url` must not auto-restore on boot.
    assert!(!prefs.can_auto_restore_for("https://lab-a.example", 1_700_000_010));

    // Confirming lab-a must never auto-migrate or merge lab-b even when display_name matches.
    let check = prefs.reconcile_observed_operator(
        "https://lab-a.example",
        "11111111-1111-4111-8111-111111111111",
        "a.example",
    );
    assert_eq!(check, OperatorBindingCheck::BoundFirstTime);
    assert_eq!(
        prefs.expected_operator_id_for_auth_url("https://lab-a.example"),
        Some("11111111-1111-4111-8111-111111111111")
    );
    assert_eq!(
        prefs.expected_operator_id_for_auth_url("https://lab-b.example"),
        None,
        "legacy unconfirmed profile with identical display_name must stay unconfirmed"
    );
}

#[test]
fn s965_remember_me_restart_binds_auth_url_and_operator_id_and_halts_on_mismatch() {
    struct TempPrefsEnv {
        dir: std::path::PathBuf,
        prev: Option<std::ffi::OsString>,
    }
    impl Drop for TempPrefsEnv {
        fn drop(&mut self) {
            match self.prev.take() {
                Some(v) => std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", v),
                None => std::env::remove_var("ALCHEMY_CLIENT_PREFS_DIR"),
            }
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    let _env = prefs_env_lock_for_tests();
    let _epoch = RememberClearEpochGuard::install_isolated();
    let dir = std::env::temp_dir().join(format!("alchemy_s965_prefs_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    if let Err(err) = fs::create_dir_all(&dir) {
        panic!("create temp dir: {err}");
    }
    let _guard = TempPrefsEnv {
        prev: std::env::var_os("ALCHEMY_CLIENT_PREFS_DIR"),
        dir: dir.clone(),
    };
    std::env::set_var("ALCHEMY_CLIENT_PREFS_DIR", &dir);

    let vault = refresh_vault::MemoryRefreshVault::new();
    let ep_a = expand_custom("https://a.example");
    let ep_b = expand_custom("https://b.example");

    // 1. Login to A with Remember Me, then confirm op-A via /me.
    assert!(persist_remember_me_for_binding(
        &ep_a.auth_url,
        None,
        "alice",
        "rt-a-1",
        &vault,
        |p| {
            p.operator_chosen = true;
            p.operator = OperatorKind::Custom;
            p.apply_endpoints(&ep_a);
            p.upsert_recent_profile("Lab A".into(), &ep_a);
        },
    ));
    let check_a =
        update_prefs(|p| p.reconcile_observed_operator(&ep_a.auth_url, "op-a", "a.example"));
    assert_eq!(check_a, OperatorBindingCheck::BoundFirstTime);
    let now = now_unix_secs();
    // Half-bound state (remembered_operator_id == None while expected == Some("op-a")) must NOT auto-restore.
    assert!(!load().can_auto_restore_for(&ep_a.auth_url, now));
    assert!(rebind_remember_me_operator(
        &ep_a.auth_url,
        "op-a",
        "alice",
        &vault
    ));

    // Restart check: Remember Me is allowed for A (case-insensitive host), forbidden for B.
    let loaded = load();
    assert!(loaded.can_auto_restore_for("HTTPS://A.EXAMPLE/", now));
    assert!(!loaded.can_auto_restore_for(&ep_b.auth_url, now));
    assert_eq!(
        load_refresh_secret(&loaded, &vault).as_deref(),
        Some("rt-a-1")
    );

    // Legacy prefs lacking `remembered_auth_url` must be rejected by rotated refresh sync.
    update_prefs(|p| p.remembered_auth_url = None);
    sync_rotated_refresh_for_auth_url(&ep_a.auth_url, "rt-should-not-overwrite", &vault);
    assert_eq!(
        load_refresh_secret(&load(), &vault).as_deref(),
        Some("rt-a-1")
    );
    update_prefs(|p| p.remembered_auth_url = Some(ep_a.auth_url.clone()));

    // 2. Same URL A now returns op-X in /me → mismatch + auto-resend halted.
    let mismatch =
        update_prefs(|p| p.reconcile_observed_operator(&ep_a.auth_url, "op-x", "x.example"));
    assert_eq!(
        mismatch,
        OperatorBindingCheck::Mismatch {
            expected_operator_id: "op-a".into(),
            observed_operator_id: "op-x".into(),
        }
    );
    halt_auto_resend_on_mismatch(&ep_a.auth_url, "op-a", "op-x", Some("x.example"), &vault);

    let after_halt = load();
    assert!(after_halt.is_auto_resend_blocked_for("HTTPS://A.EXAMPLE/"));
    assert!(!after_halt.can_auto_restore_for(&ep_a.auth_url, now));
    assert!(load_refresh_secret(&after_halt, &vault).is_none());
    // Saved expected operator_id is preserved (never silently overwritten as a rename).
    assert_eq!(
        after_halt.expected_operator_id_for_auth_url(&ep_a.auth_url),
        Some("op-a")
    );
    // Even if original op-a reappears before explicit reset, halt stays active AND preserves
    // the original unexpected observed_operator_id ("op-x") without overwriting it with "op-a".
    let still_halted =
        update_prefs(|p| p.reconcile_observed_operator(&ep_a.auth_url, "op-a", "a.example"));
    assert_eq!(
        still_halted,
        OperatorBindingCheck::Mismatch {
            expected_operator_id: "op-a".into(),
            observed_operator_id: "op-x".into(),
        }
    );
    // Multi-URL independence: halting URL B must not clobber URL A's mismatch or binding.
    assert_eq!(
        update_prefs(|p| p.reconcile_observed_operator(&ep_b.auth_url, "op-b", "b.example")),
        OperatorBindingCheck::BoundFirstTime
    );
    assert!(matches!(
        update_prefs(|p| p.reconcile_observed_operator(&ep_b.auth_url, "op-y", "y.example")),
        OperatorBindingCheck::Mismatch { .. }
    ));
    assert!(load().is_auto_resend_blocked_for(&ep_a.auth_url));
    assert!(load().is_auto_resend_blocked_for(&ep_b.auth_url));
    // Half-bound `(Some(rem_op), None)` must also be refused by `can_auto_restore_for`.
    let half_bound = OnboardingPrefs {
        operator_chosen: true,
        refresh_vault_key: Some("v2:dummy".into()),
        last_login_at: Some(now),
        remembered_auth_url: Some("https://c.example".into()),
        remembered_operator_id: Some("op-c".into()),
        ..Default::default()
    };
    assert!(!half_bound.can_auto_restore_for("https://c.example", now));
    // Subsequent Remember Me persist and rotated refresh are refused while halted.
    assert!(!persist_remember_me_for_binding(
        &ep_a.auth_url,
        Some("op-x"),
        "alice",
        "rt-x-should-not-store",
        &vault,
        |_| {},
    ));
    sync_rotated_refresh_for_auth_url(&ep_a.auth_url, "rt-x-rotated", &vault);
    assert!(load_refresh_secret(&load(), &vault).is_none());

    // 3. Explicit user reset clears halt + old binding so the endpoint can be re-confirmed.
    update_prefs(|p| p.reset_operator_binding(&ep_a.auth_url));
    let after_reset = load();
    assert!(!after_reset.is_auto_resend_blocked_for(&ep_a.auth_url));
    assert_eq!(
        after_reset.expected_operator_id_for_auth_url(&ep_a.auth_url),
        None
    );
}
