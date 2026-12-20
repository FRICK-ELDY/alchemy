#[cfg(feature = "vector-harness")]
use std::collections::BTreeMap;

use alchemy_protocol::wt_control::{decode_auth_ticket_frame, WtCloseCode};
#[cfg(feature = "vector-harness")]
use serde_json::Value;

use crate::allocate::{AllocateClient, AllocateRequest, AllocateResponse};
use crate::session::{ConnectionId, SessionKey};
use crate::ticket::{TicketVerifier, VerifiedTicket};

use super::state::{AuthEvent, AuthGateway, AuthOutcome, Phase, PreAuthAction};

impl<V: TicketVerifier, A: AllocateClient> AuthGateway<V, A> {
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
        use alchemy_protocol::space_transport::{decode_space_frame, guest_control_frame_prefix};
        use alchemy_protocol::wt_control::FrameError;
        use alchemy_protocol::wt_lease::KIND_LEASE_RENEW;

        loop {
            let Some(state) = self.conns.get_mut(&conn) else {
                return AuthOutcome::Close(WtCloseCode::AuthFailed);
            };
            if state.phase != Phase::Authenticated {
                return AuthOutcome::Close(WtCloseCode::AuthFailed);
            }
            let total = match guest_control_frame_prefix(&state.control_buf) {
                Ok(frame) => frame.len(),
                Err(FrameError::Truncated) => return AuthOutcome::Pending,
                Err(e) => return self.close_conn(conn, e.close_code()),
            };
            let frame: Vec<u8> = state.control_buf.drain(..total).collect();
            let Ok((kind, payload)) = decode_space_frame(&frame) else {
                return self.close_conn(conn, WtCloseCode::LeaseDenied);
            };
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
}
