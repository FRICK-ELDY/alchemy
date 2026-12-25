//! Site-wide concurrent active allocation capacity limits (s-1118).
//!
//! Guarantees:
//! - Tracks active allocations keyed by `jti` with per-entry expiration (`Instant`) so expired
//!   leases are automatically reclaimed on every operation without leaking capacity counts.
//! - Enforces a site-wide hard CCU cap (fail-closed `HardLimitReached` with `retry_after_secs`)
//!   before OpenSSL CSR signing, and reports soft-limit exceedance for warnings/metrics.
//! - `release(jti)` immediately frees a reserved slot on signing/serialization/write failure.
//! - `renew(jti, now)` extends an existing active slot in place without double-counting it
//!   toward capacity, and returns a [`CapacityAcquire`] carrying both `expires_at` and
//!   `prior_expires_at` so failed renewals restore the exact prior expiration (via CAS check on
//!   `expires_at` to avoid clobbering a concurrent successful renewal) without leaking TTL.
//!
//! Non-guarantees:
//! - Distributed cross-process CCU counters (single `relay-agent` instance scope only).
//! - L7 Zenoh session tracking or active TCP/QUIC connection revocation.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::agent_state::CERT_TTL_SECS;

/// Default site-wide soft active allocation limit (warning / metric threshold).
pub const DEFAULT_SOFT_LIMIT: usize = 800;
/// Default site-wide hard active allocation limit (429 reject threshold).
pub const DEFAULT_HARD_LIMIT: usize = 1000;
/// Default `Retry-After` header value in seconds when hard capacity is reached.
pub const DEFAULT_CAPACITY_RETRY_AFTER_SECS: u64 = 5;

/// Configured soft/hard active allocation limits for a single relay-agent instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapacityLimits {
    /// Soft threshold at or above which allocations succeed with a warning.
    pub soft_limit: usize,
    /// Hard ceiling at or above which new allocations are rejected with HTTP 429.
    pub hard_limit: usize,
    /// `Retry-After` seconds advertised on HTTP 429 capacity rejection.
    pub retry_after_secs: u64,
    /// Active lease TTL matching the issued short-lived certificate lifetime.
    pub lease_ttl: Duration,
}

impl Default for CapacityLimits {
    fn default() -> Self {
        Self {
            soft_limit: DEFAULT_SOFT_LIMIT,
            hard_limit: DEFAULT_HARD_LIMIT,
            retry_after_secs: DEFAULT_CAPACITY_RETRY_AFTER_SECS,
            lease_ttl: Duration::from_secs(CERT_TTL_SECS),
        }
    }
}

impl CapacityLimits {
    /// Load limits from environment variables and sanitize inverted/zero values.
    ///
    /// Recognized variables:
    /// - `RELAY_AGENT_CAPACITY_HARD_LIMIT` (alias: `RELAY_AGENT_MAX_ACTIVE_ALLOCATIONS`)
    /// - `RELAY_AGENT_CAPACITY_SOFT_LIMIT` (alias: `RELAY_AGENT_SOFT_ACTIVE_ALLOCATIONS`)
    /// - `RELAY_AGENT_CAPACITY_RETRY_AFTER_SECS`
    pub fn from_env() -> Self {
        let mut lim = Self::default();
        if let Some(n) = parse_env_usize("RELAY_AGENT_CAPACITY_HARD_LIMIT")
            .or_else(|| parse_env_usize("RELAY_AGENT_MAX_ACTIVE_ALLOCATIONS"))
        {
            lim.hard_limit = n;
        }
        if let Some(n) = parse_env_usize("RELAY_AGENT_CAPACITY_SOFT_LIMIT")
            .or_else(|| parse_env_usize("RELAY_AGENT_SOFT_ACTIVE_ALLOCATIONS"))
        {
            lim.soft_limit = n;
        }
        if let Some(secs) = parse_env_u64("RELAY_AGENT_CAPACITY_RETRY_AFTER_SECS") {
            lim.retry_after_secs = secs;
        }
        lim.sanitize()
    }

    /// Clamp invalid values safely: `hard_limit >= 1`, `soft_limit <= hard_limit`,
    /// `retry_after_secs >= 1`, and `lease_ttl >= 1s`.
    pub fn sanitize(mut self) -> Self {
        if self.hard_limit == 0 {
            log::warn!("RELAY_AGENT_CAPACITY_HARD_LIMIT=0 is invalid; clamping to 1");
            self.hard_limit = 1;
        }
        if self.soft_limit > self.hard_limit {
            log::warn!(
                "RELAY_AGENT_CAPACITY_SOFT_LIMIT ({}) > HARD_LIMIT ({}); lowering soft_limit",
                self.soft_limit,
                self.hard_limit
            );
            self.soft_limit = self.hard_limit;
        }
        if self.retry_after_secs == 0 {
            self.retry_after_secs = 1;
        }
        if self.lease_ttl.is_zero() {
            self.lease_ttl = Duration::from_secs(1);
        }
        self
    }

    /// Log the effective capacity limits at startup.
    pub fn log_effective(&self) {
        log::info!(
            "allocate capacity limits soft={} hard={} retry_after_secs={} lease_ttl={:?}",
            self.soft_limit,
            self.hard_limit,
            self.retry_after_secs,
            self.lease_ttl
        );
    }
}

fn parse_env_usize(name: &str) -> Option<usize> {
    let raw = std::env::var(name).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.parse::<usize>() {
        Ok(v) => Some(v),
        Err(_) => {
            log::warn!("ignoring invalid {name}={trimmed:?}; using default");
            None
        }
    }
}

fn parse_env_u64(name: &str) -> Option<u64> {
    let raw = std::env::var(name).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.parse::<u64>() {
        Ok(v) => Some(v),
        Err(_) => {
            log::warn!("ignoring invalid {name}={trimmed:?}; using default");
            None
        }
    }
}

/// Result of a successful capacity slot reservation or renewal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapacityAcquire {
    /// Current active allocation count after this reservation.
    pub active: usize,
    /// True when `active >= soft_limit` (soft threshold reached or exceeded).
    pub soft_exceeded: bool,
    /// Expiration instant written by this reservation/renewal (used for CAS rollback).
    pub expires_at: Instant,
    /// Prior expiration instant for rollback of `renew` on downstream failure.
    pub prior_expires_at: Option<Instant>,
}

/// Snapshot of current capacity state for `/health` and metrics synchronization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapacitySnapshot {
    /// Current active (non-expired) allocation count.
    pub active: usize,
    /// Configured soft limit.
    pub soft_limit: usize,
    /// Configured hard limit.
    pub hard_limit: usize,
    /// Configured `Retry-After` seconds for overload responses.
    pub retry_after_secs: u64,
}

impl CapacitySnapshot {
    /// True when active allocations have reached or exceeded the hard cap.
    pub fn is_overloaded(self) -> bool {
        self.active >= self.hard_limit
    }

    /// True when active allocations have reached or exceeded the soft cap.
    pub fn is_soft_exceeded(self) -> bool {
        self.soft_limit > 0 && self.active >= self.soft_limit
    }
}

/// Rejection reasons returned by [`AllocationCapacity`] checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapacityError {
    /// Active allocations reached `hard_limit`; reject with HTTP 429 and `Retry-After`.
    HardLimitReached {
        active: usize,
        hard_limit: usize,
        retry_after_secs: u64,
    },
    /// Internal mutex was poisoned (fail closed with HTTP 503).
    LockPoisoned,
}

/// Single-process active allocation tracker with TTL expiry and soft/hard caps.
#[derive(Debug)]
pub struct AllocationCapacity {
    limits: CapacityLimits,
    /// `jti` -> expiration instant.
    active: HashMap<String, Instant>,
}

impl Default for AllocationCapacity {
    fn default() -> Self {
        Self::new(CapacityLimits::default())
    }
}

impl AllocationCapacity {
    /// Create a new tracker with sanitized limits.
    pub fn new(limits: CapacityLimits) -> Self {
        Self {
            limits: limits.sanitize(),
            active: HashMap::new(),
        }
    }

    /// Create a tracker from environment variables and log the effective limits.
    pub fn from_env() -> Self {
        let limits = CapacityLimits::from_env();
        limits.log_effective();
        Self::new(limits)
    }

    /// Remove all entries whose `expires_at <= now`.
    pub fn purge_expired(&mut self, now: Instant) -> usize {
        self.active.retain(|_, expires_at| *expires_at > now);
        self.active.len()
    }

    /// Reserve a new active allocation slot for `jti`.
    ///
    /// If `jti` is already tracked and unexpired, refreshes its TTL without double-counting.
    /// Otherwise rejects with [`CapacityError::HardLimitReached`] when `active >= hard_limit`.
    pub fn try_acquire(
        &mut self,
        jti: &str,
        now: Instant,
    ) -> Result<CapacityAcquire, CapacityError> {
        self.purge_expired(now);
        let expires_at = now + self.limits.lease_ttl;

        if let Some(slot) = self.active.get_mut(jti) {
            let prior = *slot;
            *slot = expires_at;
            let count = self.active.len();
            return Ok(CapacityAcquire {
                active: count,
                soft_exceeded: self.limits.soft_limit > 0 && count >= self.limits.soft_limit,
                expires_at,
                prior_expires_at: Some(prior),
            });
        }

        if self.active.len() >= self.limits.hard_limit {
            return Err(CapacityError::HardLimitReached {
                active: self.active.len(),
                hard_limit: self.limits.hard_limit,
                retry_after_secs: self.limits.retry_after_secs,
            });
        }

        self.active.insert(jti.to_string(), expires_at);
        let count = self.active.len();
        Ok(CapacityAcquire {
            active: count,
            soft_exceeded: self.limits.soft_limit > 0 && count >= self.limits.soft_limit,
            expires_at,
            prior_expires_at: None,
        })
    }

    /// Renew an existing active slot (e.g. WT `lease_renew`) without double-counting.
    ///
    /// If the slot already expired, attempts to re-acquire it under the hard cap.
    pub fn renew(&mut self, jti: &str, now: Instant) -> Result<CapacityAcquire, CapacityError> {
        self.try_acquire(jti, now)
    }

    /// Roll back a failed renewal to its prior expiration (or remove if newly re-acquired).
    ///
    /// Performs a compare-and-swap check against `acquired_expires_at` so a slow failing renewal
    /// cannot overwrite or delete a slot that was already updated by a concurrent successful renewal.
    pub fn rollback_renew(
        &mut self,
        jti: &str,
        acquired_expires_at: Instant,
        prior_expires_at: Option<Instant>,
        now: Instant,
    ) -> usize {
        if self.active.get(jti).copied() == Some(acquired_expires_at) {
            match prior_expires_at {
                Some(prev) if prev > now => {
                    self.active.insert(jti.to_string(), prev);
                }
                _ => {
                    self.active.remove(jti);
                }
            }
        }
        self.purge_expired(now)
    }

    /// Release an active slot (e.g. rollback on CSR signing or write failure) and return the new count.
    pub fn release(&mut self, jti: &str, now: Instant) -> usize {
        self.active.remove(jti);
        self.purge_expired(now)
    }

    /// Return a consistent snapshot after purging expired allocations.
    pub fn snapshot(&mut self, now: Instant) -> CapacitySnapshot {
        let active = self.purge_expired(now);
        CapacitySnapshot {
            active,
            soft_limit: self.limits.soft_limit,
            hard_limit: self.limits.hard_limit,
            retry_after_secs: self.limits.retry_after_secs,
        }
    }
}

#[cfg(test)]
mod tests;
