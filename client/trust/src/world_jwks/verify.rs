//! Cache-only RS256 JWT verification, TTL gates, and cooldown refresh kicks (x0044).

use anyhow::{anyhow, Context, Result};
use jsonwebtoken::{decode, decode_header, Validation};
use serde::de::DeserializeOwned;
use std::time::Instant;

use super::{WorldJwks, JWKS_HARD_TTL, JWKS_SOFT_TTL, UNKNOWN_KID_COOLDOWN};

impl WorldJwks {
    /// True when decode can succeed without HTTP: non-empty and not hard-stale (x0044 / #306).
    ///
    /// Soft-stale still returns true (SWR). On hard-stale this is **intentionally impure**: same
    /// side effects as [`Self::decode_claims`] (metrics `inc_jwks_hard_stale` +
    /// [`Self::kick_refresh_hard_stale`] with cooldown) so cold-join Manifest GET skips the short
    /// query budget **and** still arms background refresh instead of waiting for a later decode.
    pub fn has_usable_keys(&self) -> bool {
        let Ok(cache) = self.cache.read() else {
            return false;
        };
        let Some(fetched_at) = cache.fetched_at else {
            return false;
        };
        if cache.keys.is_empty() {
            return false;
        }
        if fetched_at.elapsed() > JWKS_HARD_TTL {
            drop(cache);
            // Parity with decode_claims hard-stale branch (not a pure predicate).
            self.with_metrics(|m| m.inc_jwks_hard_stale());
            self.kick_refresh_hard_stale();
            return false;
        }
        true
    }

    /// Decode RS256 JWT claims from cache only (no HTTP). Soft-stale still accepts (SWR);
    /// hard-stale / unknown kid reject and kick background refresh (x0044).
    pub fn decode_claims<T: DeserializeOwned>(
        &self,
        token: &str,
        validation: &Validation,
    ) -> Result<T> {
        let header = decode_header(token).context("JWT header")?;
        let kid = header.kid.ok_or_else(|| anyhow!("JWT missing kid"))?;

        {
            let cache = self.cache.read().unwrap_or_else(|p| p.into_inner());
            // Intentional: no kick_refresh on empty (host parity). Startup bg refresh /
            // explicit refresh populates the cache; decode fails closed while empty.
            let Some(fetched_at) = cache.fetched_at else {
                return Err(anyhow!("JWKS cache empty; call refresh before decode"));
            };
            if cache.keys.is_empty() {
                return Err(anyhow!("JWKS cache empty; call refresh before decode"));
            }
            let age = fetched_at.elapsed();
            if age > JWKS_HARD_TTL {
                drop(cache);
                self.with_metrics(|m| m.inc_jwks_hard_stale());
                self.kick_refresh_hard_stale();
                return Err(anyhow!(
                    "JWKS cache hard-stale (age > {}s); refresh required (x0044)",
                    JWKS_HARD_TTL.as_secs()
                ));
            }
            if age > JWKS_SOFT_TTL {
                drop(cache);
                self.request_refresh();
            }
        }

        if !self.has_kid(&kid) {
            self.kick_refresh_unknown_kid();
            return Err(anyhow!("unknown kid: {kid}"));
        }

        self.decode_with_cached_kid(token, &kid, validation)
            .with_context(|| format!("RS256 verify (kid={kid})"))
    }

    fn has_kid(&self, kid: &str) -> bool {
        let cache = self.cache.read().unwrap_or_else(|p| p.into_inner());
        cache.keys.contains_key(kid)
    }

    fn decode_with_cached_kid<T: DeserializeOwned>(
        &self,
        token: &str,
        kid: &str,
        validation: &Validation,
    ) -> Result<T> {
        let cache = self.cache.read().unwrap_or_else(|p| p.into_inner());
        let key = cache
            .keys
            .get(kid)
            .ok_or_else(|| anyhow!("unknown kid: {kid}"))?;
        Ok(decode::<T>(token, key, validation)
            .context("RS256 verify")?
            .claims)
    }

    fn kick_refresh_unknown_kid(&self) {
        {
            let mut cache = self.cache.write().unwrap_or_else(|p| p.into_inner());
            if let Some(last) = cache.last_unknown_kid_kick {
                if last.elapsed() < UNKNOWN_KID_COOLDOWN {
                    return;
                }
            }
            cache.last_unknown_kid_kick = Some(Instant::now());
        }
        self.request_refresh();
    }

    fn kick_refresh_hard_stale(&self) {
        {
            let mut cache = self.cache.write().unwrap_or_else(|p| p.into_inner());
            if let Some(last) = cache.last_hard_stale_kick {
                if last.elapsed() < UNKNOWN_KID_COOLDOWN {
                    return;
                }
            }
            cache.last_hard_stale_kick = Some(Instant::now());
        }
        self.request_refresh();
    }

    /// Test-only: inject a key so verify works without HTTP.
    #[cfg(test)]
    pub fn insert_decoding_key_for_test(&self, kid: &str, key: jsonwebtoken::DecodingKey) {
        let mut cache = self.cache.write().unwrap_or_else(|p| p.into_inner());
        cache.keys.insert(kid.to_string(), key);
        cache.fetched_at = Some(Instant::now());
    }

    /// Test-only: age the JWKS cache (for soft/hard stale tests).
    #[cfg(test)]
    pub fn set_fetched_at_age_for_test(&self, age: std::time::Duration) {
        let mut cache = self.cache.write().unwrap_or_else(|p| p.into_inner());
        if let Some(ts) = Instant::now().checked_sub(age) {
            cache.fetched_at = Some(ts);
        }
    }

    /// Test-only: unknown-kid kick timestamp (cooldown assertions).
    #[cfg(test)]
    pub(super) fn last_unknown_kid_kick_for_test(&self) -> Option<Instant> {
        self.cache
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .last_unknown_kid_kick
    }

    /// Test-only: true while a fetch for the current generation is in flight.
    #[cfg(test)]
    pub(super) fn is_refresh_in_flight_for_test(&self) -> bool {
        let target = self.target.lock().unwrap_or_else(|p| p.into_inner());
        target.in_flight_generation == Some(target.generation)
    }
}
