//! SoftLease, physical Grab lease synchronization, and Trash GC clock (x00e2 / x00e3 / S14).
//!
//! Guarantees: structural edits check SoftLease and Grab leases before mutation; Trash GC
//! evicts by FIFO count/TTL and prunes undo history for hard-removed entities.
//! Non-guarantees: physical XPBD grab authority (`holder_slot` is owned by `sim`).

use alchemy_shared_sim::{is_trash_entity_id, SoftLease, SoftLeaseConflict, SOFT_LEASE_TTL_TICKS};

use super::LiveEditLedger;

impl LiveEditLedger {
    /// Advance SoftLease + Trash GC clock (call once per host physics tick).
    ///
    /// Returns entity IDs hard-removed by Trash GC so physics can evict their Trash backups (S13).
    pub fn advance_lease_tick(&mut self) -> Vec<u32> {
        self.lease_tick = self.lease_tick.saturating_add(1);
        self.soft_leases.purge_expired(self.lease_tick);
        self.grab_leases.retain(|&eid, &mut aid| {
            self.soft_leases
                .get(eid)
                .is_some_and(|l| l.holder_actor_id == aid)
        });
        self.gc_trash()
    }

    /// Hard-remove TrashStore GC candidates (`remove_node_sparse`).
    ///
    /// [`Self::pending_despawns`] is **kept** until Save folds them. Undo of a
    /// GC'd child is No-op (`Ok(None)`).
    fn gc_trash(&mut self) -> Vec<u32> {
        let doomed = self.trash.gc(self.lease_tick);
        for &entity_id in &doomed {
            let _ = self.store.remove_node_sparse(entity_id);
            self.session_created_nodes.remove(&entity_id);
            self.soft_leases.clear(entity_id);
            self.grab_leases.remove(&entity_id);
            self.logic_authors.remove(&entity_id);
        }
        doomed
    }

    /// Test helper: force Trash GC with custom TTL/cap (does not advance tick).
    #[cfg(test)]
    pub(super) fn gc_trash_with_limits(&mut self, ttl_ticks: u64, max_entries: usize) {
        for entity_id in self
            .trash
            .gc_with_limits(self.lease_tick, ttl_ticks, max_entries)
        {
            let _ = self.store.remove_node_sparse(entity_id);
            self.soft_leases.clear(entity_id);
            self.grab_leases.remove(&entity_id);
            self.logic_authors.remove(&entity_id);
        }
    }

    /// SoftLease conflict check (no TTL refresh) covering `entity_id` and its ancestor chain (x00e2 / S14).
    ///
    /// Checking ancestors guarantees that when peer A holds a physical Grab (or SoftLease) on
    /// parent `P`, any EditProposal from peer B targeting descendant `D` is rejected with `SOFT_LEASE`.
    pub fn soft_lease_allows(
        &self,
        entity_id: u32,
        actor_id: u64,
    ) -> Result<(), SoftLeaseConflict> {
        let mut cur = entity_id;
        for _ in 0..=alchemy_shared_sim::MAX_PARENT_HOPS {
            self.soft_leases.allows(cur, actor_id, self.lease_tick)?;
            match self.store.parent(cur) {
                Some(p) if p != 0 && p != cur && !is_trash_entity_id(p) => cur = p,
                _ => break,
            }
        }
        Ok(())
    }

    /// Check `root_entity_id`, all of its ancestors, and all of its descendants for an active
    /// SoftLease held by another actor (`!= actor_id`). Returns the conflicting `holder_actor_id` (S14).
    ///
    /// Zero-allocation `O(depth + active_leases * depth)` scan: walks upward from `root_entity_id`
    /// and upward from each active peer lease to test ancestry without copying the scene tree.
    pub fn soft_lease_conflict_in_subtree(
        &self,
        root_entity_id: u32,
        actor_id: u64,
    ) -> Option<u64> {
        if self.soft_leases.is_empty() {
            return None;
        }
        // 1) Self + ancestor chain.
        let mut cur = root_entity_id;
        for _ in 0..=alchemy_shared_sim::MAX_PARENT_HOPS {
            if let Some(lease) = self.soft_leases.get(cur) {
                if lease.blocks(actor_id, self.lease_tick) {
                    return Some(lease.holder_actor_id);
                }
            }
            match self.store.parent(cur) {
                Some(p) if p != 0 && p != cur && !is_trash_entity_id(p) => cur = p,
                _ => break,
            }
        }
        // 2) Active peer leases whose ancestor chain reaches `root_entity_id` (descendants).
        for (leased_id, lease) in self.soft_leases.iter() {
            if leased_id == root_entity_id || !lease.blocks(actor_id, self.lease_tick) {
                continue;
            }
            let mut walk = leased_id;
            for _ in 0..alchemy_shared_sim::MAX_PARENT_HOPS {
                match self.store.parent(walk) {
                    Some(p) if p == root_entity_id => return Some(lease.holder_actor_id),
                    Some(p) if p != 0 && p != walk && !is_trash_entity_id(p) => walk = p,
                    _ => break,
                }
            }
        }
        None
    }

    /// True if `entity_id` currently has an active SoftLease held directly by `actor_id` (S14).
    pub fn has_active_own_soft_lease(&self, entity_id: u32, actor_id: u64) -> bool {
        self.soft_leases
            .get(entity_id)
            .is_some_and(|l| l.is_active(self.lease_tick) && l.holder_actor_id == actor_id)
    }

    /// Release a SoftLease on `entity_id` if currently held by `actor_id` (failed pre-lock rollback · S14).
    pub fn release_own_soft_lease(&mut self, entity_id: u32, actor_id: u64) {
        if self
            .soft_leases
            .get(entity_id)
            .is_some_and(|l| l.holder_actor_id == actor_id)
        {
            self.soft_leases.clear(entity_id);
        }
    }

    /// True when `actor_id` is allowed to begin/keep a physical Grab on `entity_id` (S14).
    ///
    /// Enforces subtree mutual exclusion: rejects if any ancestor or descendant (including self)
    /// currently has an active SoftLease held by another actor.
    pub fn grab_lease_allows(&self, entity_id: u32, actor_id: u64) -> bool {
        if entity_id == 0 || actor_id == 0 {
            return false;
        }
        self.soft_lease_conflict_in_subtree(entity_id, actor_id)
            .is_none()
    }

    /// Acquire or refresh a physical-Grab SoftLease on `entity_id` for `actor_id` (S14).
    pub fn refresh_grab_lease(
        &mut self,
        entity_id: u32,
        actor_id: u64,
    ) -> Result<(), SoftLeaseConflict> {
        if !self.grab_lease_allows(entity_id, actor_id) {
            return Err(SoftLeaseConflict);
        }
        self.soft_leases
            .try_acquire(entity_id, actor_id, self.lease_tick, SOFT_LEASE_TTL_TICKS)?;
        self.grab_leases.insert(entity_id, actor_id);
        Ok(())
    }

    /// Fast `O(1)` TTL renewal for an already-held Grab SoftLease on steady physics ticks (S14).
    ///
    /// Returns `true` if the lease is still owned by `actor_id` and was renewed.
    pub fn renew_held_grab_lease(&mut self, entity_id: u32, actor_id: u64) -> bool {
        if self.grab_leases.get(&entity_id).copied() != Some(actor_id) {
            return false;
        }
        self.soft_leases
            .try_acquire(entity_id, actor_id, self.lease_tick, SOFT_LEASE_TTL_TICKS)
            .is_ok()
    }

    /// Release a physical-Grab SoftLease on `entity_id` if currently held by `actor_id` (S14).
    pub fn release_grab_lease(&mut self, entity_id: u32, actor_id: u64) {
        if self.grab_leases.get(&entity_id).copied() == Some(actor_id) {
            self.grab_leases.remove(&entity_id);
            if self
                .soft_leases
                .get(entity_id)
                .is_some_and(|l| l.holder_actor_id == actor_id)
            {
                self.soft_leases.clear(entity_id);
            }
        }
    }

    /// SoftLease acquire/refresh after a **successful** sparse apply.
    ///
    /// Failed decode / CYCLE / etc. must not call this (avoids TTL extension
    /// without a scene change). Barrier / APPLY rollback intentionally leaves
    /// the lease so the same actor can retry.
    pub fn try_acquire_soft_lease(
        &mut self,
        entity_id: u32,
        actor_id: u64,
    ) -> Result<(), SoftLeaseConflict> {
        self.soft_lease_allows(entity_id, actor_id)?;
        self.soft_leases
            .try_acquire(entity_id, actor_id, self.lease_tick, SOFT_LEASE_TTL_TICKS)
    }

    /// Active SoftLease effective for `entity_id` (self first, then nearest leased ancestor; x00f3 / S14).
    #[inline]
    pub fn soft_lease_of(&self, entity_id: u32) -> Option<SoftLease> {
        let mut cur = entity_id;
        for _ in 0..=alchemy_shared_sim::MAX_PARENT_HOPS {
            if let Some(lease) = self
                .soft_leases
                .get(cur)
                .filter(|l| l.is_active(self.lease_tick))
            {
                return Some(lease);
            }
            match self.store.parent(cur) {
                Some(p) if p != 0 && p != cur && !is_trash_entity_id(p) => cur = p,
                _ => break,
            }
        }
        None
    }

    /// Test helper: drop SoftLease without despawn (same-tick race with accept Commit).
    #[cfg(test)]
    pub(crate) fn clear_soft_lease_for_test(&mut self, entity_id: u32) {
        self.soft_leases.clear(entity_id);
    }
}
