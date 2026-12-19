use super::*;
use crate::sim_pages::page::{KinematicPoseF32, NO_HOLDER};

#[test]
fn arena_alloc_commit_transfer() {
    let mut arena = MvccPageArena::new(16);
    let id = arena.alloc_page().expect("page");
    {
        let page = arena.page_mut(id).expect("mut");
        page.set_active(0, true);
        assert!(page.try_set_kinematic_pose(
            0,
            KinematicPoseF32::xyz_quat(1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0)
        ));
    }
    arena.commit_transfer_slice(1, &[id]).unwrap();
    assert_eq!(arena.latest_tick(), 1);
    assert!(arena.snapshot_at(1).is_some());
    assert_eq!(arena.refcount(id), 1);
    let id2 = arena.alloc_page().expect("page2");
    arena
        .commit_transfer_slice(1 + HISTORY_TICKS as u64, &[id2])
        .unwrap();
    assert_eq!(arena.refcount(id), 0);
    assert_eq!(arena.refcount(id2), 1);
}

#[test]
fn commit_transfer_rejects_dead_page() {
    let mut arena = MvccPageArena::new(16);
    let dead = PageId(0);
    assert_eq!(
        arena.commit_transfer_slice(1, &[dead]),
        Err(ArenaError::DeadPage(dead))
    );
    assert!(arena.snapshot_at(1).is_none());
}

#[test]
fn commit_transfer_rejects_history_only_page() {
    let mut arena = MvccPageArena::new(16);
    let id = arena.alloc_page().expect("page");
    arena.commit_transfer_slice(1, &[id]).unwrap();
    assert!(arena.page_in_history(id));
    assert_eq!(
        arena.commit_transfer_slice(2, &[id]),
        Err(ArenaError::NotCallerOwned(id))
    );
    assert_eq!(arena.refcount(id), 1);
    assert!(arena.page(id).is_some());
    assert!(arena.snapshot_at(1).is_some());
    assert!(arena.snapshot_at(2).is_none());
}

#[test]
fn commit_rejects_duplicate_page_ids() {
    let mut arena = MvccPageArena::new(16);
    let id = arena.alloc_page().expect("page");
    assert_eq!(
        arena.commit_transfer_slice(1, &[id, id]),
        Err(ArenaError::DuplicatePage(id))
    );
    assert_eq!(arena.refcount(id), 1);
    assert!(arena.snapshot_at(1).is_none());
    arena.commit_transfer_slice(1, &[id]).unwrap();
    assert_eq!(
        arena.commit_share_slice(2, &[id, id]),
        Err(ArenaError::DuplicatePage(id))
    );
    assert_eq!(arena.refcount(id), 1);
}

#[test]
fn recommit_same_page_without_fork_stays_live() {
    let mut arena = MvccPageArena::new(16);
    let id = arena.alloc_page().expect("page");
    arena.commit_transfer_slice(1, &[id]).unwrap();
    assert_eq!(arena.refcount(id), 1);
    arena.commit_share_slice(2, &[id]).unwrap();
    assert_eq!(arena.refcount(id), 2);
    assert!(arena.page(id).is_some());
    let filler = arena.alloc_page().unwrap();
    arena
        .commit_transfer_slice(1 + HISTORY_TICKS as u64, &[filler])
        .unwrap();
    assert_eq!(arena.refcount(id), 1);
    assert_eq!(arena.refcount(filler), 1);
    assert!(arena.snapshot_at(2).is_some());
    assert!(arena.page(id).is_some());
}

#[test]
fn fork_page_copies_and_clears_dirty() {
    let mut arena = MvccPageArena::new(16);
    let src = arena.alloc_page().expect("src");
    {
        let page = arena.page_mut(src).expect("mut");
        page.set_active(0, true);
        assert!(page.try_set_kinematic_pose(
            0,
            KinematicPoseF32::xyz_quat(2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0)
        ));
        assert_ne!(page.dirty_entity_mask[0] & 1, 0);
    }
    let dst = arena.fork_page(src).expect("fork");
    let src_page = arena.page(src).expect("src");
    let dst_page = arena.page(dst).expect("dst");
    assert_eq!(dst_page.soa.pos_x[0], 2.0);
    assert_eq!(dst_page.dirty_entity_mask, [0u64; BITMASK_WORDS]);
    assert_ne!(src_page.dirty_entity_mask[0] & 1, 0);
    assert_eq!(arena.tick_page_allocs(), 2);
}

#[test]
fn make_mut_forks_history_page_and_preserves_history() {
    let mut arena = MvccPageArena::new(16);
    let mut id = arena.alloc_page().expect("page");
    {
        let page = arena.page_mut(id).expect("mut");
        page.set_active(0, true);
        page.soa.pos_x[0] = 3.0;
        page.soa.drot_x[0] = 0.5;
        assert!(page.set_holder(0, 1, 9));
    }
    arena.commit_transfer_slice(1, &[id]).unwrap();
    assert!(
        arena.page_mut(id).is_none(),
        "history page must not be exclusive"
    );

    {
        let page = arena.make_mut(&mut id).expect("make_mut");
        assert_eq!(page.soa.pos_x[0], 3.0);
        page.soa.pos_x[0] = 99.0;
        page.soa.drot_x[0] = 1.0;
    }
    let hist = arena.snapshot_at(1).expect("hist");
    let hist_page = arena.page(hist.pages_slice()[0]).expect("hist page");
    assert_eq!(hist_page.soa.pos_x[0], 3.0);
    assert_eq!(hist_page.soa.drot_x[0].to_bits(), 0.5f32.to_bits());
    assert_eq!(hist_page.holder_at(0), 1);
    assert_eq!(arena.page(id).expect("working").soa.pos_x[0], 99.0);
    assert_ne!(id, hist.pages_slice()[0]);
    // History tip path: rc was 1 — no release of tip.
    assert_eq!(arena.refcount(hist.pages_slice()[0]), 1);
}

#[test]
fn make_mut_releases_caller_ref_when_rc_gt_one() {
    let mut arena = MvccPageArena::new(16);
    let mut id = arena.alloc_page().expect("page");
    {
        let page = arena.page_mut(id).expect("mut");
        page.set_active(0, true);
        page.soa.pos_x[0] = 1.0;
    }
    arena.commit_transfer_slice(1, &[id]).unwrap();
    // Caller retains a second ref (commit_share-style ownership).
    arena.retain_page(id).unwrap();
    assert_eq!(arena.refcount(id), 2);
    let old = id;
    {
        let page = arena.make_mut(&mut id).expect("make_mut");
        page.soa.pos_x[0] = 7.0;
    }
    assert_ne!(id, old);
    assert_eq!(
        arena.refcount(old),
        1,
        "history keeps one ref; caller share released"
    );
    assert_eq!(arena.refcount(id), 1);
    assert_eq!(arena.page(old).unwrap().soa.pos_x[0], 1.0);
    assert_eq!(arena.page(id).unwrap().soa.pos_x[0], 7.0);
}

#[test]
fn commit_rejects_too_many_pages() {
    let mut arena = MvccPageArena::new(MAX_PAGES_PER_SNAPSHOT + 16);
    let mut ids = Vec::new();
    for _ in 0..=MAX_PAGES_PER_SNAPSHOT {
        ids.push(arena.alloc_page().expect("page"));
    }
    assert_eq!(
        arena.commit_transfer_slice(1, &ids),
        Err(ArenaError::TooManyPages {
            len: MAX_PAGES_PER_SNAPSHOT + 1,
            max: MAX_PAGES_PER_SNAPSHOT,
        })
    );
    assert!(arena.snapshot_at(1).is_none());
}

#[test]
fn holder_default_is_no_holder() {
    let page = HotPhysicsPage::zeroed_page();
    assert_eq!(page.holder_at(0), NO_HOLDER);
}
