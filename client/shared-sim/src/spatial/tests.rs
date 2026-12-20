use super::query::ray_capsule;
use super::*;
use crate::tape::{ColliderShape, EpochSheet, ReadinessMask, WorldTransformf64};

#[test]
fn morton_nearby_points_close_in_code_space() {
    let b = SceneBounds::default();
    let a = morton_code30([0.0, 0.0, 0.0], b);
    let c = morton_code30([0.1, 0.0, 0.0], b);
    let far = morton_code30([50.0, 50.0, 50.0], b);
    let da = a.abs_diff(c);
    let df = a.abs_diff(far);
    assert!(da < df);
}

#[test]
fn morton_golden_origin() {
    let b = SceneBounds {
        min: [0.0, 0.0, 0.0],
        max: [1.0, 1.0, 1.0],
    };
    // center of cell 0
    assert_eq!(morton_code30([0.0, 0.0, 0.0], b), 0);
}

#[test]
fn radix_sort_deterministic_ties() {
    let mut pairs = vec![(5, 3), (1, 9), (5, 1), (5, 2), (1, 2)];
    radix_sort_morton(&mut pairs);
    assert_eq!(pairs, vec![(1, 2), (1, 9), (5, 1), (5, 2), (5, 3)]);
}

#[test]
fn lbvh_root_contains_leaves() {
    let mut sheet = EpochSheet::with_capacity(2);
    let a = sheet.alloc_row();
    let b = sheet.alloc_row();
    sheet
        .set_transform(a.row_id, WorldTransformf64::identity_at([-1.0, 0.0, 0.0]))
        .unwrap();
    sheet
        .set_transform(b.row_id, WorldTransformf64::identity_at([1.0, 0.0, 0.0]))
        .unwrap();
    sheet.colliders[0] = ColliderShape {
        shape_type: ColliderShape::SPHERE,
        extents: [0.5, 0.0, 0.0],
    };
    sheet.colliders[1] = ColliderShape {
        shape_type: ColliderShape::SPHERE,
        extents: [0.5, 0.0, 0.0],
    };
    sheet.readiness[0] = ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
    sheet.readiness[1] = ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
    let tree = FlatLbvh::build_from_sheet(&sheet, SceneBounds::default());
    let root = tree.root.unwrap() as usize;
    assert!(tree.nodes[root].aabb.min[0] <= -1.5);
    assert!(tree.nodes[root].aabb.max[0] >= 1.5);
}

#[test]
fn ray_sphere_hit_and_miss() {
    let xf = WorldTransformf64::identity_at([0.0, 0.0, 0.0]);
    let shape = ColliderShape {
        shape_type: ColliderShape::SPHERE,
        extents: [1.0, 0.0, 0.0],
    };
    assert!(ray_collider([-5.0, 0.0, 0.0], [1.0, 0.0, 0.0], &xf, &shape).is_some());
    assert!(ray_collider([-5.0, 3.0, 0.0], [1.0, 0.0, 0.0], &xf, &shape).is_none());
}

#[test]
fn ray_capsule_hits_midshaft_not_only_caps() {
    // Vertical capsule; ray at y=0 midshaft — exact cylinder (not axis samples).
    let hit = ray_capsule(
        [-5.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 1.0, 0.0],
        0.5,
    );
    assert!(hit.is_some());
    assert!((hit.unwrap() - 4.5).abs() < 1e-3);
    assert!(ray_capsule(
        [-5.0, 5.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 1.0, 0.0],
        0.5,
    )
    .is_none());
}

#[test]
fn raycast_respects_collider_bit_and_occlusion() {
    let mut sheet = EpochSheet::with_capacity(2);
    let near = sheet.alloc_row();
    let far = sheet.alloc_row();
    sheet
        .set_transform(near.row_id, WorldTransformf64::identity_at([0.0, 0.0, 0.0]))
        .unwrap();
    sheet
        .set_transform(far.row_id, WorldTransformf64::identity_at([3.0, 0.0, 0.0]))
        .unwrap();
    for i in 0..2 {
        sheet.colliders[i] = ColliderShape {
            shape_type: ColliderShape::SPHERE,
            extents: [0.5, 0.0, 0.0],
        };
        sheet.readiness[i] = ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
    }
    let tree = FlatLbvh::build_from_sheet(&sheet, SceneBounds::default());
    let hit = raycast(&tree, &sheet, [-5.0, 0.0, 0.0], [1.0, 0.0, 0.0], 100.0).unwrap();
    assert_eq!(hit.row_id, near.row_id);

    // Disable near collider
    sheet.readiness[near.row_id as usize] = ReadinessMask(ReadinessMask::ALLOCATED);
    let tree2 = FlatLbvh::build_from_sheet(&sheet, SceneBounds::default());
    let hit2 = raycast(&tree2, &sheet, [-5.0, 0.0, 0.0], [1.0, 0.0, 0.0], 100.0).unwrap();
    assert_eq!(hit2.row_id, far.row_id);
}

#[test]
fn lbvh_overlap_pairs_find_neighbors_not_all_pairs() {
    let mut sheet = EpochSheet::with_capacity(3);
    let a = sheet.alloc_row();
    let b = sheet.alloc_row();
    let c = sheet.alloc_row();
    sheet
        .set_transform(a.row_id, WorldTransformf64::identity_at([0.0, 0.0, 0.0]))
        .unwrap();
    sheet
        .set_transform(b.row_id, WorldTransformf64::identity_at([0.5, 0.0, 0.0]))
        .unwrap();
    sheet
        .set_transform(c.row_id, WorldTransformf64::identity_at([50.0, 0.0, 0.0]))
        .unwrap();
    for i in 0..3 {
        sheet.colliders[i] = ColliderShape {
            shape_type: ColliderShape::SPHERE,
            extents: [0.4, 0.0, 0.0],
        };
        sheet.readiness[i] = ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
    }
    let tree = FlatLbvh::build_from_sheet(&sheet, SceneBounds::default());
    let pairs = collect_overlap_pairs(&tree);
    assert!(pairs.contains(&(a.row_id.min(b.row_id), a.row_id.max(b.row_id))));
    assert!(!pairs
        .iter()
        .any(|&(x, y)| { (x == a.row_id && y == c.row_id) || (x == b.row_id && y == c.row_id) }));
}

#[test]
fn capsule_extrude_out_of_box() {
    let mut sheet = EpochSheet::with_capacity(2);
    let cap = sheet.alloc_row();
    let wall = sheet.alloc_row();
    sheet
        .set_transform(cap.row_id, WorldTransformf64::identity_at([0.0, 0.0, 0.0]))
        .unwrap();
    sheet
        .set_transform(wall.row_id, WorldTransformf64::identity_at([0.0, 0.0, 0.0]))
        .unwrap();
    sheet.colliders[cap.row_id as usize] = ColliderShape {
        shape_type: ColliderShape::CAPSULE,
        extents: [0.3, 0.5, 0.0],
    };
    sheet.colliders[wall.row_id as usize] = ColliderShape {
        shape_type: ColliderShape::BOX,
        extents: [1.0, 1.0, 1.0],
    };
    sheet.readiness[cap.row_id as usize] =
        ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
    sheet.readiness[wall.row_id as usize] =
        ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
    let pos = extrude_capsule(&sheet, cap.row_id, 8).unwrap();
    // Must be pushed outside expanded box.
    assert!(pos[0].abs() >= 1.0 || pos[1].abs() >= 1.0 || pos[2].abs() >= 1.0);
}

fn sheet_with_n_spheres(n: usize, spacing: f64) -> EpochSheet {
    let mut sheet = EpochSheet::with_capacity(n);
    for i in 0..n {
        let h = sheet.alloc_row();
        let x = (i as f64) * spacing;
        sheet
            .set_transform(h.row_id, WorldTransformf64::identity_at([x, 0.0, 0.0]))
            .unwrap();
        sheet.colliders[h.row_id as usize] = ColliderShape {
            shape_type: ColliderShape::SPHERE,
            extents: [0.4, 0.0, 0.0],
        };
        sheet.readiness[h.row_id as usize] =
            ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
    }
    sheet
}

#[test]
fn lbvh_refit_tracks_leaf_motion() {
    let mut sheet = sheet_with_n_spheres(2, 2.0);
    let bounds = SceneBounds::default();
    let mut tree = FlatLbvh::build_from_sheet(&sheet, bounds);
    let root_before = tree.nodes[tree.root.unwrap() as usize].aabb;

    sheet
        .set_transform(0, WorldTransformf64::identity_at([10.0, 0.0, 0.0]))
        .unwrap();
    sheet
        .set_transform(1, WorldTransformf64::identity_at([10.5, 0.0, 0.0]))
        .unwrap();
    assert!(tree.refit_from_sheet(&sheet));
    let root_after = tree.nodes[tree.root.unwrap() as usize].aabb;
    assert!(root_after.min[0] > root_before.min[0]);
    assert!(root_after.max[0] > root_before.max[0]);
    let pairs = collect_overlap_pairs(&tree);
    assert!(pairs.contains(&(0, 1)));
}

#[test]
fn lbvh_refit_rejects_topology_change() {
    let mut sheet = sheet_with_n_spheres(2, 2.0);
    let mut tree = FlatLbvh::build_from_sheet(&sheet, SceneBounds::default());
    // Drop collider readiness on leaf 0 → count mismatch.
    sheet.readiness[0] = ReadinessMask(ReadinessMask::ALLOCATED);
    assert!(!tree.refit_from_sheet(&sheet));

    // Grow leaf set → count mismatch.
    sheet = sheet_with_n_spheres(2, 2.0);
    tree.rebuild_from_sheet(&sheet, SceneBounds::default());
    let extra = sheet.alloc_row();
    sheet
        .set_transform(
            extra.row_id,
            WorldTransformf64::identity_at([4.0, 0.0, 0.0]),
        )
        .unwrap();
    sheet.colliders[extra.row_id as usize] = ColliderShape {
        shape_type: ColliderShape::SPHERE,
        extents: [0.4, 0.0, 0.0],
    };
    sheet.readiness[extra.row_id as usize] =
        ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
    assert!(!tree.refit_from_sheet(&sheet));
}

#[test]
fn lbvh_rebuild_reuses_capacity() {
    let sheet = sheet_with_n_spheres(8, 1.0);
    let mut tree = FlatLbvh::build_from_sheet(&sheet, SceneBounds::default());
    let cap = tree.nodes.capacity();
    let pairs_cap = tree.scratch_pairs.capacity();
    let radix_cap = tree.scratch_radix_keys.capacity();
    tree.rebuild_from_sheet(&sheet, SceneBounds::default());
    assert!(tree.nodes.capacity() >= cap);
    assert!(tree.scratch_pairs.capacity() >= pairs_cap);
    assert!(tree.scratch_radix_keys.capacity() >= radix_cap);
    assert_eq!(tree.leaf_node_indices.len(), 8);
}

fn assert_aabbs_unchanged(tree: &FlatLbvh, before: &[Aabb]) {
    assert_eq!(tree.nodes.len(), before.len());
    for (i, node) in tree.nodes.iter().enumerate() {
        assert_eq!(node.aabb.min, before[i].min);
        assert_eq!(node.aabb.max, before[i].max);
    }
}

#[test]
fn lbvh_refit_fail_leaves_tree_unmodified() {
    // Path A: sheet collider count ≠ leaf_count (early return).
    let mut sheet = sheet_with_n_spheres(2, 2.0);
    let mut tree = FlatLbvh::build_from_sheet(&sheet, SceneBounds::default());
    let before: Vec<Aabb> = tree.nodes.iter().map(|n| n.aabb).collect();
    sheet.readiness[0] = ReadinessMask(ReadinessMask::ALLOCATED);
    assert!(!tree.refit_from_sheet(&sheet));
    assert_aabbs_unchanged(&tree, &before);

    // Path B: counts match, but a tree leaf's row lost COLLIDER (validate loop).
    // Swap COLLIDER from row 0 onto a new row so sheet_colliders == leaf_count == 2.
    sheet = sheet_with_n_spheres(2, 2.0);
    tree.rebuild_from_sheet(&sheet, SceneBounds::default());
    let before: Vec<Aabb> = tree.nodes.iter().map(|n| n.aabb).collect();
    sheet.readiness[0] = ReadinessMask(ReadinessMask::ALLOCATED);
    let extra = sheet.alloc_row();
    sheet
        .set_transform(
            extra.row_id,
            WorldTransformf64::identity_at([4.0, 0.0, 0.0]),
        )
        .unwrap();
    sheet.colliders[extra.row_id as usize] = ColliderShape {
        shape_type: ColliderShape::SPHERE,
        extents: [0.4, 0.0, 0.0],
    };
    sheet.readiness[extra.row_id as usize] =
        ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
    let mut sheet_colliders = 0usize;
    for row in sheet.iter_active_rows() {
        if sheet.readiness[row as usize].is_ready(ReadinessMask::COLLIDER) {
            sheet_colliders += 1;
        }
    }
    assert_eq!(sheet_colliders, tree.leaf_node_indices.len());
    assert!(!tree.refit_from_sheet(&sheet));
    assert_aabbs_unchanged(&tree, &before);
}

/// Manual: `cargo test -p alchemy-shared-sim lbvh_build_timing -- --ignored --nocapture`
#[test]
#[ignore]
fn lbvh_build_timing_1024_4096() {
    use std::time::Instant;
    let bounds = SceneBounds::default();
    let mut rebuild_ms_by_n = [0.0f64; 2];
    for (slot, &n) in [1024usize, 4096usize].iter().enumerate() {
        let mut sheet = sheet_with_n_spheres(n, 0.5);
        let mut tree = FlatLbvh::default();
        let t0 = Instant::now();
        tree.rebuild_from_sheet(&sheet, bounds);
        let rebuild_ms = t0.elapsed().as_secs_f64() * 1000.0;
        rebuild_ms_by_n[slot] = rebuild_ms;

        for i in 0..n {
            let p = sheet.world_transforms[i].position;
            sheet
                .set_transform(
                    i as u32,
                    WorldTransformf64::identity_at([p[0] + 0.01, p[1], p[2]]),
                )
                .unwrap();
        }
        let t1 = Instant::now();
        assert!(tree.refit_from_sheet(&sheet));
        let refit_ms = t1.elapsed().as_secs_f64() * 1000.0;

        eprintln!("n={n}: rebuild={rebuild_ms:.3}ms refit={refit_ms:.3}ms");
        // Absolute: generous for debug/slow hosts, but far below O(n²) at 4096.
        assert!(
            rebuild_ms < 200.0,
            "rebuild n={n} took {rebuild_ms:.1}ms (expected O(n))"
        );
        assert!(
            refit_ms <= rebuild_ms * 2.0 + 1.0,
            "refit slower than rebuild unexpectedly"
        );
    }
    // Scaling: 4× n should not approach 16× time (O(n²)). Allow 10× headroom for noise.
    let ratio = rebuild_ms_by_n[1] / rebuild_ms_by_n[0].max(1e-9);
    eprintln!("rebuild scale 4096/1024 = {ratio:.2}×");
    assert!(
        ratio < 10.0,
        "rebuild time scaled {ratio:.1}× for 4× n (O(n²) would be ~16×)"
    );
}
