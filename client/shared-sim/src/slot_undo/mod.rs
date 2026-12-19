//! Per-operator session undo/redo for Slot reparent transitions (x005b / x00b3 / x00e1 / x00e3).
//!
//! Guarantees: reverse/reapply last reparent recorded for an operator stack;
//! stack cap with drop-oldest on overflow; cycle/depth apply failures restore the
//! entry; [`UndoError::Stale`] (parent mismatch, or store LWW stale) **discards**
//! the popped entry; missing child after Trash GC is **No-op** on **undo and redo**
//! (`Ok(None)`, entry discarded); Scene Store path applies the inverse as a
//! **fresh** [`CrdtOp::MoveNode`] (latest lamport, caller `actor_id`).
//! Non-guarantees: persistence across leave; undoing another operator's moves;
//! physics velocity restore; Undo Intent / tip / FrameBridge wire (host peel is
//! test-only until Intent); SoftLease is host edit gate (x00e2);
//! restoring a trashed parent does **not** re-attach evacuated children (退避).

use std::collections::VecDeque;

use crate::scene_store::{ApplyOutcome, CrdtOp, OpTimestamp, SceneStore};
use crate::slot_graph::{ReparentError, SlotGraph};

/// Undo precondition / apply failure (x00b3 / x00e1 / mvcc_xpbd §4.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoError {
    /// Lost stack entry: parent ≠ recorded `to`, or store
    /// [`ApplyOutcome::RejectedStale`]. **Entry is discarded** (not restored) —
    /// UI must treat as dropped, not "stack unchanged". Missing child after
    /// Trash GC is **not** this variant — undo returns `Ok(None)` (No-op).
    Stale,
    /// Underlying [`SlotGraph::reparent`] / store cycle·depth rejected the inverse
    /// (**entry restored** on the stack).
    Reparent(ReparentError),
    /// [`SceneStore`] rejected the inverse Move for a non-Stale reason
    /// (**entry restored**). Prefer mapping missing → [`Self::Stale`].
    Store(ApplyOutcome),
}

/// One reversible reparent (`child` moved from `from` → `to`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotTransition {
    pub child: u32,
    pub from: Option<u32>,
    pub to: Option<u32>,
}

impl SlotTransition {
    pub fn inverse(self) -> Self {
        Self {
            child: self.child,
            from: self.to,
            to: self.from,
        }
    }
}

/// Per-operator undo/redo stacks (session-local).
#[derive(Clone, Debug)]
pub struct SlotUndoStack {
    undo: VecDeque<SlotTransition>,
    redo: VecDeque<SlotTransition>,
    cap: usize,
}

impl Default for SlotUndoStack {
    fn default() -> Self {
        Self::new(32)
    }
}

impl SlotUndoStack {
    pub fn new(cap: usize) -> Self {
        Self {
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            cap: cap.max(1),
        }
    }

    #[inline]
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    #[inline]
    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    pub fn push(&mut self, t: SlotTransition) {
        if self.undo.len() >= self.cap {
            let _ = self.undo.pop_front();
        }
        self.undo.push_back(t);
        self.redo.clear();
    }

    /// Drop undo/redo entries whose `child` matches (live despawn / lost target).
    pub fn discard_child(&mut self, child: u32) {
        self.undo.retain(|t| t.child != child);
        self.redo.retain(|t| t.child != child);
    }

    pub fn undo(&mut self, graph: &mut SlotGraph) -> Result<Option<SlotTransition>, ReparentError> {
        let Some(t) = self.undo.pop_back() else {
            return Ok(None);
        };
        let inv = t.inverse();
        match graph.reparent(inv.child, inv.to) {
            Ok(()) => {
                self.redo.push_back(t);
                Ok(Some(inv))
            }
            Err(e) => {
                self.undo.push_back(t);
                Err(e)
            }
        }
    }

    /// Undo only if `graph.parent(child)` still equals the transition's `to`.
    ///
    /// On [`UndoError::Stale`] the transition is **popped and discarded** (does not rewrite
    /// another operator's parent). Undo UI must treat that as "lost stack entry", not as
    /// "stack unchanged".
    pub fn undo_checked(
        &mut self,
        graph: &mut SlotGraph,
    ) -> Result<Option<SlotTransition>, UndoError> {
        let Some(t) = self.undo.pop_back() else {
            return Ok(None);
        };
        if graph.parent(t.child) != t.to {
            return Err(UndoError::Stale);
        }
        let inv = t.inverse();
        match graph.reparent(inv.child, inv.to) {
            Ok(()) => {
                self.redo.push_back(t);
                Ok(Some(inv))
            }
            Err(e) => {
                self.undo.push_back(t);
                Err(UndoError::Reparent(e))
            }
        }
    }

    pub fn redo(&mut self, graph: &mut SlotGraph) -> Result<Option<SlotTransition>, ReparentError> {
        let Some(t) = self.redo.pop_back() else {
            return Ok(None);
        };
        match graph.reparent(t.child, t.to) {
            Ok(()) => {
                self.undo.push_back(t);
                Ok(Some(t))
            }
            Err(e) => {
                self.redo.push_back(t);
                Err(e)
            }
        }
    }

    /// Undo against [`SceneStore`] (fresh MoveNode; enqueues [`crate::SimPatch`] on success).
    pub fn undo_store(
        &mut self,
        store: &mut SceneStore,
        actor_id: u64,
    ) -> Result<Option<SlotTransition>, UndoError> {
        self.undo_store_inner(store, actor_id, true, false)
    }

    /// Like [`Self::undo_checked`] but applies inverse via Scene Store LWW Move.
    ///
    /// On [`UndoError::Stale`] the transition is popped and discarded.
    pub fn undo_checked_store(
        &mut self,
        store: &mut SceneStore,
        actor_id: u64,
    ) -> Result<Option<SlotTransition>, UndoError> {
        self.undo_store_inner(store, actor_id, true, true)
    }

    /// Facade path: same as [`Self::undo_checked_store`] but uses [`SceneStore::apply_sparse`]
    /// (no `SimPatch` enqueue — FrameBridge still owns dense Reparent).
    pub fn undo_checked_store_sparse(
        &mut self,
        store: &mut SceneStore,
        actor_id: u64,
    ) -> Result<Option<SlotTransition>, UndoError> {
        self.undo_store_inner(store, actor_id, false, true)
    }

    /// Redo against [`SceneStore`] (fresh MoveNode; enqueues patches on success).
    pub fn redo_store(
        &mut self,
        store: &mut SceneStore,
        actor_id: u64,
    ) -> Result<Option<SlotTransition>, UndoError> {
        self.redo_store_inner(store, actor_id, true)
    }

    /// Facade redo via [`SceneStore::apply_sparse`].
    pub fn redo_store_sparse(
        &mut self,
        store: &mut SceneStore,
        actor_id: u64,
    ) -> Result<Option<SlotTransition>, UndoError> {
        self.redo_store_inner(store, actor_id, false)
    }

    fn undo_store_inner(
        &mut self,
        store: &mut SceneStore,
        actor_id: u64,
        enqueue_patches: bool,
        checked: bool,
    ) -> Result<Option<SlotTransition>, UndoError> {
        let Some(t) = self.undo.pop_back() else {
            return Ok(None);
        };
        // Missing child (Trash GC / hard remove): No-op — entry already popped.
        // Do **not** treat as Stale (parent() is always None and would false-match
        // world-root `t.to == None`).
        if checked && !store.contains(t.child) {
            return Ok(None);
        }
        if checked && store.parent(t.child) != t.to {
            return Err(UndoError::Stale);
        }
        let inv = t.inverse();
        match apply_move(store, actor_id, inv.child, inv.to, enqueue_patches) {
            Ok(()) => {
                self.redo.push_back(t);
                Ok(Some(inv))
            }
            // Stale = discard popped entry (do not restore / jam).
            // Missing maps to Stale via [`map_store_outcome`]; GC No-op is the
            // `!contains` check above (do not special-case RejectedMissing here).
            Err(UndoError::Stale) => Err(UndoError::Stale),
            Err(e) => {
                self.undo.push_back(t);
                Err(e)
            }
        }
    }

    fn redo_store_inner(
        &mut self,
        store: &mut SceneStore,
        actor_id: u64,
        enqueue_patches: bool,
    ) -> Result<Option<SlotTransition>, UndoError> {
        let Some(t) = self.redo.pop_back() else {
            return Ok(None);
        };
        // Trash GC / hard remove: same No-op as undo (do not jam redo stack).
        if !store.contains(t.child) {
            return Ok(None);
        }
        match apply_move(store, actor_id, t.child, t.to, enqueue_patches) {
            Ok(()) => {
                self.undo.push_back(t);
                Ok(Some(t))
            }
            Err(UndoError::Stale) => Err(UndoError::Stale),
            Err(e) => {
                self.redo.push_back(t);
                Err(e)
            }
        }
    }
}

fn apply_move(
    store: &mut SceneStore,
    actor_id: u64,
    child: u32,
    new_parent: Option<u32>,
    enqueue_patches: bool,
) -> Result<(), UndoError> {
    let ts = OpTimestamp::new(store.max_lamport().saturating_add(1), actor_id);
    let op = CrdtOp::MoveNode {
        ts,
        node: child,
        new_parent,
    };
    let outcome = if enqueue_patches {
        store.apply(op)
    } else {
        store.apply_sparse(op)
    };
    map_store_outcome(outcome)
}

fn map_store_outcome(outcome: ApplyOutcome) -> Result<(), UndoError> {
    match outcome {
        ApplyOutcome::Applied | ApplyOutcome::AppliedAsReparent => Ok(()),
        // Lost target / lost LWW race → discard stack entry (same as parent mismatch).
        ApplyOutcome::RejectedStale | ApplyOutcome::RejectedMissing => Err(UndoError::Stale),
        ApplyOutcome::RejectedCycle => Err(UndoError::Reparent(ReparentError::Cycle)),
        ApplyOutcome::RejectedDepthExceeded => {
            Err(UndoError::Reparent(ReparentError::DepthExceeded))
        }
        other => Err(UndoError::Store(other)),
    }
}

#[cfg(test)]
mod tests;
