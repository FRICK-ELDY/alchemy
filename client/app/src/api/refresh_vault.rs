//! Refresh-token OS vault (x00cf / P1-6).
//!
//! Guarantees: set/get/delete in the default or explicitly named profile's
//! OS credential service; failures are explicit `Result`s for session-only fallback.
//! Non-guarantees: vault strength / sync / cross-process isolation; in-process memory
//! secrecy after load; availability on headless CI without a Secret Service.

#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::sync::Mutex;

pub const SERVICE: &str = "alchemy.refresh";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    Unavailable(String),
    Io(String),
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(msg) => write!(f, "refresh vault unavailable: {msg}"),
            Self::Io(msg) => write!(f, "refresh vault io: {msg}"),
        }
    }
}

impl std::error::Error for VaultError {}

/// Backend for remember-me refresh secrets (OS or in-memory for tests).
pub trait RefreshVault: Send + Sync {
    fn store(&self, key_id: &str, secret: &str) -> Result<(), VaultError>;
    fn load(&self, key_id: &str) -> Result<Option<String>, VaultError>;
    fn delete(&self, key_id: &str) -> Result<(), VaultError>;
}

/// Production backend: Windows Credential Manager / macOS Keychain / Secret Service.
pub struct OsRefreshVault;

fn os_entry(key_id: &str) -> Result<keyring::Entry, VaultError> {
    let profile = std::env::var("ALCHEMY_REFRESH_VAULT_PROFILE");
    let service = match &profile {
        Ok(name) => Some(profile_service(name)?),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => return Err(invalid_profile()),
    };
    keyring::Entry::new(service.as_deref().unwrap_or(SERVICE), key_id).map_err(map_keyring_err)
}

fn profile_service(name: &str) -> Result<String, VaultError> {
    if name.is_empty()
        || name.len() > 48
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(invalid_profile());
    }
    Ok(format!("{SERVICE}.{name}"))
}

fn invalid_profile() -> VaultError {
    VaultError::Unavailable("invalid ALCHEMY_REFRESH_VAULT_PROFILE".into())
}

impl RefreshVault for OsRefreshVault {
    fn store(&self, key_id: &str, secret: &str) -> Result<(), VaultError> {
        os_entry(key_id)?
            .set_password(secret)
            .map_err(map_keyring_err)
    }

    fn load(&self, key_id: &str) -> Result<Option<String>, VaultError> {
        match os_entry(key_id)?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(map_keyring_err(err)),
        }
    }

    fn delete(&self, key_id: &str) -> Result<(), VaultError> {
        match os_entry(key_id)?.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(map_keyring_err(err)),
        }
    }
}

fn map_keyring_err(err: keyring::Error) -> VaultError {
    match err {
        keyring::Error::NoDefaultStore => {
            VaultError::Unavailable("no default credential store".into())
        }
        other => VaultError::Io(other.to_string()),
    }
}

/// Normalize an `auth_url` for operator/vault binding keys: trim whitespace, strip trailing `/`,
/// and lowercase the scheme and authority (`host[:port]`) while preserving path case.
pub fn normalize_auth_url(auth_url: &str) -> String {
    let trimmed = auth_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(auth_end);
        format!(
            "{}://{}{}",
            scheme.to_ascii_lowercase(),
            authority.to_ascii_lowercase(),
            tail
        )
    } else {
        trimmed.to_ascii_lowercase()
    }
}

/// Legacy vault key id (pre-s-965; username-only). Kept for migration/compatibility tests.
pub fn key_id_for_username(username: &str) -> String {
    format!("user:{username}")
}

/// Operator- and endpoint-bound vault key id (s-965).
///
/// Guarantees: two accounts with the same `username` on different `auth_url`s or different
/// confirmed `operator_id`s never share an OS credential slot. Uses a fixed-length BLAKE3
/// digest (`v2:<64-hex>`) so OS keyring target-name length and character restrictions are safe.
pub fn key_id_for_binding(auth_url: &str, operator_id: Option<&str>, username: &str) -> String {
    let url = normalize_auth_url(auth_url);
    let op = operator_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("unconfirmed");
    let user = username.trim().to_ascii_lowercase();
    let mut hasher = blake3::Hasher::new();
    hasher.update(url.as_bytes());
    hasher.update(&[0]);
    hasher.update(op.as_bytes());
    hasher.update(&[0]);
    hasher.update(user.as_bytes());
    format!("v2:{}", hasher.finalize().to_hex())
}

/// In-memory vault for unit tests (CI does not require OS Secret Service).
#[cfg(test)]
#[derive(Default)]
pub struct MemoryRefreshVault {
    map: Mutex<HashMap<String, String>>,
}

#[cfg(test)]
impl MemoryRefreshVault {
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg(test)]
impl RefreshVault for MemoryRefreshVault {
    fn store(&self, key_id: &str, secret: &str) -> Result<(), VaultError> {
        self.map
            .lock()
            .map_err(|_| VaultError::Io("memory vault lock poisoned".into()))?
            .insert(key_id.to_string(), secret.to_string());
        Ok(())
    }

    fn load(&self, key_id: &str) -> Result<Option<String>, VaultError> {
        Ok(self
            .map
            .lock()
            .map_err(|_| VaultError::Io("memory vault lock poisoned".into()))?
            .get(key_id)
            .cloned())
    }

    fn delete(&self, key_id: &str) -> Result<(), VaultError> {
        self.map
            .lock()
            .map_err(|_| VaultError::Io("memory vault lock poisoned".into()))?
            .remove(key_id);
        Ok(())
    }
}

/// Always-failing vault (session-only path tests).
#[cfg(test)]
pub struct UnavailableRefreshVault;

#[cfg(test)]
impl RefreshVault for UnavailableRefreshVault {
    fn store(&self, _key_id: &str, _secret: &str) -> Result<(), VaultError> {
        Err(VaultError::Unavailable("test unavailable".into()))
    }

    fn load(&self, _key_id: &str) -> Result<Option<String>, VaultError> {
        Err(VaultError::Unavailable("test unavailable".into()))
    }

    fn delete(&self, _key_id: &str) -> Result<(), VaultError> {
        Err(VaultError::Unavailable("test unavailable".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_uses_distinct_service_and_invalid_names_do_not_fall_back() {
        assert_eq!(SERVICE, "alchemy.refresh");
        assert_eq!(
            profile_service("web-guest-room").unwrap(),
            "alchemy.refresh.web-guest-room"
        );
        for invalid in ["", "Web-Guest", "..", "a:b", "a/b"] {
            assert!(profile_service(invalid).is_err());
        }
    }

    #[test]
    fn memory_roundtrip_and_delete() {
        let vault = MemoryRefreshVault::new();
        vault.store("user:a", "rt-1").unwrap();
        assert_eq!(vault.load("user:a").unwrap().as_deref(), Some("rt-1"));
        vault.delete("user:a").unwrap();
        assert_eq!(vault.load("user:a").unwrap(), None);
    }

    #[test]
    fn unavailable_is_session_only_signal() {
        let vault = UnavailableRefreshVault;
        assert!(matches!(
            vault.store("k", "s"),
            Err(VaultError::Unavailable(_))
        ));
    }

    #[test]
    fn binding_key_isolates_same_username_across_auth_urls_and_operators() {
        let a = key_id_for_binding(
            "https://a.example/",
            Some("11111111-1111-4111-8111-111111111111"),
            "alice",
        );
        let a_trimmed = key_id_for_binding(
            "https://a.example",
            Some("11111111-1111-4111-8111-111111111111"),
            "ALICE",
        );
        let b_url = key_id_for_binding(
            "https://b.example",
            Some("11111111-1111-4111-8111-111111111111"),
            "alice",
        );
        let b_op = key_id_for_binding(
            "https://a.example",
            Some("22222222-2222-4222-8222-222222222222"),
            "alice",
        );
        let unconfirmed = key_id_for_binding("https://a.example", None, "alice");

        assert_eq!(a, a_trimmed);
        assert_ne!(a, b_url);
        assert_ne!(a, b_op);
        assert_ne!(a, unconfirmed);
        assert!(a.starts_with("v2:"));
    }
}
