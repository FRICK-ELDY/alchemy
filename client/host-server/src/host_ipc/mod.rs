//! Host IPC for client `HostSupervisor` and standalone TCP (x0032 / x009f / #405 / s-1224).
//!
//! Guarantees:
//! - Supervised (`ALCHEMY_HOST_PIPE_IPC=1`): secrets from stdin pipe; `READY` on stdout;
//!   `SHUTDOWN` / `AUTH_PUSH` / `KICK_EVICT` on the same pipe. No ready file.
//! - Standalone: when `ALCHEMY_HOST_IPC_TOKEN` is set, bind `127.0.0.1:0` and accept the
//!   same commands. Optional `ALCHEMY_HOST_READY_FILE` for smoke waiters.
//! - `AUTH_PUSH` `OK` means inbox accepted; ParentBroker apply is separate (x009f).
//!
//! Non-guarantees: remote hosts, TLS, JWT signature verification, Zenoh host_control.

mod handle;
mod pipe;
mod tcp;

#[cfg(test)]
mod tests;

pub use pipe::{pipe_mode_enabled, read_supervised_bootstrap};

use crate::kick_evict::KickEvictHandles;
use anyhow::Result;
use host_server::room_token::AuthBrokerInbox;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
static BOUND_ADDR: OnceLock<Mutex<Option<String>>> = OnceLock::new();

pub(super) fn shutdown_flag() -> &'static AtomicBool {
    &SHUTDOWN_REQUESTED
}

pub(super) fn bound_slot() -> &'static Mutex<Option<String>> {
    BOUND_ADDR.get_or_init(|| Mutex::new(None))
}

/// True after an authenticated IPC SHUTDOWN (main should break and return Ok).
pub fn shutdown_requested() -> bool {
    SHUTDOWN_REQUESTED.load(Ordering::SeqCst)
}

/// Bound `127.0.0.1:port` after TCP [`spawn_listener`], if standalone IPC is enabled.
#[allow(dead_code)]
pub fn bound_addr() -> Option<String> {
    bound_slot().lock().ok().and_then(|g| g.clone())
}

/// Start pipe IPC when `pipe_token` is `Some`; otherwise standalone TCP / ready-file.
pub fn spawn_listener(
    auth_broker: AuthBrokerInbox,
    kick_evict: KickEvictHandles,
    pipe_token: Option<String>,
) -> Result<()> {
    if let Some(token) = pipe_token {
        return pipe::spawn_pipe_listener(token, auth_broker, kick_evict);
    }
    tcp::spawn_tcp_listener(auth_broker, kick_evict)
}

pub(super) fn write_ready_file_if_configured(ipc: Option<&str>) {
    let Ok(path) = std::env::var("ALCHEMY_HOST_READY_FILE") else {
        return;
    };
    if path.is_empty() {
        return;
    }
    let body = alchemy_protocol::host_ipc::ready_file_body(ipc);
    match std::fs::write(&path, body.as_bytes()) {
        Ok(()) => log::info!("host ready file written (after IPC bind): {path}"),
        Err(err) => log::warn!("ALCHEMY_HOST_READY_FILE write failed ({path}): {err}"),
    }
}
