//! Room frame / manifest / presence handling (fail-closed).
//!
//! Guarantees: Room `put` / AEAD seal failure → `process::exit(78)` (`put_or_die` /
//! `seal_or_die`); cell / lod soft-puts run only **after** Room put succeeded, via
//! [`super::cell`] / [`super::lod`]; `…/snapshot` cache upserts are the full
//! `WorkerState` `last_sent` roster (minus this tick's published `removes`), never the
//! dirty-only Frame sample (#359). Non-guarantees: soft-put reachability; snapshot vs
//! physics atomicity across ticks; wire format / Prometheus (see [`super`] index).
//!
//! `WorkerState` here: `handle_manifest` / `handle_presence` ([`control`]) and
//! `handle_frame` / `put_signed_frame` ([`frame`]; Room put → then cell dirty → cell
//! keyframe → lod; see [`super`] module index).

mod control;
mod frame;
mod snapshot;

#[cfg(test)]
mod tests;

pub use snapshot::catchup_after_publish_gate;
