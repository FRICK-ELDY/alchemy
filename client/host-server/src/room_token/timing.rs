//! Credential TTL arithmetic (pure; no I/O).
//!
//! Guarantees: soft refresh at 80% of TTL, hard expiry at full TTL; `expires_in=0` => no deadline.
//! Soft/hard due checks may use **Instant and/or wall clock** so a frozen monotonic clock
//! (VM pause) cannot skip refresh while JWT wall `exp` has passed.
//! Wall OR hard-close is **fail-closed for any wall jump forward** (NTP step as well as VM
//! resume) — Instant may still look valid; publish stops until refresh succeeds.
//! Wall `checked_add` overflow ⇒ treat as already due (`UNIX_EPOCH`), never as "unmonitored".
//! Non-guarantees: HTTP, token verification, worker scheduling.

use std::time::{Duration, Instant, SystemTime};

/// Soft refresh fraction of token TTL (match client x0021).
pub const TOKEN_REFRESH_FRACTION: f64 = 0.8;

/// Hint TTL when Room Token bypass omits `expires_in` (debug).
pub(super) const BYPASS_ROOM_TOKEN_TTL_HINT: u64 = 300;

/// Instant at which a token with `expires_in` should be refreshed, or `None` if TTL is 0.
pub fn refresh_deadline(expires_in: u64) -> Option<Instant> {
    if expires_in == 0 {
        return None;
    }
    let secs = ((expires_in as f64) * TOKEN_REFRESH_FRACTION).floor() as u64;
    Some(Instant::now() + Duration::from_secs(secs.max(1)))
}

/// Wall-clock soft refresh deadline (same fraction as [`refresh_deadline`]).
///
/// Overflow of `checked_add` ⇒ [`SystemTime::UNIX_EPOCH`] (already due), not `None`.
/// `None` is reserved for `expires_in=0` (no wall monitoring by design).
pub fn refresh_deadline_wall(expires_in: u64) -> Option<SystemTime> {
    if expires_in == 0 {
        return None;
    }
    let secs = ((expires_in as f64) * TOKEN_REFRESH_FRACTION).floor() as u64;
    Some(
        SystemTime::now()
            .checked_add(Duration::from_secs(secs.max(1)))
            .unwrap_or(SystemTime::UNIX_EPOCH),
    )
}

/// Instant at which a token with `expires_in` is fully expired (hard), or `None` if TTL is 0.
pub fn hard_expire_deadline(expires_in: u64) -> Option<Instant> {
    if expires_in == 0 {
        return None;
    }
    Some(Instant::now() + Duration::from_secs(expires_in))
}

/// Wall-clock hard expiry (full TTL).
///
/// Overflow ⇒ [`SystemTime::UNIX_EPOCH`] (already due); same contract as [`refresh_deadline_wall`].
pub fn hard_expire_deadline_wall(expires_in: u64) -> Option<SystemTime> {
    if expires_in == 0 {
        return None;
    }
    Some(
        SystemTime::now()
            .checked_add(Duration::from_secs(expires_in))
            .unwrap_or(SystemTime::UNIX_EPOCH),
    )
}

/// Earliest hard-expiry among candidates (`None` entries ignored).
pub fn earliest_hard_expire(candidates: &[Option<Instant>]) -> Option<Instant> {
    candidates.iter().flatten().copied().min()
}

/// Earliest wall hard-expiry among candidates (`None` entries ignored).
pub fn earliest_hard_expire_wall(candidates: &[Option<SystemTime>]) -> Option<SystemTime> {
    candidates.iter().flatten().copied().min()
}

/// Soft/hard due when **either** monotonic or wall clock says the deadline has passed.
pub fn deadline_due(
    now_mono: Instant,
    mono_at: Instant,
    now_wall: SystemTime,
    wall_at: Option<SystemTime>,
) -> bool {
    now_mono >= mono_at || wall_at.is_some_and(|at| now_wall >= at)
}

/// Optional soft deadline due (auth may be `None` for ParentBroker).
pub fn optional_deadline_due(
    now_mono: Instant,
    mono_at: Option<Instant>,
    now_wall: SystemTime,
    wall_at: Option<SystemTime>,
) -> bool {
    mono_at.is_some_and(|at| now_mono >= at) || wall_at.is_some_and(|at| now_wall >= at)
}

/// Publish gate: once hard-expired (mono **or** wall), publishing stops until a successful refresh.
pub fn publish_allowed_at(
    now: Instant,
    hard_expire_at: Option<Instant>,
    currently_allowed: bool,
) -> bool {
    currently_allowed && !matches!(hard_expire_at, Some(at) if now >= at)
}

/// Publish gate with wall-clock hard expiry.
///
/// Wall OR Instant: either clock past hard deadline stops publish. Covers VM pause (Instant
/// frozen) **and** wall jumps forward (NTP); not scoped to pause-only. Fail-closed until refresh.
pub fn publish_allowed_dual(
    now_mono: Instant,
    hard_mono: Option<Instant>,
    now_wall: SystemTime,
    hard_wall: Option<SystemTime>,
    currently_allowed: bool,
) -> bool {
    currently_allowed
        && !matches!(hard_mono, Some(at) if now_mono >= at)
        && !matches!(hard_wall, Some(at) if now_wall >= at)
}

pub(super) fn hard_expire_or_hint(expires_in: u64, hint_secs: u64) -> Instant {
    hard_expire_deadline(expires_in)
        .unwrap_or_else(|| Instant::now() + Duration::from_secs(hint_secs))
}

pub(super) fn hard_expire_wall_or_hint(expires_in: u64, hint_secs: u64) -> SystemTime {
    // `expires_in=0` → hint; overflow inside deadline helpers → UNIX_EPOCH (already due).
    hard_expire_deadline_wall(expires_in).unwrap_or_else(|| {
        SystemTime::now()
            .checked_add(Duration::from_secs(hint_secs))
            .unwrap_or(SystemTime::UNIX_EPOCH)
    })
}

pub(super) fn refresh_deadline_or_hint(expires_in: u64, hint_secs: u64) -> Instant {
    refresh_deadline(expires_in).unwrap_or_else(|| Instant::now() + Duration::from_secs(hint_secs))
}

pub(super) fn refresh_deadline_wall_or_hint(expires_in: u64, hint_secs: u64) -> SystemTime {
    refresh_deadline_wall(expires_in).unwrap_or_else(|| {
        SystemTime::now()
            .checked_add(Duration::from_secs(hint_secs))
            .unwrap_or(SystemTime::UNIX_EPOCH)
    })
}

/// `now + dur` without `Add` panic on overflow; overflow ⇒ [`SystemTime::UNIX_EPOCH`] (due).
pub fn wall_after(dur: Duration) -> SystemTime {
    SystemTime::now()
        .checked_add(dur)
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_deadline_none_when_ttl_zero() {
        assert!(refresh_deadline(0).is_none());
        assert!(refresh_deadline_wall(0).is_none());
    }

    #[test]
    fn refresh_deadline_at_80_percent() {
        let start = Instant::now();
        let at = refresh_deadline(100).expect("ttl>0");
        let delta = at.duration_since(start);
        assert!(delta >= Duration::from_secs(79) && delta <= Duration::from_secs(81));
    }

    #[test]
    fn hard_expire_deadline_full_ttl() {
        let start = Instant::now();
        let at = hard_expire_deadline(100).expect("ttl>0");
        let delta = at.duration_since(start);
        assert!(delta >= Duration::from_secs(99) && delta <= Duration::from_secs(101));
        assert!(hard_expire_deadline(0).is_none());
    }

    #[test]
    fn earliest_hard_expire_picks_min() {
        let a = Instant::now() + Duration::from_secs(10);
        let b = Instant::now() + Duration::from_secs(5);
        assert_eq!(earliest_hard_expire(&[Some(a), None, Some(b)]), Some(b));
        assert!(earliest_hard_expire(&[None, None]).is_none());
    }

    #[test]
    fn publish_allowed_clears_after_hard_expiry() {
        let now = Instant::now();
        assert!(publish_allowed_at(
            now,
            Some(now + Duration::from_secs(1)),
            true
        ));
        assert!(!publish_allowed_at(
            now,
            Some(now - Duration::from_millis(1)),
            true
        ));
        assert!(!publish_allowed_at(
            now,
            Some(now + Duration::from_secs(60)),
            false
        ));
        assert!(publish_allowed_at(now, None, true));
    }

    #[test]
    fn deadline_due_when_wall_passes_even_if_mono_future() {
        let now_mono = Instant::now();
        let mono_future = now_mono + Duration::from_secs(3600);
        let now_wall = SystemTime::now();
        let wall_past = now_wall - Duration::from_secs(1);
        assert!(deadline_due(
            now_mono,
            mono_future,
            now_wall,
            Some(wall_past)
        ));
        assert!(!deadline_due(
            now_mono,
            mono_future,
            now_wall,
            Some(now_wall + Duration::from_secs(60))
        ));
        assert!(!deadline_due(now_mono, mono_future, now_wall, None));
    }

    #[test]
    fn publish_allowed_dual_clears_on_wall_hard_expiry() {
        let now_mono = Instant::now();
        let mono_future = now_mono + Duration::from_secs(3600);
        let now_wall = SystemTime::now();
        let wall_past = now_wall - Duration::from_secs(1);
        assert!(!publish_allowed_dual(
            now_mono,
            Some(mono_future),
            now_wall,
            Some(wall_past),
            true
        ));
        assert!(publish_allowed_dual(
            now_mono,
            Some(mono_future),
            now_wall,
            Some(now_wall + Duration::from_secs(60)),
            true
        ));
    }

    #[test]
    fn wall_deadline_none_only_when_ttl_zero_not_on_overflow_path() {
        // expires_in=0 ⇒ no monitoring; positive TTL always Some (overflow → UNIX_EPOCH).
        assert!(refresh_deadline_wall(0).is_none());
        assert!(hard_expire_deadline_wall(0).is_none());
        let soft = refresh_deadline_wall(60).expect("ttl>0");
        let hard = hard_expire_deadline_wall(60).expect("ttl>0");
        assert!(soft > SystemTime::UNIX_EPOCH);
        assert!(hard > SystemTime::UNIX_EPOCH);
        let before = SystemTime::now();
        let hinted = refresh_deadline_wall_or_hint(0, 10);
        let after = wall_after(Duration::from_secs(10));
        assert!(hinted >= before);
        assert!(hinted <= after + Duration::from_secs(1));
    }

    #[test]
    fn wall_after_uses_checked_add() {
        let t = wall_after(Duration::from_secs(15));
        assert!(t > SystemTime::UNIX_EPOCH);
        // Duration::MAX would overflow → UNIX_EPOCH (fail-closed due).
        assert_eq!(wall_after(Duration::MAX), SystemTime::UNIX_EPOCH);
    }
}
