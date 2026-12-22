//! Local persistent block list (x0152 Phase 3 / s-965).
//!
//! Guarantees:
//! - Operator-isolated blocks are stored under `by_member` keyed by `(operator_id, account_sub)`
//!   as plain JSON under the Alchemy prefs directory ([`prefs_path`]) so two accounts with the
//!   same `sub` UUID on different operators never share block entries (s-965).
//! - Legacy `by_account` entries (pre-s-965, without `operator_id`) deserialize cleanly but are
//!   never auto-migrated or auto-merged into `by_member`.
//! - Load / save are process-serialized; a missing or corrupt file yields an empty list for that
//!   account; no voice samples are written; sign-out clears RAM and does **not** re-apply another
//!   account's list (apply only after `/me` confirms `operator_id`).
//!
//! Non-guarantees: server-side sync, cross-device share, mute / Safe Mode / devices persistence.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use super::control::{SilenceReason, VoiceControl};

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

/// On-disk shape:
/// - `by_account`: legacy (pre-s-965) account `sub` → sorted unique peer `sub` strings.
///   Kept deserialize-compatible and never auto-migrated into `by_member`.
/// - `by_member`: operator-isolated `(operator_id, account_sub)` key → sorted unique peer `sub`s.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceBlockPrefs {
    #[serde(default)]
    pub by_account: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub by_member: BTreeMap<String, Vec<String>>,
}

/// Build the `(operator_id, account_sub)` persistence key (s-965).
/// Returns `None` if either component is blank. Uses BLAKE3 with a NUL separator so an
/// adversarial `operator_id` containing delimiters cannot collide with another member.
pub fn member_scope_key(operator_id: &str, account_sub: &str) -> Option<String> {
    let op = operator_id.trim();
    let sub = account_sub.trim();
    if op.is_empty() || sub.is_empty() {
        return None;
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(op.as_bytes());
    hasher.update(&[0]);
    hasher.update(sub.as_bytes());
    Some(format!("v2:{}", hasher.finalize().to_hex()))
}

fn normalize_map(map: BTreeMap<String, Vec<String>>) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    for (key, peers) in map {
        if key.is_empty() {
            continue;
        }
        let mut set: Vec<String> = peers.into_iter().filter(|s| !s.is_empty()).collect();
        set.sort_unstable();
        set.dedup();
        set.truncate(MAX_BLOCKED_PER_ACCOUNT);
        if !set.is_empty() {
            out.insert(key, set);
        }
    }
    out
}

impl VoiceBlockPrefs {
    fn normalize(mut self) -> Self {
        self.by_account = normalize_map(self.by_account);
        self.by_member = normalize_map(self.by_member);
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
    crate::prefs::path::file("voice_blocks.json", "alchemy_voice_blocks.json")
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

/// Record or clear a local block scoped to `(operator_id, account_sub)` (s-965).
pub fn set_blocked_for_member(operator_id: &str, account_sub: &str, peer_sub: &str, blocked: bool) {
    let Some(scope_key) = member_scope_key(operator_id, account_sub) else {
        return;
    };
    if peer_sub.is_empty() {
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
    let entry = prefs.by_member.entry(scope_key.clone()).or_default();
    if blocked {
        if entry.iter().any(|s| s == peer_sub) {
            // already recorded
        } else if entry.len() >= MAX_BLOCKED_PER_ACCOUNT {
            log::warn!(
                "voice block prefs: member hit MAX_BLOCKED_PER_ACCOUNT ({MAX_BLOCKED_PER_ACCOUNT}); not persisting {peer_sub}"
            );
        } else {
            entry.push(peer_sub.to_owned());
        }
    } else {
        entry.retain(|s| s != peer_sub);
    }
    if entry.is_empty() {
        prefs.by_member.remove(&scope_key);
    }
    save_to_path(&path, &prefs);
}

/// Apply the confirmed `(operator_id, account_sub)` persisted blocks onto `control` (s-965).
/// Never falls back to or migrates legacy `by_account` entries.
pub fn apply_to_member(control: &VoiceControl, operator_id: &str, account_sub: &str) {
    let Some(scope_key) = member_scope_key(operator_id, account_sub) else {
        return;
    };
    let peers = load()
        .by_member
        .get(&scope_key)
        .cloned()
        .unwrap_or_default();
    for sub in peers {
        control.silence(&sub, SilenceReason::Blocked);
    }
}

/// Record or clear a local block for `account_sub` (legacy pre-s-965 helper; tests only).
#[cfg(test)]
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

/// Apply the signed-in account's persisted blocks onto `control` (legacy pre-s-965; tests only).
#[cfg(test)]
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
        *TEST_PREFS_PATH.lock().unwrap_or_else(|p| p.into_inner()) = Some(path);
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        *TEST_PREFS_PATH.lock().unwrap_or_else(|p| p.into_inner()) = None;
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

    #[test]
    fn s965_member_blocks_isolate_same_sub_across_operators_and_do_not_auto_migrate_legacy() {
        with_temp_prefs(|| {
            // Seed a legacy pre-s-965 `by_account` entry for the same sub UUID.
            let legacy_json =
                r#"{"by_account":{"44444444-4444-4444-8444-444444444444":["legacy-peer"]}}"#;
            if let Err(err) = fs::write(prefs_path(), legacy_json) {
                panic!("write legacy voice_blocks: {err}");
            }

            let sub = "44444444-4444-4444-8444-444444444444";
            // Legacy entry must NOT auto-migrate into operator-scoped blocks.
            let ctrl_before = VoiceControl::default();
            apply_to_member(&ctrl_before, "op-a", sub);
            assert!(!ctrl_before.peer_explicit("legacy-peer").blocked);

            // Same sub UUID on op-a vs op-b stays completely isolated.
            set_blocked_for_member("op-a", sub, "peer-in-a", true);
            set_blocked_for_member("op-b", sub, "peer-in-b", true);

            let ctrl_a = VoiceControl::default();
            apply_to_member(&ctrl_a, "op-a", sub);
            assert!(ctrl_a.peer_explicit("peer-in-a").blocked);
            assert!(!ctrl_a.peer_explicit("peer-in-b").blocked);
            assert!(!ctrl_a.peer_explicit("legacy-peer").blocked);

            let ctrl_b = VoiceControl::default();
            apply_to_member(&ctrl_b, "op-b", sub);
            assert!(ctrl_b.peer_explicit("peer-in-b").blocked);
            assert!(!ctrl_b.peer_explicit("peer-in-a").blocked);
            assert!(!ctrl_b.peer_explicit("legacy-peer").blocked);

            // Adversarial delimiter-containing operator_id / sub never collide (BLAKE3 + NUL).
            assert_ne!(
                member_scope_key("a:sub:b", "c"),
                member_scope_key("a", "b:sub:c")
            );
        });
    }
}
