//! 1-RTT auth connection state machine (design D4b / D6 / D8).

use std::collections::BTreeMap;
use std::time::Instant;

use alchemy_protocol::wt_control::{
    decode_auth_ticket_frame, negotiate_protocols, NegotiatedProtocols, WtCloseCode,
    AUTH_DEADLINE_MS,
};
#[cfg(feature = "vector-harness")]
use serde_json::Value;

use crate::allocate::{AllocateClient, AllocateRequest, AllocateResponse};
use crate::metrics::AuthMetrics;
use crate::origin::OriginAllowlist;
use crate::session::{ConnectionId, SessionKey, SessionTable};
use crate::ticket::{TicketVerifier, TicketVerifyError, VerifiedTicket};

#[derive(Debug, Clone)]
pub struct GatewayConfig {
    pub wt_endpoint: String,
    pub origin: OriginAllowlist,
    pub auth_deadline_ms: u64,
}

impl GatewayConfig {
    pub fn new(
        wt_endpoint: impl Into<String>,
        origins: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            wt_endpoint: wt_endpoint.into(),
            origin: OriginAllowlist::new(origins),
            auth_deadline_ms: AUTH_DEADLINE_MS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    AwaitingTicket,
    Authenticated,
    Closed,
}

#[derive(Debug)]
struct ConnState {
    phase: Phase,
    accepted_at: Instant,
    control_stream: Option<u64>,
    control_buf: Vec<u8>,
    negotiated: NegotiatedProtocols,
    session_key: Option<SessionKey>,
    verified: Option<VerifiedTicket>,
    /// Compact JWT retained for lease renew allocate (x015d).
    ticket_jwt: Option<String>,
}

/// Inbound transport events (no live QUIC dependency in this skeleton).
#[derive(Debug, Clone)]
pub enum AuthEvent {
    /// Client opened a bidirectional stream (`stream_id` Gateway-local).
    BidiStream { stream_id: u64 },
    /// Bytes on a bidi stream.
    StreamData { stream_id: u64, data: Vec<u8> },
    /// Client datagram (ignored until authenticated).
    Datagram { data: Vec<u8> },
    /// Uni-directional stream open (ignored until authenticated).
    UniStream { stream_id: u64 },
    /// Auth deadline tick.
    Deadline,
    /// Authenticated-session liveness miss (design D8 HB sweep).
    /// Same T1 cleanup as [`AuthGateway::disconnect`] — **no** application close code
    /// (peer is already dead; do not reuse [`WtCloseCode::AuthTimeout`]).
    HeartbeatMiss,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreAuthAction {
    /// Event ignored (not processed, not buffered for later).
    Discarded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthOutcome {
    /// Still waiting for a complete ticket frame.
    Pending,
    /// Authenticated; allocate already invoked successfully.
    ///
    /// When [`AllocateResponse::identity`] is `Some`, callers open zenohd via
    /// [`crate::open_zenoh_room_bus`] / [`crate::bind_zenoh_echo`] (or live-wt
    /// `zenoh_bus_factory`; 1 WT = 1 mTLS). Recording doubles leave `identity` empty
    /// and use [`crate::InMemoryRoomBus`] in harnesses.
    Authenticated {
        ticket: Box<VerifiedTicket>,
        allowed_prefix: String,
        allocate: AllocateResponse,
    },
    /// Lease renew succeeded (x015d); WT stays open. Caller **must** swap RoomBus / mTLS
    /// when `allocate.identity` is present (no-stop rollover). `ack_frame` goes on the
    /// control Stream.
    LeaseRenewed {
        allocate: AllocateResponse,
        ack_frame: Vec<u8>,
    },
    /// Lease renew soft-denied; WT stays open. Deliver `ack_frame` on the control Stream.
    LeaseDeniedAck {
        ack_frame: Vec<u8>,
        reason: &'static str,
    },
    /// Connection must close with this code.
    Close(WtCloseCode),
}

pub struct AuthGateway<V: TicketVerifier, A: AllocateClient> {
    pub config: GatewayConfig,
    pub verifier: V,
    pub allocate: A,
    pub sessions: SessionTable,
    pub metrics: AuthMetrics,
    conns: BTreeMap<ConnectionId, ConnState>,
    /// Wall-clock override for tests (unix seconds).
    pub now_unix: Option<i64>,
}

impl<V: TicketVerifier, A: AllocateClient> AuthGateway<V, A> {
    pub fn new(config: GatewayConfig, verifier: V, allocate: A) -> Self {
        Self {
            config,
            verifier,
            allocate,
            sessions: SessionTable::new(),
            metrics: AuthMetrics::new(),
            conns: BTreeMap::new(),
            now_unix: None,
        }
    }

    fn now(&self) -> i64 {
        self.now_unix.unwrap_or_else(crate::ticket::now_unix)
    }

    /// Accept a WT connection after Origin + `protocols` negotiation.
    ///
    /// Re-using a `ConnectionId` first clears any prior session for that id (T1 + conn map).
    pub fn accept(
        &mut self,
        conn: ConnectionId,
        origin: &str,
        offered_protocols: &[&str],
    ) -> Result<(), WtCloseCode> {
        if !self.config.origin.allows(origin) {
            self.metrics.incr_close(WtCloseCode::OriginDenied);
            return Err(WtCloseCode::OriginDenied);
        }
        let negotiated = negotiate_protocols(offered_protocols).inspect_err(|c| {
            self.metrics.incr_close(*c);
        })?;
        // Drop prior auth/session for this id before opening a new AwaitingTicket phase.
        self.disconnect(conn);
        self.conns.insert(
            conn,
            ConnState {
                phase: Phase::AwaitingTicket,
                accepted_at: Instant::now(),
                control_stream: None,
                control_buf: Vec::new(),
                negotiated,
                session_key: None,
                verified: None,
                ticket_jwt: None,
            },
        );
        Ok(())
    }

    /// Negotiated `protocols` for an accepted connection (if still open).
    pub fn negotiated(&self, conn: ConnectionId) -> Option<NegotiatedProtocols> {
        self.conns.get(&conn).map(|s| s.negotiated)
    }

    pub fn handle(&mut self, conn: ConnectionId, event: AuthEvent) -> AuthOutcome {
        // HB miss on an already-dropped id is a no-op (same as calling disconnect twice) —
        // never invent AuthFailed / AuthTimeout close codes for liveness sweep.
        if matches!(event, AuthEvent::HeartbeatMiss) && !self.conns.contains_key(&conn) {
            return AuthOutcome::Pending;
        }
        let Some(state) = self.conns.get(&conn) else {
            return AuthOutcome::Close(WtCloseCode::AuthFailed);
        };
        if state.phase == Phase::Closed {
            return AuthOutcome::Close(WtCloseCode::AuthFailed);
        }

        match event {
            AuthEvent::Deadline => self.on_deadline(conn),
            AuthEvent::HeartbeatMiss => self.on_heartbeat_miss(conn),
            AuthEvent::Datagram { .. } | AuthEvent::UniStream { .. } => {
                self.on_pre_auth_noise(conn, event)
            }
            AuthEvent::BidiStream { stream_id } => self.on_bidi(conn, stream_id),
            AuthEvent::StreamData { stream_id, data } => self.on_stream_data(conn, stream_id, data),
        }
    }

    /// Inject protocol shared-vector **claims** (no JWT / no control frame).
    ///
    /// Production path is [`AuthEvent::StreamData`] → `decode_auth_ticket_frame` →
    /// [`TicketVerifier::verify_jwt`]. This helper exists so x0155 claim catalogs can drive
    /// allocate-gate tests without signed JWT bytes (D19: do not copy vectors).
    #[cfg(feature = "vector-harness")]
    pub fn complete_with_claims(
        &mut self,
        conn: ConnectionId,
        claims: &BTreeMap<String, Value>,
    ) -> AuthOutcome {
        let phase = self.conns.get(&conn).map(|s| s.phase);
        match phase {
            Some(Phase::AwaitingTicket) => {}
            Some(Phase::Authenticated) => {
                self.metrics.incr("already_authenticated");
                return AuthOutcome::Pending;
            }
            Some(Phase::Closed) | None => {
                return AuthOutcome::Close(WtCloseCode::AuthFailed);
            }
        }
        let now = self.now();
        let endpoint = self.config.wt_endpoint.clone();
        match self.verifier.verify_claims(claims, &endpoint, now) {
            Ok(ticket) => self.finish_auth(conn, ticket, String::new()),
            Err(err) => self.fail_verify(conn, err),
        }
    }

    fn on_deadline(&mut self, conn: ConnectionId) -> AuthOutcome {
        let Some(state) = self.conns.get(&conn) else {
            return AuthOutcome::Close(WtCloseCode::AuthFailed);
        };
        if state.phase != Phase::AwaitingTicket {
            return AuthOutcome::Pending;
        }
        let elapsed = state.accepted_at.elapsed().as_millis() as u64;
        if elapsed < self.config.auth_deadline_ms {
            return AuthOutcome::Pending;
        }
        self.close_conn(conn, WtCloseCode::AuthTimeout)
    }

    fn on_pre_auth_noise(&mut self, conn: ConnectionId, event: AuthEvent) -> AuthOutcome {
        let phase = self
            .conns
            .get(&conn)
            .map(|s| s.phase)
            .unwrap_or(Phase::Closed);
        match phase {
            Phase::Authenticated => {
                // Post-auth datagram/uni belong to EchoBridge (x0158), not AuthGateway.
                let _ = event;
                AuthOutcome::Pending
            }
            Phase::AwaitingTicket => {
                // Design: do not process or buffer.
                let _ = PreAuthAction::Discarded;
                self.metrics.incr("pre_auth_discarded");
                AuthOutcome::Pending
            }
            Phase::Closed => AuthOutcome::Close(WtCloseCode::AuthFailed),
        }
    }

    fn on_bidi(&mut self, conn: ConnectionId, stream_id: u64) -> AuthOutcome {
        let Some(state) = self.conns.get_mut(&conn) else {
            return AuthOutcome::Close(WtCloseCode::AuthFailed);
        };
        match state.phase {
            Phase::Authenticated => AuthOutcome::Pending,
            Phase::Closed => AuthOutcome::Close(WtCloseCode::AuthFailed),
            Phase::AwaitingTicket => {
                if state.control_stream.is_none() {
                    state.control_stream = Some(stream_id);
                    AuthOutcome::Pending
                } else {
                    // Extra bidi before auth: discard (do not buffer / process).
                    self.metrics.incr("pre_auth_discarded");
                    AuthOutcome::Pending
                }
            }
        }
    }

    fn on_stream_data(&mut self, conn: ConnectionId, stream_id: u64, data: Vec<u8>) -> AuthOutcome {
        let Some(state) = self.conns.get_mut(&conn) else {
            return AuthOutcome::Close(WtCloseCode::AuthFailed);
        };
        match state.phase {
            Phase::Closed => return AuthOutcome::Close(WtCloseCode::AuthFailed),
            Phase::Authenticated => {
                if state.control_stream != Some(stream_id) {
                    self.metrics.incr("post_auth_non_control_discarded");
                    return AuthOutcome::Pending;
                }
                state.control_buf.extend_from_slice(&data);
                return self.on_authenticated_control(conn);
            }
            Phase::AwaitingTicket => {}
        }
        if state.control_stream != Some(stream_id) {
            self.metrics.incr("pre_auth_discarded");
            return AuthOutcome::Pending;
        }
        state.control_buf.extend_from_slice(&data);
        let max_frame = alchemy_protocol::wt_control::AUTH_TICKET_HEADER_BYTES
            + alchemy_protocol::wt_control::MAX_TICKET_PAYLOAD_BYTES;
        if state.control_buf.len() > max_frame {
            return self.close_conn(conn, WtCloseCode::FrameTooLarge);
        }
        match alchemy_protocol::wt_control::auth_ticket_frame_total_len(&state.control_buf) {
            Err(alchemy_protocol::wt_control::FrameError::Truncated) => AuthOutcome::Pending,
            Err(e) => self.close_conn(conn, e.close_code()),
            Ok(need) => {
                if state.control_buf.len() > need {
                    return self.close_conn(conn, WtCloseCode::AuthFailed);
                }
                let frame = std::mem::take(&mut state.control_buf);
                match decode_auth_ticket_frame(&frame) {
                    Ok(jwt) => {
                        let jwt = jwt.to_string();
                        let now = self.now();
                        let endpoint = self.config.wt_endpoint.clone();
                        match self.verifier.verify_jwt(&jwt, &endpoint, now) {
                            Ok(ticket) => self.finish_auth(conn, ticket, jwt),
                            Err(err) => self.fail_verify(conn, err),
                        }
                    }
                    Err(e) => self.close_conn(conn, e.close_code()),
                }
            }
        }
    }

    /// Post-auth control Stream: lease renew (x015d). Other kinds stay Pending (HB etc.).
    fn on_authenticated_control(&mut self, conn: ConnectionId) -> AuthOutcome {
        use alchemy_protocol::space_transport::{
            decode_space_frame, MAX_SPACE_PAYLOAD_BYTES, SPACE_FRAME_HEADER_BYTES,
        };
        use alchemy_protocol::wt_lease::KIND_LEASE_RENEW;

        loop {
            let Some(state) = self.conns.get_mut(&conn) else {
                return AuthOutcome::Close(WtCloseCode::AuthFailed);
            };
            if state.phase != Phase::Authenticated {
                return AuthOutcome::Close(WtCloseCode::AuthFailed);
            }
            if state.control_buf.len() > SPACE_FRAME_HEADER_BYTES + MAX_SPACE_PAYLOAD_BYTES {
                return self.close_conn(conn, WtCloseCode::FrameTooLarge);
            }
            if state.control_buf.len() < SPACE_FRAME_HEADER_BYTES {
                return AuthOutcome::Pending;
            }
            let kind = u16::from_be_bytes([state.control_buf[0], state.control_buf[1]]);
            let len = u32::from_be_bytes([
                state.control_buf[2],
                state.control_buf[3],
                state.control_buf[4],
                state.control_buf[5],
            ]) as usize;
            if len > MAX_SPACE_PAYLOAD_BYTES {
                return self.close_conn(conn, WtCloseCode::FrameTooLarge);
            }
            let total = SPACE_FRAME_HEADER_BYTES + len;
            if state.control_buf.len() < total {
                return AuthOutcome::Pending;
            }
            let frame: Vec<u8> = state.control_buf.drain(..total).collect();
            let Ok((frame_kind, payload)) = decode_space_frame(&frame) else {
                return self.close_conn(conn, WtCloseCode::LeaseDenied);
            };
            if frame_kind != kind {
                return self.close_conn(conn, WtCloseCode::LeaseDenied);
            }
            if kind != KIND_LEASE_RENEW {
                // HB / leave / version — not handled here; consume and continue.
                self.metrics.incr("control_ignored");
                continue;
            }
            return self.finish_lease_renew(conn, payload);
        }
    }

    fn finish_lease_renew(&mut self, conn: ConnectionId, payload: &[u8]) -> AuthOutcome {
        let Some(state) = self.conns.get(&conn) else {
            return AuthOutcome::Close(WtCloseCode::AuthFailed);
        };
        if state.phase != Phase::Authenticated {
            return AuthOutcome::Close(WtCloseCode::LeaseDenied);
        }
        let Some(ticket) = state.verified.clone() else {
            return AuthOutcome::Close(WtCloseCode::LeaseDenied);
        };
        let ticket_jwt = state.ticket_jwt.clone().unwrap_or_default();
        let now = self.now();
        let outcome = crate::lease::process_lease_renew(
            &mut self.allocate,
            &ticket,
            &ticket_jwt,
            payload,
            now,
        );
        match outcome {
            crate::lease::LeaseOutcome::Renewed {
                allocate,
                ack_frame,
            } => {
                // Kick may have raced during allocate: do not hand out new mTLS if gone.
                if !self.is_authenticated(conn) {
                    self.metrics.incr("lease_renew_race_revoked");
                    return AuthOutcome::Close(WtCloseCode::SessionRevoked);
                }
                self.metrics.incr("lease_renew_ok");
                AuthOutcome::LeaseRenewed {
                    allocate,
                    ack_frame,
                }
            }
            crate::lease::LeaseOutcome::DeniedAck { ack_frame, reason } => {
                self.metrics.incr("lease_renew_denied");
                self.metrics.incr(reason);
                AuthOutcome::LeaseDeniedAck { ack_frame, reason }
            }
            crate::lease::LeaseOutcome::Close(code) => {
                self.metrics.incr("lease_renew_close");
                self.close_conn(conn, code)
            }
        }
    }

    fn fail_verify(&mut self, conn: ConnectionId, err: TicketVerifyError) -> AuthOutcome {
        self.metrics.incr(err.metric_label());
        self.close_conn(conn, WtCloseCode::AuthFailed)
    }

    fn finish_auth(
        &mut self,
        conn: ConnectionId,
        ticket: VerifiedTicket,
        ticket_jwt: String,
    ) -> AuthOutcome {
        match self.conns.get(&conn).map(|s| s.phase) {
            Some(Phase::AwaitingTicket) => {}
            Some(Phase::Authenticated) => {
                self.metrics.incr("already_authenticated");
                return AuthOutcome::Pending;
            }
            Some(Phase::Closed) | None => {
                return AuthOutcome::Close(WtCloseCode::AuthFailed);
            }
        }

        let key = SessionKey::new(ticket.sub.clone(), ticket.room_id.clone());
        // Defense in depth: same conn already bound must not allocate again.
        if self.sessions.connections(&key).contains(&conn) {
            self.metrics.incr("already_authenticated");
            if let Some(state) = self.conns.get_mut(&conn) {
                state.phase = Phase::Authenticated;
                state.session_key = Some(key);
                state.verified = Some(ticket.clone());
                state.ticket_jwt = Some(ticket_jwt);
            }
            return AuthOutcome::Authenticated {
                allowed_prefix: ticket.allowed_prefix.clone(),
                ticket: Box::new(ticket),
                allocate: AllocateResponse {
                    ok: true,
                    identity: None,
                    expires_in: 300,
                },
            };
        }
        if self.sessions.try_register(key.clone(), conn).is_err() {
            return self.close_conn(conn, WtCloseCode::SessionConflict);
        }

        let req = AllocateRequest::from_verified(&ticket, ticket_jwt.clone());
        let allocate = match self.allocate.allocate(&req) {
            Ok(resp) if resp.ok => resp,
            Ok(_) | Err(_) => {
                self.sessions.unregister(&key, conn);
                self.metrics.incr("allocate_failed");
                return self.close_conn(conn, WtCloseCode::AuthFailed);
            }
        };

        if let Some(state) = self.conns.get_mut(&conn) {
            state.phase = Phase::Authenticated;
            state.session_key = Some(key);
            state.verified = Some(ticket.clone());
            state.ticket_jwt = Some(ticket_jwt);
        }
        self.metrics.incr("auth_ok");
        AuthOutcome::Authenticated {
            allowed_prefix: ticket.allowed_prefix.clone(),
            ticket: Box::new(ticket),
            allocate,
        }
    }

    fn close_conn(&mut self, conn: ConnectionId, code: WtCloseCode) -> AuthOutcome {
        if let Some(mut state) = self.conns.remove(&conn) {
            state.phase = Phase::Closed;
            if let Some(key) = state.session_key.take() {
                self.sessions.unregister(&key, conn);
            }
        }
        self.metrics.incr_close(code);
        AuthOutcome::Close(code)
    }

    pub fn disconnect(&mut self, conn: ConnectionId) {
        if let Some(state) = self.conns.remove(&conn) {
            if let Some(key) = state.session_key.as_ref() {
                self.sessions.unregister(key, conn);
            }
        }
    }

    /// Heartbeat miss on an authenticated connection: free the T1 slot (D8).
    /// Same path as transport drop ([`Self::disconnect`]) — does **not** invent a close
    /// code (AuthTimeout remains pre-auth ticket deadline only). Does not replace /
    /// steal another session — only drops the missed `conn`.
    fn on_heartbeat_miss(&mut self, conn: ConnectionId) -> AuthOutcome {
        let Some(state) = self.conns.get(&conn) else {
            return AuthOutcome::Pending;
        };
        if state.phase != Phase::Authenticated {
            // Pre-auth liveness is the auth deadline path, not HB.
            return AuthOutcome::Pending;
        }
        self.metrics.incr("heartbeat_miss");
        self.disconnect(conn);
        AuthOutcome::Pending
    }

    /// world kick / deny → immediate close of every WT for `(sub, room_id)` (x015c / D18).
    ///
    /// Single disconnect authority is [`SessionTable`]: only connections **registered** under
    /// that key (post T1 / auth) are closed. Pre-auth WT (ticket not finished) are not in the
    /// table and are **not** closed here. Other `(sub, room_id)` pairs are untouched.
    ///
    /// Returns `(ConnectionId, AuthOutcome::Close(SessionRevoked))` for each closed WT.
    /// Callers **must** drop the per-conn RoomBus / mTLS Session for those ids (1 WT = 1 mTLS).
    pub fn revoke(&mut self, room_id: &str, sub: &str) -> Vec<(ConnectionId, AuthOutcome)> {
        let key = SessionKey::new(sub, room_id);
        // Take under the key so a concurrent try_register cannot race into this set mid-loop.
        let conns = self.sessions.take_connections(&key);
        if conns.is_empty() {
            self.metrics.incr("revoke_no_match");
            return Vec::new();
        }
        self.metrics.incr("revoke");
        let mut out = Vec::with_capacity(conns.len());
        for conn in conns {
            if !self.conns.contains_key(&conn) {
                self.metrics.incr("revoke_orphan_slot");
                continue;
            }
            // close_conn also unregister's session_key (already taken → no-op).
            out.push((conn, self.close_conn(conn, WtCloseCode::SessionRevoked)));
        }
        out
    }

    pub fn is_authenticated(&self, conn: ConnectionId) -> bool {
        self.conns
            .get(&conn)
            .is_some_and(|s| s.phase == Phase::Authenticated)
    }

    /// Control stream id chosen during 1-RTT auth (for [`crate::bridge::EchoBridge`]).
    pub fn control_stream(&self, conn: ConnectionId) -> Option<u64> {
        self.conns.get(&conn).and_then(|s| s.control_stream)
    }

    /// Verified ticket after auth (prefix / room binding for the bus).
    pub fn verified_ticket(&self, conn: ConnectionId) -> Option<&VerifiedTicket> {
        self.conns.get(&conn).and_then(|s| s.verified.as_ref())
    }

    pub fn pre_auth_discard_count(&self) -> u64 {
        self.metrics.get("pre_auth_discarded")
    }
}
