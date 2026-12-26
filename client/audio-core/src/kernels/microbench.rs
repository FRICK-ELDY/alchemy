//! Release microbenchmarks for s-1096 (ignored in normal `cargo test`).
//!
//! Run: `cargo test -p alchemy-audio-core --release --features simd -- --ignored --nocapture microbench`

use std::hint::black_box;
use std::time::Instant;

use super::distance::{distances_batch, distances_batch_scalar};
use super::limit::{apply_gains_clamp, apply_gains_clamp_scalar};
use super::mix::{mix_peer_accumulate, mix_peer_accumulate_scalar};

fn ns_per(iters: u32, mut body: impl FnMut()) -> f64 {
    let t0 = Instant::now();
    for _ in 0..iters {
        body();
    }
    t0.elapsed().as_nanos() as f64 / f64::from(iters)
}

#[test]
#[ignore]
fn microbench_mix_limiter_distance() {
    const N: usize = 960;
    const PEERS: usize = 256;
    let samples: Vec<f32> = (0..N).map(|i| ((i as f32) * 0.01).sin() * 0.4).collect();
    let mut out_l = vec![0.0f32; N];
    let mut out_r = vec![0.0f32; N];
    let mut buf = vec![0.2f32; N];
    let gains = vec![0.9f32; N];
    let listener = [0.0, 1.6, 0.0];
    let peers: Vec<[f32; 3]> = (0..PEERS)
        .map(|i| [i as f32 * 0.25, 1.6, -(i as f32) * 0.1])
        .collect();
    let mut dist = vec![0.0f32; PEERS];

    let mix_disp = ns_per(4_000, || {
        mix_peer_accumulate(
            black_box(&samples),
            0.0,
            0.0,
            1.0 / N as f32,
            0.5 / N as f32,
            &mut out_l,
            &mut out_r,
        );
        black_box(&out_l);
    });
    let mix_sc = ns_per(4_000, || {
        mix_peer_accumulate_scalar(
            black_box(&samples),
            0.0,
            0.0,
            1.0 / N as f32,
            0.5 / N as f32,
            &mut out_l,
            &mut out_r,
        );
        black_box(&out_l);
    });
    let lim_disp = ns_per(8_000, || {
        apply_gains_clamp(black_box(&mut buf), &gains, 0.891_250_9);
        black_box(&buf);
    });
    let lim_sc = ns_per(8_000, || {
        apply_gains_clamp_scalar(black_box(&mut buf), &gains, 0.891_250_9);
        black_box(&buf);
    });
    let dist_disp = ns_per(20_000, || {
        distances_batch(listener, black_box(&peers), &mut dist);
        black_box(&dist);
    });
    let dist_sc = ns_per(20_000, || {
        distances_batch_scalar(listener, black_box(&peers), &mut dist);
        black_box(&dist);
    });

    use crate::limiter::LimiterConfig;
    use crate::mixer::{Mixer, MixerConfig, PeerFrame, PeerMixParams};
    use crate::spatial::SpatialGains;
    let mut mixer = Mixer::new(
        MixerConfig {
            frame_len: N,
            max_peers: 16,
        },
        LimiterConfig::default(),
    );
    let frames: Vec<PeerFrame<'_>> = (0..16)
        .map(|slot| PeerFrame {
            slot,
            samples: &samples,
            params: PeerMixParams {
                user_volume: 1.0,
                spatial: SpatialGains {
                    distance_m: 1.0,
                    distance_gain: 1.0,
                    left: 0.7,
                    right: 0.7,
                },
                shield_gain: 1.0,
                muted: false,
            },
        })
        .collect();
    let mix_frame = ns_per(2_000, || {
        let _ = mixer.mix_frame(black_box(&frames), 1.0, &mut out_l, &mut out_r);
        black_box(&out_l);
    });

    println!(
        "s-1096 audio-core release: mix_dispatch={mix_disp:.0}ns mix_scalar={mix_sc:.0}ns \
         limiter_dispatch={lim_disp:.0}ns limiter_scalar={lim_sc:.0}ns \
         dist_dispatch={dist_disp:.0}ns dist_scalar={dist_sc:.0}ns \
         mix_frame_16peers={mix_frame:.0}ns simd_feature={}",
        cfg!(feature = "simd")
    );
}
