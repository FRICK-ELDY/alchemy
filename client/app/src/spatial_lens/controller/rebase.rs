//! Atomic panel/primitive rebasing for merging multiple UI boards into one GPU upload batch.
//!
//! Guarantees: all index/offset bounds are validated up front so overflow or out-of-range panel
//! indices never partially mutate destination buffers.
//! Non-guarantees: GPU buffer allocation or upload scheduling.

use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};

/// Append `(src_headers, src_prims)` onto `(dst_headers, dst_prims)`, rebasing panel indices and
/// primitive offsets so multiple UI boards render in one `SpatialLensGpu::upload` batch.
///
/// Validates all panel/primitive offsets up front so overflow or out-of-range panel indices are
/// rejected atomically without mutating `dst_headers` / `dst_prims`.
pub fn append_rebased_panels(
    src_headers: &[GpuPanelHeader],
    src_prims: &[GpuUiPrim],
    dst_headers: &mut Vec<GpuPanelHeader>,
    dst_prims: &mut Vec<GpuUiPrim>,
) {
    if src_headers.is_empty() || src_prims.is_empty() {
        return;
    }
    let Ok(panel_offset) = u16::try_from(dst_headers.len()) else {
        return;
    };
    let Ok(src_count) = u16::try_from(src_headers.len()) else {
        return;
    };
    let Ok(prim_offset) = u32::try_from(dst_prims.len()) else {
        return;
    };
    let Ok(src_prim_count) = u32::try_from(src_prims.len()) else {
        return;
    };
    if panel_offset.checked_add(src_count).is_none()
        || prim_offset.checked_add(src_prim_count).is_none()
    {
        return;
    }
    for header in src_headers {
        let Some(src_end) = header.prim_start_index.checked_add(header.prim_count) else {
            return;
        };
        if src_end > src_prim_count {
            return;
        }
        let Some(rebased_start) = header.prim_start_index.checked_add(prim_offset) else {
            return;
        };
        if rebased_start.checked_add(header.prim_count).is_none() {
            return;
        }
    }
    for prim in src_prims {
        let old_panel = (prim.panel_and_kind & 0xffff) as u16;
        if old_panel >= src_count || panel_offset.checked_add(old_panel).is_none() {
            return;
        }
    }

    dst_headers.reserve(src_headers.len());
    for header in src_headers {
        let mut rebased = *header;
        rebased.prim_start_index += prim_offset;
        dst_headers.push(rebased);
    }
    dst_prims.reserve(src_prims.len());
    for prim in src_prims {
        let mut rebased = *prim;
        let old_panel = (rebased.panel_and_kind & 0xffff) as u16;
        let new_panel = old_panel + panel_offset;
        rebased.panel_and_kind = (rebased.panel_and_kind & !0xffff) | u32::from(new_panel);
        dst_prims.push(rebased);
    }
}
