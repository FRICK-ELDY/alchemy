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

/// Production remember-me persist bound to `(auth_url, operator_id, username)` (s-965).
///
/// Refuses to persist when `auth_url` is halted by an [`super::binding::OperatorMismatchRecord`].
/// If logout / remember-me OFF bumps the remember-clear epoch between `store` and the
/// prefs write, the key is **not** installed and the just-stored vault entry is deleted.
pub fn persist_remember_me_for_binding(
    auth_url: &str,
    operator_id: Option<&str>,
    username: &str,
    refresh: &str,
    vault: &dyn RefreshVault,
    mut apply_non_session: impl FnMut(&mut OnboardingPrefs),
) -> bool {
    let norm_url = refresh_vault::normalize_auth_url(auth_url);
    let op_opt = operator_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let key = refresh_vault::key_id_for_binding(&norm_url, op_opt.as_deref(), username);
    let epoch = load_remember_clear_epoch();
    let (old_key, halted) = {
        let _g = prefs_io_lock();
        let p = load_unlocked();
        (
            p.refresh_vault_key.clone(),
            p.is_auto_resend_blocked_for(&norm_url),
        )
    };
    if halted {
        log::warn!(
            "onboarding: remember-me persist refused — operator_id mismatch halted {norm_url}"
        );
        let cleared_key = update_prefs(|prefs| {
            apply_non_session(prefs);
            clear_remember_me_fields(prefs)
        });
        if cleared_key.as_deref() != old_key.as_deref() {
            delete_refresh_vault_key(cleared_key, vault);
        }
        delete_refresh_vault_key(old_key, vault);
        return false;
    }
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
                let mismatch_blocked = prefs.is_auto_resend_blocked_for(&norm_url);
                if load_remember_clear_epoch() != epoch || mismatch_blocked {
                    prefs.refresh_token = None;
                    if !mismatch_blocked {
                        prefs.username = Some(username.to_string());
                    }
                    true
                } else {
                    prefs.refresh_vault_key = Some(key.clone());
                    prefs.refresh_token = None;
                    prefs.username = Some(username.to_string());
                    prefs.last_login_at = Some(now_unix_secs());
                    prefs.remembered_auth_url = Some(norm_url.clone());
                    prefs.remembered_operator_id = op_opt.clone();
                    false
                }
            });
            if orphaned {
                log::info!(
                    "onboarding: persist_remember_me raced past clear/mismatch; deleting entry"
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
                prefs.remembered_auth_url = None;
                prefs.remembered_operator_id = None;
            });
            false
        }
    }
}

/// Upgrade an active remember-me vault entry for `auth_url` from unconfirmed to confirmed
/// `operator_id` after `GET /api/v1/auth/me` succeeds (s-965).
pub fn rebind_remember_me_operator(
    auth_url: &str,
    operator_id: &str,
    username: &str,
    vault: &dyn RefreshVault,
) -> bool {
    let norm_url = refresh_vault::normalize_auth_url(auth_url);
    let op_id = operator_id.trim();
    if norm_url.is_empty() || op_id.is_empty() {
        return false;
    }
    let epoch = load_remember_clear_epoch();
    let snapshot = {
        let _g = prefs_io_lock();
        load_unlocked()
    };
    if snapshot.is_auto_resend_blocked_for(&norm_url) {
        return false;
    }
    if snapshot
        .remembered_auth_url
        .as_deref()
        .map(refresh_vault::normalize_auth_url)
        .as_deref()
        != Some(norm_url.as_str())
    {
        return false;
    }
    let Some(old_key) = snapshot.refresh_vault_key.clone() else {
        return false;
    };
    let new_key = refresh_vault::key_id_for_binding(&norm_url, Some(op_id), username);
    if old_key == new_key && snapshot.remembered_operator_id.as_deref() == Some(op_id) {
        return true;
    }
    let Ok(Some(secret)) = vault.load(&old_key) else {
        return false;
    };
    if secret.is_empty() {
        return false;
    }
    if vault.store(&new_key, &secret).is_err() {
        return false;
    }
    let committed = update_prefs(|prefs| {
        if load_remember_clear_epoch() != epoch
            || prefs.is_auto_resend_blocked_for(&norm_url)
            || prefs.refresh_vault_key.as_deref() != Some(old_key.as_str())
        {
            return false;
        }
        prefs.refresh_vault_key = Some(new_key.clone());
        prefs.remembered_auth_url = Some(norm_url.clone());
        prefs.remembered_operator_id = Some(op_id.to_string());
        true
    });
    if committed {
        if old_key != new_key {
            let _ = vault.delete(&old_key);
        }
        true
    } else {
        if old_key != new_key {
            let _ = vault.delete(&new_key);
        }
        false
    }
}

/// Record mismatch halt, clear remember-me pointers under prefs lock, and delete vault entry (s-965).
pub fn halt_auto_resend_on_mismatch(
    auth_url: &str,
    expected_operator_id: &str,
    observed_operator_id: &str,
    observed_handle_domain: Option<&str>,
    vault: &dyn RefreshVault,
) {
    let norm_url = refresh_vault::normalize_auth_url(auth_url);
    let key = update_prefs(|prefs| {
        if !prefs.is_auto_resend_blocked_for(&norm_url) {
            prefs.record_mismatch(super::binding::OperatorMismatchRecord {
                auth_url: norm_url.clone(),
                expected_operator_id: expected_operator_id.to_string(),
                observed_operator_id: observed_operator_id.to_string(),
                observed_handle_domain: observed_handle_domain.map(str::to_string),
            });
        }
        prefs.clear_session_fields()
    });
    delete_refresh_vault_key(key, vault);
}

#[cfg(test)]
pub(crate) fn persist_remember_me(
    username: &str,
    refresh: &str,
    vault: &dyn RefreshVault,
    apply_non_session: impl FnMut(&mut OnboardingPrefs),
) -> bool {
    let (auth_url, op_id) = {
        let _g = prefs_io_lock();
        let p = load_unlocked();
        (p.auth_url.clone(), p.confirmed_operator_id.clone())
    };
    persist_remember_me_for_binding(
        &auth_url,
        op_id.as_deref(),
        username,
        refresh,
        vault,
        apply_non_session,
    )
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

/// Drop remember-me fields (key id + last_login + binding); keep username. No vault I/O.
///
/// Epoch bumps only when a vault key or legacy plaintext was present.
pub fn clear_remember_me_fields(prefs: &mut OnboardingPrefs) -> Option<String> {
    if prefs.refresh_vault_key.is_some() || prefs.refresh_token.is_some() {
        bump_remember_clear_epoch();
    }
    let key = prefs.refresh_vault_key.take();
    prefs.refresh_token = None;
    prefs.last_login_at = None;
    prefs.remembered_auth_url = None;
    prefs.remembered_operator_id = None;
    key
}

fn drop_remember_me_fields(prefs: &mut OnboardingPrefs) -> Option<String> {
    clear_remember_me_fields(prefs)
}

/// Soft-refresh rotation sync scoped to `auth_url` (x00cf / s-965).
///
/// Refuses to update the vault if `auth_url` is halted by an operator mismatch or does not
/// match `remembered_auth_url`.
pub fn sync_rotated_refresh_for_auth_url(auth_url: &str, refresh: &str, vault: &dyn RefreshVault) {
    let norm_url = refresh_vault::normalize_auth_url(auth_url);
    if norm_url.is_empty() {
        return;
    }
    let key = {
        let _g = prefs_io_lock();
        let prefs = load_unlocked();
        if prefs.is_auto_resend_blocked_for(&norm_url) {
            return;
        }
        if prefs
            .remembered_auth_url
            .as_deref()
            .map(refresh_vault::normalize_auth_url)
            .as_deref()
            != Some(norm_url.as_str())
        {
            return;
        }
        prefs.refresh_vault_key
    };
    let Some(key) = key else {
        return;
    };
    match vault.store(&key, refresh) {
        Ok(()) => {
            let orphaned = {
                let _g = prefs_io_lock();
                let mut prefs = load_unlocked();
                if prefs.refresh_vault_key.as_deref() == Some(key.as_str())
                    && !prefs.is_auto_resend_blocked_for(&norm_url)
                {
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

#[cfg(test)]
pub(crate) fn sync_rotated_refresh(refresh: &str, vault: &dyn RefreshVault) {
    let auth_url = {
        let _g = prefs_io_lock();
        load_unlocked().auth_url
    };
    sync_rotated_refresh_for_auth_url(&auth_url, refresh, vault);
}

/// Clear a stale remember-me pointer when vault secret is missing (boot scrub).
#[cfg(test)]
pub fn scrub_missing_refresh_secret(prefs: &mut OnboardingPrefs, vault: &dyn RefreshVault) {
    if let Some(key) = drop_remember_me_fields(prefs) {
        delete_refresh_vault_key(Some(key), vault);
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
