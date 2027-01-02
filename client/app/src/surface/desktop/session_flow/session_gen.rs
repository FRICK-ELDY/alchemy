//! Session generation fence and mTLS/Zenoh reopen backoff (s-1217).
//!
//! Guarantees: a result tagged with a stale generation is never applied, so Leave / cancel
//! cannot resurrect a connection. Failed reopen waits an exponential delay before the next
//! attempt. Non-guarantees: cancelling the worker thread itself (the worker runs to
//! completion; the UI drops the stale outcome and closes any returned Zenoh session).

use std::time::{Duration, Instant};

/// First retry delay after a failed joined-session reopen.
pub(in crate::surface::desktop) const REOPEN_BACKOFF_BASE: Duration = Duration::from_millis(200);
/// Cap for exponential reopen backoff.
pub(in crate::surface::desktop) const REOPEN_BACKOFF_MAX: Duration = Duration::from_secs(8);

/// True when `result_gen` is still the live session generation.
pub(in crate::surface::desktop) fn session_result_is_current(
    current: u64,
    result_gen: u64,
) -> bool {
    current == result_gen
}

/// Delay before retry `attempt` (0 = first failure → base delay).
pub(in crate::surface::desktop) fn reopen_backoff_delay(attempt: u32) -> Duration {
    let shift = attempt.min(16);
    let millis = REOPEN_BACKOFF_BASE
        .as_millis()
        .saturating_mul(1u128 << shift);
    let capped = millis.min(REOPEN_BACKOFF_MAX.as_millis());
    Duration::from_millis(capped as u64)
}

/// UI-side reopen retry clock. `next_at == None` means a retry may start immediately.
#[derive(Debug, Default, Clone)]
pub(in crate::surface::desktop) struct ReopenBackoff {
    attempt: u32,
    next_at: Option<Instant>,
}

impl ReopenBackoff {
    pub(in crate::surface::desktop) fn reset(&mut self) {
        self.attempt = 0;
        self.next_at = None;
    }

    pub(in crate::surface::desktop) fn should_attempt(&self, now: Instant) -> bool {
        match self.next_at {
            Some(at) => now >= at,
            None => true,
        }
    }

    pub(in crate::surface::desktop) fn on_failure(&mut self, now: Instant) {
        let delay = reopen_backoff_delay(self.attempt);
        self.attempt = self.attempt.saturating_add(1);
        self.next_at = Some(now + delay);
    }

    pub(in crate::surface::desktop) fn on_success(&mut self) {
        self.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_generation_is_rejected_after_cancel() {
        let live = 4;
        assert!(session_result_is_current(live, 4));
        let after_leave = live.wrapping_add(1);
        assert!(
            !session_result_is_current(after_leave, 4),
            "Leave/cancel must drop the in-flight bind/rejoin/kick/reopen result"
        );
        assert!(session_result_is_current(after_leave, after_leave));
    }

    #[test]
    fn invalidate_rejects_in_flight_bind_generation() {
        let mut session = super::super::session_worker::SessionAsync::start();
        let in_flight = session.gen;
        session.invalidate();
        assert!(
            !session_result_is_current(session.gen, in_flight),
            "Leave/cancel must drop the in-flight bind result"
        );
        assert!(session_result_is_current(session.gen, session.gen));
    }

    #[test]
    fn invalidate_does_not_drop_in_flight_leave() {
        let mut session = super::super::session_worker::SessionAsync::start();
        session.leave_in_flight = true;
        session.clear_auth_on_leave = true;
        let gen = session.gen;
        session.invalidate();
        assert_eq!(session.gen, gen, "Leave teardown must keep its generation");
        assert!(session.leave_in_flight);
        assert!(session.clear_auth_on_leave);
        assert!(!session.prepare_for_enter());
    }

    #[test]
    fn invalidate_keeps_bind_flag_until_worker_returns() {
        let mut session = super::super::session_worker::SessionAsync::start();
        session.bind_in_flight = true;
        session.invalidate();
        assert!(
            session.bind_in_flight,
            "Leave during bind must wait for the worker-held Zenoh"
        );
        assert!(!session.prepare_for_enter());
    }

    #[test]
    fn kick_in_flight_blocks_prepare_for_enter() {
        let mut session = super::super::session_worker::SessionAsync::start();
        session.kick_in_flight = true;
        assert!(!session.prepare_for_enter());
        assert!(session.kick_in_flight);
    }

    #[test]
    fn invalidate_does_not_advance_generation_during_kick() {
        let mut session = super::super::session_worker::SessionAsync::start();
        session.kick_in_flight = true;
        let gen = session.gen;
        session.invalidate();
        assert_eq!(
            session.gen, gen,
            "Kick in flight must keep generation so evict stays fenced"
        );
        assert!(session.kick_in_flight);
        assert!(!session.prepare_for_enter());
    }

    #[test]
    fn reopen_backoff_grows_and_blocks_immediate_retry() {
        let t0 = Instant::now();
        let mut backoff = ReopenBackoff::default();
        assert!(backoff.should_attempt(t0));

        backoff.on_failure(t0);
        assert!(
            !backoff.should_attempt(t0),
            "a failed reopen must not retry on the same frame"
        );
        assert!(!backoff.should_attempt(t0 + Duration::from_millis(199)));
        assert!(backoff.should_attempt(t0 + REOPEN_BACKOFF_BASE));

        let first = reopen_backoff_delay(0);
        let second = reopen_backoff_delay(1);
        let third = reopen_backoff_delay(2);
        assert_eq!(first, REOPEN_BACKOFF_BASE);
        assert!(
            second > first,
            "backoff must grow: {first:?} then {second:?}"
        );
        assert!(
            third > second,
            "backoff must keep growing: {second:?} then {third:?}"
        );
        assert_eq!(reopen_backoff_delay(32), REOPEN_BACKOFF_MAX);

        backoff.on_failure(t0 + first);
        assert!(!backoff.should_attempt(t0 + first + Duration::from_millis(1)));
        assert!(backoff.should_attempt(t0 + first + second));

        backoff.on_success();
        assert!(backoff.should_attempt(t0));
    }
}
