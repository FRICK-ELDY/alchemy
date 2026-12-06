//! Background refresh of the friend cache while a room is joined (x0152).
//!
//! Guarantees:
//! - One thread per voice generation: it stops when the [`crate::voice_control::VoiceControl`]
//!   lifecycle moves on (Leave / sign-out / a newer room bus), so it never outlives its room.
//! - A refresh runs when the peer set **changed** (join / leave: new peers are unconfirmed until
//!   answered, i.e. non-friends) or the answer is older than [`REFRESH_EVERY`]; attempts are
//!   spaced by at least [`MIN_GAP`], and failures back off by [`ERROR_BACKOFF`].
//! - A result is committed only if the cache was not cleared since the fetch began
//!   ([`crate::friend_cache::FriendCache::commit`]), and only after **every** batch succeeded.
//! - The thread never touches audio, Zenoh, or the UI; failures are logged as a count-free
//!   one-liner (no ids, no token).
//!
//! Non-guarantees: learning of a relation change before the next refresh, token refresh (it reads
//! whatever access token the room's refresh loop keeps in `SharedState::auth`), and offline
//! operation (no network = the answer expires and everyone reads as a non-friend).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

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
        .presence_peer_sessions
        .lock()
        .map(|g| g.keys().cloned().collect())
        .unwrap_or_default()
}

fn run(shared: &SharedState, generation: u64) {
    let mut last_set: BTreeSet<String> = BTreeSet::new();
    let mut last_attempt: Option<Instant> = None;
    let mut backoff_until: Option<Instant> = None;
    while shared.voice.control.lifecycle() == generation {
        thread::sleep(POLL);
        let now = Instant::now();
        let peers = current_peers(shared);
        if peers.is_empty() {
            last_set.clear();
            continue;
        }
        if backoff_until.is_some_and(|t| now < t)
            || last_attempt.is_some_and(|t| now.duration_since(t) < MIN_GAP)
        {
            continue;
        }
        let stale = shared
            .voice
            .control
            .friends
            .age(now)
            .is_none_or(|a| a >= REFRESH_EVERY);
        if peers == last_set && !stale {
            continue;
        }
        last_attempt = Some(now);
        match refresh_once(shared, &peers) {
            Ok(()) => {
                last_set = peers;
                backoff_until = None;
            }
            Err(err) => {
                log::debug!("friend refresh failed: {err:#}");
                backoff_until = Some(Instant::now() + ERROR_BACKOFF);
            }
        }
    }
    log::debug!("friend refresh thread stopped");
}

/// One complete lookup of `peers`; commits only a full answer.
fn refresh_once(shared: &SharedState, peers: &BTreeSet<String>) -> Result<()> {
    let token = shared
        .auth
        .lock()
        .ok()
        .and_then(|g| g.access_token.clone())
        .context("no access token")?;
    let ids: Vec<String> = peers.iter().cloned().collect();
    let started = shared.voice.control.friends.begin_fetch();
    let friends = social_api::friends_among(&shared.get_auth_url(), &token, &ids)?;
    // `false` = Leave / sign-out ran meanwhile: the answer belongs to a finished room.
    let _ = shared
        .voice
        .control
        .friends
        .commit(started, &ids, &friends, Instant::now());
    Ok(())
}
