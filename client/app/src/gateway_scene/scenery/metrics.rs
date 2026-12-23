//! Same-condition performance measurement and budget-exceeded downgrade evaluation for optional
//! garden scenery (`gateway_scene/scenery/`, s-985).
//!
//! Guarantees:
//! - Evaluates Initial, Interacting, and Decorated garden phases under identical sample definitions
//!   (CPU time, GPU time, resident memory delta, and per-frame upload bytes).
//! - Detects any budget overrun fail-closed and signals downgrade to [`GardenSceneryMode::MinimalStatic`]
//!   so the minimal garden can be re-evaluated within budget.
//!
//! Non-guarantees:
//! - External telemetry upload or GPU hardware vendor-specific timestamp queries.

#![forbid(unsafe_code)]

use super::quality::{MAX_SCENERY_RESIDENT_BYTES, MAX_SCENERY_UPLOAD_BYTES_PER_FRAME};

/// Measurement phase for comparing minimal and decorated garden overhead under identical conditions.
// テスト専用 (s-985): 同条件計測ハーネス（metrics_tests）で使用
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GardenPerfPhase {
    /// First active pre-room frames with minimal garden only.
    Initial,
    /// Active crystal/bridge interaction frames.
    Interacting,
    /// Frames after optional scenery (sky gradient + distant scenery + particles) is active.
    Decorated,
    /// Re-evaluation after dropping optional scenery back to minimal static mode.
    MinimalReEvaluated,
}

/// Measured resource and timing snapshot for one phase.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GardenPerfSample {
    pub phase: GardenPerfPhase,
    /// CPU frame preparation & encode time in milliseconds.
    pub cpu_ms: f64,
    /// GPU draw submission / estimated pass time in milliseconds.
    pub gpu_ms: f64,
    /// Resident scenery memory delta in bytes relative to minimal baseline.
    pub memory_delta_bytes: usize,
    /// Maximum single-frame GPU upload bytes observed during this phase.
    pub peak_upload_bytes_per_frame: usize,
}

/// Performance budget ceilings governing optional garden scenery (s-985).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GardenPerfBudget {
    /// Maximum acceptable CPU time (ms) for garden frame preparation + encode.
    pub max_cpu_ms: f64,
    /// Maximum acceptable GPU time (ms) for garden pass.
    pub max_gpu_ms: f64,
    /// Maximum acceptable resident scenery memory delta (bytes).
    pub max_memory_delta_bytes: usize,
    /// Maximum acceptable single-frame upload size (bytes).
    pub max_upload_bytes_per_frame: usize,
}

impl Default for GardenPerfBudget {
    fn default() -> Self {
        Self {
            max_cpu_ms: 2.0,
            max_gpu_ms: 4.0,
            max_memory_delta_bytes: MAX_SCENERY_RESIDENT_BYTES,
            max_upload_bytes_per_frame: MAX_SCENERY_UPLOAD_BYTES_PER_FRAME,
        }
    }
}

impl GardenPerfBudget {
    /// Target 90 Hz HMD stereo frame budget share allocated to the onboarding garden pass (s-995).
    ///
    /// Out of the 11.11 ms total 90 Hz frame budget (both eyes + overlays + Dash), the garden
    /// reserves at most 1.5 ms CPU and 2.5 ms GPU so interactive responsiveness stays locked even
    /// when optional scenery is downgraded.
    #[cfg(test)]
    pub const fn xr_hmd_90hz() -> Self {
        Self {
            max_cpu_ms: 1.5,
            max_gpu_ms: 2.5,
            max_memory_delta_bytes: MAX_SCENERY_RESIDENT_BYTES,
            max_upload_bytes_per_frame: MAX_SCENERY_UPLOAD_BYTES_PER_FRAME,
        }
    }
}

/// Result of checking a [`GardenPerfSample`] against [`GardenPerfBudget`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetVerdict {
    /// All metrics are finite and within budget.
    WithinBudget,
    /// One or more metrics exceeded budget (or were non-finite): drop optional scenery and re-evaluate.
    ExceededFallbackToMinimal,
}

/// Evaluate `sample` against `budget` fail-closed (non-finite timings are treated as exceeded).
pub fn evaluate_scenery_budget(
    sample: GardenPerfSample,
    budget: GardenPerfBudget,
) -> BudgetVerdict {
    if !sample.cpu_ms.is_finite()
        || !sample.gpu_ms.is_finite()
        || sample.cpu_ms < 0.0
        || sample.gpu_ms < 0.0
        || sample.cpu_ms > budget.max_cpu_ms
        || sample.gpu_ms > budget.max_gpu_ms
        || sample.memory_delta_bytes > budget.max_memory_delta_bytes
        || sample.peak_upload_bytes_per_frame > budget.max_upload_bytes_per_frame
    {
        BudgetVerdict::ExceededFallbackToMinimal
    } else {
        BudgetVerdict::WithinBudget
    }
}

/// Complete same-condition comparison report across Initial, Interacting, Decorated, and optional
/// minimal re-evaluation.
// テスト専用 (s-985): 同条件計測レポート（metrics_tests）で使用
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GardenSceneryMetricsReport {
    pub initial: GardenPerfSample,
    pub interacting: GardenPerfSample,
    pub decorated: GardenPerfSample,
    pub decorated_verdict: BudgetVerdict,
    pub re_evaluated_minimal: Option<GardenPerfSample>,
    pub re_evaluated_verdict: Option<BudgetVerdict>,
}
