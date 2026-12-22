//! World JWKS retargeting, background worker, single-flight deduplication, and HTTP fetch (s-973).

use anyhow::{anyhow, Context, Result};
use jsonwebtoken::DecodingKey;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Instant;

use super::{RefreshOutcome, TargetState, WorldJwks, JWKS_BG_POLL, JWKS_HTTP_TIMEOUT};

#[derive(Debug, Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}

#[derive(Debug, Deserialize)]
struct Jwk {
    kid: Option<String>,
    kty: String,
    n: Option<String>,
    e: Option<String>,
}

struct InFlightGuard<'a> {
    target: &'a Mutex<TargetState>,
    in_flight_done: &'a Condvar,
    generation: u64,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        let mut target = self.target.lock().unwrap_or_else(|p| p.into_inner());
        if target.in_flight_generation == Some(self.generation) {
            target.in_flight_generation = None;
            self.in_flight_done.notify_all();
        }
    }
}

impl WorldJwks {
    /// Point JWKS at a new world base URL, bump generation, and drop the cache
    /// (onboarding operator switch).
    ///
    /// Returns `true` when the normalized JWKS URL changed, or `false` if it already
    /// matched (no-op that preserves an active cache or in-flight fetch).
    pub fn retarget_world(&self, world_url: &str) -> bool {
        let base = world_url.trim_end_matches('/');
        let new_url = format!("{base}/.well-known/jwks.json");
        {
            let mut target = self.target.lock().unwrap_or_else(|p| p.into_inner());
            if target.jwks_url == new_url {
                return false;
            }
            target.jwks_url = new_url;
            let next = target.generation.wrapping_add(1);
            target.generation = if next == 0 { 1 } else { next };
            // Do not let an old generation's in-flight fetch block the new target.
            target.in_flight_generation = None;
            self.in_flight_done.notify_all();

            let mut cache = self.cache.write().unwrap_or_else(|p| p.into_inner());
            cache.keys.clear();
            cache.fetched_at = None;
            cache.last_unknown_kid_kick = None;
            cache.last_hard_stale_kick = None;
        }
        // `JwksMetrics::set_jwks_fetched_at` only records the last successful fetch instant,
        // so metrics will update when the new target's fetch succeeds.
        true
    }

    /// Non-blocking signal to the background refresh worker for the current target.
    ///
    /// Coalesced with any queued signal and skipped when a fetch for the current
    /// generation is already in flight.
    pub fn request_refresh(&self) {
        let should_kick = {
            let target = self.target.lock().unwrap_or_else(|p| p.into_inner());
            target.in_flight_generation != Some(target.generation)
        };
        if should_kick {
            self.kick_refresh();
        }
    }

    /// Start the background JWKS refresh worker and immediately trigger an initial
    /// non-blocking fetch (s-973). Safe to call more than once (idempotent).
    ///
    /// The worker holds a [`std::sync::Weak`] reference so dropping all external
    /// `Arc<WorldJwks>` handles disconnects the channel and terminates the thread cleanly.
    pub fn spawn_background_refresh(self: &Arc<Self>) {
        if self
            .bg_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let (tx, rx) = mpsc::sync_channel::<()>(1);
        if let Ok(mut slot) = self.refresh_tx.lock() {
            *slot = Some(tx);
        }
        // Kick immediate initial refresh off the boot/UI thread.
        self.request_refresh();
        let weak = Arc::downgrade(self);
        if let Err(err) = thread::Builder::new()
            .name("world-jwks-refresh".into())
            .spawn(move || {
                while let Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) =
                    rx.recv_timeout(JWKS_BG_POLL)
                {
                    let Some(this) = weak.upgrade() else {
                        break;
                    };
                    if let Err(err) = this.refresh_once() {
                        log::warn!("world JWKS background refresh failed (keeping cache): {err:#}");
                    }
                    this.publish_jwks_age();
                }
            })
        {
            log::error!("failed to spawn world-jwks-refresh thread: {err:#}");
            if let Ok(mut slot) = self.refresh_tx.lock() {
                *slot = None;
            }
            self.bg_started.store(false, Ordering::SeqCst);
        }
    }

    /// Fetch JWKS over HTTP (background / non-UI join path only — never from `decode_claims`).
    ///
    /// Concurrent calls for the same generation are deduplicated: instead of issuing a duplicate
    /// HTTP request, this waits for the in-flight fetch of that generation to finish so cold-join
    /// callers observe the populated cache (or an error if it failed / timed out). Responses whose
    /// `(jwks_url, generation)` no longer match the active target are discarded.
    pub fn refresh(&self) -> Result<()> {
        match self.refresh_once()? {
            RefreshOutcome::Updated => Ok(()),
            RefreshOutcome::DiscardedStale => {
                Err(anyhow!("world JWKS response discarded (target changed)"))
            }
            RefreshOutcome::SkippedInFlight { generation } => {
                let completed = self.wait_for_in_flight(generation);
                if completed && self.has_usable_keys() {
                    Ok(())
                } else {
                    Err(anyhow!(
                        "in-flight world JWKS refresh did not populate usable keys"
                    ))
                }
            }
        }
    }

    fn wait_for_in_flight(&self, expected_gen: u64) -> bool {
        let deadline = Instant::now() + JWKS_HTTP_TIMEOUT;
        let mut target = self.target.lock().unwrap_or_else(|p| p.into_inner());
        #[cfg(test)]
        self.in_flight_waiters.fetch_add(1, Ordering::SeqCst);
        let completed = loop {
            if target.generation != expected_gen
                || target.in_flight_generation != Some(expected_gen)
            {
                break true;
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break false;
            };
            let (guard, timeout) = self
                .in_flight_done
                .wait_timeout(target, remaining)
                .unwrap_or_else(|p| p.into_inner());
            target = guard;
            if timeout.timed_out() {
                break target.generation != expected_gen
                    || target.in_flight_generation != Some(expected_gen);
            }
        };
        #[cfg(test)]
        self.in_flight_waiters.fetch_sub(1, Ordering::SeqCst);
        completed
    }

    pub(crate) fn refresh_once(&self) -> Result<RefreshOutcome> {
        let (jwks_url, fetch_gen) = {
            let mut target = self.target.lock().unwrap_or_else(|p| p.into_inner());
            if target.in_flight_generation == Some(target.generation) {
                return Ok(RefreshOutcome::SkippedInFlight {
                    generation: target.generation,
                });
            }
            let url = target.jwks_url.clone();
            let gen = target.generation;
            target.in_flight_generation = Some(gen);
            (url, gen)
        };
        let _in_flight = InFlightGuard {
            target: &self.target,
            in_flight_done: &self.in_flight_done,
            generation: fetch_gen,
        };

        let agent = ureq::AgentBuilder::new().timeout(JWKS_HTTP_TIMEOUT).build();
        let jwks: Jwks = agent
            .get(&jwks_url)
            .call()
            .context("fetch world JWKS")?
            .into_json()
            .context("parse world JWKS")?;
        let mut keys = HashMap::new();
        for jwk in jwks.keys {
            if jwk.kty != "RSA" {
                continue;
            }
            let (Some(kid), Some(n), Some(e)) = (jwk.kid, jwk.n, jwk.e) else {
                continue;
            };
            let key = DecodingKey::from_rsa_components(&n, &e).context("JWKS RSA components")?;
            keys.insert(kid, key);
        }
        if keys.is_empty() {
            return Err(anyhow!("world JWKS empty"));
        }

        let committed = {
            let target = self.target.lock().unwrap_or_else(|p| p.into_inner());
            if target.generation != fetch_gen || target.jwks_url != jwks_url {
                false
            } else {
                let mut cache = self.cache.write().unwrap_or_else(|p| p.into_inner());
                cache.keys = keys;
                cache.fetched_at = Some(Instant::now());
                true
            }
        };
        if !committed {
            log::debug!("discarded stale world JWKS response (fetch_gen={fetch_gen})");
            return Ok(RefreshOutcome::DiscardedStale);
        }
        self.publish_jwks_age();
        Ok(RefreshOutcome::Updated)
    }

    pub(super) fn kick_refresh(&self) {
        if let Ok(guard) = self.refresh_tx.lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.try_send(());
            }
        }
    }
}
