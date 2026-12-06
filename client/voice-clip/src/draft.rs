//! Explicit report draft (x014f): a RAM-only copy of one cut, independent of the live ring.
//! Crate-private; the public surface is on [`crate::VoiceClipRingBuffer`].

use std::time::{Duration, Instant};

use alchemy_protocol::VoiceReportClip;

use crate::stream::{frame_cost, CKPT_COST};

pub(crate) struct ClipDraft {
    pub clip: VoiceReportClip,
    /// Local monotonic creation time; expiry is `now - created > ttl`.
    pub created: Instant,
}

impl ClipDraft {
    pub fn is_expired(&self, now: Instant, ttl: Duration) -> bool {
        now.saturating_duration_since(self.created) > ttl
    }

    /// Best-effort overwrite of held audio bytes before the allocation is freed. The optimizer
    /// may elide dead stores and the OS may have swapped pages: this is not a guarantee.
    pub fn wipe(mut self) {
        wipe_clip(&mut self.clip);
    }
}

pub(crate) fn wipe_clip(clip: &mut VoiceReportClip) {
    for stream in &mut clip.streams {
        for frame in &mut stream.frames {
            frame.payload.fill(0);
        }
    }
}

/// Accounted size of a cut, using **the same accounting as the live ring** so that any subset of
/// a ring within its byte cap also fits the draft cap (a cut copy is exact-size, so this is never
/// larger than what the ring charged for the same entries).
pub(crate) fn clip_cost(clip: &VoiceReportClip) -> usize {
    clip.streams
        .iter()
        .map(|s| {
            let frames: usize = s.frames.iter().map(|f| frame_cost(f.payload.len())).sum();
            frames + s.checkpoints.len() * CKPT_COST
        })
        .sum()
}
