//! Room bus under a single P2 `allowed_prefix` (1 WT = 1 bus handle).
//!
//! # Guarantees
//! - Puts / subs / queries outside `allowed_prefix` are rejected at the Gateway gate
//!   (before Zenoh).
//! - [`InMemoryRoomBus`] shares no state across separately constructed instances
//!   (no `allowPooling`-style share) unless constructed with [`InMemoryRoomBus::with_shared_store`]
//!   (**KV store only**; each handle keeps its own subscribe inbox).
//! - [`ZenohRoomBus`] wraps one `zenoh::Session` owned by this handle.
//! - [`ZenohRoomBus::subscribe`] calls `declare_subscriber` with a callback into a **bounded**
//!   inbox; [`poll_inbound`] drains it (x0161). Full inbox drops samples and increments
//!   [`ZenohRoomBus::dropped_backpressure`].
//!
//! # Non-guarantees
//! - zenohd ACL correctness; Room-key AEAD.
//! - Filling empty Zenoh `get` replies from local put cache (query returns only remote samples).
//! - Replaying local puts into the subscribe inbox (would duplicate frames forever).

use std::collections::{HashMap, VecDeque};
use std::future::{self, Future};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zenoh::Wait;

use crate::zenoh_open::{open_client_mtls, ZenohOpenError};

/// Bounded inbox for live Zenoh push (matches native frame fan-in order of magnitude).
pub const ZENOH_INBOX_CAP: usize = 512;
// Match the native snapshot client's bounded query wait; unready hosts are retried by guests.
const ROOM_QUERY_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubscriptionId(pub u64);

type InboundSample = (SubscriptionId, String, Vec<u8>);
type InboundInbox = Arc<Mutex<VecDeque<InboundSample>>>;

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
    /// Subscribe with an optional pre-copy sample limit for transports that own the inbox.
    fn subscribe_bounded(&self, key: &str, _max_bytes: usize) -> Result<SubscriptionId, BusError> {
        self.subscribe(key)
    }
    /// Drop a prior subscription (undeclare / stop inbox delivery for `id`).
    fn unsubscribe(&self, id: SubscriptionId);
    /// Drain inbound samples for this handle's subscriptions (may be empty).
    fn poll_inbound(&self) -> Vec<(SubscriptionId, String, Vec<u8>)>;
    /// Query / get samples for `key` (snapshot queryable path).
    fn query(&self, key: &str, payload: &[u8]) -> Result<Vec<Vec<u8>>, BusError>;
    /// Wait for one successful query reply; live implementations should avoid blocking the WT loop.
    fn query_first(
        &self,
        key: &str,
        payload: &[u8],
        max_bytes: usize,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, BusError>> + Send
    where
        Self: Sized,
    {
        future::ready(self.query(key, payload).and_then(|samples| {
            let first = samples.into_iter().next();
            if let Some(ref sample) = first {
                check_query_reply_len(sample.len(), max_bytes)?;
            }
            Ok(first)
        }))
    }
}

fn check_query_reply_len(len: usize, max_bytes: usize) -> Result<(), BusError> {
    if len > max_bytes {
        Err(BusError::Query(format!(
            "reply too large: {len} > {max_bytes}"
        )))
    } else {
        Ok(())
    }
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

    fn unsubscribe(&self, id: SubscriptionId) {
        let mut st = self.subs.lock().expect("sub lock");
        st.subs.remove(&id);
        st.inbox.retain(|(sid, _, _)| *sid != id);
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

struct ZenohSubEntry {
    /// Kept so drop undeclares the subscriber.
    _subscriber: zenoh::pubsub::Subscriber<()>,
}

/// Live Zenoh session bound to one guest mTLS identity (co-located zenohd).
pub struct ZenohRoomBus {
    allowed_prefix: String,
    session: zenoh::Session,
    last: Mutex<HashMap<String, Vec<u8>>>,
    subs: Mutex<HashMap<SubscriptionId, ZenohSubEntry>>,
    next_sub: Mutex<u64>,
    inbox: InboundInbox,
    dropped_backpressure: Arc<AtomicU64>,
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
            inbox: Arc::new(Mutex::new(VecDeque::new())),
            dropped_backpressure: Arc::new(AtomicU64::new(0)),
        })
    }

    /// Samples dropped because the bounded inbox was full.
    pub fn dropped_backpressure(&self) -> u64 {
        self.dropped_backpressure.load(Ordering::Relaxed)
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
        self.subscribe_bounded(key, usize::MAX)
    }

    fn subscribe_bounded(&self, key: &str, max_bytes: usize) -> Result<SubscriptionId, BusError> {
        ensure_prefix(&self.allowed_prefix, key)?;
        let mut next = self.next_sub.lock().expect("next_sub");
        let id = SubscriptionId(*next);
        *next = next.saturating_add(1);
        drop(next);

        let inbox = Arc::clone(&self.inbox);
        let dropped = Arc::clone(&self.dropped_backpressure);
        let key_for_cb = Arc::new(key.to_string());
        let subscriber = self
            .session
            .declare_subscriber(key)
            .callback(move |sample| {
                if sample.payload().len() > max_bytes {
                    return;
                }
                let payload = sample.payload().to_bytes().into_owned();
                let mut q = inbox.lock().expect("zenoh inbox");
                if q.len() >= ZENOH_INBOX_CAP {
                    let _ = q.pop_front();
                    dropped.fetch_add(1, Ordering::Relaxed);
                }
                q.push_back((id, (*key_for_cb).clone(), payload));
            })
            .wait()
            .map_err(|e| BusError::Subscribe(e.to_string()))?;

        self.subs.lock().expect("subs").insert(
            id,
            ZenohSubEntry {
                _subscriber: subscriber,
            },
        );
        Ok(id)
    }

    fn unsubscribe(&self, id: SubscriptionId) {
        let _ = self.subs.lock().expect("subs").remove(&id);
        let mut q = self.inbox.lock().expect("zenoh inbox");
        q.retain(|(sid, _, _)| *sid != id);
    }

    fn poll_inbound(&self) -> Vec<(SubscriptionId, String, Vec<u8>)> {
        let mut q = self.inbox.lock().expect("zenoh inbox");
        q.drain(..).collect()
    }

    fn query(&self, key: &str, payload: &[u8]) -> Result<Vec<Vec<u8>>, BusError> {
        ensure_prefix(&self.allowed_prefix, key)?;
        let query = self.session.get(key).timeout(ROOM_QUERY_TIMEOUT);
        let query = if payload.is_empty() {
            query
        } else {
            query.payload(payload.to_vec())
        };
        let replies = query.wait().map_err(|e| BusError::Query(e.to_string()))?;
        let mut samples = Vec::new();
        while let Ok(reply) = replies.recv() {
            if let Ok(sample) = reply.result() {
                samples.push(sample.payload().to_bytes().into_owned());
            }
        }
        Ok(samples)
    }

    async fn query_first(
        &self,
        key: &str,
        payload: &[u8],
        max_bytes: usize,
    ) -> Result<Option<Vec<u8>>, BusError> {
        ensure_prefix(&self.allowed_prefix, key)?;
        let query = self.session.get(key).timeout(ROOM_QUERY_TIMEOUT);
        let query = if payload.is_empty() {
            query
        } else {
            query.payload(payload.to_vec())
        };
        let replies = query.await.map_err(|e| BusError::Query(e.to_string()))?;
        while let Ok(reply) = replies.recv_async().await {
            if let Ok(sample) = reply.result() {
                check_query_reply_len(sample.payload().len(), max_bytes)?;
                return Ok(Some(sample.payload().to_bytes().into_owned()));
            }
        }
        Ok(None)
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
