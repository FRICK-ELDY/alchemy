//! Shared SHUTDOWN / AUTH_PUSH / KICK_EVICT line handling for TCP and pipe transports.

use crate::kick_evict::KickEvictHandles;
use alchemy_protocol::host_ipc::{authenticates_shutdown, parse_auth_push, parse_kick_evict};
use host_server::room_token::AuthBrokerInbox;
use std::io::Write;

pub(super) enum ClientResult {
    Shutdown,
    AuthPushed,
    KickEvicted,
    Ignored,
}

pub(super) fn handle_line(
    line: &str,
    expected_token: &str,
    inbox: &AuthBrokerInbox,
    kick: &KickEvictHandles,
    writer: &mut impl Write,
) -> ClientResult {
    if authenticates_shutdown(line, expected_token) {
        return ClientResult::Shutdown;
    }
    if let Some(push) = parse_auth_push(line, expected_token) {
        match inbox.store(push) {
            Ok(()) => {
                let _ = writer.write_all(b"OK\n");
                let _ = writer.flush();
                log::info!("host IPC: accepted AUTH_PUSH from parent broker");
                return ClientResult::AuthPushed;
            }
            Err(err) => {
                let _ = writer.write_all(b"ERR\n");
                let _ = writer.flush();
                log::error!("host IPC: AUTH_PUSH store failed ({err}); replied ERR");
                return ClientResult::Ignored;
            }
        }
    }
    if let Some(sub) = parse_kick_evict(line, expected_token) {
        kick.deny_and_evict(&sub);
        let _ = writer.write_all(b"OK\n");
        let _ = writer.flush();
        log::info!("host IPC: accepted KICK_EVICT sub={sub}");
        return ClientResult::KickEvicted;
    }
    if line.trim_start().starts_with("AUTH_PUSH") || line.trim_start().starts_with("KICK_EVICT") {
        let _ = writer.write_all(b"ERR\n");
        let _ = writer.flush();
    }
    log::warn!("host IPC: ignored unauthenticated or malformed line");
    ClientResult::Ignored
}
