//! Typed SparseSet: entity_id → dense pack (x00dd).
//!
//! Guarantees: memory is **not** sized by the largest entity id; it follows the
//! peak number of live entries (high-water mark, not shrunk on remove/clear).
//! Entity ids are sparse in practice (user roots start at
//! `USER_ROOT_ENTITY_FIRST = 0x1000_0000`); a dense `Vec` indexed by id would commit
//! ~1 GiB for a 4-entity scene (host-server RSS, #504).
//! Non-guarantees: lookup is a hash probe (O(1) average, not a direct array index).

use super::EntityId;
use crate::ids::SLOT_ABSENT;
use std::collections::HashMap;

/// Reserved entity id ([`crate::ids::SLOT_ABSENT`], `u32::MAX`). Rejected on insert.
///
/// Kept as an explicit reject (not a table sentinel) so the `EntityId` contract with
/// [`crate::ids`] and the wire stays unchanged. Do not remove as "unnecessary".
const ABSENT: u32 = SLOT_ABSENT;

/// Typed sparse set: entity id → dense slot, plus packed values.
///
/// Guarantees: O(1) average insert / remove / contains by [`EntityId`]; dense iteration
/// visits only live entries in insert-stable order except after swap-remove; no table
/// sized by the maximum id.
/// Non-guarantees: parent hierarchy / LWW (see [`crate::scene_store::SceneStore`]);
/// Arena `LocalSlotId` map.
///
/// # Caller contract
///
/// - [`EntityId`] **must not** be [`crate::ids::SLOT_ABSENT`] (`u32::MAX`). Insert of
///   that id is rejected (no-op, returns `None`).
#[derive(Clone)]
pub struct SparseSet<T> {
    /// `entity_id` → dense index. Holds exactly one entry per live element.
    index: HashMap<EntityId, u32>,
    /// Packed live entity ids (same order as [`Self::dense_values`]).
    dense_slots: Vec<EntityId>,
    dense_values: Vec<T>,
}

impl<T> Default for SparseSet<T> {
    fn default() -> Self {
        Self {
            index: HashMap::new(),
            dense_slots: Vec::new(),
            dense_values: Vec::new(),
        }
    }
}

/// Debug prints the dense walk only (`HashMap` order is random per process).
impl<T: std::fmt::Debug> std::fmt::Debug for SparseSet<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SparseSet")
            .field("dense_slots", &self.dense_slots)
            .field("dense_values", &self.dense_values)
            .finish()
    }
}

impl<T> SparseSet<T> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of live (dense) entries.
    #[inline]
    pub fn len(&self) -> usize {
        self.dense_slots.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.dense_slots.is_empty()
    }

    #[inline]
    pub fn contains(&self, entity_id: EntityId) -> bool {
        self.dense_index(entity_id).is_some()
    }

    #[inline]
    pub fn get(&self, entity_id: EntityId) -> Option<&T> {
        self.dense_index(entity_id).map(|di| &self.dense_values[di])
    }

    #[inline]
    pub fn get_mut(&mut self, entity_id: EntityId) -> Option<&mut T> {
        self.dense_index(entity_id)
            .map(|di| &mut self.dense_values[di])
    }

    /// Packed live entity ids (dense walk order).
    #[inline]
    pub fn dense_slots(&self) -> &[EntityId] {
        &self.dense_slots
    }

    /// Packed live values (same order as [`Self::dense_slots`]).
    #[inline]
    pub fn dense_values(&self) -> &[T] {
        &self.dense_values
    }

    /// Dense `(entity_id, &value)` pairs in packed order.
    pub fn iter(&self) -> impl Iterator<Item = (EntityId, &T)> {
        self.dense_slots
            .iter()
            .copied()
            .zip(self.dense_values.iter())
    }

    /// Insert or replace. Returns the previous value if the id was already live.
    ///
    /// Rejects `entity_id == u32::MAX` (absent sentinel): returns `None` without
    /// mutating the set (callers must not use this id).
    ///
    /// `None` is **not** proof of a successful new insert — it also means “no
    /// previous value” on first insert, and the same `None` on ABSENT reject.
    /// Reject vs store: pre-check the id, or verify with [`Self::contains`] after.
    pub fn insert(&mut self, entity_id: EntityId, value: T) -> Option<T> {
        if entity_id == ABSENT {
            return None;
        }
        if let Some(di) = self.dense_index(entity_id) {
            return Some(std::mem::replace(&mut self.dense_values[di], value));
        }
        let dense = self.dense_slots.len() as u32;
        self.index.insert(entity_id, dense);
        self.dense_slots.push(entity_id);
        self.dense_values.push(value);
        None
    }

    /// Remove by entity id (swap-remove on dense). Returns the removed value.
    pub fn remove(&mut self, entity_id: EntityId) -> Option<T> {
        let di = self.dense_index(entity_id)?;
        debug_assert_eq!(
            self.dense_slots.len(),
            self.dense_values.len(),
            "dense_slots / dense_values length invariant"
        );
        let last = self.dense_slots.len() - 1;
        self.index.remove(&entity_id);

        if di != last {
            let moved_id = self.dense_slots[last];
            self.dense_slots.swap(di, last);
            self.dense_values.swap(di, last);
            self.index.insert(moved_id, di as u32);
            debug_assert_eq!(self.dense_slots[di], moved_id);
        }

        self.dense_slots.pop();
        debug_assert_eq!(
            self.dense_values.len(),
            self.dense_slots.len() + 1,
            "dense_values must still hold the removed tail before pop"
        );
        self.dense_values.pop()
    }

    pub fn clear(&mut self) {
        self.index.clear();
        self.dense_slots.clear();
        self.dense_values.clear();
    }

    /// Resolve entity id → dense index with reverse-lookup checks (debug).
    #[inline]
    fn dense_index(&self, entity_id: EntityId) -> Option<usize> {
        // Defensive short-circuit: ABSENT is never stored (insert rejects it), so this is
        // redundant with the map lookup. Kept so lookups on the reserved id stay a cheap
        // no-op even if the insert contract changes.
        if entity_id == ABSENT {
            return None;
        }
        let di = *self.index.get(&entity_id)? as usize;
        debug_assert!(
            di < self.dense_slots.len(),
            "index→dense OOB: entity_id={entity_id} di={di} dense_len={}",
            self.dense_slots.len()
        );
        debug_assert_eq!(
            self.dense_slots[di], entity_id,
            "index↔dense reverse mismatch at di={di}"
        );
        debug_assert_eq!(
            self.dense_values.len(),
            self.dense_slots.len(),
            "dense_slots / dense_values length invariant"
        );
        Some(di)
    }

    /// Number of index entries (test-only invariant: equals [`Self::len`], no ghost keys).
    #[cfg(test)]
    fn index_len(&self) -> usize {
        self.index.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_get_and_dense_walk() {
        let mut set = SparseSet::new();
        assert!(set.is_empty());
        assert!(set.insert(2, "b").is_none());
        assert!(set.insert(0, "a").is_none());
        assert!(set.insert(5, "c").is_none());

        assert_eq!(set.len(), 3);
        assert_eq!(set.get(0), Some(&"a"));
        assert_eq!(set.get(2), Some(&"b"));
        assert_eq!(set.get(5), Some(&"c"));
        assert!(!set.contains(1));
        assert!(!set.contains(3));

        // Holes are not materialized: index holds exactly the live keys.
        assert_eq!(set.index_len(), set.len());

        let collected: Vec<_> = set.iter().map(|(id, v)| (id, *v)).collect();
        assert_eq!(collected, vec![(2, "b"), (0, "a"), (5, "c")]);
        assert_eq!(set.dense_slots(), &[2, 0, 5]);
        assert_eq!(set.dense_values(), &["b", "a", "c"]);
    }

    #[test]
    fn insert_replaces_existing() {
        let mut set = SparseSet::new();
        set.insert(7, 1);
        assert_eq!(set.insert(7, 2), Some(1));
        assert_eq!(set.len(), 1);
        assert_eq!(set.get(7), Some(&2));
        assert_eq!(set.dense_slots(), &[7]);
    }

    #[test]
    fn insert_rejects_absent_sentinel_id() {
        let mut set = SparseSet::new();
        assert!(set.insert(ABSENT, "nope").is_none());
        assert!(set.is_empty());
        assert_eq!(set.index_len(), 0);
        assert!(!set.contains(ABSENT));
        assert!(set.get(ABSENT).is_none());
        assert!(set.remove(ABSENT).is_none());
    }

    #[test]
    fn remove_swap_updates_moved_index_entry() {
        let mut set = SparseSet::new();
        set.insert(1, 'a');
        set.insert(3, 'b');
        set.insert(8, 'c');
        set.insert(4, 'd');
        assert_eq!(set.dense_slots(), &[1, 3, 8, 4]);
        assert_eq!(set.dense_values(), &['a', 'b', 'c', 'd']);
        assert_eq!(set.index_len(), 4);

        // Remove dense index 1 (id=3): last (id=4) swaps into that slot.
        assert_eq!(set.remove(3), Some('b'));
        assert_eq!(set.dense_slots(), &[1, 4, 8]);
        assert_eq!(set.dense_values(), &['a', 'd', 'c']);
        assert!(!set.contains(3));
        assert_eq!(set.index_len(), 3);

        // index[4] must now resolve to dense index 1 (not the old last index).
        assert_eq!(set.get(4), Some(&'d'));
        assert_eq!(set.dense_slots()[1], 4);
        assert_eq!(set.get(1), Some(&'a'));
        assert_eq!(set.get(8), Some(&'c'));
        assert!(!set.contains(2));
        assert!(!set.contains(5));

        assert_eq!(set.remove(1), Some('a'));
        // last (8) swaps into index 0
        assert_eq!(set.dense_slots(), &[8, 4]);
        assert_eq!(set.dense_values(), &['c', 'd']);
        assert_eq!(set.get(8), Some(&'c'));
        assert_eq!(set.get(4), Some(&'d'));

        assert_eq!(set.remove(8), Some('c'));
        assert_eq!(set.dense_slots(), &[4]);
        assert_eq!(set.remove(4), Some('d'));
        assert!(set.is_empty());
        assert!(set.remove(4).is_none());
        assert_eq!(set.index_len(), 0);
    }

    #[test]
    fn dense_walk_skips_removed_and_allows_reinsert() {
        let mut set = SparseSet::new();
        for id in [10u32, 20, 30, 40] {
            set.insert(id, id * 10);
        }
        set.remove(20);
        set.remove(40);

        let walked: Vec<_> = set.iter().map(|(id, v)| (id, *v)).collect();
        assert_eq!(walked.len(), 2);
        assert!(walked.iter().all(|(id, _)| *id == 10 || *id == 30));
        assert!(!set.contains(20));

        set.insert(20, 999);
        assert_eq!(set.get(20), Some(&999));
        assert_eq!(set.len(), 3);
    }

    #[test]
    fn clear_drops_all_keys() {
        let mut set = SparseSet::new();
        set.insert(0, 1);
        set.insert(100, 2);
        set.clear();
        assert!(set.is_empty());
        assert_eq!(set.index_len(), 0);
        assert!(!set.contains(0));
        assert!(!set.contains(100));
        set.insert(100, 3);
        assert_eq!(set.get(100), Some(&3));
    }

    /// Regression (#504): user-root ids start at `0x1000_0000`. A table indexed by raw id
    /// committed ~1 GiB for a 4-entity scene. Memory must track live entries only.
    #[test]
    fn high_entity_ids_do_not_scale_with_max_id() {
        const USER_ROOT_FIRST: u32 = 0x1000_0000;
        let mut set = SparseSet::new();
        for slot in 0..4u32 {
            assert!(set.insert(USER_ROOT_FIRST + slot, slot).is_none());
        }
        assert!(set.insert(u32::MAX - 1, 99).is_none());
        assert_eq!(set.len(), 5);
        assert_eq!(set.index_len(), 5);
        assert_eq!(set.get(USER_ROOT_FIRST + 2), Some(&2));
        assert_eq!(set.get(u32::MAX - 1), Some(&99));
        assert_eq!(set.remove(USER_ROOT_FIRST + 1), Some(1));
        assert_eq!(set.index_len(), 4);
        assert_eq!(set.get(USER_ROOT_FIRST + 3), Some(&3));
    }

    #[test]
    fn get_mut_updates_dense_value() {
        let mut set = SparseSet::new();
        set.insert(42, 0);
        *set.get_mut(42).expect("present") += 5;
        assert_eq!(set.dense_values(), &[5]);
    }
}
