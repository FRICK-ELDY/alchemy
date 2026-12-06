//! Limits for the voice clip ring (x014f). One guarantee unit: hard ceilings that a caller
//! cannot configure past.

use std::time::Duration;

use alchemy_protocol::decode_limits::{
    MAX_VOICE_REPORT_BYTES, MAX_VOICE_REPORT_CHECKPOINTS_PER_STREAM,
    MAX_VOICE_REPORT_FRAMES_PER_STREAM, MAX_VOICE_REPORT_STREAMS,
};

/// Live ring retention ceiling (measured on the local monotonic clock).
pub const WINDOW_CEILING: Duration = Duration::from_secs(60);
/// Explicit report draft lifetime ceiling.
pub const DRAFT_TTL_CEILING: Duration = Duration::from_secs(300);

const WINDOW_FLOOR: Duration = Duration::from_secs(1);
const DRAFT_TTL_FLOOR: Duration = Duration::from_secs(1);
/// Floor so that at least one maximum-size frame always fits.
const BYTES_FLOOR: usize = 64 * 1024;

/// Ring limits. Construct with [`VoiceClipConfig::default`]; values handed to
/// [`crate::VoiceClipRingBuffer::new`] are always clamped by [`VoiceClipConfig::clamped`], so a
/// caller can lower but never raise a ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceClipConfig {
    /// How long a frame / checkpoint is retained, from its **local arrival** (max 60 s).
    pub window: Duration,
    /// Lifetime of an explicitly started report draft (max 5 min).
    pub draft_ttl: Duration,
    /// Hard cap on frames held across all streams.
    pub max_frames: usize,
    /// Hard cap on accounted bytes across all streams (entry size + payload buffer capacity; max
    /// 8 MiB).
    pub max_bytes: usize,
    /// Hard cap on concurrently held `(origin, sender_sub, session_pub, epoch)` streams.
    pub max_streams: usize,
    /// Per-stream frame cap, so one flooding stream cannot evict everyone else's evidence.
    pub max_frames_per_stream: usize,
    /// Per-stream accounted-byte cap (same accounting as `max_bytes`). Frame count alone does not
    /// bound a stream that sends maximum-size payloads; this does. At most `max_bytes`.
    pub max_bytes_per_stream: usize,
    /// Per-stream checkpoint cap.
    pub max_checkpoints_per_stream: usize,
}

impl Default for VoiceClipConfig {
    fn default() -> Self {
        Self {
            window: WINDOW_CEILING,
            draft_ttl: DRAFT_TTL_CEILING,
            max_frames: 24_000,
            max_bytes: 6 * 1024 * 1024,
            max_streams: MAX_VOICE_REPORT_STREAMS,
            max_frames_per_stream: MAX_VOICE_REPORT_FRAMES_PER_STREAM,
            max_bytes_per_stream: 1024 * 1024,
            max_checkpoints_per_stream: MAX_VOICE_REPORT_CHECKPOINTS_PER_STREAM,
        }
    }
}

impl VoiceClipConfig {
    /// Clamp every field into `[floor, wire-contract ceiling]`.
    pub fn clamped(self) -> Self {
        let max_bytes = self.max_bytes.clamp(BYTES_FLOOR, MAX_VOICE_REPORT_BYTES);
        Self {
            window: self.window.clamp(WINDOW_FLOOR, WINDOW_CEILING),
            draft_ttl: self.draft_ttl.clamp(DRAFT_TTL_FLOOR, DRAFT_TTL_CEILING),
            max_frames: self.max_frames.clamp(
                1,
                MAX_VOICE_REPORT_STREAMS * MAX_VOICE_REPORT_FRAMES_PER_STREAM,
            ),
            max_bytes,
            max_streams: self.max_streams.clamp(1, MAX_VOICE_REPORT_STREAMS),
            max_frames_per_stream: self
                .max_frames_per_stream
                .clamp(1, MAX_VOICE_REPORT_FRAMES_PER_STREAM),
            max_bytes_per_stream: self.max_bytes_per_stream.clamp(BYTES_FLOOR, max_bytes),
            max_checkpoints_per_stream: self
                .max_checkpoints_per_stream
                .clamp(1, MAX_VOICE_REPORT_CHECKPOINTS_PER_STREAM),
        }
    }
}
