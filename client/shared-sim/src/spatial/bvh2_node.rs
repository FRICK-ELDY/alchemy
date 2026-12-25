//! 64B cache-line-aligned BVH2 sibling-pair node layout (`Bvh2Node` 32B × 2 = 64B).
//!
//! Guarantees:
//! - `size_of::<Bvh2Node>() == 32`, `size_of::<Bvh2NodePair>() == 64`,
//!   `align_of::<Bvh2NodePair>() == 64` (enforced by compile-time `const` asserts).
//! - Every sibling pair occupies a single 64B cache line without straddling boundaries.
//! - `#![forbid(unsafe_code)]`, zero external dependencies, Wasm-compatible.

use super::aabb::Aabb;

const TAG_INTERNAL: u32 = 0;
const TAG_LEAF: u32 = 1;
const TAG_EMPTY: u32 = u32::MAX;

/// Single 32-byte BVH2 child slot stored inside a 64-byte [`Bvh2NodePair`].
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bvh2Node {
    /// World-space AABB minimum corner.
    pub aabb_min: [f32; 3],
    /// Internal node: child [`Bvh2NodePair`] index in [`super::FlatLbvh::pairs`].
    /// Leaf node: `EpochSheet` `row_id`.
    pub child_or_row: u32,
    /// World-space AABB maximum corner.
    pub aabb_max: [f32; 3],
    /// Node kind tag (`0` = internal, `1` = leaf, `u32::MAX` = empty slot).
    pub tag: u32,
}

impl Default for Bvh2Node {
    #[inline]
    fn default() -> Self {
        Self::empty()
    }
}

impl Bvh2Node {
    /// Empty sentinel slot (used for the unused right sibling of a 1-leaf root).
    #[inline]
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            aabb_min: [0.0; 3],
            child_or_row: u32::MAX,
            aabb_max: [0.0; 3],
            tag: TAG_EMPTY,
        }
    }

    /// Construct a leaf node referencing `row_id`.
    #[inline]
    #[must_use]
    pub const fn leaf(aabb: Aabb, row_id: u32) -> Self {
        Self {
            aabb_min: aabb.min,
            child_or_row: row_id,
            aabb_max: aabb.max,
            tag: TAG_LEAF,
        }
    }

    /// Construct an internal node referencing `child_pair_idx` in [`super::FlatLbvh::pairs`].
    #[inline]
    #[must_use]
    pub const fn internal(aabb: Aabb, child_pair_idx: u32) -> Self {
        Self {
            aabb_min: aabb.min,
            child_or_row: child_pair_idx,
            aabb_max: aabb.max,
            tag: TAG_INTERNAL,
        }
    }

    /// Returns `true` when this slot holds no node.
    #[inline]
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.tag == TAG_EMPTY
    }

    /// Returns `true` when this slot is an internal node pointing to a child pair.
    #[inline]
    #[must_use]
    pub const fn is_internal(&self) -> bool {
        self.tag == TAG_INTERNAL
    }

    /// Returns `Some(row_id)` if this slot is a leaf, or `None` otherwise.
    #[inline]
    #[must_use]
    pub const fn leaf_row_id(&self) -> Option<u32> {
        if self.tag == TAG_LEAF {
            Some(self.child_or_row)
        } else {
            None
        }
    }

    /// Returns `Some(pair_idx)` if this slot is an internal node, or `None` otherwise.
    #[inline]
    #[must_use]
    pub const fn child_pair_index(&self) -> Option<u32> {
        if self.tag == TAG_INTERNAL {
            Some(self.child_or_row)
        } else {
            None
        }
    }

    /// Extract the node's world-space [`Aabb`].
    #[inline]
    #[must_use]
    pub const fn aabb(&self) -> Aabb {
        Aabb {
            min: self.aabb_min,
            max: self.aabb_max,
        }
    }

    /// Overwrite the node's world-space [`Aabb`] in place.
    #[inline]
    pub fn set_aabb(&mut self, aabb: Aabb) {
        self.aabb_min = aabb.min;
        self.aabb_max = aabb.max;
    }
}

/// Cache-line-aligned sibling pair (`32B × 2 = 64B`, `align(64)`).
///
/// Storing both children of an internal node in one 64B-aligned struct prevents
/// cache-line straddling and lets ray traversal test both siblings from a single fetch.
#[repr(C, align(64))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bvh2NodePair {
    pub left: Bvh2Node,
    pub right: Bvh2Node,
}

impl Bvh2NodePair {
    /// Merged world-space AABB covering all populated children in this pair.
    #[inline]
    #[must_use]
    pub fn merged_aabb(&self) -> Aabb {
        if self.right.is_empty() {
            self.left.aabb()
        } else if self.left.is_empty() {
            self.right.aabb()
        } else {
            self.left.aabb().merge(self.right.aabb())
        }
    }
}

// Compile-time layout guarantees for cache-line alignment.
const _: () = {
    assert!(std::mem::size_of::<Bvh2Node>() == 32);
    assert!(std::mem::size_of::<Bvh2NodePair>() == 64);
    assert!(std::mem::align_of::<Bvh2NodePair>() == 64);
};
