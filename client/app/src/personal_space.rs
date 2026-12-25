//! Personal space glue (x0152): where peers stand → shield factors for voice and avatars.
//!
//! Guarantees:
//! - Distances are between the **local `user_root`** and the peer's `user_root` entity in the
//!   host-authoritative world table, read under one `world` lock. The peer ↔ entity mapping comes
//!   from every Presence assignment (`SharedState::presence_peer_entities`), so a peer is
//!   identified even before it announced a voice `session_pub`.
//! - **Fail-closed on position**: a missing pose (peer not in the frame yet, local pose not set,
//!   an entity id shared with the local one) is *not* "far away": [`VoiceControl::peer_shield`]
//!   treats it as touching, so a non-friend is silent / faded while the shield applies. Friends
//!   and adults who opted out are exempt; a minor cannot opt out. A non-finite pose is the same.
//! - Avatar opacity uses the **same** friend trust, viewer tier and shield policy as the voice gain
//!   ([`VoiceControl::peer_shield`]); a locally **blocked** peer is fully hidden (`0.0`), a muted
//!   peer is not (mute is audio only). **Safe Mode** (x0152 Phase 3) also hides non-friends
//!   (`0.0`) without writing block bits.
//! - An entity that Presence does not map to a `sub` is treated as a non-friend, not blocked.
//!
//! Non-guarantees: hiding a blocked peer before Presence has mapped its entity (a blocked peer
//! whose entity is not mapped yet is drawn like any non-friend, i.e. faded by distance),
//! per-frame interpolation exactness (voice uses wire poses, rendering uses display poses), and
//! the collider pushing a body away (this only fades).

use std::time::Instant;

use crate::scene::{SharedState, LOCAL_USER_ROOT_UNSET};
use crate::voice::control::{AudioLevelSnapshot, VoiceControl};

/// Avatar opacity (`0.0..=1.0`) for a peer already resolved to `sub` (if any).
///
/// `0.0` for a blocked peer or a non-friend under Safe Mode, regardless of distance; otherwise
/// the proximity shield's `avatar_opacity` (`0.0` for a non-friend when `distance_m` is `None`:
/// fail-closed).
pub(crate) fn avatar_opacity_for(
    control: &VoiceControl,
    sub: Option<&str>,
    distance_m: Option<f32>,
    now: Instant,
) -> f32 {
    let sub = sub.unwrap_or("");
    if control.peer_explicit(sub).blocked || control.safe_mode_hides(sub, now) {
        return 0.0;
    }
    // Unknown identity: friend status cannot be proven, so the cache answers NonFriend.
    control.peer_shield(sub, distance_m, now).avatar_opacity
}

impl SharedState {
    /// Meters between the local `user_root` and `entity_id` (wire poses). `None` if either is
    /// unknown (callers treat that as fail-closed, see the module docs).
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

    /// Meters to the Presence entity of `sub`; `None` if the peer is not mapped or either pose is
    /// unknown.
    pub(crate) fn distance_to_peer_m(&self, sub: &str) -> Option<f32> {
        let entity_id = self.presence_peer_entities.lock().ok()?.get(sub).copied()?;
        self.distance_to_entity_m(entity_id)
    }

    /// World positions of remote `user_root` entities for nameplates (x0152 Phase 2).
    ///
    /// Walks Presence peers (bounded) rather than every world entity. Uses display poses when
    /// available so the plate tracks what is drawn. Local root excluded.
    pub(crate) fn remote_nameplate_anchors(&self) -> Vec<(u32, glam::Vec3)> {
        let local_root = self.local_user_root();
        let ids: Vec<u32> = {
            let Ok(peers) = self.presence_peer_entities.lock() else {
                return Vec::new();
            };
            peers
                .values()
                .copied()
                .filter(|&id| {
                    crate::scene::is_user_root_entity(id)
                        && (local_root == crate::scene::LOCAL_USER_ROOT_UNSET || id != local_root)
                })
                .collect()
        };
        if ids.is_empty() {
            return Vec::new();
        }
        let wires: Vec<(u32, crate::scene::EntityPose)> = {
            let Ok(world) = self.world.lock() else {
                return Vec::new();
            };
            ids.into_iter()
                .filter_map(|id| world.entities.get(&id).map(|wire| (id, *wire)))
                .collect()
        };
        wires
            .into_iter()
            .filter_map(|(id, wire)| {
                let (display, _) = self.display_pose_for_draw(id, wire);
                let p = display.position();
                p.is_finite().then_some((id, p))
            })
            .collect()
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
        match self.presence_peer_entities.lock() {
            Ok(peers) => {
                let sub = peers
                    .iter()
                    .find(|(_, id)| **id == entity_id)
                    .map(|(sub, _)| sub.as_str());
                avatar_opacity_for(control, sub, distance, now)
            }
            // Poisoned: identity unknown → treated as a non-friend (shield applies).
            Err(_) => avatar_opacity_for(control, None, distance, now),
        }
    }

    /// Allocation-free normalized voice energy snapshot for `entity_id` (s-1152).
    ///
    /// - Local avatar: lock-free read of [`VoiceRuntime::local_audio_level`] (zero when muted,
    ///   not speaking, or unavailable).
    /// - Remote avatar: resolves `sub` from `presence_peer_entities` (borrow only) and reads
    ///   [`VoiceRuntime::peer_audio_level`], failing closed to zero when unmapped, silenced
    ///   (muted / blocked / Safe Mode non-friend), or fully attenuated by personal space.
    #[must_use]
    pub(crate) fn avatar_audio_level(
        &self,
        entity_id: u32,
        is_local: bool,
        distance_m: Option<f32>,
    ) -> AudioLevelSnapshot {
        let local_root = self.local_user_root();
        if is_local || (local_root != LOCAL_USER_ROOT_UNSET && entity_id == local_root) {
            return self.voice.local_audio_level();
        }
        let now = Instant::now();
        match self.presence_peer_entities.lock() {
            Ok(peers) => {
                let Some((sub, _)) = peers.iter().find(|(_, id)| **id == entity_id) else {
                    return AudioLevelSnapshot::default();
                };
                self.voice.peer_audio_level(sub.as_str(), distance_m, now)
            }
            Err(_) => AudioLevelSnapshot::default(),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::friend_cache::MAX_AGE;
    use crate::voice::control::SilenceReason;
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
    fn safe_mode_hides_non_friends_but_not_friends() {
        let c = VoiceControl::default();
        let now = Instant::now();
        befriend(&c, "bob", now);
        c.enter_safe_mode();
        assert_eq!(avatar_opacity_for(&c, Some("bob"), Some(5.0), now), 1.0);
        assert_eq!(avatar_opacity_for(&c, Some("carol"), Some(5.0), now), 0.0);
        assert_eq!(avatar_opacity_for(&c, None, Some(5.0), now), 0.0);
        c.exit_safe_mode();
        assert_eq!(avatar_opacity_for(&c, Some("carol"), Some(5.0), now), 1.0);
    }

    #[test]
    fn unmapped_entities_are_treated_as_non_friends() {
        let c = VoiceControl::default();
        let now = Instant::now();
        assert_eq!(avatar_opacity_for(&c, None, Some(0.0), now), 0.0);
        assert_eq!(avatar_opacity_for(&c, None, Some(2.0), now), 1.0);
        assert_eq!(
            avatar_opacity_for(&c, None, None, now),
            0.0,
            "unknown position fails closed for a non-friend"
        );
        befriend(&c, "bob", now);
        assert_eq!(avatar_opacity_for(&c, Some("bob"), None, now), 1.0);
    }

    #[test]
    fn minor_lock_keeps_the_fade_even_if_the_shield_was_switched_off() {
        let c = VoiceControl::default();
        let now = Instant::now();
        c.set_shield_enabled(false);
        assert_eq!(avatar_opacity_for(&c, Some("bob"), Some(0.0), now), 0.0);
        c.set_viewer_tier(crate::prefs::content_rating::AgeTier::Adult.into());
        assert_eq!(avatar_opacity_for(&c, Some("bob"), Some(0.0), now), 1.0);
    }
}
