//! Voice load / latency / loss measurement harness (x0154 Phase 2c + s-1114).
//!
//! Guarantees (recorded, not gated):
//! - Shared-clock send→mixer latency percentiles (`p50`/`p95`/`p99`/`max`, `over_200ms_count`),
//!   sent / received / played / `jitter_drops` / undelivered counts, admitted wire bandwidth, and
//!   Ed25519 verify CPU across configurable peer/speaker counts and `debug`/`release` builds.
//! - Deterministic seeded application-boundary packet loss and jitter injection (`fault`) plus
//!   optional concurrent 30 Hz spatial Frame traffic (`frame_bg`).
//! - Structured JSON/CSV reporting (`report`) aligned with `performance-measurement-plan.md` §2
//!   without emitting user IDs, room IDs, JWTs, or keys.
//!
//! Non-guarantees: mouth-to-ear hardware latency, real HMD, WAN internet routing, or §6.4 public
//! voice release approval.

mod env;
mod fault;
mod frame_bg;
mod report;
mod runner;

pub(crate) use runner::run;
