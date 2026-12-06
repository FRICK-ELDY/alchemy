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
//! Non-guarantees: persistence of mute / block (x0152), UI, audio already handed to the OS,
//! unmuting sending audio that was never captured.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use alchemy_voice_clip::{VoiceClipConfig, VoiceClipRingBuffer};

/// Why a peer is silenced locally. Several reasons may hold at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// `Blocked` / `OutOfRange` are set by the personal-space / settings UI (x0152).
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

    // Driven by the voice UI (x0152); unit tests exercise it until then.
    #[allow(dead_code)]
    pub fn set_mic_muted(&self, muted: bool) {
        self.mic_muted.store(muted, Ordering::Release);
    }

    /// Ask the voice thread to reopen the transmit gate for the current microphone.
    /// Must only be called from an explicit user action.
    #[allow(dead_code)]
    pub fn request_transmit_approval(&self) {
        self.approve_requested.store(true, Ordering::Release);
    }

    /// Consume a pending approval request (voice thread).
    pub(crate) fn take_transmit_approval_request(&self) -> bool {
        self.approve_requested.swap(false, Ordering::AcqRel)
    }

    /// Silence `sub` for `reason` (idempotent) and stamp a new flush epoch.
    #[allow(dead_code)]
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
    #[allow(dead_code)]
    pub fn restore(&self, sub: &str, reason: SilenceReason) {
        if let Some(p) = self.peers().get_mut(sub) {
            p.bits &= !reason.bit();
        }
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

    /// Forget every local policy entry (sign-out: mute / block are per account).
    fn reset_policies(&self) {
        self.peers().clear();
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
    pub ring: Mutex<VoiceClipRingBuffer>,
}

impl Default for VoiceRuntime {
    fn default() -> Self {
        Self {
            control: VoiceControl::default(),
            ring: Mutex::new(VoiceClipRingBuffer::new(VoiceClipConfig::default())),
        }
    }
}

impl VoiceRuntime {
    /// Leave: stop voice threads, free the live report ring, forget per-room range silencing.
    /// Explicit local mute / block survive (they are per `sub`, not per room).
    pub fn on_room_left(&self) {
        self.control.end_lifecycle();
        // The next room starts muted with a closed gate (matches a fresh VoiceIo).
        self.control.reset_transmit();
        self.control.clear_reason(SilenceReason::OutOfRange);
        self.ring
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .leave_room();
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
}
