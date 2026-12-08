//! Local persistent block list (x0152 Phase 3).
//!
//! Guarantees: blocked peer `sub` values are stored per **account** `sub` as plain JSON under the
//! Alchemy prefs directory ([`prefs_path`]); load / save are process-serialized; a missing or
//! corrupt file yields an empty list for that account (fail-open for the file, fail-closed once
//! applied via [`SilenceReason::Blocked`]); no voice samples are written; sign-out clears RAM and
//! does **not** re-apply another account's list (apply on sign-in only).
//!
//! Non-guarantees: server-side sync, cross-device share, mute / Safe Mode / devices persistence.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::voice_control::{SilenceReason, VoiceControl};

/// Upper bound of blocked peers remembered per account (matches room peer scale).
pub const MAX_BLOCKED_PER_ACCOUNT: usize = 256;

static PREFS_IO_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
static TEST_PREFS_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

fn prefs_io_lock() -> MutexGuard<'static, ()> {
    PREFS_IO_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// On-disk shape: account `sub` → sorted unique peer `sub` strings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceBlockPrefs {
    #[serde(default)]
    pub by_account: BTreeMap<String, Vec<String>>,
}

impl VoiceBlockPrefs {
    fn normalize(mut self) -> Self {
        let mut out = BTreeMap::new();
        for (account, peers) in self.by_account {
            if account.is_empty() {
                continue;
            }
            let mut set: Vec<String> = peers.into_iter().filter(|s| !s.is_empty()).collect();
            set.sort_unstable();
            set.dedup();
            set.truncate(MAX_BLOCKED_PER_ACCOUNT);
            if !set.is_empty() {
                out.insert(account, set);
            }
        }
        self.by_account = out;
        self
    }
}

pub fn prefs_path() -> PathBuf {
    #[cfg(test)]
    {
        if let Some(path) = TEST_PREFS_PATH
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        {
            return path;
        }
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        return PathBuf::from(appdata)
            .join("Alchemy")
            .join("voice_blocks.json");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home)
            .join(".config")
            .join("alchemy")
            .join("voice_blocks.json");
    }
    PathBuf::from("alchemy_voice_blocks.json")
}

enum LoadOutcome {
    Ok(VoiceBlockPrefs),
    /// Missing file → empty prefs (first run).
    Missing,
    /// I/O or decode failure: callers that would *write* must abort so they do not wipe peers.
    Err,
}

fn load_from_path(path: &Path) -> LoadOutcome {
    match fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str::<VoiceBlockPrefs>(&raw) {
            Ok(prefs) => LoadOutcome::Ok(prefs.normalize()),
            Err(err) => {
                log::warn!("voice block prefs decode failed: {err}");
                LoadOutcome::Err
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => LoadOutcome::Missing,
        Err(err) => {
            log::warn!("voice block prefs read failed: {err}");
            LoadOutcome::Err
        }
    }
}

fn save_to_path(path: &Path, prefs: &VoiceBlockPrefs) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let normalized = prefs.clone().normalize();
    match serde_json::to_string_pretty(&normalized) {
        Ok(raw) => {
            // Write to a sibling tmp, then rename over the destination (Windows replaces in place).
            // Do **not** delete the destination first — a crash between delete and rename would
            // drop every account's blocks.
            let tmp = path.with_extension("json.tmp");
            if let Err(err) = fs::write(&tmp, &raw) {
                log::warn!("voice block prefs save failed: {err}");
                return;
            }
            if let Err(err) = fs::rename(&tmp, path) {
                log::warn!("voice block prefs replace failed: {err}");
                // Keep tmp for diagnosis; leave the previous destination intact.
            }
        }
        Err(err) => log::warn!("voice block prefs encode failed: {err}"),
    }
}

pub fn load() -> VoiceBlockPrefs {
    let _g = prefs_io_lock();
    match load_from_path(&prefs_path()) {
        LoadOutcome::Ok(prefs) => prefs,
        LoadOutcome::Missing | LoadOutcome::Err => VoiceBlockPrefs::default(),
    }
}

/// Record or clear a local block for `account_sub` and write the file.
pub fn set_blocked(account_sub: &str, peer_sub: &str, blocked: bool) {
    if account_sub.is_empty() || peer_sub.is_empty() {
        return;
    }
    let _g = prefs_io_lock();
    let path = prefs_path();
    let mut prefs = match load_from_path(&path) {
        LoadOutcome::Ok(prefs) => prefs,
        LoadOutcome::Missing => VoiceBlockPrefs::default(),
        // Refuse to write over a file we could not read — would wipe other accounts.
        LoadOutcome::Err => return,
    };
    let entry = prefs.by_account.entry(account_sub.to_owned()).or_default();
    if blocked {
        if entry.iter().any(|s| s == peer_sub) {
            // already recorded
        } else if entry.len() >= MAX_BLOCKED_PER_ACCOUNT {
            log::warn!(
                "voice block prefs: account hit MAX_BLOCKED_PER_ACCOUNT ({MAX_BLOCKED_PER_ACCOUNT}); not persisting {peer_sub}"
            );
        } else {
            entry.push(peer_sub.to_owned());
        }
    } else {
        entry.retain(|s| s != peer_sub);
    }
    if entry.is_empty() {
        prefs.by_account.remove(account_sub);
    }
    save_to_path(&path, &prefs);
}

/// Apply the signed-in account's persisted blocks onto `control` (sign-in / token latch).
pub fn apply_to(control: &VoiceControl, account_sub: &str) {
    if account_sub.is_empty() {
        return;
    }
    let peers = load()
        .by_account
        .get(account_sub)
        .cloned()
        .unwrap_or_default();
    for sub in peers {
        control.silence(&sub, SilenceReason::Blocked);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);
    /// Serialize path override: parallel tests must not share `TEST_PREFS_PATH`.
    static TEST_GUARD: Mutex<()> = Mutex::new(());

    fn with_temp_prefs<R>(f: impl FnOnce() -> R) -> R {
        let _guard = TEST_GUARD.lock().unwrap_or_else(|p| p.into_inner());
        let n = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "alchemy_voice_blocks_test_{}_{}",
            std::process::id(),
            n
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("voice_blocks.json");
        *TEST_PREFS_PATH
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(path);
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        *TEST_PREFS_PATH
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = None;
        let _ = fs::remove_dir_all(&dir);
        match out {
            Ok(v) => v,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }

    #[test]
    fn roundtrip_is_per_account_and_apply_scopes() {
        with_temp_prefs(|| {
            assert!(load().by_account.is_empty());
            set_blocked("acct-a", "alice", true);
            set_blocked("acct-a", "bob", true);
            set_blocked("acct-b", "carol", true);
            set_blocked("acct-a", "alice", true); // idempotent
            assert_eq!(
                load().by_account.get("acct-a").map(Vec::as_slice),
                Some(["alice".to_owned(), "bob".to_owned()].as_slice())
            );
            set_blocked("acct-a", "alice", false);
            assert_eq!(
                load().by_account.get("acct-a").map(Vec::as_slice),
                Some(["bob".to_owned()].as_slice())
            );

            let a = VoiceControl::default();
            apply_to(&a, "acct-a");
            assert!(a.peer_explicit("bob").blocked);
            assert!(!a.peer_explicit("carol").blocked);

            let b = VoiceControl::default();
            apply_to(&b, "acct-b");
            assert!(b.peer_explicit("carol").blocked);
            assert!(!b.peer_explicit("bob").blocked);
        });
    }

    #[test]
    fn corrupt_file_yields_empty_list_on_read_but_set_blocked_refuses_to_overwrite() {
        with_temp_prefs(|| {
            let path = prefs_path();
            fs::write(&path, "{not json").expect("write");
            assert!(load().by_account.is_empty());
            set_blocked("acct-a", "bob", true);
            // Decode failure must not replace the on-disk bytes with a one-entry file.
            let raw = fs::read_to_string(&path).expect("still there");
            assert_eq!(raw, "{not json");
        });
    }
}
