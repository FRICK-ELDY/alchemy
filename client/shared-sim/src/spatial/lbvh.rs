//! 64B cache-line-aligned sibling-pair BVH2 (`Bvh2NodePair`: 32B × 2) construction,
//! tick-local O(n) refit, and iterative broadphase overlap collection.
//!
//! Guarantees:
//! - `size_of::<Bvh2Node>() == 32`, `size_of::<Bvh2NodePair>() == 64`,
//!   `align_of::<Bvh2NodePair>() == 64` (enforced by compile-time `const` asserts) so every
//!   sibling pair fits in a single 64B cache line without straddling cache-line boundaries.
//! - O(n) Morton + radix sort + bottom-up pairwise merge with resident scratch reuse.
//! - O(n) fail-closed tick-local refit (tree left untouched when returning `false`).
//! - Recursion-free iterative broadphase overlap collection using a fixed stack.
//!
//! Non-guarantees:
//! - Parallel Karras build or SAH optimization.
//! - Zero heap growth on first build (steady-state capacity reuse after warm-up only).

use super::aabb::{collider_world_aabb, Aabb, SceneBounds};
use super::bvh2_node::{Bvh2Node, Bvh2NodePair};
use super::morton::{morton_code30, radix_sort_morton_with_scratch};
use crate::tape::{EpochHotGrowCounter, EpochSheet, ReadinessMask};

/// Fixed stack capacity for iterative cross-subtree overlap traversal.
///
/// Bottom-up pairwise merge produces a balanced binary tree of depth `<= 32` even for
/// `2^32` leaves; cross-traversal pushes at most 4 children per pop (`<= 3 * depth + 1`),
/// so 128 entries cover all realistic trees without heap allocation.
const OVERLAP_FIXED_STACK_CAP: usize = 128;

/// Flat Morton BVH2 backed by 64B-aligned [`Bvh2NodePair`] sibling pairs.
#[derive(Clone, Debug, Default)]
pub struct FlatLbvh {
    /// 64B-aligned sibling pairs in bottom-up order (child pair index < parent pair index).
    pub pairs: Vec<Bvh2NodePair>,
    /// Root pair index in [`Self::pairs`], or `None` if empty.
    pub root_pair: Option<u32>,
    /// World-space AABB enclosing the entire tree, or `None` if empty.
    pub root_aabb: Option<Aabb>,
    /// `(morton, row_id)` in Morton-sorted leaf order (debug / consumers).
    pub sorted_leaves: Vec<(u32, u32)>,
    /// Encoded leaf slot `(pair_idx << 1) | side` (`0` = left, `1` = right) in Morton order.
    pub(super) leaf_slots: Vec<u32>,
    /// Rebuild scratch: `(morton, leaf_index)` before/after radix sort.
    pub(super) scratch_pairs: Vec<(u32, u32)>,
    scratch_leaf_aabbs: Vec<Aabb>,
    scratch_leaf_rows: Vec<u32>,
    /// Pairwise-merge level buffers: `(node, Some(sorted_leaf_idx) if leaf else None)`.
    scratch_level: Vec<(Bvh2Node, Option<u32>)>,
    scratch_level_next: Vec<(Bvh2Node, Option<u32>)>,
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
    #[must_use]
    pub fn build_from_sheet(sheet: &EpochSheet, bounds: SceneBounds) -> Self {
        let mut tree = Self::default();
        tree.rebuild_from_sheet(sheet, bounds);
        tree
    }

    /// Borrow the 64B-aligned sibling-pair slice.
    #[inline]
    #[must_use]
    pub fn pairs(&self) -> &[Bvh2NodePair] {
        &self.pairs
    }

    /// Root pair index, or `None` when the tree is empty.
    #[inline]
    #[must_use]
    pub fn root_pair(&self) -> Option<u32> {
        self.root_pair
    }

    /// Enclosing world-space AABB of the root, or `None` when empty.
    #[inline]
    #[must_use]
    pub fn root_aabb(&self) -> Option<Aabb> {
        self.root_aabb
    }

    /// Returns `true` when the tree contains no leaves.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.root_pair.is_none()
    }

    /// Number of leaves currently indexed by this tree.
    #[inline]
    #[must_use]
    pub fn leaf_count(&self) -> usize {
        self.leaf_slots.len()
    }

    /// Fill [`Self::scratch_overlap_pairs`], reusing capacity (x0106).
    pub fn collect_overlap_pairs_into(&mut self, grows: &mut EpochHotGrowCounter) {
        let before = self.scratch_overlap_pairs.capacity();
        self.scratch_overlap_pairs.clear();
        if self.root_pair.is_some() {
            let mut pairs = std::mem::take(&mut self.scratch_overlap_pairs);
            collect_all_overlaps_iter(self, &mut pairs);
            if pairs.capacity() > before {
                grows.record_grow();
            }
            self.scratch_overlap_pairs = pairs;
        }
    }

    /// Borrow the most recently collected broadphase overlap pairs.
    #[must_use]
    pub fn overlap_pairs(&self) -> &[(u32, u32)] {
        &self.scratch_overlap_pairs
    }

    /// Full O(n) rebuild: Morton codes + radix sort + bottom-up pairwise merge into
    /// 64B-aligned [`Bvh2NodePair`] entries. Reuses resident buffer capacity.
    pub fn rebuild_from_sheet(&mut self, sheet: &EpochSheet, bounds: SceneBounds) {
        #[cfg(test)]
        {
            self.test_rebuild_calls = self.test_rebuild_calls.saturating_add(1);
        }
        self.pairs.clear();
        self.sorted_leaves.clear();
        self.leaf_slots.clear();
        self.root_pair = None;
        self.root_aabb = None;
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
        let leaf_len = self.scratch_pairs.len();
        if leaf_len == 0 {
            return;
        }

        if leaf_len == 1 {
            let (code, leaf_index) = self.scratch_pairs[0];
            let li = leaf_index as usize;
            let row = self.scratch_leaf_rows[li];
            let aabb = self.scratch_leaf_aabbs[li];
            self.pairs.push(Bvh2NodePair {
                left: Bvh2Node::leaf(aabb, row),
                right: Bvh2Node::empty(),
            });
            self.sorted_leaves.push((code, row));
            self.leaf_slots.push(0);
            self.root_pair = Some(0);
            self.root_aabb = Some(aabb);
            return;
        }

        self.pairs.reserve(leaf_len - 1);
        self.leaf_slots.resize(leaf_len, 0);
        self.scratch_level.clear();
        self.scratch_level.reserve(leaf_len);
        for i in 0..leaf_len {
            let (code, leaf_index) = self.scratch_pairs[i];
            let li = leaf_index as usize;
            let row = self.scratch_leaf_rows[li];
            let aabb = self.scratch_leaf_aabbs[li];
            self.sorted_leaves.push((code, row));
            self.scratch_level
                .push((Bvh2Node::leaf(aabb, row), Some(i as u32)));
        }

        // Bottom-up pairwise merge into 64B sibling pairs.
        // Invariant: every child pair index referenced by `pairs[p]` is strictly less than `p`.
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
                let (left_node, left_leaf) = self.scratch_level[i];
                let (right_node, right_leaf) = self.scratch_level[i + 1];
                let pair_idx = self.pairs.len() as u32;
                let merged = left_node.aabb().merge(right_node.aabb());
                self.pairs.push(Bvh2NodePair {
                    left: left_node,
                    right: right_node,
                });
                if let Some(slot_idx) = left_leaf {
                    self.leaf_slots[slot_idx as usize] = pair_idx << 1;
                }
                if let Some(slot_idx) = right_leaf {
                    self.leaf_slots[slot_idx as usize] = (pair_idx << 1) | 1;
                }
                self.scratch_level_next
                    .push((Bvh2Node::internal(merged, pair_idx), None));
                i += 2;
            }
            std::mem::swap(&mut self.scratch_level, &mut self.scratch_level_next);
        }

        if let Some((root_node, _)) = self.scratch_level.first() {
            self.root_pair = root_node.child_pair_index();
            self.root_aabb = Some(root_node.aabb());
        }
    }

    /// Update leaf AABBs from `sheet` and re-merge internal bounds in place (topology fixed).
    ///
    /// Returns `false` if leaf count / row readiness no longer match this tree
    /// (caller should [`Self::rebuild_from_sheet`]). **On `false`, the tree is left
    /// unmodified** — all validation runs before any leaf AABB write.
    pub fn refit_from_sheet(&mut self, sheet: &EpochSheet) -> bool {
        let leaf_count = self.leaf_slots.len();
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
            let ok = self.root_pair.is_none();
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
        for &slot in &self.leaf_slots {
            let Some(node) = self.slot_node_checked(slot) else {
                #[cfg(test)]
                {
                    self.test_refit_fail_calls = self.test_refit_fail_calls.saturating_add(1);
                }
                return false;
            };
            let Some(row) = node.leaf_row_id() else {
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

        // Update all leaf AABBs in place.
        for i in 0..self.leaf_slots.len() {
            let slot = self.leaf_slots[i];
            if let Some(node) = self.slot_node_mut_checked(slot) {
                if let Some(row) = node.leaf_row_id() {
                    let idx = row as usize;
                    node.set_aabb(collider_world_aabb(
                        &sheet.world_transforms[idx],
                        &sheet.colliders[idx],
                    ));
                }
            }
        }

        // Ascending pair index order is a valid bottom-up pass because child_pair_index < p.
        for p in 0..self.pairs.len() {
            if let Some(child_p) = self.pairs[p].left.child_pair_index() {
                let ci = child_p as usize;
                debug_assert!(
                    ci < p,
                    "refit requires parent pair index > child pair index"
                );
                let merged = self.pairs[ci].merged_aabb();
                self.pairs[p].left.set_aabb(merged);
            }
            if let Some(child_p) = self.pairs[p].right.child_pair_index() {
                let ci = child_p as usize;
                debug_assert!(
                    ci < p,
                    "refit requires parent pair index > child pair index"
                );
                let merged = self.pairs[ci].merged_aabb();
                self.pairs[p].right.set_aabb(merged);
            }
        }

        if let Some(root_p) = self.root_pair {
            if let Some(pair) = self.pairs.get(root_p as usize) {
                self.root_aabb = Some(pair.merged_aabb());
            }
        }

        #[cfg(test)]
        {
            self.test_refit_ok_calls = self.test_refit_ok_calls.saturating_add(1);
        }
        true
    }

    #[inline]
    fn slot_node(&self, slot: u32) -> &Bvh2Node {
        let pair = &self.pairs[(slot >> 1) as usize];
        if (slot & 1) == 0 {
            &pair.left
        } else {
            &pair.right
        }
    }

    #[inline]
    fn slot_node_checked(&self, slot: u32) -> Option<&Bvh2Node> {
        let pair = self.pairs.get((slot >> 1) as usize)?;
        if (slot & 1) == 0 {
            Some(&pair.left)
        } else {
            Some(&pair.right)
        }
    }

    #[inline]
    fn slot_node_mut_checked(&mut self, slot: u32) -> Option<&mut Bvh2Node> {
        let pair = self.pairs.get_mut((slot >> 1) as usize)?;
        if (slot & 1) == 0 {
            Some(&mut pair.left)
        } else {
            Some(&mut pair.right)
        }
    }
}

/// Collect overlapping leaf pairs into a new `Vec` (tests / one-shot callers).
/// Hot path should use [`FlatLbvh::collect_overlap_pairs_into`] (x0106).
#[must_use]
pub fn collect_overlap_pairs(lbvh: &FlatLbvh) -> Vec<(u32, u32)> {
    let mut pairs = Vec::new();
    if lbvh.root_pair.is_none() {
        return pairs;
    }
    collect_all_overlaps_iter(lbvh, &mut pairs);
    pairs
}

/// Iterative overlap collection across all sibling pairs (no recursion).
fn collect_all_overlaps_iter(lbvh: &FlatLbvh, out: &mut Vec<(u32, u32)>) {
    let mut fixed_stack = [(0u32, 0u32); OVERLAP_FIXED_STACK_CAP];
    let mut overflow_stack: Vec<(u32, u32)> = Vec::new();

    for (p, pair) in lbvh.pairs.iter().enumerate() {
        if pair.left.is_empty() || pair.right.is_empty() {
            continue;
        }
        let left_slot = (p as u32) << 1;
        let right_slot = left_slot | 1;
        let mut sp = 1usize;
        fixed_stack[0] = (left_slot, right_slot);

        while sp > 0 || !overflow_stack.is_empty() {
            let (sa, sb) = if let Some(top) = overflow_stack.pop() {
                top
            } else {
                sp -= 1;
                fixed_stack[sp]
            };

            let na = lbvh.slot_node(sa);
            let nb = lbvh.slot_node(sb);
            if na.is_empty() || nb.is_empty() || !na.aabb().overlaps(&nb.aabb()) {
                continue;
            }

            let mut push_pair = |a: u32, b: u32| {
                if sp < OVERLAP_FIXED_STACK_CAP {
                    fixed_stack[sp] = (a, b);
                    sp += 1;
                } else {
                    overflow_stack.push((a, b));
                }
            };

            match (na.leaf_row_id(), nb.leaf_row_id()) {
                (Some(ra), Some(rb)) => {
                    if ra != rb {
                        out.push((ra.min(rb), ra.max(rb)));
                    }
                }
                (Some(_), None) => {
                    if let Some(cb) = nb.child_pair_index() {
                        let base = cb << 1;
                        push_pair(sa, base | 1);
                        push_pair(sa, base);
                    }
                }
                (None, Some(_)) => {
                    if let Some(ca) = na.child_pair_index() {
                        let base = ca << 1;
                        push_pair(base | 1, sb);
                        push_pair(base, sb);
                    }
                }
                (None, None) => {
                    if let (Some(ca), Some(cb)) = (na.child_pair_index(), nb.child_pair_index()) {
                        let ba = ca << 1;
                        let bb = cb << 1;
                        push_pair(ba | 1, bb | 1);
                        push_pair(ba | 1, bb);
                        push_pair(ba, bb | 1);
                        push_pair(ba, bb);
                    }
                }
            }
        }
    }
}
