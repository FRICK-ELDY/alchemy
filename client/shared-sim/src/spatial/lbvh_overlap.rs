//! Iterative broadphase overlap collection over 64B-aligned [`Bvh2NodePair`] sibling pairs.
//!
//! Guarantees:
//! - Recursion-free traversal backed by a fixed stack (`OVERLAP_FIXED_STACK_CAP = 128`) plus a
//!   caller-owned reusable overflow buffer (zero-alloc steady path).
//! - Each overlapping leaf pair is emitted once as `(min(ra, rb), max(ra, rb))`.

use super::lbvh::FlatLbvh;

/// Fixed stack capacity for iterative cross-subtree overlap traversal.
///
/// Bottom-up pairwise merge produces a balanced binary tree of depth `<= 32` even for
/// `2^32` leaves; cross-traversal pushes at most 4 children per pop (`<= 3 * depth + 1`),
/// so 128 entries cover all realistic trees without heap allocation.
const OVERLAP_FIXED_STACK_CAP: usize = 128;

/// Collect overlapping leaf pairs into a new `Vec` (tests / one-shot callers).
/// Hot path should use [`FlatLbvh::collect_overlap_pairs_into`] (x0106).
#[must_use]
pub fn collect_overlap_pairs(lbvh: &FlatLbvh) -> Vec<(u32, u32)> {
    let mut pairs = Vec::new();
    if lbvh.root_pair.is_none() {
        return pairs;
    }
    let mut overflow = Vec::new();
    collect_all_overlaps_with_overflow(lbvh, &mut overflow, &mut pairs);
    pairs
}

/// Iterative overlap collection across all sibling pairs (no recursion).
pub(super) fn collect_all_overlaps_with_overflow(
    lbvh: &FlatLbvh,
    overflow_stack: &mut Vec<(u32, u32)>,
    out: &mut Vec<(u32, u32)>,
) {
    let mut fixed_stack = [(0u32, 0u32); OVERLAP_FIXED_STACK_CAP];
    overflow_stack.clear();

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
