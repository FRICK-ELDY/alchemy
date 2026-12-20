//! Hierarchy virtual-scroll views, topology scrub, and Tape X-Ray formatting.

use std::collections::HashSet;

use alchemy_shared_sim::spatial::{morton_code30, SceneBounds};
use alchemy_shared_sim::tape::{EpochSheet, WorldTransformf64};
use alchemy_shared_sim::topology::FlatTopology;

use super::display::{row_is_live, EpochViewState};

/// One Hierarchy panel row for System UI (x0094).
///
/// Equality is **structure-only** (layout dirty). Live world pose belongs in
/// Tape X-Ray, not in this row — embedding `{:.2}` coords made `pull_hierarchy`
/// dirty every frame and forced LayoutTree rebuilds on the hot path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HierarchyRowView {
    pub row_id: u32,
    pub depth: u32,
    pub entity_id: u32,
    pub collapsed: bool,
    pub has_children: bool,
}

impl HierarchyRowView {
    /// Stable label for LayoutTree (no per-frame pose). Retained for future Inspector integration.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn label(&self) -> String {
        let mark = if self.has_children {
            if self.collapsed {
                "[+]"
            } else {
                "[-]"
            }
        } else {
            " · "
        };
        let indent = "  ".repeat(self.depth as usize);
        format!("{indent}{mark} row {} eid {}", self.row_id, self.entity_id)
    }
}

/// Rebuild client topology as flat roots matching Curr sheet length (x0094).
/// No-op when length is unchanged (flat parents are the only shape this Slice writes).
pub fn sync_topology_flat_roots(state: &EpochViewState) {
    let n = state.snapshots.load_curr().len();
    let Ok(mut topo) = state.topology.lock() else {
        return;
    };
    if topo.parent_of.len() == n {
        return;
    }
    *topo = FlatTopology::flat_roots(n);
}

/// Drop collapsed ids that are no longer live.
///
/// Freelist reuse is handled separately: ingest clears row ids at **tombstone**
/// and at **alloc** time via [`clear_hierarchy_collapsed_rows`] so a revived
/// `row_id` cannot keep a stale collapse bit.
pub fn scrub_hierarchy_collapsed(state: &EpochViewState) {
    let curr = state.snapshots.load_curr();
    if let Ok(mut collapsed) = state.hierarchy_collapsed.lock() {
        collapsed.retain(|&row| row_is_live(&curr, row));
    }
}

/// Remove specific row ids from the collapse set (tombstone / freelist alloc).
pub fn clear_hierarchy_collapsed_rows(state: &EpochViewState, rows: &[u32]) {
    if rows.is_empty() {
        return;
    }
    if let Ok(mut collapsed) = state.hierarchy_collapsed.lock() {
        for &row in rows {
            collapsed.remove(&row);
        }
    }
}

/// Clear X-Ray selection when the row is no longer live.
pub fn scrub_xray_row(state: &EpochViewState) {
    let Some(row) = state.xray_row() else {
        return;
    };
    if !row_is_live(&state.snapshots.load_curr(), row) {
        state.set_xray_row(None);
    }
}

/// Virtual-scroll Hierarchy: emit only the window slice (O(window + skipped), not full list).
///
/// Production UI uses [`hierarchy_panel_rows`] → [`hierarchy_visible_rows_filtered`];
/// this unfiltered entry stays as the Slice / unit-test contract surface.
#[cfg_attr(
    not(test),
    allow(dead_code, reason = "x0094 public walk API; UI uses _filtered")
)]
pub fn hierarchy_visible_rows(
    topo: &FlatTopology,
    collapsed: &HashSet<u32>,
    window_start: usize,
    window_len: usize,
) -> Vec<u32> {
    hierarchy_visible_rows_filtered(topo, collapsed, window_start, window_len, |_| true)
}

/// Same walk as [`hierarchy_visible_rows`], with an include predicate (e.g. skip tombstones).
pub fn hierarchy_visible_rows_filtered(
    topo: &FlatTopology,
    collapsed: &HashSet<u32>,
    window_start: usize,
    window_len: usize,
    mut include: impl FnMut(u32) -> bool,
) -> Vec<u32> {
    if window_len == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(window_len);
    let mut visible_idx = 0usize;
    let mut i = 0usize;
    let order = &topo.euler_order;
    while i < order.len() && out.len() < window_len {
        let row = order[i];
        if !include(row) {
            i += 1;
            continue;
        }
        if visible_idx >= window_start {
            out.push(row);
        }
        visible_idx += 1;
        if collapsed.contains(&row) {
            if let Some(skip) = topo.collapsed_skip_order_index(row) {
                let tin = topo.euler_tin.get(row as usize).copied().unwrap_or(0) as usize;
                let jump = (skip as usize).saturating_sub(tin);
                i = i.saturating_add(jump.max(1));
                continue;
            }
        }
        i += 1;
    }
    out
}

#[allow(dead_code)]
fn row_has_children(topo: &FlatTopology, row: u32) -> bool {
    let idx = row as usize;
    let Some(&tin) = topo.euler_tin.get(idx) else {
        return false;
    };
    let Some(&tout) = topo.euler_tout.get(idx) else {
        return false;
    };
    tout > tin
}

/// Active-only Hierarchy window for Settings (skips tombstones via shared walk).
///
/// Locks `hierarchy_collapsed` then `topology` briefly — no HashSet clone.
#[allow(dead_code)] // P2-2: 未結線 — Lens Hierarchy uses SceneStore flatten
pub fn hierarchy_panel_rows(
    state: &EpochViewState,
    window_start: usize,
    window_len: usize,
) -> Vec<HierarchyRowView> {
    let faces = state.snapshots.load_pair();
    let Ok(collapsed) = state.hierarchy_collapsed.lock() else {
        return Vec::new();
    };
    let Ok(topo) = state.topology.lock() else {
        return Vec::new();
    };
    let ids = hierarchy_visible_rows_filtered(&topo, &collapsed, window_start, window_len, |row| {
        row_is_live(&faces.curr, row)
    });
    ids.into_iter()
        .map(|row| {
            let depth = depth_via_parents(&topo, row);
            let entity_id = faces
                .curr
                .owner_scope
                .get(row as usize)
                .copied()
                .unwrap_or(0);
            HierarchyRowView {
                row_id: row,
                depth,
                entity_id,
                collapsed: collapsed.contains(&row),
                has_children: row_has_children(&topo, row),
            }
        })
        .collect()
}

/// Layout-dirty key for X-Ray (row / mask / depth only — no pose, no morton).
/// Retained for future Inspector integration (removed from Dash Settings in #574).
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XrayStructureKey {
    pub row_id: u32,
    pub mask: u64,
    pub depth: u32,
    pub valid: bool,
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn xray_structure_key(row_id: u32, curr: &EpochSheet, topo: &FlatTopology) -> XrayStructureKey {
    let idx = row_id as usize;
    if idx >= curr.readiness.len() {
        return XrayStructureKey {
            row_id,
            ..XrayStructureKey::default()
        };
    }
    XrayStructureKey {
        row_id,
        mask: curr.readiness[idx].0,
        depth: depth_via_parents(topo, row_id),
        valid: true,
    }
}

/// Format Bitmask / Tape X-Ray panel text for Inspector (includes live pose + morton).
#[cfg_attr(not(test), allow(dead_code))]
pub fn format_xray_panel(
    row_id: u32,
    prev: &EpochSheet,
    curr: &EpochSheet,
    topo: &FlatTopology,
    bounds: SceneBounds,
) -> String {
    let key = xray_structure_key(row_id, curr, topo);
    if !key.valid {
        return format!("row {row_id}: out of range");
    }
    let idx = row_id as usize;
    let curr_xf = &curr.world_transforms[idx];
    let prev_xf = prev
        .world_transforms
        .get(idx)
        .copied()
        .unwrap_or_else(|| WorldTransformf64::identity_at([0.0, 0.0, 0.0]));
    let center = [
        curr_xf.position[0] as f32,
        curr_xf.position[1] as f32,
        curr_xf.position[2] as f32,
    ];
    let morton = morton_code30(center, bounds);
    format!(
        "X-Ray row {}\n\
         mask {:064b}\n\
         depth {}  morton 0x{morton:08x}\n\
         prev ({:.3},{:.3},{:.3})\n\
         curr ({:.3},{:.3},{:.3})",
        key.row_id,
        key.mask,
        key.depth,
        prev_xf.position[0],
        prev_xf.position[1],
        prev_xf.position[2],
        curr_xf.position[0],
        curr_xf.position[1],
        curr_xf.position[2],
    )
}

fn depth_via_parents(topo: &FlatTopology, row_id: u32) -> u32 {
    let mut depth = 0u32;
    let mut cur = row_id;
    let mut guard = 0usize;
    while let Some(&parent) = topo.parent_of.get(cur as usize) {
        if parent == u32::MAX {
            break;
        }
        cur = parent;
        depth = depth.saturating_add(1);
        guard += 1;
        if guard > topo.parent_of.len() {
            break;
        }
    }
    depth
}

/// If no X-Ray row is selected (or selection is dead), pick the first active Curr row.
#[allow(dead_code)] // retained for future Inspector integration
pub fn ensure_xray_row(state: &EpochViewState) -> Option<u32> {
    scrub_xray_row(state);
    if let Some(r) = state.xray_row() {
        return Some(r);
    }
    let first = state.snapshots.load_curr().iter_active_rows().next()?;
    state.set_xray_row(Some(first));
    Some(first)
}

/// Full X-Ray panel text (structure + pose). Prefer [`xray_structure_key_from_state`] for dirty.
#[allow(dead_code)] // retained for future Inspector integration
pub fn xray_text_from_state(state: &EpochViewState) -> Option<String> {
    let row = state.xray_row()?;
    let faces = state.snapshots.load_pair();
    let topo = state.topology.lock().ok()?;
    let bounds = state.scene_bounds.lock().map(|g| *g).unwrap_or_default();
    Some(format_xray_panel(
        row,
        &faces.prev,
        &faces.curr,
        &topo,
        bounds,
    ))
}

/// Structure-only X-Ray key for Layout dirty (excludes live pose / morton).
#[allow(dead_code)] // retained for future Inspector integration
pub fn xray_structure_key_from_state(state: &EpochViewState) -> Option<XrayStructureKey> {
    let row = state.xray_row()?;
    let faces = state.snapshots.load_pair();
    let topo = state.topology.lock().ok()?;
    Some(xray_structure_key(row, &faces.curr, &topo))
}
