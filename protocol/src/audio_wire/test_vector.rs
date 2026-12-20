//! Shared fixed inputs for the cross-language test vector (`testdata/audio/`).
//! **Test / tooling only**: `SEED` is a public, non-secret constant. Never use it for real keys.

use crate::{AudioCodec, AudioFrame};

pub const SEED: [u8; 32] = [0x49; 32];
pub const ROOM_ID: &str = "demo-room";
pub const SENDER_SUB: &str = "11111111-2222-3333-4444-555555555555";
pub const EPOCH: u64 = 3;

/// Unsigned frame: 60-byte Opus-sized payload `0..60`.
pub fn frame(seq: u64, capture_tick: u64) -> AudioFrame {
    AudioFrame {
        seq,
        capture_tick,
        timestamp_ms: 1_700_000_000_123,
        codec: AudioCodec::Opus as i32,
        payload: (0u8..60).collect(),
        sig: Vec::new(),
    }
}

/// Ticks for the 3-frame checkpoint vector: seq 42..=44 with a DTX gap before 44.
pub const CKPT_FRAMES: [(u64, u64); 3] = [(42, 1000), (43, 1001), (44, 1005)];
