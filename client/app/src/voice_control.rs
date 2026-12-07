//! Local voice policy shared by UI, the Zenoh audio bus and the final mix (x0151).
//!
//! Guarantees:
//! - [`VoiceControl::silence`] (mute / block / out-of-audible-range) takes effect for the
//!   **next** receive-gate check and the **next** mix tick: both read this state directly, so a
//!   change is never waiting on a queue.
//! - Every `silence` stamps the peer with a fresh *flush epoch*. A receive pipeline that sees a
//!   flush epoch it has not applied yet drops that peer's jitter buffer, decoder history and
//!   packet lineage **even if the peer was un-silenced again in between**. A quick mute → unmute
//!   therefore never resurrects audio that was queued before the mute.
//! - The microphone is muted by default; the transmit gate (`audio-io`) stays closed until
//!   [`VoiceControl::request_transmit_approval`] is honoured by the voice thread.
//! - [`VoiceRuntime::on_room_left`] ends every running voice thread (lifecycle bump) and frees
//!   the report ring.
//!
//! - Personal-space shield inputs (x0152): the viewer's age tier defaults to **minor** and the
//!   shield is ON; a minor can never switch it off (the DSP forces it, the UI only mirrors that).
//!   A peer's friend status comes from [`FriendCache`] (fail-closed: unknown / expired = non-friend).
//!
//! Non-guarantees: persistence of mute / block (x0152 phase 3), audio already handed to the OS,
//! unmuting sending audio that was never captured, where peers stand (callers pass the distance).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use alchemy_audio_core::shield::{
    proximity_shield, AgeTier as DspAgeTier, ProximityShield, ProximityShieldConfig,
};
use alchemy_voice_clip::{VoiceClipConfig, VoiceClipRingBuffer};

use crate::content_rating::AgeTier;
use crate::friend_cache::FriendCache;
use crate::voice_report::ReportFlow;

/// Why a peer is silenced locally. Several reasons may hold at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// `OutOfRange` is reserved for the audible-range policy (x0152 phase 2).
#[allow(dead_code)]
pub enum SilenceReason {
    /// The local user muted the peer.
    Muted,
    /// The local user blocked the peer.
    Blocked,
    /// The peer is outside the audible range (personal space / distance policy).
    OutOfRange,
}

impl SilenceReason {
    fn bit(self) -> u8 {
        match self {
            Self::Muted => 1,
            Self::Blocked => 2,
            Self::OutOfRange => 4,
        }
    }
}

/// Snapshot of one peer's local policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PeerAudibility {
    pub silenced: bool,
    /// Changes whenever the peer is (re-)silenced; see the module docs.
    pub flush_epoch: u64,
}

/// What the local user explicitly chose for one peer (UI state; independent of range silencing).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PeerExplicit {
    pub muted: bool,
    pub blocked: bool,
}

/// Highest output volume the UI offers, in percent (the mixer itself accepts up to 200 %).
pub const OUTPUT_VOLUME_MAX_PCT: u8 = 100;

/// Policy entries kept without an active reason (epoch bookkeeping) before they are pruned.
const MAX_TRACKED_PEERS: usize = 1024;

#[derive(Debug, Default)]
struct PeerPolicy {
    bits: u8,
    flush_epoch: u64,
}

/// Mute / block / audible-range state plus the microphone and lifecycle flags.
#[derive(Debug)]
pub struct VoiceControl {
    mic_muted: AtomicBool,
    approve_requested: AtomicBool,
    /// Source of flush epochs.
    clock: AtomicU64,
    /// Voice threads run while this equals the value they were started with.
    lifecycle: AtomicU64,
    peers: Mutex<HashMap<String, PeerPolicy>>,
    /// `false` (minor) until a sign-in proves otherwise: fail-closed (x0152).
    viewer_adult: AtomicBool,
    /// Adult opt-out of the personal-space shield (ignored for minors).
    shield_enabled: AtomicBool,
    /// Final-mix output volume in percent (`0..=OUTPUT_VOLUME_MAX_PCT`).
    output_volume_pct: AtomicU8,
    /// Friend relations of the peers in the current room (x0152).
    pub friends: FriendCache,
}

impl Default for VoiceControl {
    fn default() -> Self {
        Self {
            // Safe default: nothing is sent until the user unmutes (x0152 UI).
            mic_muted: AtomicBool::new(true),
            approve_requested: AtomicBool::new(false),
            clock: AtomicU64::new(0),
            lifecycle: AtomicU64::new(0),
            peers: Mutex::new(HashMap::new()),
            viewer_adult: AtomicBool::new(false),
            shield_enabled: AtomicBool::new(true),
            output_volume_pct: AtomicU8::new(OUTPUT_VOLUME_MAX_PCT),
            friends: FriendCache::default(),
        }
    }
}

impl VoiceControl {
    fn peers(&self) -> MutexGuard<'_, HashMap<String, PeerPolicy>> {
        // Plain data: a poisoned lock still holds a consistent map.
        self.peers.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn mic_muted(&self) -> bool {
        self.mic_muted.load(Ordering::Acquire)
    }

    pub fn set_mic_muted(&self, muted: bool) {
        self.mic_muted.store(muted, Ordering::Release);
    }

    /// Ask the voice thread to reopen the transmit gate for the current microphone.
    /// Must only be called from an explicit user action.
    pub fn request_transmit_approval(&self) {
        self.approve_requested.store(true, Ordering::Release);
    }

    /// Consume a pending approval request (voice thread).
    pub(crate) fn take_transmit_approval_request(&self) -> bool {
        self.approve_requested.swap(false, Ordering::AcqRel)
    }

    /// Silence `sub` for `reason` (idempotent) and stamp a new flush epoch.
    pub fn silence(&self, sub: &str, reason: SilenceReason) {
        let epoch = self.clock.fetch_add(1, Ordering::AcqRel) + 1;
        let mut peers = self.peers();
        let policy = match peers.get_mut(sub) {
            Some(p) => p,
            None => peers.entry(sub.to_owned()).or_default(),
        };
        policy.bits |= reason.bit();
        policy.flush_epoch = epoch;
    }

    /// Drop one silence reason. Audio queued before the matching [`Self::silence`] stays gone.
    pub fn restore(&self, sub: &str, reason: SilenceReason) {
        if let Some(p) = self.peers().get_mut(sub) {
            p.bits &= !reason.bit();
        }
    }

    /// Flip `reason` for `sub`; returns whether it now holds. Explicit user action (mute / block
    /// buttons); silencing stamps a fresh flush epoch exactly like [`Self::silence`].
    pub fn toggle(&self, sub: &str, reason: SilenceReason) -> bool {
        let held = self
            .peers()
            .get(sub)
            .is_some_and(|p| p.bits & reason.bit() != 0);
        if held {
            self.restore(sub, reason);
        } else {
            self.silence(sub, reason);
        }
        !held
    }

    /// The user's explicit mute / block choice for `sub` (range silencing is not included).
    pub fn peer_explicit(&self, sub: &str) -> PeerExplicit {
        match self.peers().get(sub) {
            Some(p) => PeerExplicit {
                muted: p.bits & SilenceReason::Muted.bit() != 0,
                blocked: p.bits & SilenceReason::Blocked.bit() != 0,
            },
            None => PeerExplicit::default(),
        }
    }

    // ---- personal space + output volume (x0152) ----------------------------------------------

    /// Record the signed-in viewer's age tier (self-declared claim; fail-closed default = minor).
    pub fn set_viewer_tier(&self, tier: AgeTier) {
        self.viewer_adult.store(tier.is_adult(), Ordering::Release);
    }

    pub fn viewer_tier(&self) -> AgeTier {
        if self.viewer_adult.load(Ordering::Acquire) {
            AgeTier::Adult
        } else {
            AgeTier::Minor
        }
    }

    /// Adult opt-out switch of the shield. Returns the **effective** state afterwards (always
    /// `true` for a minor: the request is stored but cannot take effect).
    pub fn set_shield_enabled(&self, enabled: bool) -> bool {
        self.shield_enabled.store(enabled, Ordering::Release);
        self.shield_effective()
    }

    /// Whether the shield actually applies to the viewer right now.
    pub fn shield_effective(&self) -> bool {
        self.shield_config().effective_enabled(self.dsp_tier())
    }

    /// `true` while the shield cannot be switched off (minor viewer).
    pub fn shield_locked(&self) -> bool {
        self.dsp_tier() == DspAgeTier::Minor
    }

    fn dsp_tier(&self) -> DspAgeTier {
        match self.viewer_tier() {
            AgeTier::Adult => DspAgeTier::Adult,
            AgeTier::Minor => DspAgeTier::Minor,
        }
    }

    fn shield_config(&self) -> ProximityShieldConfig {
        ProximityShieldConfig {
            enabled: self.shield_enabled.load(Ordering::Acquire),
            ..ProximityShieldConfig::default()
        }
    }

    /// Voice-gain / avatar-opacity factors for `sub`.
    ///
    /// **Fail-closed on position**: `distance_m == None` (a pose is unknown) is treated like a
    /// non-finite distance, i.e. as touching (`0 m`), so a non-friend is attenuated while the
    /// shield applies. Friends and adults who opted out stay untouched (decided inside the DSP).
    /// This keeps a host that withholds or garbles positions (Presence / Frame are host-signed
    /// claims) from switching a minor's shield off, at the price of a short silence for
    /// non-friends until the first Frame places them. Allocation-free.
    pub fn peer_shield(&self, sub: &str, distance_m: Option<f32>, now: Instant) -> ProximityShield {
        proximity_shield(
            &self.shield_config(),
            self.dsp_tier(),
            self.friends.trust(sub, now),
            distance_m.unwrap_or(f32::NAN),
        )
    }

    /// Output volume in percent.
    pub fn output_volume_pct(&self) -> u8 {
        self.output_volume_pct.load(Ordering::Acquire)
    }

    pub fn set_output_volume_pct(&self, pct: u8) {
        self.output_volume_pct
            .store(pct.min(OUTPUT_VOLUME_MAX_PCT), Ordering::Release);
    }

    /// Master gain for the final mix.
    pub fn master_volume(&self) -> f32 {
        f32::from(self.output_volume_pct()) / 100.0
    }

    /// Drop `reason` for every peer (room change). Flush epochs are kept: a peer silenced a moment
    /// ago must still have its queued audio dropped by a pipeline that has not applied the epoch.
    pub fn clear_reason(&self, reason: SilenceReason) {
        let mut peers = self.peers();
        for p in peers.values_mut() {
            p.bits &= !reason.bit();
        }
        // Bound the table: entries without a reason only carry an epoch, which is worthless once
        // the table is this large (the pipelines that could still need it are long gone).
        if peers.len() > MAX_TRACKED_PEERS {
            peers.retain(|_, p| p.bits != 0);
        }
    }

    /// Back to the safe defaults of a fresh room / account: microphone muted, no pending
    /// transmit approval.
    fn reset_transmit(&self) {
        self.mic_muted.store(true, Ordering::Release);
        self.approve_requested.store(false, Ordering::Release);
    }

    /// Forget every local policy entry (sign-out: mute / block are per account) and fall back to
    /// the fail-closed viewer defaults: minor tier, shield ON.
    fn reset_policies(&self) {
        self.peers().clear();
        self.viewer_adult.store(false, Ordering::Release);
        self.shield_enabled.store(true, Ordering::Release);
    }

    pub fn peer_audibility(&self, sub: &str) -> PeerAudibility {
        match self.peers().get(sub) {
            Some(p) => PeerAudibility {
                silenced: p.bits != 0,
                flush_epoch: p.flush_epoch,
            },
            None => PeerAudibility::default(),
        }
    }

    /// Start a new voice-thread generation; every previously started thread stops.
    pub(crate) fn begin_lifecycle(&self) -> u64 {
        // A new bus opens a new VoiceIo whose transmit gate starts closed: the control state must
        // start in the same place (muted, nothing pending), or the UI shows 'live' over a closed gate.
        self.reset_transmit();
        self.lifecycle.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// Stop every running voice thread.
    pub(crate) fn end_lifecycle(&self) {
        self.lifecycle.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn lifecycle(&self) -> u64 {
        self.lifecycle.load(Ordering::Acquire)
    }
}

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
    /// Explicit local mute / block survive (they are per `sub`, not per room).
    pub fn on_room_left(&self) {
        self.control.end_lifecycle();
        // The next room starts muted with a closed gate (matches a fresh VoiceIo).
        self.control.reset_transmit();
        self.control.clear_reason(SilenceReason::OutOfRange);
        // Friend answers belong to the peers of the room that just ended; an in-flight fetch of
        // it must not repopulate the cache either (x0152).
        self.control.friends.clear();
        self.ring
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .leave_room();
        // Recent participants stay (metadata only) so a report remains possible after Leave; a
        // kept draft survives too, by design (explicit "keep for report and leave").
        self.reports.on_room_left();
    }

    /// Sign-out / account switch: everything of [`Self::on_room_left`], plus the per-account local
    /// policy and any explicit report draft held by the ring.
    pub fn on_sign_out(&self) {
        self.on_room_left();
        self.control.reset_policies();
        self.ring
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .sign_out();
        // Participants, kept draft and dialog belong to the account that just signed out.
        self.reports.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mic_is_muted_by_default() {
        assert!(VoiceControl::default().mic_muted());
    }

    #[test]
    fn silence_and_restore_follow_reasons() {
        let c = VoiceControl::default();
        assert!(!c.peer_audibility("bob").silenced);
        c.silence("bob", SilenceReason::Muted);
        c.silence("bob", SilenceReason::Blocked);
        assert!(c.peer_audibility("bob").silenced);
        c.restore("bob", SilenceReason::Muted);
        assert!(c.peer_audibility("bob").silenced, "still blocked");
        c.restore("bob", SilenceReason::Blocked);
        assert!(!c.peer_audibility("bob").silenced);
    }

    #[test]
    fn every_silence_stamps_a_new_flush_epoch_even_after_a_quick_restore() {
        let c = VoiceControl::default();
        let before = c.peer_audibility("bob").flush_epoch;
        c.silence("bob", SilenceReason::Muted);
        let e1 = c.peer_audibility("bob").flush_epoch;
        c.restore("bob", SilenceReason::Muted);
        assert_eq!(c.peer_audibility("bob").flush_epoch, e1, "restore keeps it");
        c.silence("bob", SilenceReason::Muted);
        let e2 = c.peer_audibility("bob").flush_epoch;
        assert!(e1 > before && e2 > e1);
    }

    #[test]
    fn leaving_ends_lifecycle_clears_range_but_keeps_mutes() {
        let rt = VoiceRuntime::default();
        let id = rt.control.begin_lifecycle();
        rt.control.silence("far", SilenceReason::OutOfRange);
        rt.control.silence("rude", SilenceReason::Blocked);
        rt.on_room_left();
        assert_ne!(
            rt.control.lifecycle(),
            id,
            "running voice threads must stop"
        );
        assert!(!rt.control.peer_audibility("far").silenced);
        assert!(rt.control.peer_audibility("rude").silenced);
    }

    #[test]
    fn leaving_restores_the_muted_default_and_drops_pending_approval() {
        let rt = VoiceRuntime::default();
        rt.control.set_mic_muted(false);
        rt.control.request_transmit_approval();
        rt.on_room_left();
        assert!(rt.control.mic_muted(), "next room starts muted");
        assert!(
            !rt.control.take_transmit_approval_request(),
            "an old approval must not open the next room's gate"
        );
    }

    #[test]
    fn a_new_voice_generation_discards_an_approval_aimed_at_no_room() {
        let c = VoiceControl::default();
        c.set_mic_muted(false);
        c.request_transmit_approval();
        let _ = c.begin_lifecycle();
        assert!(!c.take_transmit_approval_request());
        assert!(c.mic_muted(), "a new bus starts muted like its closed gate");
    }

    #[test]
    fn clearing_a_reason_keeps_the_flush_epoch() {
        let c = VoiceControl::default();
        c.silence("bob", SilenceReason::OutOfRange);
        let e = c.peer_audibility("bob").flush_epoch;
        c.clear_reason(SilenceReason::OutOfRange);
        let a = c.peer_audibility("bob");
        assert!(!a.silenced);
        assert_eq!(
            a.flush_epoch, e,
            "queued audio of bob must still be flushed"
        );
    }

    #[test]
    fn sign_out_forgets_policies_and_the_report_draft() {
        let rt = VoiceRuntime::default();
        rt.control.silence("rude", SilenceReason::Blocked);
        rt.on_sign_out();
        assert!(!rt.control.peer_audibility("rude").silenced);
        assert!(rt.control.mic_muted());
    }

    #[test]
    fn transmit_approval_request_is_consumed_once() {
        let c = VoiceControl::default();
        assert!(!c.take_transmit_approval_request());
        c.request_transmit_approval();
        assert!(c.take_transmit_approval_request());
        assert!(!c.take_transmit_approval_request());
    }

    #[test]
    fn toggle_flips_one_reason_and_reports_the_new_state() {
        let c = VoiceControl::default();
        assert!(c.toggle("bob", SilenceReason::Muted));
        assert_eq!(
            c.peer_explicit("bob"),
            PeerExplicit {
                muted: true,
                blocked: false
            }
        );
        assert!(c.toggle("bob", SilenceReason::Blocked));
        assert!(!c.toggle("bob", SilenceReason::Muted));
        let e = c.peer_explicit("bob");
        assert!(!e.muted && e.blocked);
        assert!(c.peer_audibility("bob").silenced, "still blocked");
        assert!(!c.toggle("bob", SilenceReason::Blocked));
        assert!(!c.peer_audibility("bob").silenced);
    }

    #[test]
    fn unmute_after_toggle_never_resurrects_queued_audio() {
        let c = VoiceControl::default();
        let before = c.peer_audibility("bob").flush_epoch;
        c.toggle("bob", SilenceReason::Muted);
        let muted_epoch = c.peer_audibility("bob").flush_epoch;
        c.toggle("bob", SilenceReason::Muted);
        assert!(muted_epoch > before);
        assert_eq!(c.peer_audibility("bob").flush_epoch, muted_epoch);
    }

    #[test]
    fn range_silence_is_not_an_explicit_choice() {
        let c = VoiceControl::default();
        c.silence("far", SilenceReason::OutOfRange);
        assert_eq!(c.peer_explicit("far"), PeerExplicit::default());
        assert!(c.peer_audibility("far").silenced);
    }

    #[test]
    fn viewer_defaults_are_fail_closed_minor_with_shield_on() {
        let c = VoiceControl::default();
        assert_eq!(c.viewer_tier(), AgeTier::Minor);
        assert!(c.shield_locked());
        assert!(c.shield_effective());
    }

    #[test]
    fn a_minor_cannot_switch_the_shield_off() {
        let c = VoiceControl::default();
        assert!(
            c.set_shield_enabled(false),
            "request is ignored for a minor"
        );
        assert!(c.shield_effective());
        let near = c.peer_shield("stranger", Some(0.1), Instant::now());
        assert!(near.voice_gain < 0.5 && near.avatar_opacity < 0.5);
    }

    #[test]
    fn an_adult_can_opt_out_and_back_in() {
        let c = VoiceControl::default();
        c.set_viewer_tier(AgeTier::Adult);
        assert!(!c.shield_locked());
        assert!(!c.set_shield_enabled(false));
        assert_eq!(
            c.peer_shield("stranger", Some(0.1), Instant::now()),
            ProximityShield::IDENTITY
        );
        assert!(c.set_shield_enabled(true));
        assert!(
            c.peer_shield("stranger", Some(0.1), Instant::now())
                .voice_gain
                < 0.5
        );
        // Demotion back to minor re-locks the shield even if the adult had switched it off.
        c.set_shield_enabled(false);
        c.set_viewer_tier(AgeTier::Minor);
        assert!(c.shield_effective());
    }

    #[test]
    fn shield_follows_distance_and_friend_status() {
        let c = VoiceControl::default();
        let now = Instant::now();
        // Non-friend: attenuated inside 0.6 m, untouched at conversation distance (1.0 m).
        assert!(c.peer_shield("bob", Some(0.3), now).voice_gain < 1.0);
        assert_eq!(
            c.peer_shield("bob", Some(1.0), now),
            ProximityShield::IDENTITY
        );
        // Confirmed friend: never attenuated.
        let tok = c.friends.begin_fetch();
        assert!(c
            .friends
            .commit(tok, &["bob".to_owned()], &["bob".to_owned()], now));
        assert_eq!(
            c.peer_shield("bob", Some(0.0), now),
            ProximityShield::IDENTITY
        );
        // Same friend once the answer expired: fail-closed back to attenuation.
        let late = now + crate::friend_cache::MAX_AGE + std::time::Duration::from_secs(1);
        assert!(c.peer_shield("bob", Some(0.0), late).voice_gain < 0.01);
    }

    #[test]
    fn an_unknown_or_non_finite_position_fails_closed_for_non_friends_only() {
        let c = VoiceControl::default();
        let now = Instant::now();
        assert!(c.peer_shield("bob", None, now).voice_gain < 0.01);
        assert!(c.peer_shield("bob", None, now).avatar_opacity < 0.01);
        assert!(c.peer_shield("bob", Some(f32::NAN), now).voice_gain < 0.01);
        // A confirmed friend is exempt even without a position.
        let tok = c.friends.begin_fetch();
        assert!(c
            .friends
            .commit(tok, &["bob".to_owned()], &["bob".to_owned()], now));
        assert_eq!(c.peer_shield("bob", None, now), ProximityShield::IDENTITY);
        // An adult who opted out is exempt too; a minor cannot opt out.
        c.set_shield_enabled(false);
        assert!(c.peer_shield("carol", None, now).voice_gain < 0.01, "minor");
        c.set_viewer_tier(AgeTier::Adult);
        assert_eq!(c.peer_shield("carol", None, now), ProximityShield::IDENTITY);
    }

    #[test]
    fn output_volume_is_clamped_and_scales_the_master_gain() {
        let c = VoiceControl::default();
        assert_eq!(c.master_volume(), 1.0);
        c.set_output_volume_pct(40);
        assert!((c.master_volume() - 0.4).abs() < 1e-6);
        c.set_output_volume_pct(250);
        assert_eq!(c.output_volume_pct(), OUTPUT_VOLUME_MAX_PCT);
    }

    #[test]
    fn leaving_clears_friend_answers_and_sign_out_resets_the_viewer() {
        let rt = VoiceRuntime::default();
        let now = Instant::now();
        rt.control.set_viewer_tier(AgeTier::Adult);
        rt.control.set_shield_enabled(false);
        let tok = rt.control.friends.begin_fetch();
        rt.control
            .friends
            .commit(tok, &["bob".to_owned()], &["bob".to_owned()], now);
        rt.on_room_left();
        assert!(!rt.control.friends.is_fresh(now), "next room asks again");
        assert_eq!(
            rt.control.viewer_tier(),
            AgeTier::Adult,
            "Leave keeps the account"
        );
        rt.on_sign_out();
        assert_eq!(rt.control.viewer_tier(), AgeTier::Minor);
        assert!(rt.control.shield_effective());
    }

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
}
