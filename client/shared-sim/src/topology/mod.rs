//! Flat topology schedules — depth buckets, Euler tour, constraint color stubs.
//!
//! Guarantees: never reorders `EpochSheet` rows; only rebuilds indirect index arrays
//! from `parent_of`. Cycle parents are rejected.
//! Non-guarantees: XR Hierarchy widget rendering; XPBD color fill (see `xpbd`).
//!
//! Safety: `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::tape::{EpochSheet, WorldTransformf64, XpbdConstraintRow};

/// Indirect schedule over immutable SoA rows.
///
/// Contract: `parent_of[row] = parent_row` or `u32::MAX` for roots. Reparent rebuilds
/// this struct only — never moves `EpochSheet` columns.
#[derive(Clone, Debug, Default)]
pub struct FlatTopology {
    pub parent_of: Vec<u32>,
    pub depth_sorted_rows: Vec<u32>,
    pub depth_offsets: Vec<u32>,
    pub euler_tin: Vec<u32>,
    pub euler_tout: Vec<u32>,
    pub euler_order: Vec<u32>,
    /// Filled by XPBD graph coloring; stub may be empty until colored.
    pub constraint_color_batches: Vec<XpbdConstraintRow>,
    pub color_batch_offsets: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopologyError {
    Cycle,
    OutOfBounds,
    Empty,
}

impl FlatTopology {
    pub fn from_parents(parent_of: Vec<u32>) -> Result<Self, TopologyError> {
        let mut topo = Self {
            parent_of,
            ..Default::default()
        };
        topo.rebuild()?;
        Ok(topo)
    }

    /// All rows are world roots (`parent_of = MAX`). Used by client Hierarchy until
    /// held / Prefab parents are mirrored (x0094).
    ///
    /// All-`MAX` parents cannot cycle; bake failure is treated as a logic bug and
    /// returns empty (caller should see `parent_of.len() != sheet.len()`).
    pub fn flat_roots(len: usize) -> Self {
        if len == 0 {
            return Self::default();
        }
        match Self::from_parents(vec![u32::MAX; len]) {
            Ok(topo) => topo,
            Err(err) => {
                debug_assert!(false, "flat_roots bake failed for len={len}: {err:?}");
                Self::default()
            }
        }
    }

    pub fn rebuild(&mut self) -> Result<(), TopologyError> {
        let n = self.parent_of.len();
        if n == 0 {
            self.depth_sorted_rows.clear();
            self.depth_offsets.clear();
            self.euler_tin.clear();
            self.euler_tout.clear();
            self.euler_order.clear();
            return Ok(());
        }
        for (i, &p) in self.parent_of.iter().enumerate() {
            if p != u32::MAX && p as usize >= n {
                return Err(TopologyError::OutOfBounds);
            }
            if p == i as u32 {
                return Err(TopologyError::Cycle);
            }
        }
        detect_cycles(&self.parent_of)?;
        bake_depth_buckets(self)?;
        bake_euler_tour(self)?;
        Ok(())
    }

    /// Jump index used by collapsed Hierarchy virtual scroll: `i <- tout[u] + 1` in order space.
    pub fn collapsed_skip_order_index(&self, row: u32) -> Option<u32> {
        let idx = row as usize;
        if idx >= self.euler_tout.len() {
            return None;
        }
        Some(self.euler_tout[idx].saturating_add(1))
    }
}

fn detect_cycles(parent_of: &[u32]) -> Result<(), TopologyError> {
    let n = parent_of.len();
    let mut state = vec![0u8; n]; // 0=unseen, 1=stack, 2=done
    for start in 0..n {
        if state[start] != 0 {
            continue;
        }
        let mut cur = start;
        loop {
            match state[cur] {
                1 => return Err(TopologyError::Cycle),
                2 => break,
                _ => {
                    state[cur] = 1;
                    let p = parent_of[cur];
                    if p == u32::MAX {
                        state[cur] = 2;
                        break;
                    }
                    cur = p as usize;
                    if cur >= n {
                        return Err(TopologyError::OutOfBounds);
                    }
                }
            }
        }
        // Mark path done by walking again from start.
        let mut cur = start;
        while state[cur] == 1 {
            state[cur] = 2;
            let p = parent_of[cur];
            if p == u32::MAX {
                break;
            }
            cur = p as usize;
        }
    }
    Ok(())
}

fn bake_depth_buckets(topo: &mut FlatTopology) -> Result<(), TopologyError> {
    let n = topo.parent_of.len();
    let mut depth = vec![0u32; n];
    for (i, depth_i) in depth.iter_mut().enumerate() {
        let mut d = 0u32;
        let mut cur = i;
        let mut guard = 0usize;
        while topo.parent_of[cur] != u32::MAX {
            cur = topo.parent_of[cur] as usize;
            d += 1;
            guard += 1;
            if guard > n {
                return Err(TopologyError::Cycle);
            }
        }
        *depth_i = d;
    }
    let max_depth = depth.iter().copied().max().unwrap_or(0);
    let mut counts = vec![0u32; (max_depth as usize) + 1];
    for &d in &depth {
        counts[d as usize] += 1;
    }
    let mut offsets = vec![0u32; counts.len() + 1];
    for i in 0..counts.len() {
        offsets[i + 1] = offsets[i] + counts[i];
    }
    let mut cursor = offsets.clone();
    let mut sorted = vec![0u32; n];
    // Stable by row_id within depth: iterate rows ascending.
    for row in 0..n as u32 {
        let d = depth[row as usize] as usize;
        let slot = cursor[d] as usize;
        sorted[slot] = row;
        cursor[d] += 1;
    }
    topo.depth_sorted_rows = sorted;
    topo.depth_offsets = offsets;
    Ok(())
}

fn bake_euler_tour(topo: &mut FlatTopology) -> Result<(), TopologyError> {
    let n = topo.parent_of.len();
    let mut children: Vec<Vec<u32>> = vec![Vec::new(); n];
    let mut roots = Vec::new();
    for (i, &p) in topo.parent_of.iter().enumerate() {
        if p == u32::MAX {
            roots.push(i as u32);
        } else {
            children[p as usize].push(i as u32);
        }
    }
    for c in &mut children {
        c.sort_unstable();
    }
    roots.sort_unstable();

    let mut tin = vec![0u32; n];
    let mut tout = vec![0u32; n];
    let mut order = Vec::with_capacity(n);
    let mut time = 0u32;

    fn dfs(
        row: u32,
        children: &[Vec<u32>],
        tin: &mut [u32],
        tout: &mut [u32],
        order: &mut Vec<u32>,
        time: &mut u32,
    ) {
        tin[row as usize] = *time;
        order.push(row);
        *time += 1;
        for &child in &children[row as usize] {
            dfs(child, children, tin, tout, order, time);
        }
        tout[row as usize] = (*time).saturating_sub(1);
    }

    for root in roots {
        dfs(root, &children, &mut tin, &mut tout, &mut order, &mut time);
    }
    topo.euler_tin = tin;
    topo.euler_tout = tout;
    topo.euler_order = order;
    Ok(())
}

/// Recompute child **local** from preserved **world** under a new parent (F0-2 contract A).
///
/// Translation-first: `local.pos = child.world.pos - parent.world.pos`, scale divide.
/// Rotation composition is deferred (child rotation bits are kept as-is).
///
/// Returns `(local, needs_teleport)`. Non-finite results yield identity-at-origin
/// local and `needs_teleport = true` — **caller must** stamp TELEPORT (else the
/// child snaps to the parent origin with a lerp ghost).
pub fn recompute_local_from_world(
    parent_world: &WorldTransformf64,
    child_world: &WorldTransformf64,
) -> (WorldTransformf64, bool) {
    let mut local = *child_world;
    local.position = [
        child_world.position[0] - parent_world.position[0],
        child_world.position[1] - parent_world.position[1],
        child_world.position[2] - parent_world.position[2],
    ];
    const EPS: f32 = 1e-8;
    local.scale = [
        if parent_world.scale[0].abs() > EPS {
            child_world.scale[0] / parent_world.scale[0]
        } else {
            child_world.scale[0]
        },
        if parent_world.scale[1].abs() > EPS {
            child_world.scale[1] / parent_world.scale[1]
        } else {
            child_world.scale[1]
        },
        if parent_world.scale[2].abs() > EPS {
            child_world.scale[2] / parent_world.scale[2]
        } else {
            child_world.scale[2]
        },
    ];
    if !local.is_finite() {
        return (WorldTransformf64::identity_at([0.0, 0.0, 0.0]), true);
    }
    (local, false)
}

/// Propagate parent world transforms into children (depth-bucket SoA loop).
///
/// Local translation/scale live in `locals`. Only **position + scale** are written
/// into `sheet.world_transforms` — `inv_mass` / `rotation` / `frame_delta_xyz` /
/// `flags` on the sheet row are preserved (Grab / XPBD / wire delta must not be
/// clobbered by local copies). Rows themselves are never reordered. Dirty is
/// marked only when position / scale change.
///
/// Prefer [`resolve_hierarchy_depth_bucket`] on the host tick path when dirty
/// parented writers must invert against **already-finalized** ancestor worlds.
pub fn propagate_world_transforms(
    topo: &FlatTopology,
    locals: &[WorldTransformf64],
    sheet: &mut EpochSheet,
) -> Result<(), TopologyError> {
    let n = topo.parent_of.len();
    if locals.len() != n || sheet.world_transforms.len() < n {
        return Err(TopologyError::OutOfBounds);
    }
    if n == 0 {
        return Err(TopologyError::Empty);
    }
    for &row in &topo.depth_sorted_rows {
        let idx = row as usize;
        let parent = topo.parent_of[idx];
        let (new_pos, new_scale) = if parent == u32::MAX {
            (locals[idx].position, locals[idx].scale)
        } else {
            compose_pos_scale(&sheet.world_transforms[parent as usize], &locals[idx])
        };
        apply_pos_scale(sheet, row, new_pos, new_scale);
    }
    Ok(())
}

#[inline]
fn compose_pos_scale(
    parent: &WorldTransformf64,
    local: &WorldTransformf64,
) -> ([f64; 3], [f32; 3]) {
    let pos = [
        parent.position[0] + local.position[0],
        parent.position[1] + local.position[1],
        parent.position[2] + local.position[2],
    ];
    let scale = [
        parent.scale[0] * local.scale[0],
        parent.scale[1] * local.scale[1],
        parent.scale[2] * local.scale[2],
    ];
    if pos.iter().all(|v| v.is_finite()) && scale.iter().all(|v| v.is_finite()) {
        (pos, scale)
    } else {
        (parent.position, parent.scale)
    }
}

#[inline]
fn apply_pos_scale(sheet: &mut EpochSheet, row: u32, new_pos: [f64; 3], new_scale: [f32; 3]) {
    let idx = row as usize;
    let prev = &mut sheet.world_transforms[idx];
    let changed = prev.position != new_pos || prev.scale != new_scale;
    prev.position = new_pos;
    prev.scale = new_scale;
    if changed {
        sheet.mark_dirty(row);
    }
}

/// Depth-bucket hierarchy resolve (x00ef host Step 3).
///
/// Single shallow→deep pass:
/// 1. Roots: `local = world` (writer absolute).
/// 2. Parented: if `dirty_mask[row]`, invert **desired world → local** against the
///    **already finalized** parent world (ancestor follow applied earlier in this
///    pass); then write `world.pos/scale = parent ⊕ local`.
/// 3. Idle parented: keep prior local; compose against finalized parent.
///
/// `dirty_mask` must be the pre-pass snapshot (length ≥ row count).
/// `teleport_out` receives rows whose local invert was non-finite (caller stamps).
///
/// **Failure policy:** length mismatch fails **before** any write (`Ok`/`Empty`
/// aside). A mid-loop `OutOfBounds` (corrupt `parent_of` index) can leave
/// shallower rows already updated — callers treat that as a logic bug on a
/// baked topo (no transactional rollback; host logs and continues).
pub fn resolve_hierarchy_depth_bucket(
    topo: &FlatTopology,
    locals: &mut [WorldTransformf64],
    sheet: &mut EpochSheet,
    dirty_mask: &[bool],
    teleport_out: &mut Vec<u32>,
) -> Result<(), TopologyError> {
    let n = topo.parent_of.len();
    if locals.len() != n || sheet.world_transforms.len() < n || dirty_mask.len() < n {
        return Err(TopologyError::OutOfBounds);
    }
    if n == 0 {
        return Err(TopologyError::Empty);
    }
    teleport_out.clear();
    for &row in &topo.depth_sorted_rows {
        let idx = row as usize;
        let parent = topo.parent_of[idx];
        if parent == u32::MAX {
            locals[idx] = sheet.world_transforms[idx];
            let loc = locals[idx];
            apply_pos_scale(sheet, row, loc.position, loc.scale);
            continue;
        }
        let pidx = parent as usize;
        if pidx >= n {
            // Partial updates may already exist for shallower depths — see failure policy.
            return Err(TopologyError::OutOfBounds);
        }
        // Parent world is finalized (earlier depth). Invert dirty writers against it.
        if dirty_mask[idx] {
            let desired = sheet.world_transforms[idx];
            let parent_w = sheet.world_transforms[pidx];
            let (local, needs_tp) = recompute_local_from_world(&parent_w, &desired);
            locals[idx] = local;
            if needs_tp {
                teleport_out.push(row);
            }
        }
        let (new_pos, new_scale) = compose_pos_scale(&sheet.world_transforms[pidx], &locals[idx]);
        apply_pos_scale(sheet, row, new_pos, new_scale);
    }
    Ok(())
}

/// Stub: verify each color batch has no shared node endpoints (filled by `xpbd::color_constraints`).
pub fn validate_color_batches(topo: &FlatTopology) -> bool {
    if topo.color_batch_offsets.is_empty() {
        return true;
    }
    for bi in 0..topo.color_batch_offsets.len().saturating_sub(1) {
        let start = topo.color_batch_offsets[bi] as usize;
        let end = topo.color_batch_offsets[bi + 1] as usize;
        let mut used = std::collections::HashSet::new();
        for row in &topo.constraint_color_batches[start..end] {
            if !used.insert(row.node_a) {
                return false;
            }
            if row.node_b != u32::MAX && !used.insert(row.node_b) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests;
