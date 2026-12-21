#![no_main]

use std::hint::black_box;
use std::sync::LazyLock;

use alchemy_protocol::frame_delta::{
    decode_frame_delta_payload_checked, test_vector as tv, verify_and_decode_frame_delta_with_key,
    FrameDelta,
};
use alchemy_protocol::wire_crypto::VerifyingKey;
use libfuzzer_sys::fuzz_target;

static VK: LazyLock<VerifyingKey> = LazyLock::new(|| tv::key().verifying_key());

fn touch_delta(delta: &FrameDelta<'_>) {
    black_box((
        delta.tick(),
        delta.host_time_ms(),
        delta.sim_tick(),
        delta.scene_rev(),
        delta.redundancy(),
    ));
    if let Some(upserts) = delta.upserts() {
        for p in upserts.iter() {
            let pos = p.pos();
            let rot = p.rot();
            let scale = p.scale();
            let color = p.color();
            black_box((
                p.id(),
                p.holder(),
                pos.x(),
                pos.y(),
                pos.z(),
                rot.x(),
                rot.y(),
                rot.z(),
                rot.w(),
                scale.x(),
                scale.y(),
                scale.z(),
                color.r(),
                color.g(),
                color.b(),
                color.a(),
            ));
        }
    }
    if let Some(removes) = delta.removes() {
        for id in removes.iter() {
            black_box(id);
        }
    }
    if let Some(acked) = delta.acked_intent_seq() {
        for seq in acked.iter() {
            black_box(seq);
        }
    }
    if let Some(overrides) = delta.visual_overrides() {
        for ov in overrides.iter() {
            black_box((ov.component_id(), ov.kind(), ov.v0(), ov.v1(), ov.v2()));
        }
    }
}

fuzz_target!(|data: &[u8]| {
    if let Ok(delta) = decode_frame_delta_payload_checked(data) {
        touch_delta(&delta);
    }
    if let Ok(delta) = verify_and_decode_frame_delta_with_key(&VK, data) {
        touch_delta(&delta);
    }
});
