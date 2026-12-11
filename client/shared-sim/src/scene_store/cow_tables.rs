//! Sharded Copy-on-Write (COW) tables for [`super::SceneStore`] (S17).
//!
//! Guarantees:
//! - Structural sharing on `Clone` via lazily allocated fixed-bucket `Arc<HashMap<...>>`
//!   shards and per-record `Arc<T>` payloads (no external crates).
//! - Empty tables allocate zero shard maps on `Default::default()`.
//! - Single-entity / single-component mutation copies at most 1/64th of the
//!   key table and only the touched record (`O(N / 64)` map clone + `O(1)` record clone).
//! - Unmodified tables (e.g. `dense_slots`, `CowChildrenIndex` during property edits)
//!   cost at most a single `Arc::clone`.
//! - Rejects [`crate::ids::SLOT_ABSENT`] (`u32::MAX`) on node insert, matching
//!   [`super::SparseSet`].
//!
//! Non-guarantees:
//! - Lock-free concurrent mutation (writers serialize via [`super::SceneStoreSnapshot`]).

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::Arc;

use super::{ComponentId, EntityId};
use crate::ids::SLOT_ABSENT;

/// Number of independent COW shards per table (power of two).
pub(crate) const COW_BUCKETS: usize = 64;

#[inline]
const fn entity_bucket(id: EntityId) -> usize {
    ((id.wrapping_mul(0x9E37_79B1)) >> 26) as usize
}

#[inline]
const fn component_bucket(id: ComponentId) -> usize {
    ((id.wrapping_mul(0x9E37_79B9_7F4A_7C15)) >> 58) as usize
}

#[inline]
const fn parent_bucket(parent: Option<EntityId>) -> usize {
    match parent {
        None => 0,
        Some(id) => entity_bucket(id),
    }
}

/// One COW shard of `EntityId -> (dense_index, Arc<T>)`.
type NodeShard<T> = Arc<HashMap<EntityId, (usize, Arc<T>)>>;

/// Sharded COW node table: `EntityId -> (dense_index, Arc<T>)` + packed `dense_slots`.
#[derive(Clone)]
pub(crate) struct CowNodeTable<T> {
    buckets: [Option<NodeShard<T>>; COW_BUCKETS],
    dense_slots: Arc<Vec<EntityId>>,
}

impl<T> Default for CowNodeTable<T> {
    fn default() -> Self {
        Self {
            buckets: std::array::from_fn(|_| None),
            dense_slots: Arc::new(Vec::new()),
        }
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for CowNodeTable<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CowNodeTable")
            .field("len", &self.dense_slots.len())
            .finish()
    }
}

impl<T> CowNodeTable<T> {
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
        if entity_id == SLOT_ABSENT {
            return false;
        }
        self.buckets[entity_bucket(entity_id)]
            .as_ref()
            .is_some_and(|b| b.contains_key(&entity_id))
    }

    #[inline]
    pub fn get(&self, entity_id: EntityId) -> Option<&T> {
        if entity_id == SLOT_ABSENT {
            return None;
        }
        self.buckets[entity_bucket(entity_id)]
            .as_ref()?
            .get(&entity_id)
            .map(|(_, v)| v.as_ref())
    }

    #[inline]
    pub fn dense_slots(&self) -> &[EntityId] {
        self.dense_slots.as_slice()
    }

    #[cfg(test)]
    pub fn shared_bucket_count(&self, other: &Self) -> usize {
        self.buckets
            .iter()
            .zip(other.buckets.iter())
            .filter(|(a, b)| match (a, b) {
                (None, None) => true,
                (Some(x), Some(y)) => Arc::ptr_eq(x, y),
                _ => false,
            })
            .count()
    }
}

impl<T: Clone> CowNodeTable<T> {
    #[inline]
    pub fn get_mut(&mut self, entity_id: EntityId) -> Option<&mut T> {
        if entity_id == SLOT_ABSENT {
            return None;
        }
        let b = entity_bucket(entity_id);
        if !self.buckets[b]
            .as_ref()
            .is_some_and(|m| m.contains_key(&entity_id))
        {
            return None;
        }
        let shard = self.buckets[b].as_mut()?;
        let map = Arc::make_mut(shard);
        map.get_mut(&entity_id).map(|(_, v)| Arc::make_mut(v))
    }

    pub fn insert(&mut self, entity_id: EntityId, value: T) -> Option<Arc<T>> {
        if entity_id == SLOT_ABSENT {
            return None;
        }
        let b = entity_bucket(entity_id);
        let shard = self.buckets[b].get_or_insert_with(|| Arc::new(HashMap::new()));
        let map = Arc::make_mut(shard);
        if let Some((_, existing)) = map.get_mut(&entity_id) {
            return Some(std::mem::replace(existing, Arc::new(value)));
        }
        let slots = Arc::make_mut(&mut self.dense_slots);
        let dense = slots.len();
        slots.push(entity_id);
        map.insert(entity_id, (dense, Arc::new(value)));
        None
    }

    pub fn remove(&mut self, entity_id: EntityId) -> Option<Arc<T>> {
        if entity_id == SLOT_ABSENT {
            return None;
        }
        let b = entity_bucket(entity_id);
        if !self.buckets[b]
            .as_ref()
            .is_some_and(|m| m.contains_key(&entity_id))
        {
            return None;
        }
        let shard = self.buckets[b].as_mut()?;
        let (di, removed) = Arc::make_mut(shard).remove(&entity_id)?;
        if shard.is_empty() {
            self.buckets[b] = None;
        }
        let slots = Arc::make_mut(&mut self.dense_slots);
        let last = slots.len() - 1;
        if di != last {
            let moved_id = slots[last];
            slots.swap(di, last);
            let mb = entity_bucket(moved_id);
            if let Some(mshard) = self.buckets[mb].as_mut() {
                if let Some((moved_di, _)) = Arc::make_mut(mshard).get_mut(&moved_id) {
                    *moved_di = di;
                }
            }
        }
        slots.pop();
        Some(removed)
    }
}

/// One COW shard of `ComponentId -> Arc<T>`.
type ComponentShard<T> = Arc<HashMap<ComponentId, Arc<T>>>;

/// Sharded COW component table: `ComponentId -> Arc<T>`.
#[derive(Clone)]
pub(crate) struct CowComponentTable<T> {
    buckets: [Option<ComponentShard<T>>; COW_BUCKETS],
    len: usize,
}

impl<T> Default for CowComponentTable<T> {
    fn default() -> Self {
        Self {
            buckets: std::array::from_fn(|_| None),
            len: 0,
        }
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for CowComponentTable<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CowComponentTable")
            .field("len", &self.len)
            .finish()
    }
}

impl<T> CowComponentTable<T> {
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn contains_key(&self, id: &ComponentId) -> bool {
        self.buckets[component_bucket(*id)]
            .as_ref()
            .is_some_and(|b| b.contains_key(id))
    }

    #[inline]
    pub fn get(&self, id: &ComponentId) -> Option<&T> {
        self.buckets[component_bucket(*id)]
            .as_ref()?
            .get(id)
            .map(Arc::as_ref)
    }

    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.buckets
            .iter()
            .flatten()
            .flat_map(|b| b.values().map(Arc::as_ref))
    }

    #[cfg(test)]
    pub fn shared_bucket_count(&self, other: &Self) -> usize {
        self.buckets
            .iter()
            .zip(other.buckets.iter())
            .filter(|(a, b)| match (a, b) {
                (None, None) => true,
                (Some(x), Some(y)) => Arc::ptr_eq(x, y),
                _ => false,
            })
            .count()
    }
}

impl<T: Clone> CowComponentTable<T> {
    #[inline]
    pub fn get_mut(&mut self, id: &ComponentId) -> Option<&mut T> {
        let b = component_bucket(*id);
        if !self.buckets[b].as_ref().is_some_and(|m| m.contains_key(id)) {
            return None;
        }
        let shard = self.buckets[b].as_mut()?;
        let map = Arc::make_mut(shard);
        map.get_mut(id).map(Arc::make_mut)
    }

    pub fn insert(&mut self, id: ComponentId, value: T) -> Option<Arc<T>> {
        let b = component_bucket(id);
        let shard = self.buckets[b].get_or_insert_with(|| Arc::new(HashMap::new()));
        let map = Arc::make_mut(shard);
        let prev = map.insert(id, Arc::new(value));
        if prev.is_none() {
            self.len += 1;
        }
        prev
    }

    pub fn remove(&mut self, id: &ComponentId) -> Option<Arc<T>> {
        let b = component_bucket(*id);
        if !self.buckets[b].as_ref().is_some_and(|m| m.contains_key(id)) {
            return None;
        }
        let shard = self.buckets[b].as_mut()?;
        let prev = Arc::make_mut(shard).remove(id);
        if prev.is_some() {
            self.len -= 1;
        }
        if shard.is_empty() {
            self.buckets[b] = None;
        }
        prev
    }

    /// Retain entries matching pure `predicate`, only cloning shards that actually drop entries.
    pub fn retain(&mut self, predicate: impl Fn(&ComponentId, &T) -> bool) {
        for slot in &mut self.buckets {
            let Some(bucket) = slot.as_mut() else {
                continue;
            };
            if bucket.is_empty() {
                continue;
            }
            let any_drop = bucket.iter().any(|(k, v)| !predicate(k, v.as_ref()));
            if !any_drop {
                continue;
            }
            let before = bucket.len();
            Arc::make_mut(bucket).retain(|k, v| predicate(k, v.as_ref()));
            self.len -= before - bucket.len();
            if bucket.is_empty() {
                *slot = None;
            }
        }
    }
}

/// One COW shard of `Option<EntityId> -> Arc<Vec<EntityId>>`.
type ChildrenShard = Arc<HashMap<Option<EntityId>, Arc<Vec<EntityId>>>>;

/// Sharded COW `parent -> sorted direct children` index.
#[derive(Clone)]
pub(crate) struct CowChildrenIndex {
    buckets: [Option<ChildrenShard>; COW_BUCKETS],
}

impl Default for CowChildrenIndex {
    fn default() -> Self {
        Self {
            buckets: std::array::from_fn(|_| None),
        }
    }
}

impl std::fmt::Debug for CowChildrenIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CowChildrenIndex").finish()
    }
}

impl CowChildrenIndex {
    #[inline]
    pub fn children_of(&self, parent: Option<EntityId>) -> &[EntityId] {
        self.buckets[parent_bucket(parent)]
            .as_ref()
            .and_then(|b| b.get(&parent))
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    pub fn insert_child(&mut self, parent: Option<EntityId>, child: EntityId) {
        let b = parent_bucket(parent);
        if let Some(existing) = self.buckets[b].as_ref().and_then(|m| m.get(&parent)) {
            if existing.binary_search(&child).is_ok() {
                return;
            }
        }
        let shard = self.buckets[b].get_or_insert_with(|| Arc::new(HashMap::new()));
        let map = Arc::make_mut(shard);
        let kids_arc = map.entry(parent).or_insert_with(|| Arc::new(Vec::new()));
        let kids = Arc::make_mut(kids_arc);
        if let Err(pos) = kids.binary_search(&child) {
            kids.insert(pos, child);
        }
    }

    pub fn remove_child(&mut self, parent: Option<EntityId>, child: EntityId) {
        let b = parent_bucket(parent);
        let Some(existing) = self.buckets[b].as_ref().and_then(|m| m.get(&parent)) else {
            return;
        };
        let Ok(pos) = existing.binary_search(&child) else {
            return;
        };
        let is_last_child = existing.len() == 1;
        let Some(shard) = self.buckets[b].as_mut() else {
            return;
        };
        let map = Arc::make_mut(shard);
        if is_last_child {
            map.remove(&parent);
        } else {
            let mut became_empty = false;
            if let Some(kids_arc) = map.get_mut(&parent) {
                let kids = Arc::make_mut(kids_arc);
                if pos < kids.len() && kids[pos] == child {
                    kids.remove(pos);
                } else if let Ok(p) = kids.binary_search(&child) {
                    kids.remove(p);
                }
                became_empty = kids.is_empty();
            }
            if became_empty {
                map.remove(&parent);
            }
        }
        if shard.is_empty() {
            self.buckets[b] = None;
        }
    }

    pub fn take_children(&mut self, parent: Option<EntityId>) -> Vec<EntityId> {
        let b = parent_bucket(parent);
        if !self.buckets[b]
            .as_ref()
            .is_some_and(|m| m.contains_key(&parent))
        {
            return Vec::new();
        }
        let Some(shard) = self.buckets[b].as_mut() else {
            return Vec::new();
        };
        let removed = Arc::make_mut(shard).remove(&parent);
        if shard.is_empty() {
            self.buckets[b] = None;
        }
        removed.map(Arc::unwrap_or_clone).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cow_node_table_swap_remove_updates_cross_shard_dense_index() {
        let mut table = CowNodeTable::default();
        for id in 1..=200u32 {
            assert!(table.insert(id, id * 10).is_none());
        }
        assert_eq!(table.len(), 200);

        let removed = table.remove(1).expect("remove id=1");
        assert_eq!(*removed, 10);
        assert_eq!(table.len(), 199);
        assert!(!table.contains(1));
        assert_eq!(table.get(200), Some(&2000));
        assert_eq!(table.dense_slots()[0], 200);

        let removed_200 = table.remove(200).expect("remove swapped id=200");
        assert_eq!(*removed_200, 2000);
        assert_eq!(table.len(), 198);
        assert!(!table.contains(200));
    }

    #[test]
    fn cow_tables_share_untouched_shards_across_clone_and_mutate() {
        let mut nodes = CowNodeTable::default();
        let mut comps = CowComponentTable::default();
        for id in 1..=256u32 {
            nodes.insert(id, id);
            comps.insert(u64::from(id), id);
        }

        let nodes_clone = nodes.clone();
        let comps_clone = comps.clone();

        *nodes.get_mut(42).expect("node 42") = 999;
        *comps.get_mut(&42).expect("comp 42") = 888;

        assert_eq!(nodes_clone.get(42), Some(&42));
        assert_eq!(nodes.get(42), Some(&999));
        assert_eq!(comps_clone.get(&42), Some(&42));
        assert_eq!(comps.get(&42), Some(&888));

        assert_eq!(nodes.shared_bucket_count(&nodes_clone), COW_BUCKETS - 1);
        assert_eq!(comps.shared_bucket_count(&comps_clone), COW_BUCKETS - 1);
    }
}
