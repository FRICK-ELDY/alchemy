//! Bounded T1 session map: `(sub, room_id)` ≤ [`MAX_SESSIONS_PER_SUB_ROOM`] (D8 fail-closed).

use std::collections::HashMap;

/// Opaque WT connection id (Gateway-local).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConnectionId(pub u64);

/// Design D8: simultaneous WT sessions per `(sub, room_id)`.
pub const MAX_SESSIONS_PER_SUB_ROOM: usize = 2;

/// Third concurrent `(sub, room_id)` registration rejected (fail-closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConflict;

impl std::fmt::Display for SessionConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "session_conflict")
    }
}

impl std::error::Error for SessionConflict {}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionKey {
    pub sub: String,
    pub room_id: String,
}

impl SessionKey {
    pub fn new(sub: impl Into<String>, room_id: impl Into<String>) -> Self {
        Self {
            sub: sub.into(),
            room_id: room_id.into(),
        }
    }
}

#[derive(Debug, Default)]
pub struct SessionTable {
    by_key: HashMap<SessionKey, Vec<ConnectionId>>,
}

impl SessionTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register `conn` under `key`. Fails if already at capacity (**never** evicts / replaces
    /// the oldest — D8 fail-closed; stolen access must not lock out the holder forever).
    pub fn try_register(
        &mut self,
        key: SessionKey,
        conn: ConnectionId,
    ) -> Result<(), SessionConflict> {
        let entry = self.by_key.entry(key).or_default();
        if entry.len() >= MAX_SESSIONS_PER_SUB_ROOM {
            return Err(SessionConflict);
        }
        if !entry.contains(&conn) {
            entry.push(conn);
        }
        Ok(())
    }

    pub fn unregister(&mut self, key: &SessionKey, conn: ConnectionId) {
        if let Some(list) = self.by_key.get_mut(key) {
            list.retain(|c| *c != conn);
            if list.is_empty() {
                self.by_key.remove(key);
            }
        }
    }

    pub fn connections(&self, key: &SessionKey) -> &[ConnectionId] {
        self.by_key.get(key).map(|v| v.as_slice()).unwrap_or(&[])
    }

    /// Remove every connection for `key` and return them (x015c revoke source of truth).
    pub fn take_connections(&mut self, key: &SessionKey) -> Vec<ConnectionId> {
        self.by_key.remove(key).unwrap_or_default()
    }

    pub fn len(&self) -> usize {
        self.by_key.values().map(|v| v.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn third_rejected_keeps_two() {
        let mut t = SessionTable::new();
        let key = SessionKey::new("sub-a", "room-1");
        assert!(t.try_register(key.clone(), ConnectionId(1)).is_ok());
        assert!(t.try_register(key.clone(), ConnectionId(2)).is_ok());
        assert!(t.try_register(key.clone(), ConnectionId(3)).is_err());
        assert_eq!(t.connections(&key), &[ConnectionId(1), ConnectionId(2)]);
    }

    #[test]
    fn no_oldest_replacement_path_on_conflict() {
        let mut t = SessionTable::new();
        let key = SessionKey::new("sub-a", "room-1");
        t.try_register(key.clone(), ConnectionId(10)).unwrap();
        t.try_register(key.clone(), ConnectionId(20)).unwrap();
        let before = t.connections(&key).to_vec();
        assert!(t.try_register(key.clone(), ConnectionId(30)).is_err());
        // Fail-closed: conflict must not mutate the existing pair (no steal / rotate).
        assert_eq!(t.connections(&key), before.as_slice());
        assert_eq!(before, vec![ConnectionId(10), ConnectionId(20)]);
    }

    #[test]
    fn take_connections_clears_key() {
        let mut t = SessionTable::new();
        let key = SessionKey::new("sub-a", "room-1");
        t.try_register(key.clone(), ConnectionId(1)).unwrap();
        t.try_register(key.clone(), ConnectionId(2)).unwrap();
        let taken = t.take_connections(&key);
        assert_eq!(taken, vec![ConnectionId(1), ConnectionId(2)]);
        assert!(t.connections(&key).is_empty());
        assert!(t.take_connections(&key).is_empty());
    }
}
