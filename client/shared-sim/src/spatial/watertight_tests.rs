use std::collections::BTreeSet;
use std::hint::black_box;
use std::time::Instant;

use super::*;
use crate::tape::{ColliderShape, EpochSheet, ReadinessMask, WorldTransformf64};

fn make_grid_sheet(n: usize) -> EpochSheet {
    let mut sheet = EpochSheet::with_capacity(n);
    let side = (n as f64).cbrt().ceil() as usize;
    for i in 0..n {
        let h = sheet.alloc_row();
        let x = (i % side) as f64 * 2.5;
        let y = ((i / side) % side) as f64 * 2.5;
        let z = (i / (side * side)) as f64 * 2.5;
        if let Err(err) = sheet.set_transform(h.row_id, WorldTransformf64::identity_at([x, y, z])) {
            panic!("set_transform failed for {i}: {err:?}");
        }
        sheet.colliders[h.row_id as usize] = ColliderShape::sphere(0.45);
        sheet.readiness[h.row_id as usize] =
            ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
    }
    sheet
}

fn brute_force_raycast(
    sheet: &EpochSheet,
    origin: [f32; 3],
    dir: [f32; 3],
    max_t: f32,
) -> Option<(u32, f32)> {
    let mut best: Option<(u32, f32)> = None;
    for row in sheet.iter_active_rows() {
        let idx = row as usize;
        if !sheet.readiness[idx].is_ready(ReadinessMask::COLLIDER) {
            continue;
        }
        if let Some(t) = ray_collider(
            origin,
            dir,
            &sheet.world_transforms[idx],
            &sheet.colliders[idx],
        ) {
            if t.is_finite() && t >= 0.0 && t <= max_t {
                if let Some((_, bt)) = best {
                    if t < bt {
                        best = Some((row, t));
                    }
                } else {
                    best = Some((row, t));
                }
            }
        }
    }
    best
}

#[test]
fn bvh2_node_and_pair_layout_and_alignment() {
    assert_eq!(std::mem::size_of::<Bvh2Node>(), 32);
    assert_eq!(std::mem::size_of::<Bvh2NodePair>(), 64);
    assert_eq!(std::mem::align_of::<Bvh2NodePair>(), 64);

    let sheet = make_grid_sheet(16);
    let tree = FlatLbvh::build_from_sheet(&sheet, SceneBounds::default());
    assert!(!tree.is_empty());
    assert_eq!(tree.leaf_count(), 16);
    // Every pair in the heap allocation must start on a 64B boundary.
    for pair in tree.pairs() {
        let addr = (pair as *const Bvh2NodePair) as usize;
        assert_eq!(addr % 64, 0, "Bvh2NodePair not 64B-aligned: addr={addr:#x}");
    }
}

#[test]
fn bvh2_edge_sizes_build_refit_overlaps_and_raycast_match_bruteforce() {
    for n in [0usize, 1, 2, 3, 7, 16, 65] {
        let mut sheet = EpochSheet::with_capacity(n.max(1));
        for i in 0..n {
            let h = sheet.alloc_row();
            // Spacing 0.7 with radius 0.45 produces deliberate neighbor overlaps.
            let x = (i % 5) as f64 * 0.7;
            let y = (i / 5) as f64 * 1.5;
            if let Err(err) =
                sheet.set_transform(h.row_id, WorldTransformf64::identity_at([x, y, 0.0]))
            {
                panic!("set_transform failed: {err:?}");
            }
            sheet.colliders[h.row_id as usize] = ColliderShape::sphere(0.45);
            sheet.readiness[h.row_id as usize] =
                ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
        }

        let mut tree = FlatLbvh::build_from_sheet(&sheet, SceneBounds::default());
        assert_eq!(tree.leaf_count(), n);
        assert_eq!(tree.is_empty(), n == 0);

        // Verify broadphase overlaps match brute-force AABB overlap set.
        let got_pairs: BTreeSet<(u32, u32)> = collect_overlap_pairs(&tree).into_iter().collect();
        let mut want_pairs = BTreeSet::new();
        for i in 0..n {
            let ai = collider_world_aabb(&sheet.world_transforms[i], &sheet.colliders[i]);
            for j in (i + 1)..n {
                let aj = collider_world_aabb(&sheet.world_transforms[j], &sheet.colliders[j]);
                if ai.overlaps(&aj) {
                    want_pairs.insert((i as u32, j as u32));
                }
            }
        }
        assert_eq!(got_pairs, want_pairs, "overlap mismatch for n={n}");

        // Verify raycast matches brute-force on several directions.
        let rays = [
            ([-5.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
            ([10.0, 1.5, 0.0], [-1.0, 0.0, 0.0]),
            ([0.7, 0.0, -5.0], [0.0, 0.0, 1.0]),
            ([-3.0, -2.0, -4.0], [0.6, 0.4, 0.7]),
        ];
        for (origin, dir) in rays {
            let got = raycast(&tree, &sheet, origin, dir, 100.0);
            let want = brute_force_raycast(&sheet, origin, dir, 100.0);
            match (got, want) {
                (Some(g), Some((w_row, w_t))) => {
                    assert!(
                        (g.t - w_t).abs() < 1e-4,
                        "n={n} t mismatch: got {} (row {}) want {w_t} (row {w_row})",
                        g.t,
                        g.row_id
                    );
                }
                (None, None) => {}
                (g, w) => panic!("n={n} raycast mismatch: got {g:?} want {w:?}"),
            }
        }

        // Move every leaf and verify refit succeeds and stays accurate.
        for i in 0..n {
            let p = sheet.world_transforms[i].position;
            if let Err(err) = sheet.set_transform(
                i as u32,
                WorldTransformf64::identity_at([p[0] + 3.0, p[1], p[2] + 1.0]),
            ) {
                panic!("set_transform refit failed: {err:?}");
            }
        }
        assert!(tree.refit_from_sheet(&sheet), "refit failed for n={n}");
        let got_after = raycast(&tree, &sheet, [-5.0, 0.0, 1.0], [1.0, 0.0, 0.0], 100.0);
        let want_after = brute_force_raycast(&sheet, [-5.0, 0.0, 1.0], [1.0, 0.0, 0.0], 100.0);
        assert_eq!(got_after.is_some(), want_after.is_some(), "n={n}");
    }
}

#[test]
fn watertight_aabb_axis_parallel_signed_zero_and_grazing_boundaries() {
    let aabb = Aabb {
        min: [1.0, 0.0, -1.0],
        max: [2.0, 1.0, 0.0],
    };

    // Exact boundary grazing with +0.0 and -0.0 axis-parallel directions.
    let zero_variants = [0.0f32, -0.0f32];
    for &dy in &zero_variants {
        for &dz in &zero_variants {
            // Exact edge y=0.0, z=0.0
            let hit_edge = ray_aabb_watertight([0.0, 0.0, 0.0], [1.0, dy, dz], &aabb, 10.0);
            assert!(
                hit_edge.is_some_and(|t| (t - 1.0).abs() < 1e-6),
                "dy={dy:?} dz={dz:?} got {hit_edge:?}"
            );
            // Exact upper corner y=1.0, z=0.0
            let hit_corner = ray_aabb_watertight([0.0, 1.0, 0.0], [1.0, dy, dz], &aabb, 10.0);
            assert!(
                hit_corner.is_some_and(|t| (t - 1.0).abs() < 1e-6),
                "corner dy={dy:?} dz={dz:?} got {hit_corner:?}"
            );
            // Outside by 1e-4 must miss
            let miss = ray_aabb_watertight([0.0, 1.0001, 0.0], [1.0, dy, dz], &aabb, 10.0);
            assert!(miss.is_none());
        }
    }

    // Subnormal direction component whose reciprocal overflows to infinity.
    let subnormal_hit = ray_aabb_watertight([0.0, 0.0, 0.0], [1.0, 1e-42, -1e-42], &aabb, 10.0);
    assert!(subnormal_hit.is_some());

    // Grazing diagonal ray aimed exactly at corner (1.0, 0.0, 0.0) from distant origin.
    for scale in [1.0f32, 17.0, 1_000.0, 50_000.0] {
        let target = [1.0f32, 0.0, 0.0];
        let dir = [0.577_350_26, 0.577_350_26, 0.577_350_26];
        let origin = [
            target[0] - dir[0] * scale,
            target[1] - dir[1] * scale,
            target[2] - dir[2] * scale,
        ];
        let hit = ray_aabb_watertight(origin, dir, &aabb, scale * 2.0);
        assert!(
            hit.is_some(),
            "diagonal corner grazing missed at scale={scale}"
        );
    }

    // Shared face between two adjacent AABBs: rays along the shared seam must never leak.
    let left_box = Aabb {
        min: [-1.0, 0.0, 0.0],
        max: [0.0, 1.0, 1.0],
    };
    let right_box = Aabb {
        min: [0.0, 0.0, 0.0],
        max: [1.0, 1.0, 1.0],
    };
    for k in 0..=32 {
        let y = k as f32 / 32.0;
        let hit_l = ray_aabb_watertight([0.0, y, -5.0], [-0.0, 0.0, 1.0], &left_box, 20.0);
        let hit_r = ray_aabb_watertight([0.0, y, -5.0], [0.0, -0.0, 1.0], &right_box, 20.0);
        assert!(
            hit_l.is_some() && hit_r.is_some(),
            "shared seam leak at y={y}: left={hit_l:?} right={hit_r:?}"
        );
    }
}

#[test]
fn watertight_triangle_shared_edge_never_leaks() {
    // Two triangles forming a unit square on z = 0 sharing diagonal (0,0,0) -> (1,1,0).
    let v0 = [0.0, 0.0, 0.0];
    let v1 = [1.0, 0.0, 0.0];
    let v2 = [1.0, 1.0, 0.0];
    let v3 = [0.0, 1.0, 0.0];

    let origins = [
        [0.0, 0.0, -5.0],
        [0.5, 0.5, 5.0],
        [-13.7, 7.3, -100.0],
        [250.0, -180.0, 500.0],
        [0.333_333_34, 0.666_666_7, -1_000.0],
    ];

    let mut tested = 0usize;
    // Strictly interior points along the shared diagonal (0 < s < 1); outer corners
    // s=0 and s=1 sit on the open exterior boundary and are covered by the closed vertex fan test.
    for origin in origins {
        for step in 1..64 {
            let s = step as f32 / 64.0;
            let target = [s, s, 0.0];
            let dir = [
                target[0] - origin[0],
                target[1] - origin[1],
                target[2] - origin[2],
            ];
            let Some(ray) = WatertightRay::new(origin, dir) else {
                panic!("expected valid ray from {origin:?} to {target:?}");
            };
            let h1 = ray.intersect_triangle(v0, v1, v2, 10.0);
            let h2 = ray.intersect_triangle(v0, v2, v3, 10.0);
            assert!(
                h1.is_some() || h2.is_some(),
                "shared diagonal leaked: origin={origin:?} s={s}"
            );
            tested += 1;
        }
    }
    assert!(tested > 300);
}

#[test]
fn watertight_triangle_shared_vertex_fan_never_leaks() {
    // 8-triangle fan sharing the center vertex (0.125, -0.25, 0.5).
    let center = [0.125f32, -0.25, 0.5];
    let n = 8usize;
    let mut ring = Vec::with_capacity(n);
    for i in 0..n {
        let ang = (i as f32) * std::f32::consts::TAU / (n as f32);
        ring.push([center[0] + ang.cos(), center[1] + ang.sin(), center[2]]);
    }

    // Shoot rays from many oblique directions directly through the shared center vertex.
    for i in 0..72 {
        let phi = (i as f32) * std::f32::consts::TAU / 72.0;
        for dist in [2.0f32, 37.0, 2_500.0] {
            let dir = [phi.cos() * 0.6, phi.sin() * 0.6, 0.8];
            let origin = [
                center[0] - dir[0] * dist,
                center[1] - dir[1] * dist,
                center[2] - dir[2] * dist,
            ];
            let Some(ray) = WatertightRay::new(origin, dir) else {
                panic!("expected valid ray");
            };
            let any_hit = (0..n).any(|k| {
                let a = ring[k];
                let b = ring[(k + 1) % n];
                ray.intersect_triangle(center, a, b, dist * 2.0).is_some()
            });
            assert!(
                any_hit,
                "shared vertex fan leaked at i={i} dist={dist} origin={origin:?} dir={dir:?}"
            );
        }
    }
}

#[test]
fn watertight_triangle_barycentric_double_sided_and_degenerate() {
    let v0 = [0.0, 0.0, 0.0];
    let v1 = [2.0, 0.0, 0.0];
    let v2 = [0.0, 2.0, 0.0];

    // Front side hit.
    let Some(hit_front) =
        ray_triangle_watertight([0.5, 0.5, -4.0], [0.0, 0.0, 1.0], v0, v1, v2, 10.0)
    else {
        panic!("expected front hit");
    };
    assert!((hit_front.t - 4.0).abs() < 1e-5);
    let [bu, bv, bw] = hit_front.barycentric;
    assert!((bu + bv + bw - 1.0).abs() < 1e-5);
    assert!((bu - 0.5).abs() < 1e-5);
    assert!((bv - 0.25).abs() < 1e-5);
    assert!((bw - 0.25).abs() < 1e-5);

    // Back side hit (double-sided).
    let Some(hit_back) =
        ray_triangle_watertight([0.5, 0.5, 4.0], [0.0, 0.0, -1.0], v0, v1, v2, 10.0)
    else {
        panic!("expected back hit");
    };
    assert!((hit_back.t - 4.0).abs() < 1e-5);

    // Beyond t_max misses.
    assert!(ray_triangle_watertight([0.5, 0.5, -4.0], [0.0, 0.0, 1.0], v0, v1, v2, 3.5).is_none());
    // Behind ray misses.
    assert!(ray_triangle_watertight([0.5, 0.5, 4.0], [0.0, 0.0, 1.0], v0, v1, v2, 10.0).is_none());
    // Degenerate collinear triangle misses.
    assert!(ray_triangle_watertight(
        [0.5, 0.0, -2.0],
        [0.0, 0.0, 1.0],
        v0,
        [1.0, 0.0, 0.0],
        v1,
        10.0
    )
    .is_none());
}

#[test]
fn watertight_fail_closed_on_non_finite_zero_dir_and_negative_tmax() {
    let aabb = Aabb::from_center_half([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
    let v0 = [-1.0, -1.0, 0.0];
    let v1 = [1.0, -1.0, 0.0];
    let v2 = [0.0, 1.0, 0.0];

    let bad_rays = [
        ([0.0, 0.0, -5.0], [0.0, 0.0, 0.0]),
        ([0.0, 0.0, -5.0], [-0.0, 0.0, -0.0]),
        ([f32::NAN, 0.0, -5.0], [0.0, 0.0, 1.0]),
        ([f32::INFINITY, 0.0, -5.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, -5.0], [f32::NAN, 0.0, 1.0]),
        ([0.0, 0.0, -5.0], [0.0, f32::NEG_INFINITY, 1.0]),
        ([0.0, 0.0, -5.0], [1e-42, 0.0, 0.0]),
    ];

    let sheet = make_grid_sheet(4);
    let tree = FlatLbvh::build_from_sheet(&sheet, SceneBounds::default());

    for (origin, dir) in bad_rays {
        assert!(WatertightRay::new(origin, dir).is_none());
        assert!(ray_aabb_watertight(origin, dir, &aabb, 10.0).is_none());
        assert!(ray_aabb(origin, dir, &aabb).is_none());
        assert!(ray_triangle_watertight(origin, dir, v0, v1, v2, 10.0).is_none());
        assert!(raycast(&tree, &sheet, origin, dir, 10.0).is_none());
    }

    // Negative and non-finite t_max fail-closed.
    for bad_tmax in [-0.001, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(ray_aabb_watertight([0.0, 0.0, -5.0], [0.0, 0.0, 1.0], &aabb, bad_tmax).is_none());
        assert!(
            ray_triangle_watertight([0.0, 0.0, -5.0], [0.0, 0.0, 1.0], v0, v1, v2, bad_tmax)
                .is_none()
        );
        assert!(raycast(&tree, &sheet, [0.0, 0.0, -5.0], [0.0, 0.0, 1.0], bad_tmax).is_none());
    }

    // Inverted / non-finite AABB fail-closed.
    let bad_aabbs = [
        Aabb {
            min: [2.0, 0.0, 0.0],
            max: [1.0, 1.0, 1.0],
        },
        Aabb {
            min: [f32::NAN, 0.0, 0.0],
            max: [1.0, 1.0, 1.0],
        },
        Aabb {
            min: [-1.0, 0.0, 0.0],
            max: [1.0, f32::INFINITY, 1.0],
        },
    ];
    for bad_aabb in bad_aabbs {
        assert!(ray_aabb_watertight([0.0, 0.0, -5.0], [0.0, 0.0, 1.0], &bad_aabb, 10.0).is_none());
    }

    // Non-finite triangle vertices fail-closed.
    assert!(ray_triangle_watertight(
        [0.0, 0.0, -5.0],
        [0.0, 0.0, 1.0],
        [f32::NAN, 0.0, 0.0],
        v1,
        v2,
        10.0
    )
    .is_none());
    assert!(ray_triangle_watertight(
        [0.0, 0.0, -5.0],
        [0.0, 0.0, 1.0],
        v0,
        v1,
        [0.0, f32::INFINITY, 0.0],
        10.0
    )
    .is_none());
}

/// Release-mode raycast benchmark (1,024 / 4,096 elements) comparing 64B-pair BVH2
/// against brute-force scan.
///
/// Manual: `cargo test --release -p alchemy-shared-sim bvh2_raycast_bench_1024_4096 -- --ignored --nocapture`
#[test]
#[ignore]
fn bvh2_raycast_bench_1024_4096() {
    const RAY_COUNT: usize = 2048;
    let bounds = SceneBounds::default();

    for n in [1024usize, 4096usize] {
        let sheet = make_grid_sheet(n);
        let side = (n as f64).cbrt().ceil() as f32 * 2.5;
        let tree = FlatLbvh::build_from_sheet(&sheet, bounds);

        // Deterministic ray batch crossing the 3D grid from multiple sides.
        let mut rays = Vec::with_capacity(RAY_COUNT);
        for i in 0..RAY_COUNT {
            let u = ((i * 73) % 97) as f32 / 97.0;
            let v = ((i * 41) % 89) as f32 / 89.0;
            let origin = [-5.0, u * side, v * side];
            let dir = [1.0, (v - 0.5) * 0.25, (u - 0.5) * 0.25];
            rays.push((origin, dir));
        }

        // Warm-up + correctness spot-check on first 16 rays.
        for &(o, d) in rays.iter().take(16) {
            let bvh_hit = raycast(&tree, &sheet, o, d, 1000.0);
            let bf_hit = brute_force_raycast(&sheet, o, d, 1000.0);
            assert_eq!(bvh_hit.is_some(), bf_hit.is_some(), "n={n}");
        }

        let t0 = Instant::now();
        let mut bvh_hits = 0usize;
        for &(o, d) in &rays {
            if black_box(raycast(&tree, &sheet, o, d, 1000.0)).is_some() {
                bvh_hits += 1;
            }
        }
        let bvh_us = t0.elapsed().as_secs_f64() * 1e6;

        let t1 = Instant::now();
        let mut bf_hits = 0usize;
        for &(o, d) in &rays {
            if black_box(brute_force_raycast(&sheet, o, d, 1000.0)).is_some() {
                bf_hits += 1;
            }
        }
        let bf_us = t1.elapsed().as_secs_f64() * 1e6;

        assert_eq!(bvh_hits, bf_hits, "hit count mismatch for n={n}");
        let per_ray_ns = (bvh_us * 1000.0) / (RAY_COUNT as f64);
        let speedup = bf_us / bvh_us.max(1e-6);
        eprintln!(
            "n={n}: bvh2_raycast={bvh_us:.1}us ({per_ray_ns:.0}ns/ray, hits={bvh_hits}/{RAY_COUNT}) vs brute_force={bf_us:.1}us (speedup={speedup:.1}x)"
        );
    }
}
