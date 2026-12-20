//! OS vault refresh-token synchronization and remember-me clear-epoch race protection (x00cf).

use crate::api::refresh_vault::{self, RefreshVault};
use std::sync::atomic::{AtomicU64, Ordering};

use super::store::{
    load_unlocked, now_unix_secs, prefs_io_lock, save_unlocked, update_prefs, OnboardingPrefs,
};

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

pub(super) fn bump_remember_clear_epoch() {
    current_remember_clear_epoch(|epoch| epoch.bump());
}

pub(super) fn load_remember_clear_epoch() -> u64 {
    current_remember_clear_epoch(|epoch| epoch.load())
}

#[cfg(not(test))]
fn current_remember_clear_epoch<R>(f: impl FnOnce(&RememberClearEpoch) -> R) -> R {
    static PROCESS_REMEMBER_CLEAR_EPOCH: RememberClearEpoch = RememberClearEpoch::new();
    f(&PROCESS_REMEMBER_CLEAR_EPOCH)
}

#[cfg(test)]
fn current_remember_clear_epoch<R>(f: impl FnOnce(&RememberClearEpoch) -> R) -> R {
    remember_clear_epoch_test_support::with_current(f)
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

/// In-memory vault helper for unit tests only (no epoch / disk RMW).
/// Production code must use [`persist_remember_me`].
#[cfg(test)]
pub(super) fn persist_refresh_secret(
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

#[cfg(test)]
pub(super) mod remember_clear_epoch_test_support {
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
