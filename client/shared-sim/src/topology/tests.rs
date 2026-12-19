use super::*;
use crate::tape::EpochSheet;

#[test]
fn depth_buckets_linear_and_branch() {
    // 0 root, 1 child of 0, 2 child of 1, 3 child of 0
    let topo = FlatTopology::from_parents(vec![u32::MAX, 0, 1, 0]).unwrap();
    assert_eq!(topo.depth_offsets, vec![0, 1, 3, 4]);
    assert_eq!(topo.depth_sorted_rows, vec![0, 1, 3, 2]);
}

#[test]
fn cycle_detected() {
    assert_eq!(
        FlatTopology::from_parents(vec![1, 0]).unwrap_err(),
        TopologyError::Cycle
    );
}

#[test]
fn flat_roots_all_max_parents() {
    let topo = FlatTopology::flat_roots(3);
    assert_eq!(topo.parent_of, vec![u32::MAX, u32::MAX, u32::MAX]);
    assert_eq!(topo.euler_order, vec![0, 1, 2]);
    assert!(FlatTopology::flat_roots(0).euler_order.is_empty());
}

#[test]
fn euler_subtree_contiguous_and_collapse_jump() {
    let topo = FlatTopology::from_parents(vec![u32::MAX, 0, 1, 0]).unwrap();
    // order: 0,1,2,3
    assert_eq!(topo.euler_order, vec![0, 1, 2, 3]);
    assert_eq!(topo.euler_tin[0], 0);
    assert_eq!(topo.euler_tout[0], 3);
    assert_eq!(topo.euler_tin[1], 1);
    assert_eq!(topo.euler_tout[1], 2);
    // collapsing node 1 skips to after its subtree in time domain
    assert_eq!(topo.collapsed_skip_order_index(1), Some(3));
}

#[test]
fn propagate_moves_children_without_reordering_rows() {
    let topo = FlatTopology::from_parents(vec![u32::MAX, 0]).unwrap();
    let mut sheet = EpochSheet::with_capacity(2);
    let _ = sheet.alloc_row();
    let _ = sheet.alloc_row();
    let locals = vec![
        WorldTransformf64::identity_at([10.0, 0.0, 0.0]),
        WorldTransformf64::identity_at([1.0, 2.0, 0.0]),
    ];
    propagate_world_transforms(&topo, &locals, &mut sheet).unwrap();
    assert_eq!(sheet.world_transforms[0].position, [10.0, 0.0, 0.0]);
    assert_eq!(sheet.world_transforms[1].position, [11.0, 2.0, 0.0]);
    // row slots unchanged
    assert_eq!(sheet.len(), 2);
}

#[test]
fn recompute_local_preserves_world_under_new_parent() {
    let parent = WorldTransformf64::identity_at([10.0, 0.0, 0.0]);
    let child_world = WorldTransformf64::identity_at([13.0, 2.0, 0.0]);
    let (local, tp) = recompute_local_from_world(&parent, &child_world);
    assert!(!tp);
    assert_eq!(local.position, [3.0, 2.0, 0.0]);
    let topo = FlatTopology::from_parents(vec![u32::MAX, 0]).unwrap();
    let mut sheet = EpochSheet::with_capacity(2);
    let _ = sheet.alloc_row();
    let _ = sheet.alloc_row();
    let locals = vec![parent, local];
    propagate_world_transforms(&topo, &locals, &mut sheet).unwrap();
    assert_eq!(sheet.world_transforms[1].position, child_world.position);
}

#[test]
fn propagate_parent_move_follows_child_local() {
    let topo = FlatTopology::from_parents(vec![u32::MAX, 0]).unwrap();
    let mut sheet = EpochSheet::with_capacity(2);
    let _ = sheet.alloc_row();
    let _ = sheet.alloc_row();
    let mut locals = vec![
        WorldTransformf64::identity_at([0.0, 0.0, 0.0]),
        WorldTransformf64::identity_at([1.0, 0.0, 0.0]),
    ];
    propagate_world_transforms(&topo, &locals, &mut sheet).unwrap();
    assert_eq!(sheet.world_transforms[1].position, [1.0, 0.0, 0.0]);
    locals[0] = WorldTransformf64::identity_at([5.0, 0.0, 0.0]);
    propagate_world_transforms(&topo, &locals, &mut sheet).unwrap();
    assert_eq!(sheet.world_transforms[1].position, [6.0, 0.0, 0.0]);
}

#[test]
fn propagate_preserves_child_delta_inv_mass_flags() {
    let topo = FlatTopology::from_parents(vec![u32::MAX, 0]).unwrap();
    let mut sheet = EpochSheet::with_capacity(2);
    let _ = sheet.alloc_row();
    let _ = sheet.alloc_row();
    sheet.world_transforms[1].inv_mass = 0.0;
    sheet.world_transforms[1].frame_delta_xyz = [0.5, 0.0, 0.0];
    sheet.world_transforms[1].flags = WorldTransformf64::FLAG_TELEPORT;
    sheet.world_transforms[1].rotation = [0.0, 0.0, 0.0, 1.0];
    let mut local_child = WorldTransformf64::identity_at([1.0, 0.0, 0.0]);
    local_child.inv_mass = 1.0;
    local_child.frame_delta_xyz = [9.0, 9.0, 9.0];
    local_child.flags = 0;
    let locals = vec![
        WorldTransformf64::identity_at([10.0, 0.0, 0.0]),
        local_child,
    ];
    propagate_world_transforms(&topo, &locals, &mut sheet).unwrap();
    assert_eq!(sheet.world_transforms[1].position, [11.0, 0.0, 0.0]);
    assert_eq!(sheet.world_transforms[1].inv_mass, 0.0);
    assert_eq!(sheet.world_transforms[1].frame_delta_xyz, [0.5, 0.0, 0.0]);
    assert!(sheet.world_transforms[1].is_teleport());
}

#[test]
fn resolve_dirty_child_keeps_world_when_grandparent_moves() {
    // G(root) dirty move + P(idle) + C(dirty absolute) — C must stay at aim.
    // Bug: invert against P_old then compose with P_new shifts C by ancestor delta.
    let topo = FlatTopology::from_parents(vec![u32::MAX, 0, 1]).unwrap();
    let mut sheet = EpochSheet::with_capacity(3);
    let _ = sheet.alloc_row();
    let _ = sheet.alloc_row();
    let _ = sheet.alloc_row();
    sheet.world_transforms[0] = WorldTransformf64::identity_at([0.0, 0.0, 0.0]);
    sheet.world_transforms[1] = WorldTransformf64::identity_at([1.0, 0.0, 0.0]);
    sheet.world_transforms[2] = WorldTransformf64::identity_at([5.0, 0.0, 0.0]);
    let mut locals = vec![
        sheet.world_transforms[0],
        recompute_local_from_world(&sheet.world_transforms[0], &sheet.world_transforms[1]).0,
        recompute_local_from_world(&sheet.world_transforms[1], &sheet.world_transforms[2]).0,
    ];
    // Same-tick writers: G → 10, C insists on world 5; P idle.
    sheet.world_transforms[0] = WorldTransformf64::identity_at([10.0, 0.0, 0.0]);
    sheet.world_transforms[2] = WorldTransformf64::identity_at([5.0, 0.0, 0.0]);
    let dirty = [true, false, true];
    let mut teleport = Vec::new();
    resolve_hierarchy_depth_bucket(&topo, &mut locals, &mut sheet, &dirty, &mut teleport).unwrap();
    assert_eq!(sheet.world_transforms[1].position, [11.0, 0.0, 0.0]);
    assert_eq!(
        sheet.world_transforms[2].position,
        [5.0, 0.0, 0.0],
        "dirty child absolute must survive ancestor follow"
    );
    assert!(teleport.is_empty());
}
