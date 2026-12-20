use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use alchemy_protocol::wt_control::WtCloseCode;
use wtransport::endpoint::SessionRequest;
use wtransport::Connection;

use crate::allocate::{AllocateClient, AllocateResponse};
use crate::auth::AuthGateway;
use crate::room_bus::InMemoryRoomBus;
use crate::session::ConnectionId;
use crate::ticket::TicketVerifier;

/// Arguments for the live [`RoomBus`](crate::RoomBus) factory (auth and lease renew).
pub struct BusOpenCtx<'a> {
    pub allowed_prefix: &'a str,
    pub allocate: &'a AllocateResponse,
}

/// Shared counter for Gateway-local [`ConnectionId`] assignment.
#[derive(Debug, Default)]
pub struct ConnIdGen(AtomicU64);

impl ConnIdGen {
    pub fn next(&self) -> ConnectionId {
        ConnectionId(self.0.fetch_add(1, Ordering::Relaxed).saturating_add(1))
    }
}

/// Parse `wt-available-protocols` (and common aliases) into owned tokens.
pub fn offered_protocols_from_headers(headers: &HashMap<String, String>) -> Vec<String> {
    let raw = headers
        .iter()
        .find(|(k, _)| {
            let k = k.as_str();
            k.eq_ignore_ascii_case("wt-available-protocols")
                || k.eq_ignore_ascii_case("sec-websocket-protocol")
        })
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    raw.split(',')
        .map(|s| {
            let s = s.trim();
            // Chrome sends structured-field quoted tokens: `"alchemy-wt/1"`.
            s.trim_matches('"').trim().to_string()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// Resolve Origin string for [`AuthGateway::accept`].
///
/// Missing Origin is not synthesized — callers must treat [`None`] as deny.
pub fn origin_from_session(req: &SessionRequest) -> Option<String> {
    req.origin().map(str::to_string)
}

/// Accept a session request after AuthGateway Origin / protocols gate.
///
/// On deny, replies `403` and returns `Err` with the close code (connection never opened).
pub async fn accept_if_allowed<V: TicketVerifier, A: AllocateClient>(
    gateway: &mut AuthGateway<V, A>,
    conn_id: ConnectionId,
    session_request: SessionRequest,
) -> Result<Connection, WtCloseCode> {
    let Some(origin) = origin_from_session(&session_request) else {
        session_request.forbidden().await;
        return Err(WtCloseCode::OriginDenied);
    };
    let mut offered_owned = offered_protocols_from_headers(session_request.headers());
    // Chrome often omits WT-Available-Protocols even when JS passes `protocols: […]`.
    // Missing → pin-only offer. Explicit list without pin still fails negotiate.
    if offered_owned.is_empty() {
        offered_owned.push(alchemy_protocol::wt_control::WT_PROTOCOL_PIN.to_string());
    }
    let offered: Vec<&str> = offered_owned.iter().map(String::as_str).collect();
    if let Err(code) = gateway.accept(conn_id, &origin, &offered) {
        session_request.forbidden().await;
        return Err(code);
    }
    let pin = offered
        .iter()
        .find(|p| **p == alchemy_protocol::wt_control::WT_PROTOCOL_PIN)
        .copied()
        .unwrap_or(alchemy_protocol::wt_control::WT_PROTOCOL_PIN);
    let connection = session_request
        .accept_with_headers([("wt-protocol", pin)])
        .await
        .map_err(|_| WtCloseCode::AuthFailed)?;
    Ok(connection)
}

/// Convenience: shared-store factory for host injection in tests.
pub fn memory_bus_factory(
    store: std::sync::Arc<std::sync::Mutex<HashMap<String, Vec<u8>>>>,
) -> impl FnMut(BusOpenCtx<'_>) -> Result<InMemoryRoomBus, crate::room_bus::BusError> {
    move |ctx: BusOpenCtx<'_>| {
        Ok(InMemoryRoomBus::with_shared_store(
            ctx.allowed_prefix.to_string(),
            Arc::clone(&store),
        ))
    }
}

/// Production factory: open [`ZenohRoomBus`](crate::ZenohRoomBus) from allocate identity.
pub fn zenoh_bus_factory(
    zenoh_endpoint: impl Into<String>,
) -> impl FnMut(BusOpenCtx<'_>) -> Result<crate::room_bus::ZenohRoomBus, crate::room_bus::BusError>
{
    let endpoint = zenoh_endpoint.into();
    move |ctx: BusOpenCtx<'_>| {
        let identity = ctx.allocate.identity.as_ref().ok_or_else(|| {
            crate::room_bus::BusError::Open("zenoh_bus_factory requires allocate.identity".into())
        })?;
        crate::bind::open_zenoh_room_bus(identity, ctx.allowed_prefix, &endpoint)
    }
}
