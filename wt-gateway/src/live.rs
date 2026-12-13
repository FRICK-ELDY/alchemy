//! x015f: live `wtransport` accept loop wired to AuthGateway + NarrowJoinBridge.
//!
//! # Guarantees
//! - Origin from the WT session request is checked via [`AuthGateway::accept`]
//!   (**missing Origin → [`WtCloseCode::OriginDenied`]**).
//! - Offered `protocols` come from `wt-available-protocols` (comma-separated).
//!   **Empty / missing** (common for current Chrome WebTransport) → treat as
//!   offering [`WT_PROTOCOL_PIN`] only. Present-but-no-pin → [`WtCloseCode::ProtocolMismatch`].
//! - Pre-auth Datagram / extra streams are fed to [`AuthGateway`] as discard events
//!   (same contract as the event harness: not processed, not buffered for later).
//! - After auth, [`NarrowJoinBridge`] runs on the caller-supplied [`RoomBus`](crate::RoomBus)
//!   via [`BusOpenCtx`] (allocate identity available for [`ZenohRoomBus`](crate::ZenohRoomBus)).
//! - On [`AuthOutcome::LeaseRenewed`] with a new identity, the caller factory opens a fresh
//!   bus and [`NarrowJoinBridge::replace_bus`] re-subscribes the frame key (x0161).
//! - Application close uses [`WtCloseCode`](alchemy_protocol::wt_control::WtCloseCode) as
//!   the WebTransport session error code when the FSM requests close.
//! - External kick / deny (x0162): [`ConnCancelRegistry`] + internal HTTP revoke signals
//!   cancel; [`drive_connection`] closes with [`WtCloseCode::SessionRevoked`] and drops the
//!   RoomBus on return (1 WT = 1 mTLS).
//!
//! # Non-guarantees
//! - Production JWKS / HTTP allocate (caller injects verifier + allocate).
//! - Browser cert-hash UX (documented in web-guest static README).
//! - Multi-connection SessionTable fairness under load.
//! - TCP-style stream reassembly for post-auth control beyond a single read chunk
//!   (narrow join frames are expected to fit one WT read for this thin B).
//! - Sub-second global revoke reach / durable retry (world best-effort notify).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use alchemy_protocol::space_transport::{
    PathLimits, MAX_SPACE_PAYLOAD_BYTES, SPACE_FRAME_HEADER_BYTES,
};
use alchemy_protocol::wt_control::{WtCloseCode, AUTH_DEADLINE_MS};
use alchemy_protocol::wt_lease::KIND_LEASE_RENEW;
use tokio::sync::{Mutex, Notify};
use wtransport::endpoint::SessionRequest;
use wtransport::{Connection, RecvStream, SendStream};

use crate::allocate::{AllocateClient, AllocateResponse};
use crate::auth::{AuthEvent, AuthGateway, AuthOutcome};
use crate::bridge::{BridgeEvent, BridgeOutcome};
use crate::join::NarrowJoinBridge;
use crate::room_bus::{InMemoryRoomBus, RoomBus};
use crate::session::ConnectionId;
use crate::ticket::TicketVerifier;

/// Arguments for the live [`RoomBus`] factory (auth and lease renew).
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

/// Sticky cancel handle for one live WT (x0162).
///
/// [`Self::signal`] sets a latch **before** notifying, so a revoke that races with
/// `select!` / outbound drain is not lost (unlike bare [`Notify::notify_waiters`]).
#[derive(Debug, Default)]
pub struct ConnCancel {
    flagged: AtomicBool,
    notify: Notify,
}

impl ConnCancel {
    pub fn is_cancelled(&self) -> bool {
        self.flagged.load(Ordering::Acquire)
    }

    pub fn signal(&self) {
        self.flagged.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    /// Resolves when [`Self::signal`] has run (including if it already ran).
    pub async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

/// Maps live [`ConnectionId`] → sticky cancel for world kick / deny (x0162).
///
/// [`AuthGateway::revoke`](crate::AuthGateway::revoke) updates the SessionTable; the
/// orchestrator must still close the WT and drop RoomBus — this registry bridges that gap.
#[derive(Debug, Default)]
pub struct ConnCancelRegistry {
    inner: std::sync::Mutex<HashMap<ConnectionId, Arc<ConnCancel>>>,
}

/// Unregisters a connection from [`ConnCancelRegistry`] on drop.
pub struct ConnCancelGuard {
    registry: Arc<ConnCancelRegistry>,
    id: ConnectionId,
}

impl Drop for ConnCancelGuard {
    fn drop(&mut self) {
        self.registry.unregister(self.id);
    }
}

impl ConnCancelRegistry {
    /// Register `id` for external revoke. Drop the returned guard to unregister.
    pub fn register(self: &Arc<Self>, id: ConnectionId) -> (Arc<ConnCancel>, ConnCancelGuard) {
        let cancel = Arc::new(ConnCancel::default());
        self.inner
            .lock()
            .expect("conn cancel registry")
            .insert(id, Arc::clone(&cancel));
        (
            cancel,
            ConnCancelGuard {
                registry: Arc::clone(self),
                id,
            },
        )
    }

    /// Sticky-signal cancel for `id` if registered. Returns whether a slot was found.
    pub fn signal(&self, id: ConnectionId) -> bool {
        let guard = self.inner.lock().expect("conn cancel registry");
        if let Some(c) = guard.get(&id) {
            c.signal();
            true
        } else {
            false
        }
    }

    /// Signal cancel for every id (idempotent for missing entries).
    pub fn signal_many(&self, ids: impl IntoIterator<Item = ConnectionId>) {
        for id in ids {
            let _ = self.signal(id);
        }
    }

    fn unregister(&self, id: ConnectionId) {
        self.inner
            .lock()
            .expect("conn cancel registry")
            .remove(&id);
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

enum LivePhase<B: RoomBus> {
    AwaitingAuth {
        control_send: Option<SendStream>,
        control_recv: Option<RecvStream>,
        control_stream_id: Option<u64>,
        next_stream_id: u64,
    },
    Joined {
        control_send: SendStream,
        control_recv: RecvStream,
        control_stream_id: u64,
        bridge: NarrowJoinBridge<B>,
        /// Reassembly buffer for post-auth control (snapshot / lease).
        control_buf: Vec<u8>,
    },
}

fn close_with(connection: &Connection, code: WtCloseCode) {
    connection.close(
        wtransport::VarInt::from_u32(code.as_u32()),
        code.as_str().as_bytes(),
    );
}

/// Drive one live WT connection through auth + narrow join until close.
///
/// Registers `conn_id` on `cancels` for world revoke (x0162). On cancel, closes with
/// [`WtCloseCode::SessionRevoked`] and returns (RoomBus drops with the bridge).
pub async fn drive_connection<V, A, B, F>(
    gateway: Arc<Mutex<AuthGateway<V, A>>>,
    conn_id: ConnectionId,
    connection: Connection,
    limits: PathLimits,
    cancels: Arc<ConnCancelRegistry>,
    mut on_bus: F,
) -> Result<(), WtCloseCode>
where
    V: TicketVerifier + Send + 'static,
    A: AllocateClient + Send + 'static,
    B: RoomBus + Send + 'static,
    F: FnMut(BusOpenCtx<'_>) -> Result<B, crate::room_bus::BusError> + Send + 'static,
{
    let (cancel, _cancel_guard) = cancels.register(conn_id);
    let mut phase = LivePhase::AwaitingAuth {
        control_send: None,
        control_recv: None,
        control_stream_id: None,
        next_stream_id: 1,
    };
    let mut read_buf = vec![0u8; 64 * 1024];
    let auth_deadline =
        tokio::time::Instant::now() + Duration::from_millis(AUTH_DEADLINE_MS.saturating_add(500));

    loop {
        match &mut phase {
            LivePhase::AwaitingAuth {
                control_send,
                control_recv,
                control_stream_id,
                next_stream_id,
            } => {
                if cancel.is_cancelled() {
                    return fail_revoked(&gateway, conn_id, &connection).await;
                }
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        return fail_revoked(&gateway, conn_id, &connection).await;
                    }
                    _ = tokio::time::sleep_until(auth_deadline) => {
                        let mut g = gateway.lock().await;
                        let out = g.handle(conn_id, AuthEvent::Deadline);
                        let code = match out {
                            AuthOutcome::Close(c) => c,
                            _ => WtCloseCode::AuthTimeout,
                        };
                        close_with(&connection, code);
                        return Err(code);
                    }
                    stream = connection.accept_bi(), if control_recv.is_none() => {
                        let (send, recv) = stream.map_err(|_| WtCloseCode::AuthFailed)?;
                        let stream_id = *next_stream_id;
                        *next_stream_id = next_stream_id.saturating_add(1);
                        {
                            let mut g = gateway.lock().await;
                            let out = g.handle(conn_id, AuthEvent::BidiStream { stream_id });
                            if let AuthOutcome::Close(code) = out {
                                close_with(&connection, code);
                                return Err(code);
                            }
                        }
                        *control_send = Some(send);
                        *control_recv = Some(recv);
                        *control_stream_id = Some(stream_id);
                    }
                    stream = connection.accept_bi(), if control_recv.is_some() => {
                        // Extra bidi before auth: notify AuthGateway (discard metric) and drain.
                        let Ok((_s, mut r)) = stream else { continue; };
                        let stream_id = *next_stream_id;
                        *next_stream_id = next_stream_id.saturating_add(1);
                        {
                            let mut g = gateway.lock().await;
                            let _ = g.handle(conn_id, AuthEvent::BidiStream { stream_id });
                        }
                        let _ = r.read(&mut read_buf).await;
                    }
                    stream = connection.accept_uni() => {
                        let Ok(mut r) = stream else { continue; };
                        let stream_id = *next_stream_id;
                        *next_stream_id = next_stream_id.saturating_add(1);
                        {
                            let mut g = gateway.lock().await;
                            let _ = g.handle(conn_id, AuthEvent::UniStream { stream_id });
                        }
                        let _ = r.read(&mut read_buf).await;
                    }
                    dgram = connection.receive_datagram() => {
                        let Ok(dgram) = dgram else {
                            let mut g = gateway.lock().await;
                            g.disconnect(conn_id);
                            return Err(WtCloseCode::AuthFailed);
                        };
                        let mut g = gateway.lock().await;
                        let _ = g.handle(
                            conn_id,
                            AuthEvent::Datagram { data: dgram.to_vec() },
                        );
                    }
                    read = async {
                        match control_recv.as_mut() {
                            Some(recv) => recv.read(&mut read_buf).await,
                            None => std::future::pending().await,
                        }
                    } => {
                        match read {
                            Ok(Some(n)) => {
                                let data = read_buf[..n].to_vec();
                                let stream_id = control_stream_id.expect("stream id");
                                let outcome = {
                                    let mut g = gateway.lock().await;
                                    g.handle(
                                        conn_id,
                                        AuthEvent::StreamData { stream_id, data },
                                    )
                                };
                                match outcome {
                                    AuthOutcome::Pending => {}
                                    AuthOutcome::Authenticated {
                                        allowed_prefix,
                                        allocate,
                                        ..
                                    } => {
                                        let bus = match on_bus(BusOpenCtx {
                                            allowed_prefix: &allowed_prefix,
                                            allocate: &allocate,
                                        }) {
                                            Ok(b) => b,
                                            Err(_) => {
                                                let mut g = gateway.lock().await;
                                                g.disconnect(conn_id);
                                                close_with(&connection, WtCloseCode::AuthFailed);
                                                return Err(WtCloseCode::AuthFailed);
                                            }
                                        };
                                        let mut bridge =
                                            NarrowJoinBridge::new(bus, stream_id, limits);
                                        if bridge.subscribe_room_frame().is_err() {
                                            let mut g = gateway.lock().await;
                                            g.disconnect(conn_id);
                                            close_with(&connection, WtCloseCode::AuthFailed);
                                            return Err(WtCloseCode::AuthFailed);
                                        }
                                        let send = control_send.take().expect("control send");
                                        let recv = control_recv.take().expect("control recv");
                                        phase = LivePhase::Joined {
                                            control_send: send,
                                            control_recv: recv,
                                            control_stream_id: stream_id,
                                            bridge,
                                            control_buf: Vec::new(),
                                        };
                                    }
                                    AuthOutcome::Close(code) => {
                                        close_with(&connection, code);
                                        return Err(code);
                                    }
                                    AuthOutcome::LeaseRenewed { .. }
                                    | AuthOutcome::LeaseDeniedAck { .. } => {}
                                }
                            }
                            Ok(None) | Err(_) => {
                                let mut g = gateway.lock().await;
                                g.disconnect(conn_id);
                                return Err(WtCloseCode::AuthFailed);
                            }
                        }
                    }
                }
            }
            LivePhase::Joined {
                control_send,
                control_recv,
                control_stream_id,
                bridge,
                control_buf,
            } => {
                if cancel.is_cancelled() {
                    return fail_revoked(&gateway, conn_id, &connection).await;
                }
                for out in bridge.drain_frame_outbound() {
                    if let Err(code) = apply_bridge_outbound(&connection, control_send, out).await {
                        return fail_conn(&gateway, conn_id, &connection, code).await;
                    }
                }
                if cancel.is_cancelled() {
                    return fail_revoked(&gateway, conn_id, &connection).await;
                }

                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        return fail_revoked(&gateway, conn_id, &connection).await;
                    }
                    stream = connection.accept_bi() => {
                        let Ok((_s, mut r)) = stream else {
                            let mut g = gateway.lock().await;
                            g.disconnect(conn_id);
                            return Ok(());
                        };
                        let _ = r.read(&mut read_buf).await;
                    }
                    stream = connection.accept_uni() => {
                        let Ok(mut r) = stream else {
                            let mut g = gateway.lock().await;
                            g.disconnect(conn_id);
                            return Ok(());
                        };
                        if let Ok(Some(n)) = r.read(&mut read_buf).await {
                            let data = read_buf[..n].to_vec();
                            let _ = bridge.handle(BridgeEvent::UniData { stream_id: 0, data });
                        }
                    }
                    dgram = connection.receive_datagram() => {
                        let Ok(dgram) = dgram else {
                            let mut g = gateway.lock().await;
                            g.disconnect(conn_id);
                            return Ok(());
                        };
                        let out = bridge.handle(BridgeEvent::Datagram {
                            data: dgram.to_vec(),
                        });
                        if let Err(code) =
                            apply_bridge_outbound(&connection, control_send, out).await
                        {
                            return fail_conn(&gateway, conn_id, &connection, code).await;
                        }
                    }
                    read = control_recv.read(&mut read_buf) => {
                        match read {
                            Ok(Some(n)) => {
                                control_buf.extend_from_slice(&read_buf[..n]);
                                if control_buf.len()
                                    > SPACE_FRAME_HEADER_BYTES + MAX_SPACE_PAYLOAD_BYTES
                                {
                                    close_with(&connection, WtCloseCode::FrameTooLarge);
                                    return Err(WtCloseCode::FrameTooLarge);
                                }
                                loop {
                                    let frame = match take_complete_space_frame(control_buf) {
                                        Ok(Some(f)) => f,
                                        Ok(None) => break,
                                        Err(code) => {
                                            close_with(&connection, code);
                                            return Err(code);
                                        }
                                    };
                                    let kind = peek_kind(&frame);
                                    if kind == Some(KIND_LEASE_RENEW) {
                                        if cancel.is_cancelled() {
                                            return fail_revoked(
                                                &gateway,
                                                conn_id,
                                                &connection,
                                            )
                                            .await;
                                        }
                                        let auth_out = {
                                            let mut g = gateway.lock().await;
                                            g.handle(
                                                conn_id,
                                                AuthEvent::StreamData {
                                                    stream_id: *control_stream_id,
                                                    data: frame,
                                                },
                                            )
                                        };
                                        match auth_out {
                                            AuthOutcome::LeaseRenewed {
                                                allocate,
                                                ack_frame,
                                            } => {
                                                if allocate.identity.is_some() {
                                                    let prefix =
                                                        bridge.bus().allowed_prefix().to_string();
                                                    let bus = match on_bus(BusOpenCtx {
                                                        allowed_prefix: &prefix,
                                                        allocate: &allocate,
                                                    }) {
                                                        Ok(b) => b,
                                                        Err(_) => {
                                                            let mut g = gateway.lock().await;
                                                            g.disconnect(conn_id);
                                                            close_with(
                                                                &connection,
                                                                WtCloseCode::AuthFailed,
                                                            );
                                                            return Err(WtCloseCode::AuthFailed);
                                                        }
                                                    };
                                                    if bridge.replace_bus(bus).is_err() {
                                                        let mut g = gateway.lock().await;
                                                        g.disconnect(conn_id);
                                                        close_with(
                                                            &connection,
                                                            WtCloseCode::AuthFailed,
                                                        );
                                                        return Err(WtCloseCode::AuthFailed);
                                                    }
                                                }
                                                if control_send.write_all(&ack_frame).await.is_err()
                                                {
                                                    let mut g = gateway.lock().await;
                                                    g.disconnect(conn_id);
                                                    close_with(
                                                        &connection,
                                                        WtCloseCode::LeaseDenied,
                                                    );
                                                    return Err(WtCloseCode::LeaseDenied);
                                                }
                                            }
                                            AuthOutcome::LeaseDeniedAck { ack_frame, .. } => {
                                                if control_send.write_all(&ack_frame).await.is_err()
                                                {
                                                    let mut g = gateway.lock().await;
                                                    g.disconnect(conn_id);
                                                    close_with(
                                                        &connection,
                                                        WtCloseCode::LeaseDenied,
                                                    );
                                                    return Err(WtCloseCode::LeaseDenied);
                                                }
                                            }
                                            AuthOutcome::Close(code) => {
                                                // Revoke may race ahead of sticky cancel observe:
                                                // prefer session_revoked over auth_failed.
                                                if cancel.is_cancelled() {
                                                    return fail_revoked(
                                                        &gateway,
                                                        conn_id,
                                                        &connection,
                                                    )
                                                    .await;
                                                }
                                                close_with(&connection, code);
                                                return Err(code);
                                            }
                                            _ => {}
                                        }
                                    } else {
                                        if cancel.is_cancelled() {
                                            return fail_revoked(
                                                &gateway,
                                                conn_id,
                                                &connection,
                                            )
                                            .await;
                                        }
                                        let out = bridge.handle(BridgeEvent::StreamData {
                                            stream_id: *control_stream_id,
                                            data: frame,
                                        });
                                        if let Err(code) = apply_bridge_outbound(
                                            &connection,
                                            control_send,
                                            out,
                                        )
                                        .await
                                        {
                                            return fail_conn(
                                                &gateway,
                                                conn_id,
                                                &connection,
                                                code,
                                            )
                                            .await;
                                        }
                                    }
                                }
                            }
                            Ok(None) | Err(_) => {
                                let mut g = gateway.lock().await;
                                g.disconnect(conn_id);
                                return Ok(());
                            }
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(5)) => {}
                }
            }
        }
    }
}

fn peek_kind(frame: &[u8]) -> Option<u16> {
    if frame.len() < 2 {
        return None;
    }
    Some(u16::from_be_bytes([frame[0], frame[1]]))
}

/// Returns `Ok(Some(frame))` when a full frame is ready, `Ok(None)` if truncated,
/// `Err(FrameTooLarge)` when the declared length exceeds the space-frame ceiling
/// (same bound as [`AuthGateway`](crate::AuthGateway) post-auth control).
fn take_complete_space_frame(buf: &mut Vec<u8>) -> Result<Option<Vec<u8>>, WtCloseCode> {
    if buf.len() < SPACE_FRAME_HEADER_BYTES {
        return Ok(None);
    }
    let len = u32::from_be_bytes([buf[2], buf[3], buf[4], buf[5]]) as usize;
    if len > MAX_SPACE_PAYLOAD_BYTES {
        buf.clear();
        return Err(WtCloseCode::FrameTooLarge);
    }
    let total = SPACE_FRAME_HEADER_BYTES.saturating_add(len);
    if buf.len() < total {
        return Ok(None);
    }
    Ok(Some(buf.drain(..total).collect()))
}

async fn apply_bridge_outbound(
    connection: &Connection,
    control_send: &mut SendStream,
    out: BridgeOutcome,
) -> Result<(), WtCloseCode> {
    match out {
        BridgeOutcome::Pending
        | BridgeOutcome::HostGenerationIgnored { .. }
        | BridgeOutcome::Rejected(_) => Ok(()),
        BridgeOutcome::ControlEcho { data } => control_send
            .write_all(&data)
            .await
            .map_err(|_| WtCloseCode::AuthFailed),
        BridgeOutcome::DatagramEcho { data } => connection
            .send_datagram(data)
            .map_err(|_| WtCloseCode::AuthFailed),
        BridgeOutcome::UniEcho { data, .. } => {
            let mut send = connection
                .open_uni()
                .await
                .map_err(|_| WtCloseCode::AuthFailed)?
                .await
                .map_err(|_| WtCloseCode::AuthFailed)?;
            send.write_all(&data)
                .await
                .map_err(|_| WtCloseCode::AuthFailed)
        }
    }
}

async fn fail_revoked<V: TicketVerifier, A: AllocateClient>(
    gateway: &Arc<Mutex<AuthGateway<V, A>>>,
    conn_id: ConnectionId,
    connection: &Connection,
) -> Result<(), WtCloseCode> {
    fail_conn(gateway, conn_id, connection, WtCloseCode::SessionRevoked).await
}

async fn fail_conn<V: TicketVerifier, A: AllocateClient>(
    gateway: &Arc<Mutex<AuthGateway<V, A>>>,
    conn_id: ConnectionId,
    connection: &Connection,
    code: WtCloseCode,
) -> Result<(), WtCloseCode> {
    let mut g = gateway.lock().await;
    g.disconnect(conn_id);
    close_with(connection, code);
    Err(code)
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

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::wt_control::WT_PROTOCOL_PIN;
    use std::collections::HashMap;

    #[test]
    fn chrome_quoted_wt_available_protocols_strips_quotes() {
        let mut h = HashMap::new();
        h.insert("wt-available-protocols".into(), "\"alchemy-wt/1\"".into());
        let offered = offered_protocols_from_headers(&h);
        assert_eq!(offered, vec![WT_PROTOCOL_PIN]);
    }
}
