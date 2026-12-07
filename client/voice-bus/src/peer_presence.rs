//! Peer `(sub -> entity_id, session_pub)` map from verified Presence (x014d).
//!
//! Guarantees: built only from a `PresenceState` that already passed pin / `host_sig` /
//! gen-rev gates (the client's `bus::presence`); local sub and empty `sub` are skipped; only a
//! full 32B Ed25519 `session_pub` is kept (empty = host has not announced it yet → not listed).
//! Replaced wholesale on every accepted Presence, so reclaimed peers disappear.
//! Non-guarantees: world-authenticated sender identity (host-signed claim only, trusted host);
//! voice frame verification itself (the receive gate, x0151); freshness between Presence puts.
//! Map keys are raw Presence `sub`s (not charset-filtered); the receive gate matches them against
//! the `validate_audio_sender_sub`-checked key segment and treats non-matching subs as no sender.

use std::collections::HashMap;

use alchemy_protocol::wire_crypto::PUBLIC_KEY_LENGTH;
use alchemy_protocol::PresenceAssignment;

/// One remote participant as announced by the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerSession {
    pub entity_id: u32,
    pub session_pub: [u8; PUBLIC_KEY_LENGTH],
}

/// Build the peer map, excluding `local_sub`.
pub fn build_peer_sessions(
    assignments: &[PresenceAssignment],
    local_sub: &str,
) -> HashMap<String, PeerSession> {
    let mut map = HashMap::with_capacity(assignments.len());
    for a in assignments {
        if a.sub.is_empty() || a.sub == local_sub {
            continue;
        }
        let Ok(session_pub) = <[u8; PUBLIC_KEY_LENGTH]>::try_from(a.session_pub.as_slice()) else {
            continue;
        };
        map.insert(
            a.sub.clone(),
            PeerSession {
                entity_id: a.entity_id,
                session_pub,
            },
        );
    }
    map
}

/// `sub → entity_id` of every other assignment (non-empty `sub`, not local), **including** peers
/// whose `session_pub` is not announced yet: personal space (avatar fade / block) and the Voice
/// list need to know who an avatar is even before that peer can be heard.
pub fn build_peer_entities(
    assignments: &[PresenceAssignment],
    local_sub: &str,
) -> HashMap<String, u32> {
    assignments
        .iter()
        .filter(|a| !a.sub.is_empty() && a.sub != local_sub)
        .map(|a| (a.sub.clone(), a.entity_id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assignment(sub: &str, entity_id: u32, session_pub: Vec<u8>) -> PresenceAssignment {
        PresenceAssignment {
            sub: sub.to_string(),
            entity_id,
            session_pub,
        }
    }

    #[test]
    fn maps_peers_and_skips_local_empty_and_unannounced() {
        let assignments = [
            assignment("me", 1, vec![1; 32]),
            assignment("bob", 2, vec![2; 32]),
            assignment("carol", 3, vec![]),
            assignment("dave", 4, vec![4; 31]),
            assignment("", 5, vec![5; 32]),
        ];
        let map = build_peer_sessions(&assignments, "me");
        assert_eq!(map.len(), 1);
        assert_eq!(
            map["bob"],
            PeerSession {
                entity_id: 2,
                session_pub: [2; 32],
            }
        );
    }

    #[test]
    fn empty_presence_yields_empty_map() {
        assert!(build_peer_sessions(&[], "me").is_empty());
        assert!(build_peer_entities(&[], "me").is_empty());
    }

    #[test]
    fn entities_include_unannounced_peers_but_not_local_or_empty() {
        let assignments = [
            assignment("me", 1, vec![1; 32]),
            assignment("bob", 2, vec![2; 32]),
            assignment("carol", 3, vec![]),
            assignment("dave", 4, vec![4; 31]),
            assignment("", 5, vec![5; 32]),
        ];
        let map = build_peer_entities(&assignments, "me");
        assert_eq!(map.len(), 3);
        assert_eq!(map["bob"], 2);
        assert_eq!(map["carol"], 3, "no session_pub yet, still identified");
        assert_eq!(map["dave"], 4);
    }
}
