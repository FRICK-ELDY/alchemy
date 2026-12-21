//! Deterministic test vectors for `FrameDelta` FlatBuffers golden files and fuzz seeds (s-897).

use alchemy_protocol_fb::{EntityPose, Quatd, Rgba32, Vec3d, VisualOverride};
use ed25519_dalek::SigningKey;
use flatbuffers::FlatBufferBuilder;

use super::encode::{encode_signed_frame_delta_into, FrameDeltaInput};
use super::envelope::FrameDeltaError;

/// Fixed Ed25519 seed for `protocol/testdata/frame_delta/` golden vectors.
pub const SEED: [u8; 32] = [0x46; 32];

/// Deterministic host signing key for golden vectors.
pub fn key() -> SigningKey {
    SigningKey::from_bytes(&SEED)
}

/// Sample pose 1 (entity id 7, root slot 1).
pub fn sample_pose_primary() -> EntityPose {
    EntityPose::new(
        7,
        1,
        &Vec3d::new(1.5, 2.25, -3.75),
        &Quatd::new(0.0, 0.0, 0.0, 1.0),
        &Vec3d::new(1.0, 1.0, 1.0),
        &Rgba32::new(0.25, 0.5, 0.75, 1.0),
    )
}

/// Sample pose 2 (entity id 42, unheld).
pub fn sample_pose_secondary() -> EntityPose {
    EntityPose::new(
        42,
        0,
        &Vec3d::new(-10.0, 0.5, 8.125),
        &Quatd::new(
            0.0,
            core::f64::consts::FRAC_1_SQRT_2,
            0.0,
            core::f64::consts::FRAC_1_SQRT_2,
        ),
        &Vec3d::new(2.0, 1.5, 0.5),
        &Rgba32::new(1.0, 0.8, 0.2, 0.9),
    )
}

/// Sample visual overrides (LightIntensity + MaterialEmissive).
pub fn sample_visual_overrides() -> [VisualOverride; 2] {
    [
        VisualOverride::new(1001, 1, 3.5, 0.0, 0.0),
        VisualOverride::new(2002, 2, 0.1, 0.6, 0.9),
    ]
}

/// Encode the deterministic minimal signed `FrameDelta` envelope (no vectors).
pub fn encode_minimal_envelope() -> Result<Vec<u8>, FrameDeltaError> {
    let mut builder = FlatBufferBuilder::with_capacity(256);
    let mut out = Vec::with_capacity(256);
    let input = FrameDeltaInput {
        tick: 1,
        host_time_ms: 1_700_000_000_000,
        sim_tick: 1,
        scene_rev: 1,
        redundancy: 1,
        upserts: &[],
        removes: &[],
        acked_intent_seq: &[],
        visual_overrides: &[],
    };
    encode_signed_frame_delta_into(&key(), &mut builder, &input, &mut out)?;
    Ok(out)
}

/// Encode the deterministic full signed `FrameDelta` envelope (upserts, removes, acked, overrides).
pub fn encode_full_envelope() -> Result<Vec<u8>, FrameDeltaError> {
    let upserts = [sample_pose_primary(), sample_pose_secondary()];
    let removes = [99u32, 100u32];
    let acked = [10u64, 0u64, 42u64];
    let overrides = sample_visual_overrides();
    let input = FrameDeltaInput {
        tick: 42,
        host_time_ms: 1_700_000_001_234,
        sim_tick: 84,
        scene_rev: 7,
        redundancy: 2,
        upserts: &upserts,
        removes: &removes,
        acked_intent_seq: &acked,
        visual_overrides: &overrides,
    };
    let mut builder = FlatBufferBuilder::with_capacity(1024);
    let mut out = Vec::with_capacity(1024);
    encode_signed_frame_delta_into(&key(), &mut builder, &input, &mut out)?;
    Ok(out)
}
