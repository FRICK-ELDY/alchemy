//! HostSupervisor parent-child stdin/stdout pipe IPC (s-1224).
//!
//! Secrets arrive on stdin (`BOOTSTRAP`); stdout carries `READY` / `OK` / `ERR` only.
//! Diagnostic logs stay on stderr.

use super::handle::{handle_line, ClientResult};
use super::shutdown_flag;
use crate::kick_evict::KickEvictHandles;
use alchemy_protocol::host_ipc::{
    parse_bootstrap, read_ipc_line, SupervisedBootstrap, ENV_PIPE, PIPE_READY_LINE,
};
use anyhow::{bail, Context, Result};
use host_server::room_token::AuthBrokerInbox;
use std::io::Write;
use std::sync::atomic::Ordering;

/// True when HostSupervisor started this process with pipe IPC.
pub fn pipe_mode_enabled() -> bool {
    matches!(
        std::env::var(ENV_PIPE).ok().as_deref().map(str::trim),
        Some("1") | Some("true") | Some("TRUE")
    )
}

/// Read the first stdin line as [`SupervisedBootstrap`]. Call before credential bootstrap.
pub fn read_supervised_bootstrap() -> Result<SupervisedBootstrap> {
    let stdin = std::io::stdin();
    let mut lock = stdin.lock();
    let Some(line) = read_ipc_line(&mut lock).context("read supervised BOOTSTRAP from stdin")?
    else {
        bail!("supervised BOOTSTRAP missing (stdin EOF)");
    };
    parse_bootstrap(&line).ok_or_else(|| anyhow::anyhow!("malformed supervised BOOTSTRAP line"))
}

pub(super) fn spawn_pipe_listener(
    ipc_token: String,
    auth_broker: AuthBrokerInbox,
    kick_evict: KickEvictHandles,
) -> Result<()> {
    std::thread::Builder::new()
        .name("host-ipc-pipe".into())
        .spawn(move || {
            let stdin = std::io::stdin();
            loop {
                let mut lock = stdin.lock();
                match read_ipc_line(&mut lock) {
                    Ok(None) => {
                        log::info!("host IPC pipe: parent closed stdin — signaling shutdown");
                        shutdown_flag().store(true, Ordering::SeqCst);
                        break;
                    }
                    Ok(Some(line)) => {
                        drop(lock);
                        let mut stdout = std::io::stdout().lock();
                        match handle_line(&line, &ipc_token, &auth_broker, &kick_evict, &mut stdout)
                        {
                            ClientResult::Shutdown => {
                                log::info!(
                                    "host IPC pipe: authenticated shutdown — signaling main loop"
                                );
                                shutdown_flag().store(true, Ordering::SeqCst);
                                break;
                            }
                            ClientResult::AuthPushed
                            | ClientResult::KickEvicted
                            | ClientResult::Ignored => {}
                        }
                    }
                    Err(err) => {
                        log::warn!("host IPC pipe read: {err}");
                        shutdown_flag().store(true, Ordering::SeqCst);
                        break;
                    }
                }
            }
        })
        .context("spawn host-ipc-pipe thread")?;

    {
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{PIPE_READY_LINE}").context("write READY on supervised pipe")?;
        stdout.flush().context("flush READY on supervised pipe")?;
    }
    log::info!("host IPC pipe ready (supervised)");
    Ok(())
}
