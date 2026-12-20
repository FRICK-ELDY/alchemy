//! Per-tick physics, Dual-AST Logic evaluation, inbox draining, presence reclaim, and
//! network frame submission (`HostLoop::tick` / `step_dual_ast`).
//!
//! Guarantees: executes one deterministic physics tick sequence (inboxes -> gate/manifest ->
//! reclaim/presence -> intent -> `step_dt` -> mid-net/net submit -> 1Hz log).
//! Non-guarantees: OS sleep / loop pacing (owned by `main`) or Zenoh I/O.

mod barrier;
mod dual_ast;
mod inboxes;
mod intent;
mod publish;
mod step;
