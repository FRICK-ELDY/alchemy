//! Low-cardinality boot timing vocabulary, span representation, and serializable snapshot.

use serde::Serialize;

/// Schema version for `ALCHEMY_BOOT_TIMING_JSON` output.
pub const BOOT_TIMING_SCHEMA_VERSION: u32 = 1;

/// Low-cardinality authentication mode at boot (no usernames or tokens).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BootAuthMode {
    Silent,
    Ui,
}

impl BootAuthMode {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Silent => "silent",
            Self::Ui => "ui",
        }
    }
}

/// Low-cardinality outcome of boot-time operator check / session restore.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BootRestoreKind {
    Skipped,
    Silent,
    Restored,
    Blocked,
    VaultEmpty,
    Failed,
    HaltedMismatch,
    Deferred,
}

impl BootRestoreKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Skipped => "skipped",
            Self::Silent => "silent",
            Self::Restored => "restored",
            Self::Blocked => "blocked",
            Self::VaultEmpty => "vault_empty",
            Self::Failed => "failed",
            Self::HaltedMismatch => "halted_mismatch",
            Self::Deferred => "deferred",
        }
    }
}

/// Low-cardinality outcome of boot-time World JWKS setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BootJwksOutcome {
    Ok,
    Err,
    Deferred,
}

impl BootJwksOutcome {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Err => "err",
            Self::Deferred => "deferred",
        }
    }
}

/// Low-cardinality presentation surface kind chosen at boot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BootSurfaceKind {
    Desktop,
    OpenXr,
    XrEmulator,
}

impl BootSurfaceKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::OpenXr => "openxr",
            Self::XrEmulator => "xr_emulator",
        }
    }
}

/// Low-cardinality kind of the first non-synthetic user input event processed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BootInputKind {
    Pointer,
    Keyboard,
}

impl BootInputKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Pointer => "pointer",
            Self::Keyboard => "keyboard",
        }
    }
}

/// Named preparation spans measured relative to `T0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootSpan {
    PrefsVault,
    OperatorRestore,
    JwksRefresh,
    SurfaceSetup,
    WindowCreate,
    GpuInit,
    WgpuDeviceInit,
    GpuPipelinesInit,
    UiInitialRebuild,
    FirstRender,
}

/// Recorded span in milliseconds relative to `T0`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct SpanMs {
    pub start_ms: f64,
    pub duration_ms: f64,
}

/// Serializable snapshot of all boot timing spans and milestones.
///
/// Missing fields remain `None` (serialized as JSON `null`, never `0`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BootTimingSnapshot {
    pub schema_version: u32,
    pub auth_mode: Option<BootAuthMode>,
    pub restore_kind: Option<BootRestoreKind>,
    pub jwks_outcome: Option<BootJwksOutcome>,
    pub surface_kind: Option<BootSurfaceKind>,
    pub first_input_kind: Option<BootInputKind>,
    pub t_present_ms: Option<f64>,
    pub t_menu_ms: Option<f64>,
    pub t_touch_ms: Option<f64>,
    pub t_first_input_ms: Option<f64>,
    pub prefs_vault: Option<SpanMs>,
    pub operator_restore: Option<SpanMs>,
    pub jwks_refresh: Option<SpanMs>,
    pub surface_setup: Option<SpanMs>,
    pub window_create: Option<SpanMs>,
    pub gpu_init: Option<SpanMs>,
    pub wgpu_device_init: Option<SpanMs>,
    pub gpu_pipelines_init: Option<SpanMs>,
    pub ui_initial_rebuild: Option<SpanMs>,
    pub first_render: Option<SpanMs>,
}

impl BootTimingSnapshot {
    pub(super) fn empty() -> Self {
        Self {
            schema_version: BOOT_TIMING_SCHEMA_VERSION,
            auth_mode: None,
            restore_kind: None,
            jwks_outcome: None,
            surface_kind: None,
            first_input_kind: None,
            t_present_ms: None,
            t_menu_ms: None,
            t_touch_ms: None,
            t_first_input_ms: None,
            prefs_vault: None,
            operator_restore: None,
            jwks_refresh: None,
            surface_setup: None,
            window_create: None,
            gpu_init: None,
            wgpu_device_init: None,
            gpu_pipelines_init: None,
            ui_initial_rebuild: None,
            first_render: None,
        }
    }

    /// Format a single structured log line (`missing` for unrecorded values, never `0`).
    pub fn format_log_line(&self) -> String {
        format!(
            "boot_timing: auth_mode={} restore={} jwks={} surface={} \
             first_input_kind={} t_present_ms={} t_menu_ms={} t_touch_ms={} t_first_input_ms={} \
             prefs_vault_ms={} operator_restore_ms={} jwks_refresh_ms={} \
             surface_setup_ms={} window_create_ms={} gpu_init_ms={} \
             wgpu_device_ms={} gpu_pipelines_ms={} ui_rebuild_ms={} first_render_ms={}",
            self.auth_mode
                .map(BootAuthMode::as_str)
                .unwrap_or("missing"),
            self.restore_kind
                .map(BootRestoreKind::as_str)
                .unwrap_or("missing"),
            self.jwks_outcome
                .map(BootJwksOutcome::as_str)
                .unwrap_or("missing"),
            self.surface_kind
                .map(BootSurfaceKind::as_str)
                .unwrap_or("missing"),
            self.first_input_kind
                .map(BootInputKind::as_str)
                .unwrap_or("missing"),
            fmt_opt_ms(self.t_present_ms),
            fmt_opt_ms(self.t_menu_ms),
            fmt_opt_ms(self.t_touch_ms),
            fmt_opt_ms(self.t_first_input_ms),
            fmt_opt_span(self.prefs_vault),
            fmt_opt_span(self.operator_restore),
            fmt_opt_span(self.jwks_refresh),
            fmt_opt_span(self.surface_setup),
            fmt_opt_span(self.window_create),
            fmt_opt_span(self.gpu_init),
            fmt_opt_span(self.wgpu_device_init),
            fmt_opt_span(self.gpu_pipelines_init),
            fmt_opt_span(self.ui_initial_rebuild),
            fmt_opt_span(self.first_render),
        )
    }
}

pub(super) fn fmt_opt_ms(v: Option<f64>) -> String {
    match v {
        Some(ms) => format!("{ms:.3}"),
        None => "missing".to_string(),
    }
}

fn fmt_opt_span(v: Option<SpanMs>) -> String {
    match v {
        Some(span) => format!("{:.3}", span.duration_ms),
        None => "missing".to_string(),
    }
}
