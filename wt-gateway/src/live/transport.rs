use std::sync::Arc;

use alchemy_protocol::space_transport::{decode_space_frame_header, SPACE_FRAME_HEADER_BYTES};
use alchemy_protocol::wt_control::WtCloseCode;
use tokio::sync::Mutex;
use wtransport::error::SendDatagramError;
use wtransport::{Connection, RecvStream, SendStream};

use crate::allocate::AllocateClient;
use crate::auth::AuthGateway;
use crate::bridge::BridgeOutcome;
use crate::session::ConnectionId;
use crate::ticket::TicketVerifier;

use super::cancel::ConnCancel;

pub(super) fn close_with(connection: &Connection, code: WtCloseCode) {
    connection.close(
        wtransport::VarInt::from_u32(code.as_u32()),
        code.as_str().as_bytes(),
    );
}

/// Read exactly one bounded space frame for the live smoke clients and harnesses.
///
/// # Errors
/// Returns an error on I/O failure, unexpected EOF or oversized declared payload.
pub async fn read_space_frame(recv: &mut RecvStream) -> std::io::Result<(u16, Vec<u8>)> {
    let mut header = [0; SPACE_FRAME_HEADER_BYTES];
    recv.read_exact(&mut header)
        .await
        .map_err(std::io::Error::other)?;
    let (kind, len) = decode_space_frame_header(&header)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let mut data = vec![0; len];
    recv.read_exact(&mut data)
        .await
        .map_err(std::io::Error::other)?;
    Ok((kind, data))
}

pub(super) async fn apply_bridge_outbound(
    connection: &Connection,
    control_send: &mut SendStream,
    cancel: &ConnCancel,
    out: BridgeOutcome,
) -> Result<(), WtCloseCode> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(WtCloseCode::SessionRevoked),
        result = async {
            let data = match out {
                BridgeOutcome::Pending
                | BridgeOutcome::HostGenerationIgnored { .. }
                | BridgeOutcome::Rejected(_) => return Ok(()),
                BridgeOutcome::ControlEcho { data } => return control_send
                    .write_all(&data)
                    .await
                    .map_err(|_| WtCloseCode::AuthFailed),
                BridgeOutcome::DatagramEcho { data } => match connection.send_datagram(&data) {
                    Ok(()) => return Ok(()),
                    // The live path MTU may change after the batch was classified.
                    Err(SendDatagramError::TooLarge | SendDatagramError::UnsupportedByPeer) => data,
                    Err(SendDatagramError::NotConnected) => return Err(WtCloseCode::AuthFailed),
                },
                BridgeOutcome::UniEcho { data, .. } => data,
            };
            let mut send = connection.open_uni()
                .await
                .map_err(|_| WtCloseCode::AuthFailed)?
                .await
                .map_err(|_| WtCloseCode::AuthFailed)?;
            send.write_all(&data).await.map_err(|_| WtCloseCode::AuthFailed)
        } => result,
    }
}

pub(super) async fn write_control(
    send: &mut SendStream,
    data: &[u8],
    cancel: &ConnCancel,
    error_code: WtCloseCode,
) -> Result<(), WtCloseCode> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(WtCloseCode::SessionRevoked),
        result = send.write_all(data) => result.map_err(|_| error_code),
    }
}

pub(super) async fn fail_revoked<V: TicketVerifier, A: AllocateClient>(
    gateway: &Arc<Mutex<AuthGateway<V, A>>>,
    conn_id: ConnectionId,
    connection: &Connection,
) -> Result<(), WtCloseCode> {
    fail_conn(gateway, conn_id, connection, WtCloseCode::SessionRevoked).await
}

pub(super) async fn fail_conn<V: TicketVerifier, A: AllocateClient>(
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
