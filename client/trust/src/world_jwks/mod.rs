//! Shared world-server JWKS cache for RS256 JWT verification (x0025 / x0026 / **x0044** / x0070 / **s-973**).
//!
//! Guarantees:
//! - Soft TTL SWR + hard stale fail-closed; unknown kid kicks bg refresh with cooldown;
//!   **decode path never does HTTP** (parity with host `room_token` / P2-3).
//! - Startup and operator endpoint switches never block the UI thread: `spawn_background_refresh`
//!   kicks the initial fetch asynchronously and `retarget_world` + `request_refresh` trigger
//!   non-blocking background fetches (s-973).
//! - Same-generation concurrent refreshes are deduplicated (single-flight), and responses are
//!   committed only when both `(jwks_url, generation)` still match the active target; stale
//!   in-flight responses across A→B or A→B→A switches are discarded fail-closed.
//!
//! Non-guarantees:
//! - Offline freshness beyond hard TTL; per-audience claim checks (callers).
//! - Key verification bypass when cache is empty (always fails closed until keys arrive).
//! - Empty cache does not kick bg refresh from `decode_claims` (startup `spawn_background_refresh`,
//!   `request_refresh`, or explicit `refresh` populates the cache).

mod refresh;
#[cfg(test)]
mod tests;
mod verify;

use jsonwebtoken::DecodingKey;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

pub(super) const JWKS_SOFT_TTL: Duration = Duration::from_secs(60);
/// Hard stale: beyond this, decode fails until background refresh (x0044 / P2-3).
pub(super) const JWKS_HARD_TTL: Duration = Duration::from_secs(300);
pub(super) const JWKS_HTTP_TIMEOUT: Duration = Duration::from_secs(2);
pub(super) const JWKS_BG_POLL: Duration = Duration::from_secs(30);
pub(super) const UNKNOWN_KID_COOLDOWN: Duration = Duration::from_secs(1);

/// Optional JWKS scrape hooks (GUI metrics / headless no-op).
pub trait JwksMetrics: Send + Sync {
    fn set_jwks_fetched_at(&self, at: Instant);
    fn inc_jwks_hard_stale(&self);
}

pub(super) struct TargetState {
    pub(super) jwks_url: String,
    pub(super) generation: u64,
    pub(super) in_flight_generation: Option<u64>,
}

pub(super) struct KeyCache {
    pub(super) keys: HashMap<String, DecodingKey>,
    pub(super) fetched_at: Option<Instant>,
    pub(super) last_unknown_kid_kick: Option<Instant>,
    pub(super) last_hard_stale_kick: Option<Instant>,
}

/// Outcome of a single [`WorldJwks::refresh_once`] attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefreshOutcome {
    /// Fetched keys matched the active `(jwks_url, generation)` and updated the cache.
    Updated,
    /// Another fetch for the exact same generation is already in flight (deduplicated).
    SkippedInFlight { generation: u64 },
    /// Target URL or generation changed while the HTTP fetch was in flight; response discarded.
    DiscardedStale,
}

/// Cached world JWKS shared by HostAttestation and ManifestSeal verifiers.
///
/// Lock ordering invariant: whenever both `target` and `cache` locks are acquired,
/// always acquire `target` before `cache`.
pub struct WorldJwks {
    pub(super) target: Mutex<TargetState>,
    pub(super) in_flight_done: Condvar,
    #[cfg(test)]
    pub(super) in_flight_waiters: AtomicUsize,
    pub(super) cache: RwLock<KeyCache>,
    pub(super) refresh_tx: Mutex<Option<SyncSender<()>>>,
    pub(super) bg_started: AtomicBool,
    pub(super) metrics: Mutex<Option<Arc<dyn JwksMetrics>>>,
}

impl WorldJwks {
    pub fn new(world_url: &str) -> Self {
        let base = world_url.trim_end_matches('/');
        Self {
            target: Mutex::new(TargetState {
                jwks_url: format!("{base}/.well-known/jwks.json"),
                generation: 1,
                in_flight_generation: None,
            }),
            in_flight_done: Condvar::new(),
            #[cfg(test)]
            in_flight_waiters: AtomicUsize::new(0),
            cache: RwLock::new(KeyCache {
                keys: HashMap::new(),
                fetched_at: None,
                last_unknown_kid_kick: None,
                last_hard_stale_kick: None,
            }),
            refresh_tx: Mutex::new(None),
            bg_started: AtomicBool::new(false),
            metrics: Mutex::new(None),
        }
    }

    /// Attach optional metrics hooks (x0049 / x0070). Call once before verify traffic.
    pub fn set_metrics(&self, metrics: Arc<dyn JwksMetrics>) {
        if let Ok(mut slot) = self.metrics.lock() {
            *slot = Some(metrics);
        }
        self.publish_jwks_age();
    }

    pub(super) fn with_metrics(&self, f: impl FnOnce(&dyn JwksMetrics)) {
        if let Ok(slot) = self.metrics.lock() {
            if let Some(m) = slot.as_ref() {
                f(m.as_ref());
            }
        }
    }

    pub(super) fn publish_jwks_age(&self) {
        let fetched_at = self
            .cache
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .fetched_at;
        if let Some(at) = fetched_at {
            self.with_metrics(|m| m.set_jwks_fetched_at(at));
        }
    }
}
