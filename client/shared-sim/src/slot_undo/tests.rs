use super::*;

fn spawn(store: &mut SceneStore, lamport: u64, node: u32, parent: Option<u32>) {
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(lamport, 1),
            node,
            parent,
        })
        .is_success());
}

#[test]
fn undo_redo_pass_style_reparent() {
    let mut g = SlotGraph::new();
    let mut stack = SlotUndoStack::new(8);
    // A(1) holds 10 → pass to B(2)
    g.attach_held(1, 10).unwrap();
    let t = SlotTransition {
        child: 10,
        from: Some(1),
        to: Some(2),
    };
    g.reparent(10, Some(2)).unwrap();
    stack.push(t);
    assert_eq!(g.parent(10), Some(2));

    let applied = stack.undo(&mut g).unwrap();
    assert_eq!(applied.map(|x| x.to), Some(Some(1)));
    assert_eq!(g.parent(10), Some(1));

    let applied = stack.redo(&mut g).unwrap();
    assert_eq!(applied.map(|x| x.to), Some(Some(2)));
    assert_eq!(g.parent(10), Some(2));
}

#[test]
fn cap_drops_oldest() {
    let mut g = SlotGraph::new();
    let mut stack = SlotUndoStack::new(2);
    stack.push(SlotTransition {
        child: 1,
        from: None,
        to: Some(10),
    });
    stack.push(SlotTransition {
        child: 2,
        from: None,
        to: Some(10),
    });
    stack.push(SlotTransition {
        child: 3,
        from: None,
        to: Some(10),
    });
    // Oldest (child 1) dropped: first undo applies child 3 inverse.
    g.reparent(3, Some(10)).unwrap();
    let u = stack.undo(&mut g).unwrap().unwrap();
    assert_eq!(u.child, 3);
    assert_eq!(g.parent(3), None);
    let u = stack.undo(&mut g).unwrap().unwrap();
    assert_eq!(u.child, 2);
    assert!(stack.undo(&mut g).unwrap().is_none());
}

#[test]
fn undo_checked_stale_after_foreign_reparent() {
    let mut g = SlotGraph::new();
    let mut stack = SlotUndoStack::new(8);
    g.reparent(10, Some(1)).unwrap();
    stack.push(SlotTransition {
        child: 10,
        from: None,
        to: Some(1),
    });
    // Foreign move: parent is no longer `to`.
    g.reparent(10, Some(2)).unwrap();
    assert_eq!(stack.undo_checked(&mut g), Err(UndoError::Stale));
    assert_eq!(g.parent(10), Some(2));
    assert!(stack.undo.is_empty());
}

#[test]
fn undo_failure_restores_stack() {
    let mut g = SlotGraph::new();
    let mut stack = SlotUndoStack::new(8);
    // Record a transition whose inverse would create a cycle on current graph.
    stack.push(SlotTransition {
        child: 1,
        from: Some(2),
        to: Some(3),
    });
    // Graph: 2 → 1 → 3; undo wants 1 → 2 (cycle).
    g.reparent(1, Some(3)).unwrap();
    g.reparent(2, Some(1)).unwrap();
    assert!(stack.undo(&mut g).is_err());
    // Transition still on undo; redo empty.
    assert_eq!(stack.undo.len(), 1);
    assert!(stack.redo.is_empty());
    assert_eq!(g.parent(1), Some(3));
}

#[test]
fn scene_store_undo_redo_fresh_move_op() {
    let mut store = SceneStore::new();
    let mut stack = SlotUndoStack::new(8);
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 2, None);
    spawn(&mut store, 3, 10, Some(1));
    store.drain_patches();

    assert!(store
        .apply(CrdtOp::MoveNode {
            ts: OpTimestamp::new(4, 1),
            node: 10,
            new_parent: Some(2),
        })
        .is_success());
    stack.push(SlotTransition {
        child: 10,
        from: Some(1),
        to: Some(2),
    });
    assert_eq!(store.parent(10), Some(2));
    let before_lamport = store.max_lamport();

    let applied = stack.undo_checked_store(&mut store, 7).unwrap().unwrap();
    assert_eq!(applied.to, Some(1));
    assert_eq!(store.parent(10), Some(1));
    assert!(store.max_lamport() > before_lamport);
    assert_eq!(
        store.pending_patches().last(),
        Some(&crate::SimPatch::SetParent {
            slot: 10,
            parent: Some(1),
        })
    );

    let applied = stack.redo_store(&mut store, 7).unwrap().unwrap();
    assert_eq!(applied.to, Some(2));
    assert_eq!(store.parent(10), Some(2));
}

#[test]
fn scene_store_undo_checked_stale_discards_entry() {
    let mut store = SceneStore::new();
    let mut stack = SlotUndoStack::new(8);
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 2, None);
    spawn(&mut store, 3, 10, None);
    stack.push(SlotTransition {
        child: 10,
        from: None,
        to: Some(1),
    });
    assert!(store
        .apply(CrdtOp::MoveNode {
            ts: OpTimestamp::new(4, 1),
            node: 10,
            new_parent: Some(1),
        })
        .is_success());
    // Foreign move.
    assert!(store
        .apply(CrdtOp::MoveNode {
            ts: OpTimestamp::new(5, 2),
            node: 10,
            new_parent: Some(2),
        })
        .is_success());
    assert_eq!(
        stack.undo_checked_store(&mut store, 1),
        Err(UndoError::Stale)
    );
    assert_eq!(store.parent(10), Some(2));
    assert_eq!(stack.undo_len(), 0);
}

#[test]
fn scene_store_sparse_undo_does_not_enqueue_patches() {
    let mut store = SceneStore::new();
    let mut stack = SlotUndoStack::new(8);
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 2, None);
    spawn(&mut store, 3, 10, Some(1));
    store.drain_patches();
    assert!(store
        .apply_sparse(CrdtOp::MoveNode {
            ts: OpTimestamp::new(4, 1),
            node: 10,
            new_parent: Some(2),
        })
        .is_success());
    stack.push(SlotTransition {
        child: 10,
        from: Some(1),
        to: Some(2),
    });
    assert!(stack
        .undo_checked_store_sparse(&mut store, 1)
        .unwrap()
        .is_some());
    assert_eq!(store.parent(10), Some(1));
    assert!(store.pending_patches().is_empty());
}

#[test]
fn scene_store_undo_checked_noop_when_child_gc_after_root_reparent() {
    // Missing child (Trash GC / hard remove) → Ok(None) No-op, entry discarded.
    // Must not jam: parent() of missing id is None == t.to (world-root).
    let mut store = SceneStore::new();
    let mut stack = SlotUndoStack::new(8);
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 10, Some(1));
    assert!(store
        .apply(CrdtOp::MoveNode {
            ts: OpTimestamp::new(3, 1),
            node: 10,
            new_parent: None,
        })
        .is_success());
    stack.push(SlotTransition {
        child: 10,
        from: Some(1),
        to: None,
    });
    assert!(store.remove_node_sparse(10));
    assert_eq!(stack.undo_checked_store(&mut store, 1), Ok(None));
    assert_eq!(stack.undo_len(), 0);
    // Later entries still reachable.
    stack.push(SlotTransition {
        child: 99,
        from: None,
        to: Some(1),
    });
    assert_eq!(stack.undo_len(), 1);
}

#[test]
fn scene_store_undo_restores_from_trash_then_noop_after_gc() {
    use crate::scene_store::TRASH_ENTITY_ID;
    let mut store = SceneStore::new();
    let mut stack = SlotUndoStack::new(8);
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 10, Some(1));
    let prev = store
        .move_to_trash_sparse(10, OpTimestamp::new(3, 1))
        .expect("trash");
    assert_eq!(prev, Some(1));
    stack.push(SlotTransition {
        child: 10,
        from: Some(1),
        to: Some(TRASH_ENTITY_ID),
    });
    let inv = stack
        .undo_checked_store_sparse(&mut store, 1)
        .expect("undo")
        .expect("restored");
    assert_eq!(inv.to, Some(1));
    assert!(store.is_live(10));
    // Re-trash and GC hard-remove → undo No-op.
    let re_ts = OpTimestamp::new(store.max_lamport().saturating_add(1), 1);
    let _ = store.move_to_trash_sparse(10, re_ts).expect("re-trash");
    stack.push(SlotTransition {
        child: 10,
        from: Some(1),
        to: Some(TRASH_ENTITY_ID),
    });
    assert!(store.remove_node_sparse(10));
    assert_eq!(stack.undo_checked_store_sparse(&mut store, 1), Ok(None));
    assert_eq!(stack.undo_len(), 0);
}

#[test]
fn scene_store_redo_noop_when_child_gc() {
    use crate::scene_store::TRASH_ENTITY_ID;
    let mut store = SceneStore::new();
    let mut stack = SlotUndoStack::new(8);
    spawn(&mut store, 1, 1, None);
    spawn(&mut store, 2, 10, Some(1));
    let _ = store
        .move_to_trash_sparse(10, OpTimestamp::new(3, 1))
        .expect("trash");
    stack.push(SlotTransition {
        child: 10,
        from: Some(1),
        to: Some(TRASH_ENTITY_ID),
    });
    // Undo restore → entry on redo; then GC and redo must No-op (not jam).
    assert!(stack
        .undo_checked_store_sparse(&mut store, 1)
        .unwrap()
        .is_some());
    assert_eq!(stack.redo_len(), 1);
    assert!(store.remove_node_sparse(10));
    assert_eq!(stack.redo_store_sparse(&mut store, 1), Ok(None));
    assert_eq!(stack.redo_len(), 0);
}

#[test]
fn discard_child_clears_undo_and_redo() {
    let mut g = SlotGraph::new();
    let mut stack = SlotUndoStack::new(8);
    g.reparent(10, Some(1)).unwrap();
    stack.push(SlotTransition {
        child: 10,
        from: None,
        to: Some(1),
    });
    // Undo → entry on redo. Do not `push` next (that would `redo.clear()`).
    assert!(stack.undo(&mut g).unwrap().is_some());
    assert_eq!(stack.undo_len(), 0);
    assert_eq!(stack.redo_len(), 1);
    stack.discard_child(10);
    assert_eq!(stack.redo_len(), 0);

    // Undo deque path.
    stack.push(SlotTransition {
        child: 11,
        from: None,
        to: Some(1),
    });
    assert_eq!(stack.undo_len(), 1);
    stack.discard_child(11);
    assert_eq!(stack.undo_len(), 0);
    assert_eq!(stack.redo_len(), 0);
}
