//! x0154 Phase 2c: Compose voice load / latency (30 peers, 5 simultaneous speakers).
//!
//! Guarantees (recorded, not gated): shared-clock send→mixer latency p50/p95, dropout ratio,
//! admitted wire bandwidth, Ed25519 verify CPU, under baseline and `tc netem` loss/congestion.
//! Non-guarantees: mouth-to-ear, real HMD, host-server Frame co-schedule (spatial sync is noted
//! as out-of-band for this probe; see slice Phase 2c).

mod env;
mod runner;

pub(crate) use runner::run;
