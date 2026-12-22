//! Single-clock boot timing tracker and optional local JSON export.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::model::{
    fmt_opt_ms, BootAuthMode, BootInputKind, BootJwksOutcome, BootRestoreKind, BootSpan,
    BootSurfaceKind, BootTimingSnapshot, SpanMs, BOOT_TIMING_SCHEMA_VERSION,
};

/// Optional env var: write structured boot timing JSON snapshot to this local file path.
pub const ENV_BOOT_TIMING_JSON: &str = "ALCHEMY_BOOT_TIMING_JSON";

/// Optional env var: exit cleanly right after first `T_menu` frame is presented (benchmark harness).
pub const ENV_BOOT_TIMING_EXIT_AFTER_MENU: &str = "ALCHEMY_BOOT_TIMING_EXIT_AFTER_MENU";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SpanMicros {
    start_us: u64,
    duration_us: u64,
}

impl SpanMicros {
    fn to_ms(self) -> SpanMs {
        SpanMs {
            start_ms: micros_to_ms(self.start_us),
            duration_ms: micros_to_ms(self.duration_us),
        }
    }
}

fn micros_to_ms(us: u64) -> f64 {
    (us as f64) / 1000.0
}

fn dur_to_us(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

#[derive(Debug, Default)]
struct BootTimingState {
    auth_mode: Option<BootAuthMode>,
    restore_kind: Option<BootRestoreKind>,
    jwks_outcome: Option<BootJwksOutcome>,
    surface_kind: Option<BootSurfaceKind>,
    first_input_kind: Option<BootInputKind>,
    t_present_us: Option<u64>,
    t_menu_us: Option<u64>,
    t_touch_us: Option<u64>,
    t_first_input_us: Option<u64>,
    prefs_vault: Option<SpanMicros>,
    operator_restore: Option<SpanMicros>,
    jwks_refresh: Option<SpanMicros>,
    surface_setup: Option<SpanMicros>,
    window_create: Option<SpanMicros>,
    gpu_init: Option<SpanMicros>,
    wgpu_device_init: Option<SpanMicros>,
    gpu_pipelines_init: Option<SpanMicros>,
    ui_initial_rebuild: Option<SpanMicros>,
    first_render: Option<SpanMicros>,
}

impl BootTimingState {
    fn span_slot_mut(&mut self, span: BootSpan) -> &mut Option<SpanMicros> {
        match span {
            BootSpan::PrefsVault => &mut self.prefs_vault,
            BootSpan::OperatorRestore => &mut self.operator_restore,
            BootSpan::JwksRefresh => &mut self.jwks_refresh,
            BootSpan::SurfaceSetup => &mut self.surface_setup,
            BootSpan::WindowCreate => &mut self.window_create,
            BootSpan::GpuInit => &mut self.gpu_init,
            BootSpan::WgpuDeviceInit => &mut self.wgpu_device_init,
            BootSpan::GpuPipelinesInit => &mut self.gpu_pipelines_init,
            BootSpan::UiInitialRebuild => &mut self.ui_initial_rebuild,
            BootSpan::FirstRender => &mut self.first_render,
        }
    }
}

/// Process-wide single-clock boot timing tracker rooted at `T0`.
#[derive(Debug)]
pub struct BootTiming {
    t0: Instant,
    state: Mutex<BootTimingState>,
    summary_logged: AtomicBool,
    first_input_logged: AtomicBool,
}

impl Default for BootTiming {
    fn default() -> Self {
        Self::start_now()
    }
}

impl BootTiming {
    /// Start the monotonic boot clock (`T0 = Instant::now()`).
    pub fn start_now() -> Self {
        Self::with_t0(Instant::now())
    }

    /// Construct with an explicit `T0` (deterministic unit tests).
    pub fn with_t0(t0: Instant) -> Self {
        Self {
            t0,
            state: Mutex::new(BootTimingState::default()),
            summary_logged: AtomicBool::new(false),
            first_input_logged: AtomicBool::new(false),
        }
    }

    pub fn set_auth_mode(&self, mode: BootAuthMode) {
        if let Ok(mut g) = self.state.lock() {
            g.auth_mode = Some(mode);
        }
    }

    pub fn set_restore_kind(&self, kind: BootRestoreKind) {
        if let Ok(mut g) = self.state.lock() {
            g.restore_kind = Some(kind);
        }
    }

    pub fn set_jwks_outcome(&self, outcome: BootJwksOutcome) {
        if let Ok(mut g) = self.state.lock() {
            g.jwks_outcome = Some(outcome);
        }
    }

    pub fn set_surface_kind(&self, kind: BootSurfaceKind) {
        if let Ok(mut g) = self.state.lock() {
            g.surface_kind = Some(kind);
        }
    }

    /// Record a span once (idempotent; subsequent calls for the same span are ignored).
    pub fn record_span(&self, span: BootSpan, started_at: Instant) {
        self.record_span_at(span, started_at, Instant::now());
    }

    /// Record a span with explicit start/end instants (testable with a single `T0` clock).
    pub fn record_span_at(&self, span: BootSpan, started_at: Instant, ended_at: Instant) {
        let start_us = dur_to_us(started_at.saturating_duration_since(self.t0));
        let duration_us = dur_to_us(ended_at.saturating_duration_since(started_at));
        if let Ok(mut g) = self.state.lock() {
            let slot = g.span_slot_mut(span);
            if slot.is_none() {
                *slot = Some(SpanMicros {
                    start_us,
                    duration_us,
                });
            }
        }
    }

    /// Accumulate an additional segment into a span (used when a logical phase like
    /// `PrefsVault` or `OperatorRestore` spans two non-adjacent blocks without changing boot order).
    pub fn add_span_segment(&self, span: BootSpan, started_at: Instant) {
        self.add_span_segment_at(span, started_at, Instant::now());
    }

    /// Accumulate a segment with explicit start/end instants.
    pub fn add_span_segment_at(&self, span: BootSpan, started_at: Instant, ended_at: Instant) {
        let start_us = dur_to_us(started_at.saturating_duration_since(self.t0));
        let duration_us = dur_to_us(ended_at.saturating_duration_since(started_at));
        if let Ok(mut g) = self.state.lock() {
            let slot = g.span_slot_mut(span);
            match slot {
                Some(existing) => {
                    existing.duration_us = existing.duration_us.saturating_add(duration_us);
                }
                None => {
                    *slot = Some(SpanMicros {
                        start_us,
                        duration_us,
                    });
                }
            }
        }
    }

    /// Record `T_present` on the first completed swapchain present. Returns `true` on first call.
    pub fn mark_present(&self) -> bool {
        self.mark_present_at(Instant::now())
    }

    pub fn mark_present_at(&self, at: Instant) -> bool {
        let us = dur_to_us(at.saturating_duration_since(self.t0));
        if let Ok(mut g) = self.state.lock() {
            if g.t_present_us.is_none() {
                g.t_present_us = Some(us);
                return true;
            }
        }
        false
    }

    /// Record `T_menu` at `Instant::now()` (convenience wrapper over [`Self::mark_menu_ready_at`]).
    #[allow(dead_code)]
    pub fn mark_menu_ready(&self) -> bool {
        self.mark_menu_ready_at(Instant::now())
    }

    /// Record `T_menu` at an explicit instant (shared clock with `T_touch` in `redraw.rs` and tests).
    pub fn mark_menu_ready_at(&self, at: Instant) -> bool {
        let us = dur_to_us(at.saturating_duration_since(self.t0));
        if let Ok(mut g) = self.state.lock() {
            if g.t_menu_us.is_none() {
                g.t_menu_us = Some(us);
                return true;
            }
        }
        false
    }

    /// Record `T_touch` at `Instant::now()` (convenience wrapper over [`Self::mark_touch_ready_at`]).
    #[allow(dead_code)]
    pub fn mark_touch_ready(&self) -> bool {
        self.mark_touch_ready_at(Instant::now())
    }

    /// Record `T_touch` at an explicit instant (shared clock with `T_menu` in `redraw.rs` and tests; s-982).
    pub fn mark_touch_ready_at(&self, at: Instant) -> bool {
        let us = dur_to_us(at.saturating_duration_since(self.t0));
        if let Ok(mut g) = self.state.lock() {
            if g.t_touch_us.is_none() {
                g.t_touch_us = Some(us);
                return true;
            }
        }
        false
    }

    /// Record the first non-synthetic user input event handled after boot.
    pub fn mark_first_input(&self, kind: BootInputKind) -> bool {
        let recorded = self.mark_first_input_at(kind, Instant::now());
        if recorded && !self.first_input_logged.swap(true, Ordering::SeqCst) {
            let snap = self.snapshot();
            log::info!(
                "boot_timing_first_input: kind={} t_first_input_ms={} t_menu_ms={}",
                kind.as_str(),
                fmt_opt_ms(snap.t_first_input_ms),
                fmt_opt_ms(snap.t_menu_ms),
            );
        }
        recorded
    }

    pub fn mark_first_input_at(&self, kind: BootInputKind, at: Instant) -> bool {
        let us = dur_to_us(at.saturating_duration_since(self.t0));
        if let Ok(mut g) = self.state.lock() {
            if g.t_first_input_us.is_none() {
                g.t_first_input_us = Some(us);
                g.first_input_kind = Some(kind);
                return true;
            }
        }
        false
    }

    /// Return a point-in-time snapshot. Unrecorded values stay `None` (never `0`).
    pub fn snapshot(&self) -> BootTimingSnapshot {
        let Ok(g) = self.state.lock() else {
            return BootTimingSnapshot::empty();
        };
        BootTimingSnapshot {
            schema_version: BOOT_TIMING_SCHEMA_VERSION,
            auth_mode: g.auth_mode,
            restore_kind: g.restore_kind,
            jwks_outcome: g.jwks_outcome,
            surface_kind: g.surface_kind,
            first_input_kind: g.first_input_kind,
            t_present_ms: g.t_present_us.map(micros_to_ms),
            t_menu_ms: g.t_menu_us.map(micros_to_ms),
            t_touch_ms: g.t_touch_us.map(micros_to_ms),
            t_first_input_ms: g.t_first_input_us.map(micros_to_ms),
            prefs_vault: g.prefs_vault.map(SpanMicros::to_ms),
            operator_restore: g.operator_restore.map(SpanMicros::to_ms),
            jwks_refresh: g.jwks_refresh.map(SpanMicros::to_ms),
            surface_setup: g.surface_setup.map(SpanMicros::to_ms),
            window_create: g.window_create.map(SpanMicros::to_ms),
            gpu_init: g.gpu_init.map(SpanMicros::to_ms),
            wgpu_device_init: g.wgpu_device_init.map(SpanMicros::to_ms),
            gpu_pipelines_init: g.gpu_pipelines_init.map(SpanMicros::to_ms),
            ui_initial_rebuild: g.ui_initial_rebuild.map(SpanMicros::to_ms),
            first_render: g.first_render.map(SpanMicros::to_ms),
        }
    }

    /// Format a single structured log line (`missing` for unrecorded values, never `0`).
    pub fn format_log_line(&self) -> String {
        self.snapshot().format_log_line()
    }

    /// Serialize snapshot to JSON (`null` for missing fields).
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(&self.snapshot())
    }

    /// Write JSON snapshot to `path`, creating parent directories if needed.
    pub fn write_json_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let body = self
            .to_json_pretty()
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        fs::write(path, body)
    }

    fn maybe_write_env_json(&self) {
        if let Some(path) = std::env::var_os(ENV_BOOT_TIMING_JSON).filter(|p| !p.is_empty()) {
            let path = Path::new(&path);
            if let Err(err) = self.write_json_to(path) {
                log::warn!("boot_timing JSON write failed: {err}");
            }
        }
    }

    /// Emit the structured `boot_timing:` summary log at most once and export JSON if configured.
    pub fn emit_summary_once(&self) {
        if !self.summary_logged.swap(true, Ordering::SeqCst) {
            log::info!("{}", self.format_log_line());
            self.maybe_write_env_json();
        }
    }

    /// Flush summary on process exit (logs if `T_menu` was never reached; refreshes JSON export).
    pub fn flush_on_exit(&self) {
        if !self.summary_logged.swap(true, Ordering::SeqCst) {
            log::info!("{}", self.format_log_line());
        }
        self.maybe_write_env_json();
    }

    /// True when `ALCHEMY_BOOT_TIMING_EXIT_AFTER_MENU` is truthy (`1` / `true` / `yes`).
    pub fn exit_after_menu_enabled() -> bool {
        match std::env::var(ENV_BOOT_TIMING_EXIT_AFTER_MENU) {
            Ok(v) => {
                let v = v.trim();
                v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
            }
            Err(_) => false,
        }
    }
}
