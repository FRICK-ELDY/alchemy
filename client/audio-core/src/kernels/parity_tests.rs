//! Scalar vs dispatched kernel parity (remainder lengths, NaN/Inf, limiter bounds).

#[cfg(not(feature = "simd"))]
use super::distance::distances_batch;
use super::distance::distances_batch_scalar;
use super::limit::{
    apply_gains_clamp, apply_gains_clamp_scalar, sanitize_nonfinite, sanitize_nonfinite_scalar,
};
use super::mix::{
    apply_master, apply_master_scalar, mix_peer_accumulate, mix_peer_accumulate_scalar,
};
use crate::spatial::SpatialConfig;

fn ulp_close(a: f32, b: f32) -> bool {
    if a == b {
        return true;
    }
    if !a.is_finite() || !b.is_finite() {
        return a.to_bits() == b.to_bits()
            || (a.is_infinite() && b.is_infinite() && a.signum() == b.signum());
    }
    (a - b).abs() <= 8.0 * f32::EPSILON * a.abs().max(b.abs()).max(1.0)
}

#[test]
fn mix_peer_matches_scalar_including_tail_and_nonfinite() {
    let mut samples: Vec<f32> = (0..13).map(|i| (i as f32) * 0.07 - 0.4).collect();
    samples[2] = f32::NAN;
    samples[5] = f32::INFINITY;
    samples[8] = f32::NEG_INFINITY;
    samples[11] = 3.0e38;
    let mut simd_l = vec![0.1f32; 13];
    let mut simd_r = vec![-0.05f32; 13];
    let mut sc_l = simd_l.clone();
    let mut sc_r = simd_r.clone();
    let n_simd = mix_peer_accumulate(&samples, 0.2, 0.3, 0.01, -0.02, &mut simd_l, &mut simd_r);
    let n_sc = mix_peer_accumulate_scalar(&samples, 0.2, 0.3, 0.01, -0.02, &mut sc_l, &mut sc_r);
    assert_eq!(n_simd, n_sc);
    assert_eq!(n_sc, 3);
    for i in 0..13 {
        assert!(
            ulp_close(simd_l[i], sc_l[i]),
            "L[{i}] {} vs {}",
            simd_l[i],
            sc_l[i]
        );
        assert!(
            ulp_close(simd_r[i], sc_r[i]),
            "R[{i}] {} vs {}",
            simd_r[i],
            sc_r[i]
        );
    }
}

#[test]
fn mix_peer_960_frame_matches_scalar() {
    let samples: Vec<f32> = (0..960).map(|i| ((i as f32) * 0.01).sin() * 0.4).collect();
    let mut simd_l = vec![0.0f32; 960];
    let mut simd_r = vec![0.0f32; 960];
    let mut sc_l = vec![0.0f32; 960];
    let mut sc_r = vec![0.0f32; 960];
    mix_peer_accumulate(
        &samples,
        0.0,
        0.0,
        1.0 / 960.0,
        0.5 / 960.0,
        &mut simd_l,
        &mut simd_r,
    );
    mix_peer_accumulate_scalar(
        &samples,
        0.0,
        0.0,
        1.0 / 960.0,
        0.5 / 960.0,
        &mut sc_l,
        &mut sc_r,
    );
    for i in 0..960 {
        assert!(
            ulp_close(simd_l[i], sc_l[i]),
            "L[{i}] {} vs {}",
            simd_l[i],
            sc_l[i]
        );
        assert!(
            ulp_close(simd_r[i], sc_r[i]),
            "R[{i}] {} vs {}",
            simd_r[i],
            sc_r[i]
        );
    }
}

#[test]
fn master_gain_matches_scalar() {
    let mut simd_l: Vec<f32> = (0..11).map(|i| i as f32 * 0.1).collect();
    let mut simd_r: Vec<f32> = (0..11).map(|i| -(i as f32) * 0.05).collect();
    let mut sc_l = simd_l.clone();
    let mut sc_r = simd_r.clone();
    apply_master(1.5, &mut simd_l, &mut simd_r);
    apply_master_scalar(1.5, &mut sc_l, &mut sc_r);
    assert_eq!(simd_l, sc_l);
    assert_eq!(simd_r, sc_r);
}

#[test]
fn sanitize_matches_scalar() {
    let mut a = vec![
        0.1,
        f32::NAN,
        f32::INFINITY,
        -0.2,
        f32::NEG_INFINITY,
        0.3,
        0.4,
    ];
    let mut b = a.clone();
    assert_eq!(
        sanitize_nonfinite(&mut a),
        sanitize_nonfinite_scalar(&mut b)
    );
    assert_eq!(a, b);
}

#[test]
fn apply_gains_clamp_matches_scalar() {
    let mut a = vec![0.2, -0.9, 1.5, f32::NAN, 0.0, -2.0, 0.4];
    // sanitize first so clamp parity is on finite values
    sanitize_nonfinite_scalar(&mut a);
    let mut b = a.clone();
    let gains = [1.0, 1.0, 0.5, 1.0, 1.0, 0.25, 2.0];
    let ea = apply_gains_clamp(&mut a, &gains, 0.891_250_9);
    let eb = apply_gains_clamp_scalar(&mut b, &gains, 0.891_250_9);
    assert_eq!(ea, eb);
    for i in 0..a.len() {
        assert!(ulp_close(a[i], b[i]), "{} vs {}", a[i], b[i]);
        assert!(a[i].is_finite() && a[i].abs() <= 0.891_250_9 + 1e-6);
    }
}

#[test]
fn distances_batch_matches_scalar_and_nan_fails_closed() {
    let listener = [0.0, 1.6, 0.0];
    let peers = [
        [0.0, 1.6, 0.0],
        [1.0, 1.6, 0.0],
        [f32::NAN, 0.0, 0.0],
        [0.0, 1.6, -3.0],
        [2.0, 1.6, 2.0],
    ];
    let mut simd = [0.0f32; 5];
    let mut scalar = [0.0f32; 5];
    #[cfg(feature = "simd")]
    super::distance::distances_batch_simd_for_test(listener, &peers, &mut simd);
    #[cfg(not(feature = "simd"))]
    distances_batch(listener, &peers, &mut simd);
    distances_batch_scalar(listener, &peers, &mut scalar);
    for i in 0..5 {
        if scalar[i].is_infinite() {
            assert!(simd[i].is_infinite());
        } else {
            assert!(
                ulp_close(simd[i], scalar[i]),
                "{} vs {}",
                simd[i],
                scalar[i]
            );
        }
    }
    let mut gains = [0.0f32; 5];
    super::distance::attenuate_distances(&SpatialConfig::default(), &scalar, &mut gains);
    assert_eq!(gains[2], 0.0);
    assert!((gains[0] - 1.0).abs() < 1e-6);
}

#[test]
fn clamp_nan_sample_matches_scalar_and_finite_stays_bounded() {
    // SIMD clamp must match scalar `f32::clamp`: a NaN sample stays NaN; finite samples bound.
    let mut simd = [f32::NAN, 0.25, 2.0, -2.0];
    let mut scalar = simd;
    let gains = [1.0f32; 4];
    apply_gains_clamp(&mut simd, &gains, 0.891_250_9);
    apply_gains_clamp_scalar(&mut scalar, &gains, 0.891_250_9);
    assert!(simd[0].is_nan() && scalar[0].is_nan());
    for i in 1..4 {
        assert!(
            ulp_close(simd[i], scalar[i]),
            "{} vs {}",
            simd[i],
            scalar[i]
        );
        assert!(simd[i].is_finite() && simd[i].abs() <= 0.891_250_9 + 1e-6);
    }
}
