//! Operator- and member-scoped last-entered room persistence for Home resume (s-990).
//!
//! Guarantees:
//! - Stores only the minimal non-secret room reference (`room_id`, normalized `world_url`,
//!   `entered_at`) keyed by `v1:blake3(operator_id \0 user_id)` so members on different
//!   operators (even with identical usernames or `user_id`s) and different members on the
//!   same operator never share or leak resume history.
//! - Rejects empty `operator_id`, `user_id`, `world_url`, or `room_id` values fail-closed.
//! - Bounds stored entries to [`LAST_ROOM_STORE_CAP`] by pruning the oldest `entered_at`.
//! - Never persists credentials, access/refresh tokens, Room Tokens, usernames, or emails.
//!
//! Non-guarantees:
//! - Server-side history sync or room existence/visibility verification (callers must
//!   re-verify against the live `GET /api/v1/rooms` catalog on revisit).

use crate::api::refresh_vault::normalize_auth_url;
use serde::{Deserialize, Serialize};

use super::store::OnboardingPrefs;

/// Soft cap on persisted per-member last-room references in `onboarding.json`.
pub const LAST_ROOM_STORE_CAP: usize = 64;

/// Minimal non-secret reference to the last successfully entered room (s-990).
///
/// Guarantees: contains only `room_id`, normalized `world_url`, and `entered_at` Unix seconds.
/// Never carries JWTs, refresh tokens, Room Tokens, mTLS material, or personal identifiers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastRoomRef {
    pub room_id: String,
    pub world_url: String,
    #[serde(default)]
    pub entered_at: u64,
}

/// Normalize a `world_url` for strict boundary comparison (trimmed, lowercase scheme/host,
/// trailing slash stripped).
pub fn normalize_world_url(world_url: &str) -> String {
    normalize_auth_url(world_url)
}

/// Build the opaque `(operator_id, user_id)` persistence key (s-990).
///
/// Uses BLAKE3 with a NUL separator so an `operator_id` containing delimiters cannot collide
/// with another member, and avoids writing raw `user_id` strings as JSON keys.
/// Returns `None` when either component is empty/whitespace.
pub fn last_room_scope_key(operator_id: &str, user_id: &str) -> Option<String> {
    let op = operator_id.trim();
    let uid = user_id.trim();
    if op.is_empty() || uid.is_empty() {
        return None;
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(op.as_bytes());
    hasher.update(&[0]);
    hasher.update(uid.as_bytes());
    Some(format!("v1:{}", hasher.finalize().to_hex()))
}

impl OnboardingPrefs {
    /// Persist the last successfully entered room within the confirmed `(operator_id, user_id)`
    /// boundary (s-990). Returns `false` and writes nothing if any required field is empty.
    pub fn record_last_room(
        &mut self,
        operator_id: &str,
        user_id: &str,
        world_url: &str,
        room_id: &str,
        entered_at: u64,
    ) -> bool {
        let Some(key) = last_room_scope_key(operator_id, user_id) else {
            return false;
        };
        let norm_world = normalize_world_url(world_url);
        let room = room_id.trim();
        if norm_world.is_empty() || room.is_empty() {
            return false;
        }
        self.last_rooms.insert(
            key,
            LastRoomRef {
                room_id: room.to_string(),
                world_url: norm_world,
                entered_at,
            },
        );
        self.prune_last_rooms();
        true
    }

    /// Look up the saved last room strictly within `(operator_id, user_id)` and matching
    /// normalized `world_url` (s-990).
    pub fn last_room_for_member(
        &self,
        operator_id: &str,
        user_id: &str,
        world_url: &str,
    ) -> Option<&LastRoomRef> {
        let key = last_room_scope_key(operator_id, user_id)?;
        let norm_world = normalize_world_url(world_url);
        if norm_world.is_empty() {
            return None;
        }
        let rec = self.last_rooms.get(&key)?;
        if rec.room_id.trim().is_empty() || normalize_world_url(&rec.world_url) != norm_world {
            return None;
        }
        Some(rec)
    }

    fn prune_last_rooms(&mut self) {
        if self.last_rooms.len() <= LAST_ROOM_STORE_CAP {
            return;
        }
        let mut entries: Vec<(String, u64)> = self
            .last_rooms
            .iter()
            .map(|(k, v)| (k.clone(), v.entered_at))
            .collect();
        entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        for (drop_key, _) in entries.into_iter().skip(LAST_ROOM_STORE_CAP) {
            self.last_rooms.remove(&drop_key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s990_last_room_isolated_by_operator_and_user_and_world_url() {
        let mut prefs = OnboardingPrefs::default();
        assert!(prefs.record_last_room(
            "op-a",
            "user-1",
            "https://World.A.Example/",
            "plaza",
            1_700_000_001,
        ));

        // Exact (operator_id, user_id, normalized world_url) matches.
        let found = prefs.last_room_for_member("op-a", "user-1", "https://world.a.example");
        assert_eq!(found.map(|r| r.room_id.as_str()), Some("plaza"));

        // Different operator with identical user_id and even identical room name never sees it.
        assert!(prefs
            .last_room_for_member("op-b", "user-1", "https://world.a.example")
            .is_none());
        assert!(prefs
            .last_room_for_member("op-b", "user-1", "https://world.b.example")
            .is_none());

        // Different user on the same operator never sees it.
        assert!(prefs
            .last_room_for_member("op-a", "user-2", "https://world.a.example")
            .is_none());

        // Different world_url under the same operator never matches a same-named room.
        assert!(prefs
            .last_room_for_member("op-a", "user-1", "https://world2.a.example")
            .is_none());
    }

    #[test]
    fn s990_last_room_rejects_empty_components_and_stores_no_secrets() -> Result<(), String> {
        let mut prefs = OnboardingPrefs::default();
        assert!(!prefs.record_last_room("", "user-1", "https://w.example", "plaza", 10));
        assert!(!prefs.record_last_room("op-a", "  ", "https://w.example", "plaza", 10));
        assert!(!prefs.record_last_room("op-a", "user-1", "", "plaza", 10));
        assert!(!prefs.record_last_room("op-a", "user-1", "https://w.example", " ", 10));
        assert!(prefs.last_rooms.is_empty());

        assert!(prefs.record_last_room("op-a", "user-1", "https://w.example", "plaza", 42));
        let json = serde_json::to_string(&prefs).map_err(|e| format!("serialize failed: {e}"))?;
        assert!(json.contains("\"last_rooms\""));
        assert!(json.contains("\"plaza\""));
        // Opaque key hides raw user_id / operator_id and never carries secrets or tokens.
        assert!(!json.contains("room_token"));
        assert!(!json.contains("access_token"));
        assert!(!json.contains("password"));
        assert!(!json.contains("user-1"));
        Ok(())
    }

    #[test]
    fn s990_legacy_prefs_without_last_rooms_deserializes_cleanly() -> Result<(), String> {
        let legacy = r#"{
            "operator_chosen": true,
            "operator": "official",
            "custom_host": "127.0.0.1",
            "auth_url": "https://auth.frick-eldy.com",
            "world_url": "https://world.frick-eldy.com",
            "assets_url": "https://assets.frick-eldy.com",
            "zenoh_connect": "tls/relay.frick-eldy.com:7447"
        }"#;
        let prefs: OnboardingPrefs =
            serde_json::from_str(legacy).map_err(|e| format!("deserialize failed: {e}"))?;
        assert!(prefs.last_rooms.is_empty());
        Ok(())
    }

    #[test]
    fn s990_last_room_prunes_oldest_entries_beyond_cap() {
        let mut prefs = OnboardingPrefs::default();
        for i in 0..(LAST_ROOM_STORE_CAP + 5) {
            assert!(prefs.record_last_room(
                "op-a",
                &format!("user-{i}"),
                "https://w.example",
                &format!("room-{i}"),
                100 + i as u64,
            ));
        }
        assert_eq!(prefs.last_rooms.len(), LAST_ROOM_STORE_CAP);
        // Oldest 5 pruned; newest retained.
        assert!(prefs
            .last_room_for_member("op-a", "user-0", "https://w.example")
            .is_none());
        assert_eq!(
            prefs
                .last_room_for_member(
                    "op-a",
                    &format!("user-{}", LAST_ROOM_STORE_CAP + 4),
                    "https://w.example",
                )
                .map(|r| r.room_id.as_str()),
            Some(format!("room-{}", LAST_ROOM_STORE_CAP + 4).as_str())
        );
    }
}
