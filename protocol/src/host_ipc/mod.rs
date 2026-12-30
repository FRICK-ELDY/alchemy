//! Host IPC line format, TCP helpers (standalone), and HostSupervisor pipe bootstrap
//! (x0032; x009f AUTH_PUSH; s-1224 parent-child pipes; discovery LOOKUP retired).
//!
//! Guarantees: shared line format / parsers so host and client stay in sync; IPC secrets
//! from [`make_ipc_token`] (`OsRng`); supervised bootstrap framing without putting
//! credentials on the wire schema (this is not Zenoh).
//! Non-guarantees: pipe/TCP I/O, JWT signature checks, remote host control.
//!
//! Host IPC lines (TCP standalone, or parent→child pipe when supervised):
//! - `SHUTDOWN <token>\n`
//! - `AUTH_PUSH <token> <expires_in> <access_jwt>\n` (x009f parent credential broker)
//! - `KICK_EVICT <token> <sub>\n` (#405: local owner kick → Presence reclaim + key sync)
//!
//! Supervised pipe bootstrap (parent writes first; secrets never go in env):
//! - `BOOTSTRAP <token> 0 0 -\n` (durable AUTH_USER / parent env token)
//! - `BOOTSTRAP <token> 1 <expires_in> <access_jwt>\n` (ParentBroker)
//!
//! Child replies `READY\n` on the pipe after the command listener is up.
//!
//! Standalone ready file (optional second line): `ipc=127.0.0.1:<port>`.
//! Legacy discovery LOOKUP helpers remain for protocol tests / transitional callers.

mod bootstrap;
mod lines;
mod ready;
mod tcp;

#[cfg(test)]
mod tests;

pub use bootstrap::{
    bootstrap_line, make_ipc_token, parse_bootstrap, ParentBrokerBootstrap, SupervisedBootstrap,
};
pub use lines::{
    auth_push_line, authenticates_lookup, authenticates_shutdown, format_lookup_err,
    format_lookup_ok, is_loopback_addr, kick_evict_line, lookup_line, parse_auth_push,
    parse_kick_evict, parse_lookup_ok, read_ipc_line, shutdown_line, AuthPush, LookupError,
    LookupOk, ENV_ADDR, ENV_AUTH_BROKER, ENV_AUTH_EXPIRES_IN, ENV_DISCOVERY_ADDR, ENV_PIPE,
    ENV_TOKEN, EXIT_TOS_RECONSENT_REQUIRED, MAX_IPC_LINE_BYTES, PIPE_READY_LINE, READY_IPC_PREFIX,
};
pub use ready::{parse_ready_ipc_addr, ready_file_body};
pub use tcp::{request_auth_push, request_kick_evict, request_lookup, request_shutdown};
