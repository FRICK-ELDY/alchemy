//! Lockstep `entity_rows ↔ WireToLocal` registration and fail-closed lookup helpers (s-1123).
//!
//! Guarantees:
//! - Every wire entity bound into [`PhysicsWorld`] passes reserved-ID (`SLOT_ABSENT` /
//!   `TRASH_ENTITY_ID`) and total-capacity checks before allocating or mutating tables.
//! - [`PhysicsWorld::resolve_wire_to_local`] verifies forward/reverse consistency and Sheet/Arena
//!   row bounds fail-closed so unmapped, over-cap, or corrupt IDs never resize the Arena.
//!
//! Non-guarantees: cross-host `WireSlotId` persistence or mid-session freelist compaction.

use super::*;

impl PhysicsWorld {
    #[cfg(test)]
    pub fn wire_to_local(&self) -> &alchemy_shared_sim::WireToLocal {
        &self.wire_to_local
    }

    /// Pre-flight check that `entity_id` is neither reserved nor already bound and that
    /// `wire_to_local` has room for at least one more entry (fail-closed · s-1123).
    pub(in crate::sim) fn can_bind_wire_entity(&self, entity_id: u32) -> Result<(), &'static str> {
        if entity_id == alchemy_shared_sim::SLOT_ABSENT
            || entity_id == alchemy_shared_sim::TRASH_ENTITY_ID
        {
            return Err("reserved entity id");
        }
        let wire = alchemy_shared_sim::wire_from_entity_id(entity_id);
        if self.wire_to_local.wire_to_local(wire).is_some() {
            return Err("entity id already bound in wire_to_local");
        }
        if self.wire_to_local.len() >= self.wire_to_local.max_entries() {
            return Err("wire_to_local capacity exceeded");
        }
        Ok(())
    }

    /// Register `entity_id ↔ handle` in lockstep across `wire_to_local` and `entity_rows`.
    pub(in crate::sim) fn register_entity_row(
        &mut self,
        entity_id: u32,
        handle: NodeHandle,
    ) -> Result<(), alchemy_shared_sim::IdMapError> {
        let wire = alchemy_shared_sim::wire_from_entity_id(entity_id);
        self.wire_to_local.bind(wire, handle.row_id)?;
        self.entity_rows.insert(entity_id, handle);
        Ok(())
    }

    /// Remove `entity_id` in lockstep from `entity_rows` and `wire_to_local`.
    pub(in crate::sim) fn unregister_entity_row(&mut self, entity_id: u32) -> Option<NodeHandle> {
        let handle = self.entity_rows.remove(&entity_id)?;
        let _ = self
            .wire_to_local
            .unbind(alchemy_shared_sim::wire_from_entity_id(entity_id));
        Some(handle)
    }

    /// Resolve a wire `entity_id` to a dense Arena/Sheet local row via `wire_to_local`.
    ///
    /// Fail-closed: rejects reserved IDs, unmapped IDs, forward/reverse inconsistencies,
    /// and out-of-range row indices so malformed or over-cap IDs never resize the Arena.
    #[inline]
    pub(in crate::sim) fn resolve_wire_to_local(
        &self,
        entity_id: u32,
    ) -> Option<alchemy_shared_sim::LocalSlotId> {
        let wire = alchemy_shared_sim::wire_from_entity_id(entity_id);
        let local = self.wire_to_local.wire_to_local(wire)?;
        if self.wire_to_local.wire_of(local) != Some(wire) {
            return None;
        }
        if (local as usize) >= self.world.curr.len() {
            return None;
        }
        Some(local)
    }

    #[cfg(test)]
    pub fn rebuild_wire_to_local_with_cap_for_test(
        &mut self,
        max_entries: usize,
    ) -> Result<(), alchemy_shared_sim::IdMapError> {
        let mut table = alchemy_shared_sim::WireToLocal::with_max_entries(max_entries);
        let mut pairs: Vec<(u32, u32)> = self
            .entity_rows
            .iter()
            .map(|(&eid, &h)| (eid, h.row_id))
            .collect();
        pairs.sort_unstable_by_key(|&(eid, _)| eid);
        for (eid, row_id) in pairs {
            table.bind(alchemy_shared_sim::wire_from_entity_id(eid), row_id)?;
        }
        self.wire_to_local = table;
        Ok(())
    }
}
