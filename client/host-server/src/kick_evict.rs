//! Kick / deny-list session eviction (#405).
//!
//! Guarantees: when the host learns a sub is on `denied_subs` (epoch probe or local
//! IPC), that sub's presence slot is reclaimed (`reason=kick`), Intent sessions are
//! removed, and rate buckets for the sub are forgotten. Further binds / steady Intents
//! for a denied sub are dropped. Room key sync is forced so publish seals with the new
//! epoch promptly (stops decryptable snapshot delivery on the old key).
//!
//! Non-guarantees: sub-second eviction without probe/IPC; remote hosts without IPC;
//! JWT TTL revoke (Token issue already 403 `sub_denied`).

use crate::presence::{lock_or_fatal, PresenceIntents};
use host_server::intent_rate::IntentRateLimiter;
use host_server::session::SessionTable;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// Shared deny-list mirror of world `denied_subs` (owner never listed).
pub type SharedDeniedSubs = Arc<RwLock<HashSet<String>>>;

pub fn shared_denied_subs() -> SharedDeniedSubs {
    Arc::new(RwLock::new(HashSet::new()))
}

/// True when `sub` is currently denied (poison → fail-closed: treat as denied).
pub fn is_denied(denied: &SharedDeniedSubs, sub: &str) -> bool {
    match denied.read() {
        Ok(g) => g.contains(sub),
        Err(_) => true,
    }
}

/// Handles shared with credential worker + IPC + input gate (#405).
#[derive(Clone)]
pub struct KickEvictHandles {
    pub presence: Arc<Mutex<PresenceIntents>>,
    pub sessions: Arc<Mutex<SessionTable>>,
    pub rates: Arc<Mutex<IntentRateLimiter>>,
    pub denied: SharedDeniedSubs,
    /// Credential worker: run room_key_epoch probe immediately.
    pub force_key_sync: Arc<AtomicBool>,
}

impl KickEvictHandles {
    pub fn request_key_sync(&self) {
        self.force_key_sync.store(true, Ordering::SeqCst);
    }

    /// Replace local deny set with world `denied_subs` (host-role probe only); evict newly
    /// added subs. Callers must skip when the probe omits the field (do not pass `[]`).
    pub fn apply_denied_subs(&self, subs: &[String]) -> usize {
        let next: HashSet<String> = subs
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let newly: Vec<String> = {
            let Ok(mut guard) = self.denied.write() else {
                log::error!("denied_subs RwLock poisoned; skip apply");
                return 0;
            };
            let added: Vec<String> = next.difference(&guard).cloned().collect();
            *guard = next;
            added
        };
        for sub in &newly {
            self.evict_sub(sub, "kick");
        }
        newly.len()
    }

    /// Force-deny one sub (IPC path) and evict immediately; request key sync.
    pub fn deny_and_evict(&self, sub: &str) {
        let sub = sub.trim();
        if sub.is_empty() {
            return;
        }
        if let Ok(mut g) = self.denied.write() {
            g.insert(sub.to_string());
        } else {
            log::error!("denied_subs RwLock poisoned; still attempting evict");
        }
        self.evict_sub(sub, "kick");
        self.request_key_sync();
    }

    /// Lock order: presence → sessions → rates (matches Leave path in input gate).
    pub fn evict_sub(&self, sub: &str, reason: &str) {
        {
            let mut presence = lock_or_fatal(&self.presence, "presence");
            let _ = presence.reclaim_sub(sub, reason);
        }
        let removed = {
            let mut sessions = lock_or_fatal(&self.sessions, "sessions");
            sessions.remove_by_sub(sub)
        };
        {
            let mut rates = lock_or_fatal(&self.rates, "intent_rate");
            rates.forget_sub(sub);
            rates.forget_session_pubs(&removed);
        }
        log::info!(
            "kick_evict: sub={sub} reason={reason} session_pubs={}",
            removed.len()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn handles(slots: usize) -> KickEvictHandles {
        KickEvictHandles {
            presence: Arc::new(Mutex::new(PresenceIntents::with_slots(slots))),
            sessions: Arc::new(Mutex::new(SessionTable::default())),
            rates: Arc::new(Mutex::new(IntentRateLimiter::new())),
            denied: shared_denied_subs(),
            force_key_sync: Arc::new(AtomicBool::new(false)),
        }
    }

    #[test]
    fn apply_denied_reclaims_presence() {
        let h = handles(4);
        {
            let mut p = h.presence.lock().unwrap();
            assert!(p
                .assign_or_lookup("carol", "jti-1", Instant::now())
                .is_some());
        }
        assert_eq!(h.apply_denied_subs(&["carol".into()]), 1);
        assert!(is_denied(&h.denied, "carol"));
        {
            let p = h.presence.lock().unwrap();
            assert!(p.occupied_sub.iter().all(|s| s.as_deref() != Some("carol")));
        }
        assert_eq!(h.apply_denied_subs(&["carol".into()]), 0);
    }

    #[test]
    fn deny_and_evict_requests_key_sync() {
        let h = handles(2);
        h.deny_and_evict("bob");
        assert!(is_denied(&h.denied, "bob"));
        assert!(h.force_key_sync.load(Ordering::SeqCst));
    }

    #[test]
    fn shrink_undeny_does_not_count_as_new() {
        let h = handles(2);
        assert_eq!(h.apply_denied_subs(&["a".into(), "b".into()]), 2);
        assert_eq!(h.apply_denied_subs(&["a".into()]), 0);
        assert!(is_denied(&h.denied, "a"));
        assert!(!is_denied(&h.denied, "b"));
    }
}
