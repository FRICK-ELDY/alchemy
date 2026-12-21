use alchemy_protocol_fb::{
    finish_frame_delta_buffer, EntityPose, FrameDelta, FrameDeltaArgs, Quatd, Rgba32, Vec3d,
    VisualOverride,
};
use ed25519_dalek::{Signer, SigningKey};
use flatbuffers::FlatBufferBuilder;

use crate::decode_limits::MAX_FRAME_BYTES;
use crate::{Entity, VolatileVisualOverride};

use super::envelope::{
    FrameDeltaError, FRAME_DELTA_DOMAIN, FRAME_DELTA_HEADER_LEN, FRAME_DELTA_SIG_LEN,
};

/// Convert a Protobuf [`Entity`] into a fixed-size FlatBuffers [`EntityPose`] (104B).
#[inline]
pub fn entity_to_pose(e: &Entity) -> EntityPose {
    EntityPose::new(
        e.id,
        e.holder,
        &Vec3d::new(e.x, e.y, e.z),
        &Quatd::new(e.qx, e.qy, e.qz, e.qw),
        &Vec3d::new(e.sx, e.sy, e.sz),
        &Rgba32::new(e.r, e.g, e.b, e.a),
    )
}

/// Convert a Protobuf [`VolatileVisualOverride`] into a fixed-size FlatBuffers [`VisualOverride`] (24B).
#[inline]
pub fn visual_override_from_proto(v: &VolatileVisualOverride) -> VisualOverride {
    VisualOverride::new(v.component_id, v.kind, v.v0, v.v1, v.v2)
}

/// Borrowed input for building a `FrameDelta` FlatBuffers payload without owned allocations.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameDeltaInput<'a> {
    pub tick: u64,
    pub host_time_ms: u64,
    pub sim_tick: u64,
    pub scene_rev: u64,
    pub redundancy: u32,
    pub upserts: &'a [EntityPose],
    pub removes: &'a [u32],
    pub acked_intent_seq: &'a [u64],
    pub visual_overrides: &'a [VisualOverride],
}

/// Build a `FrameDelta` FlatBuffers payload into a caller-owned `FlatBufferBuilder`.
///
/// Resets `builder` before writing so steady-state calls perform zero heap allocations once
/// `builder` has been warmed up to the peak frame size.
pub fn build_frame_delta_payload<'b>(
    builder: &'b mut FlatBufferBuilder<'_>,
    input: &FrameDeltaInput<'_>,
) -> &'b [u8] {
    builder.reset();

    let upserts = if input.upserts.is_empty() {
        None
    } else {
        Some(builder.create_vector(input.upserts))
    };
    let removes = if input.removes.is_empty() {
        None
    } else {
        Some(builder.create_vector(input.removes))
    };
    let acked_intent_seq = if input.acked_intent_seq.is_empty() {
        None
    } else {
        Some(builder.create_vector(input.acked_intent_seq))
    };
    let visual_overrides = if input.visual_overrides.is_empty() {
        None
    } else {
        Some(builder.create_vector(input.visual_overrides))
    };

    let root = FrameDelta::create(
        builder,
        &FrameDeltaArgs {
            tick: input.tick,
            host_time_ms: input.host_time_ms,
            sim_tick: input.sim_tick,
            scene_rev: input.scene_rev,
            redundancy: input.redundancy,
            upserts,
            removes,
            acked_intent_seq,
            visual_overrides,
        },
    );
    finish_frame_delta_buffer(builder, root);
    builder.finished_data()
}

/// Wrap `fb_payload` into `[host_sig(64B) || domain_hdr(8B) || fb_payload]` in a reused buffer.
///
/// `out` is cleared on entry (and remains empty on error). Zero heap allocations once `out` has
/// capacity `>= FRAME_DELTA_HEADER_LEN + fb_payload.len()`.
pub fn sign_frame_delta_into(
    key: &SigningKey,
    fb_payload: &[u8],
    out: &mut Vec<u8>,
) -> Result<(), FrameDeltaError> {
    out.clear();
    let total = FRAME_DELTA_HEADER_LEN.saturating_add(fb_payload.len());
    if total > MAX_FRAME_BYTES {
        return Err(FrameDeltaError::PayloadTooLarge {
            len: total,
            max: MAX_FRAME_BYTES,
        });
    }

    out.extend_from_slice(&[0u8; FRAME_DELTA_SIG_LEN]);
    out.extend_from_slice(&FRAME_DELTA_DOMAIN);
    out.extend_from_slice(fb_payload);

    let sig = key.sign(&out[FRAME_DELTA_SIG_LEN..]).to_bytes();
    out[..FRAME_DELTA_SIG_LEN].copy_from_slice(&sig);
    Ok(())
}

/// Build and sign a `FrameDelta` envelope into caller-owned reusable buffers.
pub fn encode_signed_frame_delta_into(
    key: &SigningKey,
    builder: &mut FlatBufferBuilder<'_>,
    input: &FrameDeltaInput<'_>,
    out: &mut Vec<u8>,
) -> Result<(), FrameDeltaError> {
    let payload = build_frame_delta_payload(builder, input);
    sign_frame_delta_into(key, payload, out)
}
