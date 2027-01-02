//! On-demand local `host-server` child (replaces alchemy-launcher PM).
//!
//! Guarantees:
//! - Spawn only on host path ([`HostSupervisor::ensure_running`]); Join leaves it idle
//! - Pipe `READY` after host IPC listener is up (not after first frame); no ready file
//! - Windows: Job Object `KILL_ON_JOB_CLOSE` when child is the real host binary
//! - Linux: `PR_SET_PDEATHSIG` on the spawned process image, forked from a
//!   **process-lifetime** helper thread (PDEATHSIG tracks the forking *thread*,
//!   not the process — ephemeral `auth-http` callers must not fork; see #425)
//! - Graceful stop: pipe IPC `SHUTDOWN` then wait (exit 0). UI-facing
//!   [`HostSupervisor::shutdown_graceful_async`] runs that wait off the caller (s-1217)
//! - `ensure_running` does **not** hold the state mutex across ready-wait; Exit can cancel
//! - [`HostSupervisor::latch_exit_and_shutdown`] sticks an exit latch that `ensure_running` never clears
//!   (so Exit during Start's HTTP phase cannot be undone by a later ensure clearing cancel)
//! - Pipe AUTH_PUSH / KICK_EVICT: timeout, close, or any non-`OK` reply marks the pipe
//!   desynced (fail-closed). Late or extra `OK` is not consumed by the next RPC.
//!   `SHUTDOWN` is still written while desynced. Recovery restarts the supervised
//!   host (no in-place resync: reply lines have no request id) when AUTH_PUSH /
//!   KICK_EVICT / same-room ensure have ParentBroker credentials or durable parent
//!   env. Durable AUTH_PUSH stays a no-op. Ensure without those credentials refuses
//!   restart and leaves the pipe desynced.
//!
//! Non-guarantees:
//! - Exit Client only / host kept after client exit (abolished)
//! - host crash auto-restart / launcher discovery LOOKUP
//! - seamless room session across a pipe-desync host restart (IPC recovery restarts the child)
//! - Handover success (see `supervisor::request_handover_stub`; MVP fails → room ends)
//! - macOS hard-kill orphan prevention (Drop best-effort kill only)
//! - Supervised spawn requires `ALCHEMY_HOST_BIN` or an adjacent `host-server` exe
//!   (`cargo run` cannot carry the stdin/stdout pipes)
//! - Dev (`target/debug|release` sibling): always spawn the **exe**. If the sibling is
//!   already present, use it without running `cargo build` (a workspace build often links
//!   `host-server` before `alchemy-client`, so `host.mtime < client.mtime` is normal and
//!   must not trigger a rebuild on every launch; see #433). Only when the sibling is
//!   **missing** does [`spawn_warm_dev_host_bin`] / `host_command` run one
//!   `cargo build -p host-server` (not `cargo run`). Non-artifact dirs (shipped bundles)
//!   never run `cargo build`, and when an adjacent `host-server` exe is present they never
//!   invoke `cargo` at all. (**no timeout / Enter progress** on missing-sibling sync build
//!   — accepted for local target/dev only; ship with `ALCHEMY_HOST_BIN` or an adjacent exe)
//! - Guest Leave / non-host Logout do **not** stop the supervised host. Local-host
//!   Leave / Logout handover then stop it (x0080). Exit / failed Start / Drop also stop.
//! - UI access JWT handoff (supervised pipe, not child env): **only when** parent env lacks
//!   `AUTH_USER` (password optional — debug host may seed it) and lacks `ALCHEMY_AUTH_TOKEN`.
//!   Parent writes ParentBroker JWT on the pipe and later pushes refreshed access JWT via
//!   IPC `AUTH_PUSH` (x009f) before hard expiry.
//! - `refresh_token` is **never** passed to the child (parent broker owns refresh).
//! - Durable env `AUTH_USER`(+password) / long-lived parent `ALCHEMY_AUTH_TOKEN` skip broker.

mod auth_ipc;
mod pipe;
mod shutdown;
mod spawn;
mod supervisor;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod winjob;

pub use spawn::spawn_warm_dev_host_bin;
pub use supervisor::HostSupervisor;

#[cfg(test)]
pub use supervisor::request_handover_stub;
