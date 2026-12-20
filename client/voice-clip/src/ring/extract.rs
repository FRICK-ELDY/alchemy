//! Clip cut extraction and single-slot report draft lifecycle.

use std::time::Instant;

use alchemy_protocol::{AudioCheckpoint, AudioFrame, VoiceReportClip, VoiceReportStream};

use crate::draft::{clip_cost, ClipDraft};
use crate::error::DraftError;
use crate::stream::{expired, Origin};

use super::lifecycle::VoiceClipRingBuffer;

impl VoiceClipRingBuffer {
    /// Cut the retained window for `target_sender_sub` (received streams) and, independently,
    /// the local user's own sent streams when `include_own`. Streams are separate per
    /// `(sender_sub, session_pub, epoch)` and ordered by when their audio started; frames and
    /// checkpoints are in time (`seq`) order. Returns `None` without a room or without audio.
    ///
    /// Copies the selected bytes (the live ring keeps rolling); nothing is retained by this call.
    pub fn extract(
        &self,
        target_sender_sub: &str,
        include_own: bool,
        now: Instant,
    ) -> Option<VoiceReportClip> {
        let room_id = self.room_id.as_deref()?;
        let now = self.effective_now(now);
        let window = self.config.window;

        let mut picked: Vec<(Instant, VoiceReportStream)> = Vec::new();
        for s in &self.streams {
            let wanted = match s.origin {
                Origin::Received => s.sender_sub == target_sender_sub,
                Origin::Sent => include_own,
            };
            if !wanted {
                continue;
            }
            let mut retained = s.frames.iter().filter(|f| !expired(now, f.arrived, window));
            let Some(first) = retained.next() else {
                continue;
            };
            let first_arrival = first.arrived;
            let first_seq = first.seq;
            let last_seq = retained.next_back().map_or(first_seq, |f| f.seq);

            let frames = s
                .frames
                .iter()
                .filter(|f| !expired(now, f.arrived, window))
                .map(|f| AudioFrame {
                    seq: f.seq,
                    capture_tick: f.capture_tick,
                    timestamp_ms: f.timestamp_ms,
                    codec: f.codec,
                    payload: f.payload.clone(),
                    sig: f.sig.to_vec(),
                })
                .collect();
            // A checkpoint is useful when it overlaps the cut: audit then reports Verified /
            // Incomplete honestly instead of the clip silently losing its anchor.
            let checkpoints = s
                .ckpts
                .iter()
                .filter(|c| {
                    !expired(now, c.arrived, window)
                        && c.start_seq <= last_seq
                        && c.end_seq >= first_seq
                })
                .map(|c| AudioCheckpoint {
                    start_seq: c.start_seq,
                    end_seq: c.end_seq,
                    frame_count: c.frame_count,
                    frames_digest: c.digest.to_vec(),
                    sig: c.sig.to_vec(),
                })
                .collect();
            picked.push((
                first_arrival,
                VoiceReportStream {
                    sender_sub: s.sender_sub.clone(),
                    session_pub: s.session_pub.to_vec(),
                    epoch: s.epoch,
                    frames,
                    checkpoints,
                },
            ));
        }
        if picked.is_empty() {
            return None;
        }
        picked.sort_by_key(|(first_arrival, _)| *first_arrival);
        Some(VoiceReportClip {
            room_id: room_id.to_owned(),
            streams: picked.into_iter().map(|(_, s)| s).collect(),
        })
    }

    /// Explicit user action: copy the cut selected by [`Self::extract`] into the single draft
    /// slot. The draft survives [`Self::leave_room`] (until `draft_ttl`) and is independent of the
    /// live ring.
    pub fn begin_draft(
        &mut self,
        target_sender_sub: &str,
        include_own: bool,
        now: Instant,
    ) -> Result<(), DraftError> {
        let now = self.tick(now);
        self.expire_draft(now);
        if self.draft.is_some() {
            return Err(DraftError::AlreadyActive);
        }
        let clip = self
            .extract(target_sender_sub, include_own, now)
            .ok_or(DraftError::Empty)?;
        if clip_cost(&clip) > self.config.max_bytes {
            ClipDraft { clip, created: now }.wipe();
            return Err(DraftError::TooLarge);
        }
        self.draft = Some(ClipDraft { clip, created: now });
        Ok(())
    }

    /// The held draft, or `None` when there is none or it has expired (an expired draft is freed).
    pub fn draft(&mut self, now: Instant) -> Option<&VoiceReportClip> {
        let now = self.tick(now);
        self.expire_draft(now);
        self.draft.as_ref().map(|d| &d.clip)
    }

    /// Free the draft: call after a successful send or when the user discards it.
    pub fn release_draft(&mut self) {
        if let Some(d) = self.draft.take() {
            d.wipe();
        }
    }
}
