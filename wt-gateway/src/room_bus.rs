//! Room bus under a single P2 `allowed_prefix` (1 WT = 1 bus handle).
//!
//! # Guarantees
//! - Puts/subs outside `allowed_prefix` are rejected at the Gateway gate (before Zenoh).
//! - [`InMemoryRoomBus`] shares no state across separately constructed instances
//!   (no `allowPooling`-style share).
//! - [`ZenohRoomBus`] wraps one `zenoh::Session` owned by this handle.
//!
//! # Non-guarantees
//! - zenohd ACL correctness; Room-key AEAD; production Intent/Frame.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use zenoh::Wait;

use crate::zenoh_open::{open_client_mtls, ZenohOpenError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BusError {
    PrefixDenied { key: String, allowed_prefix: String },
    Put(String),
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

/// In-process bus for integration tests (ticket → allocate gate → Echo).
#[derive(Debug, Clone)]
pub struct InMemoryRoomBus {
    allowed_prefix: String,
    store: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl InMemoryRoomBus {
    pub fn new(allowed_prefix: impl Into<String>) -> Self {
        Self {
            allowed_prefix: allowed_prefix.into(),
            store: Arc::new(Mutex::new(HashMap::new())),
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
        Ok(())
    }

    fn get_last(&self, key: &str) -> Option<Vec<u8>> {
        self.store
            .lock()
            .expect("in-memory bus lock")
            .get(key)
            .cloned()
    }
}

/// Live Zenoh session bound to one guest mTLS identity (co-located zenohd).
pub struct ZenohRoomBus {
    allowed_prefix: String,
    session: zenoh::Session,
    last: Mutex<HashMap<String, Vec<u8>>>,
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
}
