//! Room bus under a single P2 `allowed_prefix` (1 WT = 1 bus handle).
//!
//! # Guarantees
//! - Puts / subs / queries outside `allowed_prefix` are rejected at the Gateway gate
//!   (before Zenoh).
//! - [`InMemoryRoomBus`] shares no state across separately constructed instances
//!   (no `allowPooling`-style share) unless constructed with [`InMemoryRoomBus::with_shared_store`]
//!   (**KV store only**; each handle keeps its own subscribe inbox).
//! - [`ZenohRoomBus`] wraps one `zenoh::Session` owned by this handle.
//!
//! # Non-guarantees
//! - zenohd ACL correctness; Room-key AEAD.
//! - Live Zenoh push subscribe (`ZenohRoomBus::subscribe` does not call `declare_subscriber`;
//!   `poll_inbound` returns empty until a live WT loop lands).
//! - Filling empty Zenoh `get` replies from local put cache (query returns only remote samples).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use zenoh::Wait;

use crate::zenoh_open::{open_client_mtls, ZenohOpenError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubscriptionId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BusError {
    PrefixDenied { key: String, allowed_prefix: String },
    Put(String),
    Query(String),
    Subscribe(String),
    Open(String),
}

impl std::fmt::Display for BusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PrefixDenied {
                key,
                allowed_prefix,
            } => write!(f, "prefix denied key={key} allowed={allowed_prefix}"),
            Self::Put(s) => write!(f, "put: {s}"),
            Self::Query(s) => write!(f, "query: {s}"),
            Self::Subscribe(s) => write!(f, "subscribe: {s}"),
            Self::Open(s) => write!(f, "open: {s}"),
        }
    }
}

impl std::error::Error for BusError {}

pub trait RoomBus {
    fn allowed_prefix(&self) -> &str;
    fn put(&self, key: &str, payload: &[u8]) -> Result<(), BusError>;
    /// Last payload written to `key` (test / Echo harness). Live Zenoh may return `None`
    /// if no local cache; Echo bridge keeps its own round-trip.
    fn get_last(&self, key: &str) -> Option<Vec<u8>>;
    /// Subscribe under `allowed_prefix`. Exact-key match for the narrow-join harness.
    fn subscribe(&self, key: &str) -> Result<SubscriptionId, BusError>;
    /// Drain inbound samples for this handle's subscriptions (may be empty).
    fn poll_inbound(&self) -> Vec<(SubscriptionId, String, Vec<u8>)>;
    /// Query / get samples for `key` (snapshot queryable path).
    fn query(&self, key: &str, payload: &[u8]) -> Result<Vec<Vec<u8>>, BusError>;
}

fn ensure_prefix(allowed_prefix: &str, key: &str) -> Result<(), BusError> {
    // P2 prefixes from `wt_control::allowed_prefix` end with `/`. Require that shape so a
    // truncated prefix cannot authorize an adjacent key via bare `starts_with`.
    let ok = allowed_prefix.ends_with('/') && key.starts_with(allowed_prefix);
    if ok {
        Ok(())
    } else {
        Err(BusError::PrefixDenied {
            key: key.to_string(),
            allowed_prefix: allowed_prefix.to_string(),
        })
    }
}

#[derive(Debug, Default)]
struct SubState {
    next_sub: u64,
    subs: HashMap<SubscriptionId, String>,
    inbox: Vec<(SubscriptionId, String, Vec<u8>)>,
}

/// In-process bus for integration tests (ticket → allocate gate → Echo / narrow join).
#[derive(Debug, Clone)]
pub struct InMemoryRoomBus {
    allowed_prefix: String,
    store: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    subs: Arc<Mutex<SubState>>,
}

impl InMemoryRoomBus {
    pub fn new(allowed_prefix: impl Into<String>) -> Self {
        Self {
            allowed_prefix: allowed_prefix.into(),
            store: Arc::new(Mutex::new(HashMap::new())),
            subs: Arc::new(Mutex::new(SubState {
                next_sub: 1,
                ..SubState::default()
            })),
        }
    }

    /// Shared store for multi-prefix isolation tests (still one gate per handle).
    pub fn with_shared_store(
        allowed_prefix: impl Into<String>,
        store: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    ) -> Self {
        Self {
            allowed_prefix: allowed_prefix.into(),
            store,
            subs: Arc::new(Mutex::new(SubState {
                next_sub: 1,
                ..SubState::default()
            })),
        }
    }

    pub fn store_handle(&self) -> Arc<Mutex<HashMap<String, Vec<u8>>>> {
        Arc::clone(&self.store)
    }
}

impl RoomBus for InMemoryRoomBus {
    fn allowed_prefix(&self) -> &str {
        &self.allowed_prefix
    }

    fn put(&self, key: &str, payload: &[u8]) -> Result<(), BusError> {
        ensure_prefix(&self.allowed_prefix, key)?;
        self.store
            .lock()
            .expect("in-memory bus lock")
            .insert(key.to_string(), payload.to_vec());
        let mut st = self.subs.lock().expect("sub lock");
        let matches: Vec<SubscriptionId> = st
            .subs
            .iter()
            .filter(|(_, sk)| sk.as_str() == key)
            .map(|(id, _)| *id)
            .collect();
        for id in matches {
            st.inbox.push((id, key.to_string(), payload.to_vec()));
        }
        Ok(())
    }

    fn get_last(&self, key: &str) -> Option<Vec<u8>> {
        self.store
            .lock()
            .expect("in-memory bus lock")
            .get(key)
            .cloned()
    }

    fn subscribe(&self, key: &str) -> Result<SubscriptionId, BusError> {
        ensure_prefix(&self.allowed_prefix, key)?;
        let mut st = self.subs.lock().expect("sub lock");
        let id = SubscriptionId(st.next_sub);
        st.next_sub = st.next_sub.saturating_add(1);
        st.subs.insert(id, key.to_string());
        Ok(id)
    }

    fn poll_inbound(&self) -> Vec<(SubscriptionId, String, Vec<u8>)> {
        let mut st = self.subs.lock().expect("sub lock");
        std::mem::take(&mut st.inbox)
    }

    fn query(&self, key: &str, _payload: &[u8]) -> Result<Vec<Vec<u8>>, BusError> {
        ensure_prefix(&self.allowed_prefix, key)?;
        Ok(self
            .store
            .lock()
            .expect("in-memory bus lock")
            .get(key)
            .cloned()
            .into_iter()
            .collect())
    }
}

/// Live Zenoh session bound to one guest mTLS identity (co-located zenohd).
pub struct ZenohRoomBus {
    allowed_prefix: String,
    session: zenoh::Session,
    last: Mutex<HashMap<String, Vec<u8>>>,
    subs: Mutex<HashMap<SubscriptionId, String>>,
    next_sub: Mutex<u64>,
}

impl ZenohRoomBus {
    pub fn open_mtls(
        endpoint: &str,
        allowed_prefix: impl Into<String>,
        cert_path: &str,
        key_path: &str,
    ) -> Result<Self, BusError> {
        let session = open_client_mtls(endpoint, cert_path, key_path).map_err(|e| match e {
            ZenohOpenError::Config(s) | ZenohOpenError::Open(s) => BusError::Open(s),
        })?;
        Ok(Self {
            allowed_prefix: allowed_prefix.into(),
            session,
            last: Mutex::new(HashMap::new()),
            subs: Mutex::new(HashMap::new()),
            next_sub: Mutex::new(1),
        })
    }
}

impl RoomBus for ZenohRoomBus {
    fn allowed_prefix(&self) -> &str {
        &self.allowed_prefix
    }

    fn put(&self, key: &str, payload: &[u8]) -> Result<(), BusError> {
        ensure_prefix(&self.allowed_prefix, key)?;
        self.session
            .put(key, payload.to_vec())
            .wait()
            .map_err(|e| BusError::Put(e.to_string()))?;
        self.last
            .lock()
            .expect("zenoh last lock")
            .insert(key.to_string(), payload.to_vec());
        Ok(())
    }

    fn get_last(&self, key: &str) -> Option<Vec<u8>> {
        self.last.lock().expect("zenoh last lock").get(key).cloned()
    }

    fn subscribe(&self, key: &str) -> Result<SubscriptionId, BusError> {
        ensure_prefix(&self.allowed_prefix, key)?;
        let mut next = self.next_sub.lock().expect("next_sub");
        let id = SubscriptionId(*next);
        *next = next.saturating_add(1);
        self.subs.lock().expect("subs").insert(id, key.to_string());
        Ok(id)
    }

    fn poll_inbound(&self) -> Vec<(SubscriptionId, String, Vec<u8>)> {
        // Live declare_subscriber is deferred with wtransport accept. Do not fake push
        // by replaying local puts (that would duplicate frames forever).
        Vec::new()
    }

    fn query(&self, key: &str, _payload: &[u8]) -> Result<Vec<Vec<u8>>, BusError> {
        ensure_prefix(&self.allowed_prefix, key)?;
        let replies = self
            .session
            .get(key)
            .wait()
            .map_err(|e| BusError::Query(e.to_string()))?;
        let mut samples = Vec::new();
        while let Ok(reply) = replies.recv() {
            if let Ok(sample) = reply.result() {
                samples.push(sample.payload().to_bytes().to_vec());
            }
        }
        Ok(samples)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_gate_denies_other_room() {
        let bus = InMemoryRoomBus::new("alchemy/dev/room/a/cap1/");
        let err = bus
            .put("alchemy/dev/room/b/cap1/echo/control", b"x")
            .unwrap_err();
        assert!(matches!(err, BusError::PrefixDenied { .. }));
    }

    #[test]
    fn prefix_gate_requires_trailing_slash() {
        let bus = InMemoryRoomBus::new("alchemy/dev/room/a/cap1");
        assert!(matches!(
            bus.put("alchemy/dev/room/a/cap1/echo/control", b"x"),
            Err(BusError::PrefixDenied { .. })
        ));
    }

    #[test]
    fn separate_instances_do_not_share_store() {
        let a = InMemoryRoomBus::new("alchemy/dev/room/a/cap1/");
        let b = InMemoryRoomBus::new("alchemy/dev/room/a/cap1/");
        a.put("alchemy/dev/room/a/cap1/echo/control", b"a").unwrap();
        assert!(b.get_last("alchemy/dev/room/a/cap1/echo/control").is_none());
    }

    #[test]
    fn subscribe_receives_put_on_exact_key() {
        let bus = InMemoryRoomBus::new("alchemy/dev/room/a/cap1/");
        let id = bus.subscribe("alchemy/dev/room/a/cap1/frame").expect("sub");
        bus.put("alchemy/dev/room/a/cap1/frame", b"f1").unwrap();
        let inbox = bus.poll_inbound();
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].0, id);
        assert_eq!(inbox[0].2, b"f1");
    }

    #[test]
    fn query_returns_last_put() {
        let bus = InMemoryRoomBus::new("alchemy/dev/room/a/cap1/");
        bus.put("alchemy/dev/room/a/cap1/snapshot", b"snap")
            .unwrap();
        let got = bus.query("alchemy/dev/room/a/cap1/snapshot", b"").unwrap();
        assert_eq!(got, vec![b"snap".to_vec()]);
    }
}
