//! Personal space glue (x0152): where peers stand → shield factors for voice and avatars.
//!
//! Guarantees:
//! - Distances are between the **local `user_root`** and the peer's `user_root` entity in the
//!   host-authoritative world table, read under one `world` lock. A missing pose (Presence not
//!   assigned yet, peer not in the frame yet) gives `None`: there is nothing rendered at that
//!   position either, so nothing is attenuated. A pose that is present but non-finite yields a
//!   non-finite distance, which the DSP treats as distance `0` (fail-closed).
//! - Avatar opacity uses the **same** friend trust, viewer tier and shield policy as the voice gain
//!   ([`VoiceControl::peer_shield`]); a locally **blocked** peer is fully hidden (`0.0`), a muted
//!   peer is not (mute is audio only).
//! - An entity that Presence does not map to a `sub` is treated as a non-friend, not blocked.
//!
//! Non-guarantees: the position of a peer whose entity the host has not published, per-frame
//! interpolation exactness (voice uses wire poses, rendering uses display poses), and the
//! collider pushing a body away (this only fades).

use std::time::Instant;

use crate::scene::{SharedState, LOCAL_USER_ROOT_UNSET};
use crate::voice_control::VoiceControl;

/// Avatar opacity (`0.0..=1.0`) for a peer already resolved to `sub` (if any).
///
/// `0.0` for a blocked peer regardless of distance; otherwise the proximity shield's
/// `avatar_opacity` (`1.0` when `distance_m` is `None`).
pub(crate) fn avatar_opacity_for(
    control: &VoiceControl,
    sub: Option<&str>,
    distance_m: Option<f32>,
    now: Instant,
) -> f32 {
    if let Some(sub) = sub {
        if control.peer_explicit(sub).blocked {
            return 0.0;
        }
    }
    // Unknown identity: friend status cannot be proven, so the cache answers NonFriend.
    control
        .peer_shield(sub.unwrap_or(""), distance_m, now)
        .avatar_opacity
}

impl SharedState {
    /// Meters between the local `user_root` and `entity_id` (wire poses). `None` if either is
    /// unknown.
    pub(crate) fn distance_to_entity_m(&self, entity_id: u32) -> Option<f32> {
        let local = self.local_user_root();
        if local == LOCAL_USER_ROOT_UNSET || local == entity_id {
            return None;
        }
        let world = self.world.lock().ok()?;
        let a = world.entities.get(&local)?;
        let b = world.entities.get(&entity_id)?;
        Some((a.position() - b.position()).length())
    }

    /// Opacity to draw the remote avatar `entity_id` with, given its current display distance to
    /// the local viewpoint. See the module docs for the rules.
    ///
    /// Allocation-free (called per avatar per frame): the `sub` is borrowed from the Presence map
    /// for the duration of the lookup. Lock order is Presence → voice policy → friend cache; no
    /// path takes them in the opposite order.
    pub(crate) fn avatar_opacity(&self, entity_id: u32, distance_m: f32) -> f32 {
        let control = &self.voice.control;
        let now = Instant::now();
        let distance = Some(distance_m);
        match self.presence_peer_sessions.lock() {
            Ok(peers) => {
                let sub = peers
                    .iter()
                    .find(|(_, p)| p.entity_id == entity_id)
                    .map(|(sub, _)| sub.as_str());
                avatar_opacity_for(control, sub, distance, now)
            }
            // Poisoned: identity unknown → treated as a non-friend (shield applies).
            Err(_) => avatar_opacity_for(control, None, distance, now),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::friend_cache::MAX_AGE;
    use crate::voice_control::SilenceReason;
    use std::time::Duration;

    fn befriend(c: &VoiceControl, sub: &str, now: Instant) {
        let tok = c.friends.begin_fetch();
        assert!(c
            .friends
            .commit(tok, &[sub.to_owned()], &[sub.to_owned()], now));
    }

    #[test]
    fn a_non_friend_fades_inside_the_threshold_and_not_at_conversation_distance() {
        let c = VoiceControl::default();
        let now = Instant::now();
        let near = avatar_opacity_for(&c, Some("bob"), Some(0.3), now);
        assert!(near > 0.0 && near < 1.0, "fading: {near}");
        assert_eq!(avatar_opacity_for(&c, Some("bob"), Some(0.0), now), 0.0);
        assert_eq!(avatar_opacity_for(&c, Some("bob"), Some(1.0), now), 1.0);
        assert_eq!(avatar_opacity_for(&c, Some("bob"), Some(0.6), now), 1.0);
    }

    #[test]
    fn a_friend_never_fades_until_the_answer_expires() {
        let c = VoiceControl::default();
        let now = Instant::now();
        befriend(&c, "bob", now);
        assert_eq!(avatar_opacity_for(&c, Some("bob"), Some(0.0), now), 1.0);
        let late = now + MAX_AGE + Duration::from_secs(1);
        assert_eq!(
            avatar_opacity_for(&c, Some("bob"), Some(0.0), late),
            0.0,
            "expired answer: fail-closed to non-friend"
        );
    }

    #[test]
    fn a_blocked_peer_is_hidden_at_any_distance_but_a_muted_one_is_not() {
        let c = VoiceControl::default();
        let now = Instant::now();
        befriend(&c, "bob", now);
        c.silence("bob", SilenceReason::Muted);
        assert_eq!(avatar_opacity_for(&c, Some("bob"), Some(5.0), now), 1.0);
        c.silence("bob", SilenceReason::Blocked);
        assert_eq!(avatar_opacity_for(&c, Some("bob"), Some(5.0), now), 0.0);
        c.restore("bob", SilenceReason::Blocked);
        assert_eq!(avatar_opacity_for(&c, Some("bob"), Some(5.0), now), 1.0);
    }

    #[test]
    fn unmapped_entities_are_treated_as_non_friends() {
        let c = VoiceControl::default();
        let now = Instant::now();
        assert_eq!(avatar_opacity_for(&c, None, Some(0.0), now), 0.0);
        assert_eq!(avatar_opacity_for(&c, None, Some(2.0), now), 1.0);
        assert_eq!(avatar_opacity_for(&c, None, None, now), 1.0);
    }

    #[test]
    fn minor_lock_keeps_the_fade_even_if_the_shield_was_switched_off() {
        let c = VoiceControl::default();
        let now = Instant::now();
        c.set_shield_enabled(false);
        assert_eq!(avatar_opacity_for(&c, Some("bob"), Some(0.0), now), 0.0);
        c.set_viewer_tier(crate::content_rating::AgeTier::Adult);
        assert_eq!(avatar_opacity_for(&c, Some("bob"), Some(0.0), now), 1.0);
    }
}
