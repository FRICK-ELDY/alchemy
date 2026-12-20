//! Minimal localhost Prometheus text metrics (x0049 / P3-4; tick/input duration #321;
//! Sheet→Arena sync x0116; overlay despawn resync abandon / reconcile P2-4).
//!
//! Guarantees: optional `ALCHEMY_METRICS_ADDR` (loopback only) serves `GET /metrics`;
//! tick lateness + JWKS gauges/counters; fixed-bucket tick / zenoh-input duration
//! histograms and rolling-window p50/p99 gauges; Sheet→Arena sync duration histogram +
//! rows counter (separate from full-tick #321); zenoh-input gate counters
//! (`alchemy_host_input_{accepted,leaves,dropped_*}_total`) with fixed low-cardinality
//! names; overlay-despawn resync abandon / reconcile counters + outstanding gauge
//! ([`OverlayResyncTracker`]). When scrape is off (or bind/parse fails), a side thread emits
//! `tick_timing` / self-contained `input_timing` info logs (gate deltas + duration
//! percentiles; `tick_timing` includes sheet→arena sync window when samples exist).
//! Non-guarantees: OTLP; public scrape; PromQL histogram_quantile accuracy beyond
//! fixed buckets; `sub`/`room_id` labels; window samples skipped under scrape contention
//! (`try_lock`). When scrape is enabled (bind ok), no `tick_timing` / `input_timing`
//! info logs — p50/p99 and gate counters come from `/metrics` only.

mod host;
mod overlay_resync;
mod render;
mod server;
mod window;

#[cfg(test)]
mod tests;

pub use host::{HostMetrics, InputGateSnapshot, TICK_LATE_THRESHOLD_MS};
pub use overlay_resync::OverlayResyncTracker;
pub use server::{
    enable_observability, maybe_spawn_from_env, parse_metrics_addr, spawn_metrics_server,
    ObservabilityMode,
};
pub use window::{
    DurationPercentiles, DurationWindow, INPUT_DURATION_BUCKET_LE_US,
    SHEET_ARENA_SYNC_DURATION_BUCKET_LE_US, TICK_DURATION_BUCKET_LE_US,
};
