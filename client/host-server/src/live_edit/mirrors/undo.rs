//! Per-operator Undo/Redo stack recording and test sparse peel (x00e1).
//!
//! Guarantees: only live children (or trashed children for despawn undo) enter the stack;
//! session-cancelled entities are pruned from child entries.
//! Non-guarantees: production Undo Intent / tip / EditCommit wiring.

use alchemy_shared_sim::{is_trash_entity_id, SlotTransition, SlotUndoStack};
#[cfg(test)]
use alchemy_shared_sim::{UndoError, TRASH_ENTITY_ID};

#[cfg(test)]
use super::super::HOST_ACTOR_ID;
use super::super::{wire_parent, LiveEditLedger};

impl LiveEditLedger {
    /// Record a barrier-confirmed Reparent for the operator's undo stack (x00e1).
    ///
    /// `from_parent` / `to_parent` are wire parents (`0` = world root).
    /// Recording only — applying inverse still requires Intent / edit lane
    /// (tip + EditCommit + FrameBridge) before production use.
    ///
    /// No-op when `child` is no longer live (e.g. trash / GC raced ahead of
    /// barrier Ok) so missing ids do not re-enter the stack.
    pub fn note_reparent_undo(
        &mut self,
        operator: &[u8],
        child: u32,
        from_parent: u32,
        to_parent: u32,
    ) {
        if !self.store.is_live(child) {
            return;
        }
        if is_trash_entity_id(to_parent) {
            // Despawn undo uses [`Self::note_despawn_undo`].
            return;
        }
        let t = SlotTransition {
            child,
            from: wire_parent(from_parent),
            to: wire_parent(to_parent),
        };
        if let Some(stack) = self.undo_stacks.get_mut(operator) {
            stack.push(t);
        } else {
            let mut stack = SlotUndoStack::default();
            stack.push(t);
            self.undo_stacks.insert(operator.to_vec(), stack);
        }
    }

    /// Record logical delete for undo (MoveNode → [`TRASH_ENTITY_ID`]).
    ///
    /// Call after a successful [`Self::note_despawn`] / [`Self::note_live_despawn`]
    /// while the node is still under trash (before GC). `from_parent` is the wire
    /// parent before trash (`0` = world root).
    ///
    /// **Test / Intent peel only** — HostLoop does not call this yet; drop
    /// `cfg(test)` when Undo Intent wires operator + first-trash `from_parent`.
    #[cfg(test)]
    pub fn note_despawn_undo(&mut self, operator: &[u8], child: u32, from_parent: u32) {
        if !self.store.is_trashed(child) {
            return;
        }
        let t = SlotTransition {
            child,
            from: wire_parent(from_parent),
            to: Some(TRASH_ENTITY_ID),
        };
        if let Some(stack) = self.undo_stacks.get_mut(operator) {
            stack.push(t);
        } else {
            let mut stack = SlotUndoStack::default();
            stack.push(t);
            self.undo_stacks.insert(operator.to_vec(), stack);
        }
    }

    /// Drop undo/redo entries whose **`child`** is `entity_id` (session spawn cancel).
    ///
    /// Does **not** strip entries that only mention the id as `from` / `to`
    /// (parent role). Canonical trash deletes keep stack entries for restore /
    /// GC No-op.
    pub(super) fn prune_undo_for_entity(&mut self, entity_id: u32) {
        self.undo_stacks.retain(|_, stack| {
            stack.discard_child(entity_id);
            stack.undo_len() > 0 || stack.redo_len() > 0
        });
    }

    /// **Test / library peel only** — sparse Move without tip / EditCommit /
    /// FrameBridge. Production must not call this until Undo Intent is wired
    /// (§3.3). Uses host-sequenced `actor_id` (0); operator key is `session_pub`.
    #[cfg(test)]
    pub fn undo_reparent(&mut self, operator: &[u8]) -> Result<Option<SlotTransition>, UndoError> {
        self.undo_reparent_sparse_peel(operator, HOST_ACTOR_ID)
    }

    /// **Test / library peel only** — see [`Self::undo_reparent`].
    #[cfg(test)]
    pub fn redo_reparent(&mut self, operator: &[u8]) -> Result<Option<SlotTransition>, UndoError> {
        self.redo_reparent_sparse_peel(operator, HOST_ACTOR_ID)
    }

    #[cfg(test)]
    fn undo_reparent_sparse_peel(
        &mut self,
        operator: &[u8],
        actor_id: u64,
    ) -> Result<Option<SlotTransition>, UndoError> {
        let Some(mut stack) = self.undo_stacks.remove(operator) else {
            return Ok(None);
        };
        let result = stack.undo_checked_store_sparse(&mut self.store, actor_id);
        if let Ok(Some(inv)) = &result {
            // Restore-from-trash: drop Save projection + trash index.
            if self.store.is_live(inv.child) {
                self.trash.forget(inv.child);
                self.pending_despawns.remove(&inv.child);
            }
        }
        if stack.undo_len() > 0 || stack.redo_len() > 0 {
            self.undo_stacks.insert(operator.to_vec(), stack);
        }
        result
    }

    #[cfg(test)]
    fn redo_reparent_sparse_peel(
        &mut self,
        operator: &[u8],
        actor_id: u64,
    ) -> Result<Option<SlotTransition>, UndoError> {
        let Some(mut stack) = self.undo_stacks.remove(operator) else {
            return Ok(None);
        };
        let result = stack.redo_store_sparse(&mut self.store, actor_id);
        if stack.undo_len() > 0 || stack.redo_len() > 0 {
            self.undo_stacks.insert(operator.to_vec(), stack);
        }
        result
    }

    #[cfg(test)]
    pub(in crate::live_edit) fn undo_len_for(&self, operator: &[u8]) -> usize {
        self.undo_stacks
            .get(operator)
            .map(|s| s.undo_len())
            .unwrap_or(0)
    }
}
