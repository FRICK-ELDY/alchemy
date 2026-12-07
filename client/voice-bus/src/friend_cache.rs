//! Friend-relation cache for the personal-space shield (x0152).
//!
//! Guarantees:
//! - **Fail-closed**: [`FriendCache::trust`] answers [`PeerTrust::Friend`] only for a `sub` that the
//!   auth server confirmed as an accepted friend **and** only while the answer is younger than
//!   [`MAX_AGE`]. Not fetched yet, expired, cleared, errored, unknown `sub`, or a peer that joined
//!   after the last fetch all read as [`PeerTrust::NonFriend`] (the shield then applies).
//!   A failed refresh never extends the lifetime of an older answer, so a friendship that was
//!   removed cannot keep a stale "friend" exemption alive past [`MAX_AGE`].
//! - A fetch result is accepted only if it was started after the last [`FriendCache::clear`]
//!   (sign-out / account switch / Leave): a slow response of the previous account or room cannot
//!   repopulate the cache.
//! - Only the viewer's own relation to the **queried** ids is stored (`friends ⊆ queried`).
//! - [`FriendCache::trust`] takes one short lock and allocates nothing (audio tick / render safe).
//!
//! Non-guarantees: that the relation is current within [`MAX_AGE`] (a removed friend keeps the
//! exemption until the next refresh or expiry), HTTP itself and refresh scheduling (the client's
//! `social_api` / `friend_refresh`), and any claim about third-party relations.

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use alchemy_audio_core::shield::PeerTrust;

/// How long a confirmed answer stays usable. The refresher runs well inside this window
/// (the client's `friend_refresh::REFRESH_EVERY`), so a healthy client never sees the cache expire.
pub const MAX_AGE: Duration = Duration::from_secs(90);

/// Most ids one lookup carries (mirror of `Auth.Social.max_friends_lookup/0`).
pub const MAX_QUERY: usize = 64;

/// Upper bound of remembered friends (a room holds at most this many peers anyway).
const MAX_FRIENDS: usize = 256;

#[derive(Debug, Default)]
struct Inner {
    friends: HashSet<String>,
    fetched_at: Option<Instant>,
    /// Bumped by [`FriendCache::clear`]; a fetch commits only under the token it started with.
    generation: u64,
}

/// Opaque proof of "this fetch started under this generation".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchToken(u64);

#[derive(Debug, Default)]
pub struct FriendCache {
    inner: Mutex<Inner>,
}

impl FriendCache {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        // Plain data: a poisoned lock still holds a consistent set.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Relation of `sub` to the local user at `now` (fail-closed, see module docs).
    pub fn trust(&self, sub: &str, now: Instant) -> PeerTrust {
        let g = self.inner();
        let fresh = g
            .fetched_at
            .is_some_and(|t| now.saturating_duration_since(t) <= MAX_AGE);
        if fresh && g.friends.contains(sub) {
            PeerTrust::Friend
        } else {
            PeerTrust::NonFriend
        }
    }

    /// Whether a confirmed answer younger than [`MAX_AGE`] exists.
    pub fn is_fresh(&self, now: Instant) -> bool {
        self.inner()
            .fetched_at
            .is_some_and(|t| now.saturating_duration_since(t) <= MAX_AGE)
    }

    /// Age of the held answer (`None` = nothing fetched).
    pub fn age(&self, now: Instant) -> Option<Duration> {
        self.inner()
            .fetched_at
            .map(|t| now.saturating_duration_since(t))
    }

    /// Start a fetch. Commit with the returned token; it goes stale on [`Self::clear`].
    pub fn begin_fetch(&self) -> FetchToken {
        FetchToken(self.inner().generation)
    }

    /// Store a **complete** answer (all batches succeeded): `friends` restricted to `queried`.
    /// Returns `false` (nothing stored) when [`Self::clear`] ran after the fetch started.
    pub fn commit(
        &self,
        token: FetchToken,
        queried: &[String],
        friends: &[String],
        now: Instant,
    ) -> bool {
        let mut g = self.inner();
        if g.generation != token.0 {
            return false;
        }
        let asked: HashSet<&str> = queried.iter().map(String::as_str).collect();
        g.friends = friends
            .iter()
            .filter(|f| asked.contains(f.as_str()))
            .take(MAX_FRIENDS)
            .cloned()
            .collect();
        g.fetched_at = Some(now);
        true
    }

    /// Forget everything and invalidate in-flight fetches (sign-out, account switch, Leave).
    pub fn clear(&self) {
        let mut g = self.inner();
        g.friends.clear();
        g.fetched_at = None;
        g.generation = g.generation.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn nothing_fetched_is_non_friend() {
        let c = FriendCache::default();
        let now = Instant::now();
        assert_eq!(c.trust("bob", now), PeerTrust::NonFriend);
        assert!(!c.is_fresh(now));
        assert_eq!(c.age(now), None);
    }

    #[test]
    fn confirmed_friend_is_friend_and_others_are_not() {
        let c = FriendCache::default();
        let t0 = Instant::now();
        let tok = c.begin_fetch();
        assert!(c.commit(tok, &s(&["bob", "carol"]), &s(&["bob"]), t0));
        assert_eq!(c.trust("bob", t0), PeerTrust::Friend);
        assert_eq!(c.trust("carol", t0), PeerTrust::NonFriend);
        assert_eq!(c.trust("dave", t0), PeerTrust::NonFriend, "joined later");
    }

    #[test]
    fn answer_expires_to_non_friend() {
        let c = FriendCache::default();
        let t0 = Instant::now();
        assert!(c.commit(c.begin_fetch(), &s(&["bob"]), &s(&["bob"]), t0));
        assert_eq!(c.trust("bob", t0 + MAX_AGE), PeerTrust::Friend, "boundary");
        let late = t0 + MAX_AGE + Duration::from_millis(1);
        assert_eq!(c.trust("bob", late), PeerTrust::NonFriend);
        assert!(!c.is_fresh(late));
    }

    #[test]
    fn a_failed_refresh_does_not_extend_the_old_answer() {
        // A failed fetch never calls `commit`: the timestamp stays where it was.
        let c = FriendCache::default();
        let t0 = Instant::now();
        assert!(c.commit(c.begin_fetch(), &s(&["bob"]), &s(&["bob"]), t0));
        let _failed = c.begin_fetch();
        assert_eq!(
            c.trust("bob", t0 + MAX_AGE + Duration::from_secs(1)),
            PeerTrust::NonFriend
        );
    }

    #[test]
    fn a_new_answer_replaces_the_old_one() {
        let c = FriendCache::default();
        let t0 = Instant::now();
        assert!(c.commit(c.begin_fetch(), &s(&["bob"]), &s(&["bob"]), t0));
        // bob was unfriended; the next complete answer drops him.
        assert!(c.commit(c.begin_fetch(), &s(&["bob"]), &[], t0));
        assert_eq!(c.trust("bob", t0), PeerTrust::NonFriend);
    }

    #[test]
    fn only_queried_ids_are_kept() {
        let c = FriendCache::default();
        let t0 = Instant::now();
        assert!(c.commit(c.begin_fetch(), &s(&["bob"]), &s(&["bob", "mallory"]), t0));
        assert_eq!(c.trust("mallory", t0), PeerTrust::NonFriend);
        assert_eq!(c.trust("bob", t0), PeerTrust::Friend);
    }

    #[test]
    fn clear_drops_answers_and_rejects_in_flight_fetches() {
        let c = FriendCache::default();
        let t0 = Instant::now();
        assert!(c.commit(c.begin_fetch(), &s(&["bob"]), &s(&["bob"]), t0));
        let in_flight = c.begin_fetch();
        c.clear();
        assert_eq!(c.trust("bob", t0), PeerTrust::NonFriend);
        // The previous account's slow response arrives after sign-out.
        assert!(!c.commit(in_flight, &s(&["bob"]), &s(&["bob"]), t0));
        assert_eq!(c.trust("bob", t0), PeerTrust::NonFriend);
        // A fetch started after the clear is fine.
        assert!(c.commit(c.begin_fetch(), &s(&["bob"]), &s(&["bob"]), t0));
        assert_eq!(c.trust("bob", t0), PeerTrust::Friend);
    }

    #[test]
    fn clock_going_backwards_is_not_fresh_forever() {
        let c = FriendCache::default();
        let t0 = Instant::now();
        let later = t0 + Duration::from_secs(5);
        assert!(c.commit(c.begin_fetch(), &s(&["bob"]), &s(&["bob"]), later));
        // `now` earlier than the stamp saturates to age 0 (fresh), never panics.
        assert_eq!(c.trust("bob", t0), PeerTrust::Friend);
    }
}
