//! Per-account voice state the client keeps in [`crate::scene::SharedState`] (x0151 / x0154).
//!
//! Guarantees: [`VoiceRuntime::on_room_left`] ends every running voice thread and frees the report
//! ring ([`alchemy_voice_bus::voice_control::leave_room`]) while recent report participants stay;
//! [`VoiceRuntime::on_sign_out`] additionally forgets the per-account RAM policy, the ring's draft
//! ([`alchemy_voice_bus::voice_control::sign_out`]) and the report flow. Persisted blocks are
//! re-applied on sign-in via [`VoiceRuntime::apply_persisted_blocks_for_member`] (x0152 / s-965). Policy
//! semantics are [`VoiceControl`]'s.
//!
//! Non-guarantees: mute / Safe Mode / devices across restarts (per-account block list only).

use std::sync::{Arc, Mutex};

use alchemy_voice_bus::voice_control::{leave_room, sign_out};
pub use alchemy_voice_bus::voice_control::{
    AudioLevelSnapshot, DeviceRow, DeviceSelectRequest, DeviceSnapshot, SelfMicState,
    SilenceReason, TalkMode, TransmitHaltNotice, VoiceControl, OUTPUT_VOLUME_MAX_PCT,
};
use alchemy_voice_clip::{VoiceClipConfig, VoiceClipRingBuffer};

use super::block_prefs;
use super::report::ReportFlow;

/// Everything the voice bus keeps in [`crate::scene::SharedState`].
pub struct VoiceRuntime {
    pub control: VoiceControl,
    /// RAM-only last-60 s ring for the report flow (x014f / x0154). Cleared on Leave.
    pub ring: Arc<Mutex<VoiceClipRingBuffer>>,
    /// Party-initiated report flow (x0154): recent participants, dialog, frozen attachment.
    pub reports: Arc<ReportFlow>,
}

impl Default for VoiceRuntime {
    fn default() -> Self {
        Self::with_ring(VoiceClipRingBuffer::new(VoiceClipConfig::default()))
    }
}

impl VoiceRuntime {
    /// A runtime around `ring` (the report flow cuts from the same ring the voice bus fills).
    pub fn with_ring(ring: VoiceClipRingBuffer) -> Self {
        let ring = Arc::new(Mutex::new(ring));
        Self {
            control: VoiceControl::default(),
            reports: Arc::new(ReportFlow::new(Arc::clone(&ring))),
            ring,
        }
    }

    /// Leave: stop voice threads, free the live report ring, forget per-room range silencing.
    /// Explicit local mute / block and Safe Mode survive (they are per `sub` / panic overlay).
    pub fn on_room_left(&self) {
        leave_room(&self.control, &self.ring);
        // Recent participants stay (metadata only) so a report remains possible after Leave; a
        // kept draft survives too, by design (explicit "keep for report and leave").
        self.reports.on_room_left();
    }

    /// Sign-out / account switch: everything of [`Self::on_room_left`], plus the per-account RAM
    /// policy and any explicit report draft held by the ring. Disk blocks stay under that account
    /// key and are applied again only on the next sign-in.
    pub fn on_sign_out(&self) {
        sign_out(&self.control, &self.ring);
        // Participants, kept draft and dialog belong to the account that just signed out.
        self.reports.reset();
    }

    /// Load the confirmed `(operator_id, account_sub)` persisted blocks into RAM (s-965).
    /// Legacy `by_account` entries without `operator_id` are never auto-migrated.
    pub fn apply_persisted_blocks_for_member(&self, operator_id: &str, account_sub: &str) {
        block_prefs::apply_to_member(&self.control, operator_id, account_sub);
    }

    /// Lock-free normalized audio level for the local microphone (s-1152).
    #[must_use]
    pub fn local_audio_level(&self) -> AudioLevelSnapshot {
        self.control.local_audio_level()
    }

    /// Non-blocking normalized audio level for a remote peer `sub`, honoring mute, block,
    /// Safe Mode, volume, and personal-space attenuation (s-1152).
    #[must_use]
    pub fn peer_audio_level(
        &self,
        sub: &str,
        distance_m: Option<f32>,
        now: std::time::Instant,
    ) -> AudioLevelSnapshot {
        self.control.peer_audio_level(sub, distance_m, now)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use alchemy_voice_bus::voice_control::AgeTier;

    #[test]
    fn leaving_keeps_report_participants_and_sign_out_forgets_them() {
        let rt = VoiceRuntime::default();
        let now = Instant::now();
        rt.reports.note_presence("room-a", ["bob"].into_iter(), now);
        assert_eq!(rt.reports.recent_rows().len(), 1);
        rt.on_room_left();
        let rows = rt.reports.recent_rows();
        assert_eq!(
            rows.len(),
            1,
            "Leave keeps metadata so a report stays possible"
        );
        assert!(!rows[0].present, "but nobody is present any more");
        rt.on_sign_out();
        assert!(
            rt.reports.recent_rows().is_empty(),
            "participants belong to the signed-out account"
        );
    }

    #[test]
    fn sign_out_resets_policy_but_leave_keeps_it() {
        let rt = VoiceRuntime::default();
        rt.control.set_viewer_tier(AgeTier::Adult);
        rt.control.silence("bob", SilenceReason::Muted);
        rt.on_room_left();
        assert_eq!(rt.control.viewer_tier(), AgeTier::Adult);
        assert!(rt.control.peer_explicit("bob").muted);
        rt.on_sign_out();
        assert_eq!(rt.control.viewer_tier(), AgeTier::Minor);
        assert!(!rt.control.peer_explicit("bob").muted);
    }

    #[test]
    fn sign_out_does_not_reapply_blocks_without_sign_in() {
        let rt = VoiceRuntime::default();
        rt.control.silence("bob", SilenceReason::Blocked);
        rt.on_sign_out();
        assert!(
            !rt.control.peer_explicit("bob").blocked,
            "RAM clear only; disk apply waits for the next account sign-in"
        );
    }
}
