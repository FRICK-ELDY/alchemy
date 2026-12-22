//! Boot phase & milestone timing instrumentation (s-972).
//!
//! Guarantees:
//! - Measures `T0` (process `main` entry), preparation spans (`prefs_vault`, `operator_restore`,
//!   `jwks_refresh`, `surface_setup`, `window_create`, `gpu_init`, `wgpu_device_init`,
//!   `gpu_pipelines_init`, `ui_initial_rebuild`, `first_render`), and milestones (`T_present`,
//!   `T_menu`, `T_touch` extension point, `t_first_input`) against a single monotonic `Instant`
//!   clock.
//! - Missing spans/milestones stay `None` (`missing` in log lines, `null` in JSON) and are never
//!   coerced to `0` seconds.
//! - Emits only low-cardinality enums and durations; never accepts or logs credentials, user
//!   input text, or connection history/URLs.
//!
//! Non-guarantees:
//! - Async-ifying Remember Me restore (deferred to s-974; World JWKS boot fetch moved async in s-973).
//! - External analytics or remote telemetry transmission.

#![forbid(unsafe_code)]

mod model;
#[cfg(test)]
mod tests;
mod tracker;

pub use model::{
    BootAuthMode, BootInputKind, BootJwksOutcome, BootRestoreKind, BootSpan, BootSurfaceKind,
};
pub use tracker::BootTiming;
