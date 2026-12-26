//! SIMD vs scalar parity for AABB overlap/merge.

use super::aabb::{aabb_merge, aabb_merge_scalar, aabb_overlaps, aabb_overlaps_scalar};
use crate::spatial::Aabb;

fn close3(a: [f32; 3], b: [f32; 3]) {
    for i in 0..3 {
        if a[i].is_nan() && b[i].is_nan() {
            continue;
        }
        assert!(
            (a[i] - b[i]).abs() <= 1e-6 || a[i] == b[i],
            "lane {i}: {} vs {}",
            a[i],
            b[i]
        );
    }
}

#[test]
fn aabb_overlap_matches_scalar_including_nan() {
    let a = Aabb {
        min: [0.0, 0.0, 0.0],
        max: [1.0, 1.0, 1.0],
    };
    let hit = Aabb {
        min: [0.5, 0.5, 0.5],
        max: [1.5, 1.5, 1.5],
    };
    let miss = Aabb {
        min: [2.0, 2.0, 2.0],
        max: [3.0, 3.0, 3.0],
    };
    let nan = Aabb {
        min: [f32::NAN, 0.0, 0.0],
        max: [1.0, 1.0, 1.0],
    };
    assert_eq!(aabb_overlaps(&a, &hit), aabb_overlaps_scalar(&a, &hit));
    assert_eq!(aabb_overlaps(&a, &miss), aabb_overlaps_scalar(&a, &miss));
    assert!(!aabb_overlaps(&a, &nan));
    assert_eq!(aabb_overlaps(&a, &nan), aabb_overlaps_scalar(&a, &nan));
}

#[test]
fn aabb_merge_matches_scalar_and_nan_precise() {
    let a = Aabb {
        min: [-1.0, 0.0, 2.0],
        max: [1.0, 3.0, 4.0],
    };
    let b = Aabb {
        min: [0.0, -2.0, 1.0],
        max: [2.0, 1.0, 5.0],
    };
    let m = aabb_merge(a, b);
    let s = aabb_merge_scalar(a, b);
    close3(m.min, s.min);
    close3(m.max, s.max);

    let nan = Aabb {
        min: [f32::NAN, 0.0, 0.0],
        max: [1.0, f32::NAN, 1.0],
    };
    let merged = aabb_merge(a, nan);
    let scalar = aabb_merge_scalar(a, nan);
    close3(merged.min, scalar.min);
    close3(merged.max, scalar.max);
}

fn ns_per(iters: u32, mut body: impl FnMut()) -> f64 {
    let t0 = std::time::Instant::now();
    for _ in 0..iters {
        body();
    }
    t0.elapsed().as_nanos() as f64 / f64::from(iters)
}

/// Release microbenchmark for s-1096 (ignored in normal `cargo test`).
///
/// Run: `cargo test -p alchemy-shared-sim --release -- --ignored --nocapture microbench`
#[test]
#[ignore]
fn microbench_aabb_overlap_and_merge() {
    use std::hint::black_box;

    let a = Aabb {
        min: [0.0, 0.0, 0.0],
        max: [1.0, 1.0, 1.0],
    };
    let b = Aabb {
        min: [0.5, 0.5, 0.5],
        max: [1.5, 1.5, 1.5],
    };
    let overlap_simd = ns_per(200_000, || {
        black_box(aabb_overlaps(black_box(&a), black_box(&b)));
    });
    let overlap_sc = ns_per(200_000, || {
        black_box(aabb_overlaps_scalar(black_box(&a), black_box(&b)));
    });
    let merge_simd = ns_per(200_000, || {
        black_box(aabb_merge(black_box(a), black_box(b)));
    });
    let merge_sc = ns_per(200_000, || {
        black_box(aabb_merge_scalar(black_box(a), black_box(b)));
    });

    println!(
        "s-1096 shared-sim release: overlap_simd={overlap_simd:.1}ns overlap_scalar={overlap_sc:.1}ns \
         merge_simd={merge_simd:.1}ns merge_scalar={merge_sc:.1}ns"
    );
}
