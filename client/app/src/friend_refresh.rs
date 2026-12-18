//! Background refresh of the friend cache while a room is joined (x0152).
//!
//! Guarantees:
//! - One thread per voice generation: it stops when the [`crate::voice::control::VoiceControl`]
//!   lifecycle moves on (Leave / sign-out / a newer room bus), so it never outlives its room
//!   (a thread started after a racing Leave stops at the next room's bus start and, with no peers
//!   or no token, does nothing in between).
//! - A refresh runs when the peer set **changed** (join / leave: new peers are unconfirmed until
//!   answered, i.e. non-friends) or the answer is older than [`REFRESH_EVERY`]; attempts are
//!   spaced by at least [`MIN_GAP`], and failures back off by [`ERROR_BACKOFF`] (see [`Pacer`]).
//! - The fetch token is taken **before** the peer set and access token are read, and a result is
//!   committed only if the cache was not cleared since then
//!   ([`crate::friend_cache::FriendCache::commit`]) and only after **every** batch succeeded; an
//!   answer for another account or room can therefore never be committed.
//! - The thread never touches audio, Zenoh, or the UI; failures are logged as a one-liner
//!   (no ids, no token). Without an access token (guest) it makes no request at all.
//!
//! Non-guarantees: learning of a relation change before the next refresh, token refresh (it reads
//! whatever access token the room's refresh loop keeps in `SharedState::auth`), and offline
//! operation (no network = the answer expires and everyone reads as a non-friend).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::friend_cache::FetchToken;
use crate::scene::SharedState;
use crate::social_api;

/// How often a still-current answer is renewed (well inside [`crate::friend_cache::MAX_AGE`]).
pub const REFRESH_EVERY: Duration = Duration::from_secs(20);
/// Minimum spacing between attempts, so a burst of Presence updates costs one request.
pub const MIN_GAP: Duration = Duration::from_secs(2);
/// Wait after a failed attempt.
pub const ERROR_BACKOFF: Duration = Duration::from_secs(5);
/// Lifecycle poll cadence (also the latency of noticing a peer-set change).
const POLL: Duration = Duration::from_millis(500);

/// When to attempt the next refresh. Pure (clock and peers are passed in) so the schedule can be
/// tested without a thread or a server.
#[derive(Debug, Default)]
struct Pacer {
    last_set: BTreeSet<String>,
    last_attempt: Option<Instant>,
    backoff_until: Option<Instant>,
}

impl Pacer {
    /// Should a lookup of `peers` start now? `age` is the age of the cache's current answer.
    fn due(&self, now: Instant, peers: &BTreeSet<String>, age: Option<Duration>) -> bool {
        if peers.is_empty() {
            return false;
        }
        if self.backoff_until.is_some_and(|t| now < t)
            || self
                .last_attempt
                .is_some_and(|t| now.saturating_duration_since(t) < MIN_GAP)
        {
            return false;
        }
        let stale = age.is_none_or(|a| a >= REFRESH_EVERY);
        *peers != self.last_set || stale
    }

    fn started(&mut self, now: Instant) {
        self.last_attempt = Some(now);
    }

    /// The whole lookup succeeded: `peers` is now covered.
    fn succeeded(&mut self, peers: BTreeSet<String>) {
        self.last_set = peers;
        self.backoff_until = None;
    }

    /// The lookup failed: keep the old coverage (so the next attempt retries) and wait.
    fn failed(&mut self, now: Instant) {
        self.backoff_until = Some(now + ERROR_BACKOFF);
    }

    /// Nobody is here: forget the coverage so the next arrival triggers a lookup.
    fn emptied(&mut self) {
        self.last_set.clear();
    }
}

/// Start the refresher for the voice generation that is current right now.
pub(crate) fn spawn(shared: Arc<SharedState>) -> Result<()> {
    let generation = shared.voice.control.lifecycle();
    thread::Builder::new()
        .name("friend-refresh".into())
        .spawn(move || run(&shared, generation))
        .map(|_| ())
        .context("spawn friend refresh thread")
}

fn current_peers(shared: &SharedState) -> BTreeSet<String> {
    shared
        .presence_peer_entities
        .lock()
        .map(|g| g.keys().cloned().collect())
        .unwrap_or_default()
}

fn access_token(shared: &SharedState) -> Option<String> {
    shared.auth.lock().ok().and_then(|g| g.access_token.clone())
}

fn run(shared: &SharedState, generation: u64) {
    let mut pacer = Pacer::default();
    while shared.voice.control.lifecycle() == generation {
        thread::sleep(POLL);
        let now = Instant::now();
        // First, so that anything read below can only be committed if no Leave / sign-out has
        // cleared the cache since.
        let started = shared.voice.control.friends.begin_fetch();
        let peers = current_peers(shared);
        if peers.is_empty() {
            pacer.emptied();
            continue;
        }
        let age = shared.voice.control.friends.age(now);
        if !pacer.due(now, &peers, age) {
            continue;
        }
        // Guest / signed out: no lookup (everyone stays a non-friend).
        let Some(token) = access_token(shared) else {
            continue;
        };
        pacer.started(now);
        match refresh_once(shared, started, now, &token, &peers) {
            Ok(()) => pacer.succeeded(peers),
            Err(err) => {
                log::debug!("friend refresh failed: {err:#}");
                pacer.failed(Instant::now());
            }
        }
    }
    log::debug!("friend refresh thread stopped");
}

/// One complete lookup of `peers`; commits only a full answer, stamped with the time the lookup
/// **started** (not finished) so a slow request never extends the 90 s trust window.
fn refresh_once(
    shared: &SharedState,
    started: FetchToken,
    started_at: Instant,
    token: &str,
    peers: &BTreeSet<String>,
) -> Result<()> {
    let ids: Vec<String> = peers.iter().cloned().collect();
    let friends = social_api::friends_among(&shared.get_auth_url(), token, &ids)?;
    // `false` = Leave / sign-out ran meanwhile: the answer belongs to a finished room.
    let _ = shared
        .voice
        .control
        .friends
        .commit(started, &ids, &friends, started_at);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(subs: &[&str]) -> BTreeSet<String> {
        subs.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn nothing_is_due_in_an_empty_room() {
        let p = Pacer::default();
        assert!(!p.due(Instant::now(), &BTreeSet::new(), None));
    }

    #[test]
    fn the_first_peers_are_looked_up_immediately() {
        let p = Pacer::default();
        assert!(p.due(Instant::now(), &set(&["bob"]), None));
    }

    #[test]
    fn a_covered_set_with_a_fresh_answer_is_left_alone() {
        let mut p = Pacer::default();
        let t0 = Instant::now();
        p.started(t0);
        p.succeeded(set(&["bob"]));
        let later = t0 + MIN_GAP + Duration::from_millis(1);
        assert!(!p.due(later, &set(&["bob"]), Some(Duration::from_secs(1))));
        assert!(
            p.due(later, &set(&["bob"]), Some(REFRESH_EVERY)),
            "an aging answer is renewed"
        );
        assert!(p.due(later, &set(&["bob"]), None), "no answer yet");
    }

    #[test]
    fn a_changed_peer_set_triggers_a_lookup_but_never_faster_than_min_gap() {
        let mut p = Pacer::default();
        let t0 = Instant::now();
        p.started(t0);
        p.succeeded(set(&["bob"]));
        let fresh = Some(Duration::from_secs(1));
        let joined = set(&["bob", "carol"]);
        assert!(
            !p.due(t0 + MIN_GAP - Duration::from_millis(1), &joined, fresh),
            "a burst of Presence updates costs one request"
        );
        assert!(p.due(t0 + MIN_GAP, &joined, fresh));
    }

    #[test]
    fn a_failure_backs_off_and_keeps_the_old_coverage() {
        let mut p = Pacer::default();
        let t0 = Instant::now();
        p.started(t0);
        p.succeeded(set(&["bob"]));
        let t1 = t0 + Duration::from_secs(30);
        p.started(t1);
        p.failed(t1);
        let joined = set(&["bob", "carol"]);
        assert!(!p.due(t1 + ERROR_BACKOFF - Duration::from_millis(1), &joined, None));
        assert!(p.due(t1 + ERROR_BACKOFF, &joined, None));
        // The failed attempt did not mark `carol` as covered.
        assert_eq!(p.last_set, set(&["bob"]));
    }

    #[test]
    fn leaving_forgets_the_coverage_so_the_next_arrival_is_looked_up() {
        let mut p = Pacer::default();
        let t0 = Instant::now();
        p.started(t0);
        p.succeeded(set(&["bob"]));
        p.emptied();
        let later = t0 + MIN_GAP;
        assert!(
            p.due(later, &set(&["bob"]), Some(Duration::from_secs(1))),
            "same peer re-joining is not assumed covered"
        );
    }
}
