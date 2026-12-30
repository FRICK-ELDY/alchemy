//! Standalone localhost TCP IPC listener (`ALCHEMY_HOST_IPC_TOKEN`).

use super::handle::{handle_line, ClientResult};
use super::{bound_slot, shutdown_flag, write_ready_file_if_configured};
use crate::kick_evict::KickEvictHandles;
use alchemy_protocol::host_ipc::ENV_TOKEN;
use anyhow::{Context, Result};
use host_server::room_token::AuthBrokerInbox;
use std::io::BufReader;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::time::Duration;

pub(super) fn spawn_tcp_listener(
    auth_broker: AuthBrokerInbox,
    kick_evict: KickEvictHandles,
) -> Result<()> {
    let Ok(token) = std::env::var(ENV_TOKEN) else {
        log::info!("{ENV_TOKEN} unset — host IPC shutdown/broker disabled");
        write_ready_file_if_configured(None);
        return Ok(());
    };
    let token = token.trim().to_string();
    if token.is_empty() {
        log::info!("{ENV_TOKEN} empty — host IPC shutdown/broker disabled");
        write_ready_file_if_configured(None);
        return Ok(());
    }

    let listener = TcpListener::bind("127.0.0.1:0").context("bind host IPC 127.0.0.1:0")?;
    let bound = listener
        .local_addr()
        .context("host IPC local_addr")?
        .to_string();
    {
        let mut slot = bound_slot().lock().expect("BOUND_ADDR mutex");
        *slot = Some(bound.clone());
    }
    log::info!("host IPC listening on {bound}");

    write_ready_file_if_configured(Some(&bound));

    std::thread::Builder::new()
        .name("host-ipc".into())
        .spawn(move || {
            for conn in listener.incoming() {
                match conn {
                    Ok(stream) => {
                        match handle_tcp_client(stream, &token, &auth_broker, &kick_evict) {
                            ClientResult::Shutdown => {
                                log::info!(
                                    "host IPC: authenticated shutdown — signaling main loop"
                                );
                                shutdown_flag().store(true, Ordering::SeqCst);
                                break;
                            }
                            ClientResult::AuthPushed
                            | ClientResult::KickEvicted
                            | ClientResult::Ignored => {}
                        }
                    }
                    Err(err) => log::warn!("host IPC accept: {err}"),
                }
            }
        })
        .context("spawn host-ipc thread")?;
    Ok(())
}

fn handle_tcp_client(
    stream: TcpStream,
    expected_token: &str,
    inbox: &AuthBrokerInbox,
    kick: &KickEvictHandles,
) -> ClientResult {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let Ok(reader_stream) = stream.try_clone() else {
        return ClientResult::Ignored;
    };
    let mut writer = stream;
    let mut reader = BufReader::new(reader_stream);
    let Ok(Some(line)) = alchemy_protocol::host_ipc::read_ipc_line(&mut reader) else {
        return ClientResult::Ignored;
    };
    handle_line(&line, expected_token, inbox, kick, &mut writer)
}
