use std::sync::Arc;
use std::time::Duration;

use alchemy_protocol::space_transport::{
    encode_space_frame, guest_control_frame_prefix, PathLimits, KIND_JOIN_READY,
};
use alchemy_protocol::wt_control::{FrameError, WtCloseCode, AUTH_DEADLINE_MS};
use alchemy_protocol::wt_lease::KIND_LEASE_RENEW;
use tokio::sync::Mutex;
use wtransport::{Connection, RecvStream, SendStream};

use crate::allocate::AllocateClient;
use crate::auth::{AuthEvent, AuthGateway, AuthOutcome};
use crate::join::NarrowJoinBridge;
use crate::room_bus::RoomBus;
use crate::session::ConnectionId;
use crate::ticket::TicketVerifier;

use super::accept::BusOpenCtx;
use super::cancel::ConnCancelRegistry;
use super::transport::{apply_bridge_outbound, close_with, fail_conn, fail_revoked, write_control};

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
        /// A single incomplete control frame plus at most one socket-read chunk.
        control_buf: Vec<u8>,
    },
}

/// Drive one live WT connection through auth + narrow join until close.
///
/// Registers `conn_id` on `cancels` for world revoke (x0162). On cancel, closes with
/// [`WtCloseCode::SessionRevoked`] and returns (RoomBus drops with the bridge).
pub async fn drive_connection<V, A, B, F>(
    gateway: Arc<Mutex<AuthGateway<V, A>>>,
    conn_id: ConnectionId,
    connection: Connection,
    cancels: Arc<ConnCancelRegistry>,
    mut on_bus: F,
) -> Result<(), WtCloseCode>
where
    V: TicketVerifier + Send + 'static,
    A: AllocateClient + Send + 'static,
    B: RoomBus + Send + Sync + 'static,
    F: FnMut(BusOpenCtx<'_>) -> Result<B, crate::room_bus::BusError> + Send + 'static,
{
    let (cancel, _cancel_guard) = cancels.register(conn_id);
    let mut phase = LivePhase::AwaitingAuth {
        control_send: None,
        control_recv: None,
        control_stream_id: None,
        next_stream_id: 1,
    };
    let mut read_buf = vec![0u8; 8 * 1024];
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
                        // Drop extra bidi without waiting for its sender.
                        let Ok((_s, _r)) = stream else { continue; };
                        let stream_id = *next_stream_id;
                        *next_stream_id = next_stream_id.saturating_add(1);
                        {
                            let mut g = gateway.lock().await;
                            let _ = g.handle(conn_id, AuthEvent::BidiStream { stream_id });
                        }
                    }
                    stream = connection.accept_uni() => {
                        let Ok(_r) = stream else { continue; };
                        let stream_id = *next_stream_id;
                        *next_stream_id = next_stream_id.saturating_add(1);
                        {
                            let mut g = gateway.lock().await;
                            let _ = g.handle(conn_id, AuthEvent::UniStream { stream_id });
                        }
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
                                        let limits = PathLimits::new(
                                            connection.max_datagram_size().unwrap_or(0),
                                        );
                                        let mut bridge = NarrowJoinBridge::new(bus, stream_id, limits);
                                        if bridge.subscribe_room_frame().is_err() {
                                            let mut g = gateway.lock().await;
                                            g.disconnect(conn_id);
                                            close_with(&connection, WtCloseCode::AuthFailed);
                                            return Err(WtCloseCode::AuthFailed);
                                        }
                                        let mut send = control_send.take().expect("control send");
                                        let recv = control_recv.take().expect("control recv");
                                        let ready = encode_space_frame(KIND_JOIN_READY, b"")
                                            .expect("empty join-ready payload");
                                        if let Err(code) = write_control(
                                            &mut send,
                                            &ready,
                                            &cancel,
                                            WtCloseCode::AuthFailed,
                                        ).await {
                                            return fail_conn(&gateway, conn_id, &connection, code).await;
                                        }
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
                bridge.update_path_limits(PathLimits::new(
                    connection.max_datagram_size().unwrap_or(0),
                ));
                for out in bridge.drain_frame_outbound() {
                    if let Err(code) =
                        apply_bridge_outbound(&connection, control_send, &cancel, out).await
                    {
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
                        let Ok((_s, _r)) = stream else {
                            let mut g = gateway.lock().await;
                            g.disconnect(conn_id);
                            return Ok(());
                        };
                    }
                    stream = connection.accept_uni() => {
                        let Ok(_r) = stream else {
                            let mut g = gateway.lock().await;
                            g.disconnect(conn_id);
                            return Ok(());
                        };
                    }
                    dgram = connection.receive_datagram() => {
                        let Ok(dgram) = dgram else {
                            let mut g = gateway.lock().await;
                            g.disconnect(conn_id);
                            return Ok(());
                        };
                        let out = bridge.on_live_datagram(&dgram);
                        if let Err(code) =
                            apply_bridge_outbound(&connection, control_send, &cancel, out).await
                        {
                            return fail_conn(&gateway, conn_id, &connection, code).await;
                        }
                    }
                    read = control_recv.read(&mut read_buf) => {
                        match read {
                            Ok(Some(n)) => {
                                control_buf.extend_from_slice(&read_buf[..n]);
                                let mut remaining = control_buf.as_slice();
                                loop {
                                    let frame = match guest_control_frame_prefix(remaining) {
                                        Ok(frame) => frame,
                                        Err(FrameError::Truncated) => break,
                                        Err(code) => {
                                            return fail_conn(
                                                &gateway, conn_id, &connection, code.close_code(),
                                            ).await;
                                        }
                                    };
                                    remaining = &remaining[frame.len()..];
                                    if u16::from_be_bytes([frame[0], frame[1]]) == KIND_LEASE_RENEW {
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
                                                    data: frame.to_vec(),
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
                                                if let Err(code) = write_control(
                                                    control_send, &ack_frame, &cancel,
                                                    WtCloseCode::LeaseDenied,
                                                ).await {
                                                    return fail_conn(&gateway, conn_id, &connection, code).await;
                                                }
                                            }
                                            AuthOutcome::LeaseDeniedAck { ack_frame, .. } => {
                                                if let Err(code) = write_control(
                                                    control_send, &ack_frame, &cancel,
                                                    WtCloseCode::LeaseDenied,
                                                ).await {
                                                    return fail_conn(&gateway, conn_id, &connection, code).await;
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
                                        let out = tokio::select! {
                                            biased;
                                            _ = cancel.cancelled() => {
                                                return fail_revoked(&gateway, conn_id, &connection).await;
                                            }
                                            out = bridge.on_live_control(*control_stream_id, frame) => out,
                                        };
                                        if let Err(code) = apply_bridge_outbound(
                                            &connection,
                                            control_send,
                                            &cancel,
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
                                let consumed = control_buf.len() - remaining.len();
                                control_buf.drain(..consumed);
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
