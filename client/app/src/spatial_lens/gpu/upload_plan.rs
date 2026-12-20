//! Pure CPU upload planning and dirty-gate accounting (x00f8 S4).
//!
//! Guarantees: identical frames yield `PrimUploadPlan::Skip` (zero GPU transfer);
//! partial runs are capped at [`MAX_PARTIAL_PRIM_RUNS`] and strict-majority dirty
//! upgrades to `PrimUploadPlan::Full`.
//! Non-guarantees: GPU buffer allocation or actual `queue.write_buffer` submission
//! (handled by `super::upload`).

use super::super::prim::{GpuPanelHeader, GpuUiPrim};

/// Prefer full prim rewrite when dirty runs exceed this (few large writes beat many tiny ones).
pub(super) const MAX_PARTIAL_PRIM_RUNS: usize = 8;

/// What `upload` will transfer for the prim storage buffer (x00f8 S4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrimUploadPlan {
    /// Identical to last upload — no `write_buffer`.
    Skip,
    /// Length change, more than [`MAX_PARTIAL_PRIM_RUNS`] runs, or **strict
    /// majority** dirty (`dirty * 2 > n`) — rewrite `[0, len)`. Exactly half
    /// dirty stays Partial.
    Full,
    /// Contiguous dirty runs as `(start_index, count)`.
    Partial(Vec<(u32, u32)>),
}

/// Result of one `SpatialLensGpu::upload` (contract / tests).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UploadReport {
    pub headers_written: bool,
    pub prim_bytes_written: u64,
    pub prim_full_rewrite: bool,
}

/// Plan prim `write_buffer` ranges from previous vs next CPU copies.
pub fn plan_prim_upload(prev: &[GpuUiPrim], next: &[GpuUiPrim]) -> PrimUploadPlan {
    if prev == next {
        return PrimUploadPlan::Skip;
    }
    if prev.len() != next.len() {
        return PrimUploadPlan::Full;
    }
    let mut runs = Vec::new();
    let mut i = 0u32;
    let n = next.len() as u32;
    while i < n {
        if prev[i as usize] == next[i as usize] {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < n && prev[i as usize] != next[i as usize] {
            i += 1;
        }
        runs.push((start, i - start));
        if runs.len() > MAX_PARTIAL_PRIM_RUNS {
            return PrimUploadPlan::Full;
        }
    }
    if runs.is_empty() {
        return PrimUploadPlan::Skip;
    }
    let dirty: u32 = runs.iter().map(|(_, c)| *c).sum();
    // Strict majority dirty → one full write beats many / large partials.
    if dirty.saturating_mul(2) > n {
        PrimUploadPlan::Full
    } else {
        PrimUploadPlan::Partial(runs)
    }
}

/// Pure upload decision (no GPU). Returns the prim plan **and** matching report
/// so callers cannot diverge write vs accounting. `caps_rebuilt` forces header
/// write + prim Full when non-empty (new storage buffers are blank).
pub fn decide_upload(
    last_headers: &[GpuPanelHeader],
    last_prims: &[GpuUiPrim],
    headers: &[GpuPanelHeader],
    prims: &[GpuUiPrim],
    caps_rebuilt: bool,
) -> (UploadReport, PrimUploadPlan) {
    let mut report = UploadReport::default();
    let headers_changed = caps_rebuilt || last_headers != headers;
    if headers_changed && !headers.is_empty() {
        report.headers_written = true;
    }

    let plan = if caps_rebuilt {
        if prims.is_empty() {
            PrimUploadPlan::Skip
        } else {
            PrimUploadPlan::Full
        }
    } else {
        plan_prim_upload(last_prims, prims)
    };

    let prim_stride = std::mem::size_of::<GpuUiPrim>() as u64;
    match &plan {
        PrimUploadPlan::Skip => {}
        PrimUploadPlan::Full => {
            if !prims.is_empty() {
                report.prim_bytes_written = prim_stride * prims.len() as u64;
                report.prim_full_rewrite = true;
            }
        }
        PrimUploadPlan::Partial(runs) => {
            for &(_, count) in runs {
                report.prim_bytes_written += prim_stride * u64::from(count);
            }
        }
    }
    (report, plan)
}
