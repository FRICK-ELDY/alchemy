//! Flat Morton LBVH construction, tick-local refit, and broadphase overlap collection.

use super::aabb::{collider_world_aabb, Aabb, SceneBounds};
use super::morton::{morton_code30, radix_sort_morton_with_scratch};
use crate::tape::{EpochHotGrowCounter, EpochSheet, ReadinessMask};

/// Flat LBVH node: internal nodes use `left`/`right` child indices; leaves set `row_id`.
#[derive(Clone, Debug)]
pub struct LbvhNode {
    pub aabb: Aabb,
    pub left: u32,
    pub right: u32,
    /// `Some(row)` for leaf; `None` for internal.
    pub row_id: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct FlatLbvh {
    pub nodes: Vec<LbvhNode>,
    /// Root index, or `None` if empty.
    pub root: Option<u32>,
    /// `(morton, row_id)` in Morton-sorted leaf order (debug / consumers).
    pub sorted_leaves: Vec<(u32, u32)>,
    /// Contiguous leaf node indices in Morton order (for O(n) refit leaf walk).
    pub(super) leaf_node_indices: Vec<u32>,
    /// Rebuild scratch: `(morton, leaf_index)` before/after radix sort.
    pub(super) scratch_pairs: Vec<(u32, u32)>,
    scratch_leaf_aabbs: Vec<Aabb>,
    scratch_leaf_rows: Vec<u32>,
    /// Pairwise-merge level buffers (reused across rebuilds).
    scratch_level: Vec<u32>,
    scratch_level_next: Vec<u32>,
    /// Radix-sort scratch (reused across rebuilds; see [`radix_sort_morton_with_scratch`]).
    pub(super) scratch_radix_keys: Vec<u64>,
    scratch_radix_tmp_keys: Vec<u64>,
    scratch_radix_tmp_pairs: Vec<(u32, u32)>,
    /// Overlap-pair scratch reused by [`Self::collect_overlap_pairs_into`] (x0106).
    scratch_overlap_pairs: Vec<(u32, u32)>,
    /// Test-only call counters (x00d8 regression for rebuild-once / refit-rest).
    #[cfg(test)]
    pub test_rebuild_calls: u32,
    #[cfg(test)]
    pub test_refit_ok_calls: u32,
    #[cfg(test)]
    pub test_refit_fail_calls: u32,
}

impl FlatLbvh {
    /// Allocate a fresh tree (calls [`Self::rebuild_from_sheet`]).
    pub fn build_from_sheet(sheet: &EpochSheet, bounds: SceneBounds) -> Self {
        let mut tree = Self::default();
        tree.rebuild_from_sheet(sheet, bounds);
        tree
    }

    /// Fill [`Self::scratch_overlap_pairs`], reusing capacity (x0106).
    pub fn collect_overlap_pairs_into(&mut self, grows: &mut EpochHotGrowCounter) {
        let before = self.scratch_overlap_pairs.capacity();
        self.scratch_overlap_pairs.clear();
        if let Some(root) = self.root {
            let mut pairs = std::mem::take(&mut self.scratch_overlap_pairs);
            collect_self_overlaps(self, root, &mut pairs);
            if pairs.capacity() > before {
                grows.record_grow();
            }
            self.scratch_overlap_pairs = pairs;
        }
    }

    pub fn overlap_pairs(&self) -> &[(u32, u32)] {
        &self.scratch_overlap_pairs
    }

    /// Full O(n) rebuild: Morton codes + radix sort + bottom-up pairwise merge.
    /// Reuses `nodes` / sorted leaf buffers / rebuild scratch capacity.
    pub fn rebuild_from_sheet(&mut self, sheet: &EpochSheet, bounds: SceneBounds) {
        #[cfg(test)]
        {
            self.test_rebuild_calls = self.test_rebuild_calls.saturating_add(1);
        }
        self.nodes.clear();
        self.sorted_leaves.clear();
        self.leaf_node_indices.clear();
        self.root = None;
        self.scratch_pairs.clear();
        self.scratch_leaf_aabbs.clear();
        self.scratch_leaf_rows.clear();

        for row in sheet.iter_active_rows() {
            let idx = row as usize;
            if !sheet.readiness[idx].is_ready(ReadinessMask::COLLIDER) {
                continue;
            }
            let aabb = collider_world_aabb(&sheet.world_transforms[idx], &sheet.colliders[idx]);
            let code = morton_code30(aabb.center(), bounds);
            let leaf_index = self.scratch_leaf_rows.len() as u32;
            self.scratch_pairs.push((code, leaf_index));
            self.scratch_leaf_aabbs.push(aabb);
            self.scratch_leaf_rows.push(row);
        }
        // Sort pairs with resident radix scratch (avoid per-rebuild keys/tmp alloc).
        {
            let pairs = &mut self.scratch_pairs;
            let keys = &mut self.scratch_radix_keys;
            let tmp_keys = &mut self.scratch_radix_tmp_keys;
            let tmp_pairs = &mut self.scratch_radix_tmp_pairs;
            radix_sort_morton_with_scratch(pairs, keys, tmp_keys, tmp_pairs);
        }
        self.finish_build_from_scratch();
    }

    fn finish_build_from_scratch(&mut self) {
        if self.scratch_pairs.is_empty() {
            return;
        }

        self.scratch_level.clear();
        self.scratch_level.reserve(self.scratch_pairs.len());
        let pair_len = self.scratch_pairs.len();
        for i in 0..pair_len {
            let (code, leaf_index) = self.scratch_pairs[i];
            let li = leaf_index as usize;
            let row = self.scratch_leaf_rows[li];
            let aabb = self.scratch_leaf_aabbs[li];
            let idx = self.nodes.len() as u32;
            self.nodes.push(LbvhNode {
                aabb,
                left: u32::MAX,
                right: u32::MAX,
                row_id: Some(row),
            });
            self.leaf_node_indices.push(idx);
            self.sorted_leaves.push((code, row));
            self.scratch_level.push(idx);
        }

        // Bottom-up pairwise merge (simple flat LBVH).
        // Invariant: every parent index is strictly greater than both child indices
        // (parents are always appended after children).
        while self.scratch_level.len() > 1 {
            self.scratch_level_next.clear();
            self.scratch_level_next
                .reserve(self.scratch_level.len().div_ceil(2));
            let mut i = 0;
            while i < self.scratch_level.len() {
                if i + 1 == self.scratch_level.len() {
                    self.scratch_level_next.push(self.scratch_level[i]);
                    break;
                }
                let left = self.scratch_level[i];
                let right = self.scratch_level[i + 1];
                let aabb = self.nodes[left as usize]
                    .aabb
                    .merge(self.nodes[right as usize].aabb);
                let parent = self.nodes.len() as u32;
                debug_assert!(left < parent && right < parent);
                self.nodes.push(LbvhNode {
                    aabb,
                    left,
                    right,
                    row_id: None,
                });
                self.scratch_level_next.push(parent);
                i += 2;
            }
            std::mem::swap(&mut self.scratch_level, &mut self.scratch_level_next);
        }

        self.root = self.scratch_level.first().copied();
    }

    /// Update leaf AABBs from `sheet` and re-merge internals in place (topology fixed).
    ///
    /// Returns `false` if leaf count / row readiness no longer match this tree
    /// (caller should [`Self::rebuild_from_sheet`]). **On `false`, the tree is left
    /// unmodified** — all validation runs before any leaf AABB write. Intended caller
    /// today is [`crate::xpbd::step`] only; other call sites must honor the same contract.
    pub fn refit_from_sheet(&mut self, sheet: &EpochSheet) -> bool {
        let leaf_count = self.leaf_node_indices.len();
        let mut sheet_colliders = 0usize;
        for row in sheet.iter_active_rows() {
            if sheet.readiness[row as usize].is_ready(ReadinessMask::COLLIDER) {
                sheet_colliders += 1;
            }
        }
        if sheet_colliders != leaf_count {
            #[cfg(test)]
            {
                self.test_refit_fail_calls = self.test_refit_fail_calls.saturating_add(1);
            }
            return false;
        }
        if leaf_count == 0 {
            let ok = self.root.is_none();
            #[cfg(test)]
            {
                if ok {
                    self.test_refit_ok_calls = self.test_refit_ok_calls.saturating_add(1);
                } else {
                    self.test_refit_fail_calls = self.test_refit_fail_calls.saturating_add(1);
                }
            }
            return ok;
        }
        // Validate every leaf before mutating any AABB (fail-closed / no partial update).
        for &node_idx in &self.leaf_node_indices {
            let Some(row) = self.nodes[node_idx as usize].row_id else {
                #[cfg(test)]
                {
                    self.test_refit_fail_calls = self.test_refit_fail_calls.saturating_add(1);
                }
                return false;
            };
            let idx = row as usize;
            if idx >= sheet.len() || !sheet.readiness[idx].is_ready(ReadinessMask::COLLIDER) {
                #[cfg(test)]
                {
                    self.test_refit_fail_calls = self.test_refit_fail_calls.saturating_add(1);
                }
                return false;
            }
        }
        for &node_idx in &self.leaf_node_indices {
            let row = self.nodes[node_idx as usize]
                .row_id
                .expect("leaf row_id validated above");
            let idx = row as usize;
            self.nodes[node_idx as usize].aabb =
                collider_world_aabb(&sheet.world_transforms[idx], &sheet.colliders[idx]);
        }
        // Parents are always appended after children during build, so ascending
        // index order is a valid bottom-up pass.
        for i in 0..self.nodes.len() {
            if self.nodes[i].row_id.is_some() {
                continue;
            }
            let left = self.nodes[i].left as usize;
            let right = self.nodes[i].right as usize;
            debug_assert!(
                left < i && right < i,
                "refit requires parent index > child indices (build invariant)"
            );
            let merged = self.nodes[left].aabb.merge(self.nodes[right].aabb);
            self.nodes[i].aabb = merged;
        }
        #[cfg(test)]
        {
            self.test_refit_ok_calls = self.test_refit_ok_calls.saturating_add(1);
        }
        true
    }
}

/// Collect overlapping leaf pairs into a new `Vec` (tests / one-shot callers).
/// Hot path should use [`FlatLbvh::collect_overlap_pairs_into`] (x0106).
pub fn collect_overlap_pairs(lbvh: &FlatLbvh) -> Vec<(u32, u32)> {
    let mut pairs = Vec::new();
    let Some(root) = lbvh.root else {
        return pairs;
    };
    collect_self_overlaps(lbvh, root, &mut pairs);
    pairs
}

fn collect_self_overlaps(lbvh: &FlatLbvh, node: u32, pairs: &mut Vec<(u32, u32)>) {
    let n = &lbvh.nodes[node as usize];
    if n.row_id.is_some() {
        return;
    }
    let left = n.left;
    let right = n.right;
    if left != u32::MAX {
        collect_self_overlaps(lbvh, left, pairs);
    }
    if right != u32::MAX {
        collect_self_overlaps(lbvh, right, pairs);
    }
    if left != u32::MAX && right != u32::MAX {
        collect_cross_overlaps(lbvh, left, right, pairs);
    }
}

fn collect_cross_overlaps(lbvh: &FlatLbvh, a: u32, b: u32, pairs: &mut Vec<(u32, u32)>) {
    let na = &lbvh.nodes[a as usize];
    let nb = &lbvh.nodes[b as usize];
    if !na.aabb.overlaps(&nb.aabb) {
        return;
    }
    match (na.row_id, nb.row_id) {
        (Some(ra), Some(rb)) if ra != rb => {
            pairs.push((ra.min(rb), ra.max(rb)));
        }
        (Some(_), None) => {
            if nb.left != u32::MAX {
                collect_cross_overlaps(lbvh, a, nb.left, pairs);
            }
            if nb.right != u32::MAX {
                collect_cross_overlaps(lbvh, a, nb.right, pairs);
            }
        }
        (None, Some(_)) => {
            if na.left != u32::MAX {
                collect_cross_overlaps(lbvh, na.left, b, pairs);
            }
            if na.right != u32::MAX {
                collect_cross_overlaps(lbvh, na.right, b, pairs);
            }
        }
        (None, None) => {
            if na.left != u32::MAX {
                if nb.left != u32::MAX {
                    collect_cross_overlaps(lbvh, na.left, nb.left, pairs);
                }
                if nb.right != u32::MAX {
                    collect_cross_overlaps(lbvh, na.left, nb.right, pairs);
                }
            }
            if na.right != u32::MAX {
                if nb.left != u32::MAX {
                    collect_cross_overlaps(lbvh, na.right, nb.left, pairs);
                }
                if nb.right != u32::MAX {
                    collect_cross_overlaps(lbvh, na.right, nb.right, pairs);
                }
            }
        }
        _ => {}
    }
}
