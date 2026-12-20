//! Per-peer audibility (mute/block/range), personal-space shield, volumes, and Safe Mode.

use std::sync::atomic::Ordering;
use std::time::Instant;

use alchemy_audio_core::shield::{
    proximity_shield, AgeTier, PeerTrust, ProximityShield, ProximityShieldConfig,
};

use super::state::{
    PeerAudibility, PeerExplicit, SilenceReason, VoiceControl, MAX_TRACKED_PEERS,
    OUTPUT_VOLUME_MAX_PCT,
};

impl VoiceControl {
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

    /// Drop `reason` for every peer (room change). Flush epochs are kept: a peer silenced a moment
    /// ago must still have its queued audio dropped by a pipeline that has not applied the epoch.
    pub fn clear_reason(&self, reason: SilenceReason) {
        let mut peers = self.peers();
        for p in peers.values_mut() {
            p.bits &= !reason.bit();
        }
        // Bound the table: entries without a reason only carry an epoch, which is worthless once
        // the table is this large (the pipelines that could still need it are long gone). Keep
        // non-default volumes — they are intentional UI choices across rooms.
        if peers.len() > MAX_TRACKED_PEERS {
            peers.retain(|_, p| p.bits != 0 || p.volume_pct != OUTPUT_VOLUME_MAX_PCT);
        }
    }

    // ---- personal space + output volume (x0152) ----------------------------------------------

    /// Record the signed-in viewer's age tier (self-declared claim; fail-closed default = minor).
    pub fn set_viewer_tier(&self, tier: AgeTier) {
        self.viewer_adult
            .store(tier == AgeTier::Adult, Ordering::Release);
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
        self.shield_config().effective_enabled(self.viewer_tier())
    }

    /// `true` while the shield cannot be switched off (minor viewer).
    pub fn shield_locked(&self) -> bool {
        self.viewer_tier() == AgeTier::Minor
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
            self.viewer_tier(),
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

    /// Per-peer volume in percent (default [`OUTPUT_VOLUME_MAX_PCT`]).
    pub fn peer_volume_pct(&self, sub: &str) -> u8 {
        self.peers()
            .get(sub)
            .map(|p| p.volume_pct)
            .unwrap_or(OUTPUT_VOLUME_MAX_PCT)
    }

    /// Set per-peer volume (clamped). Leaves / rooms keep the choice; sign-out clears it.
    pub fn set_peer_volume_pct(&self, sub: &str, pct: u8) {
        let pct = pct.min(OUTPUT_VOLUME_MAX_PCT);
        let mut peers = self.peers();
        let policy = peers.entry(sub.to_owned()).or_default();
        policy.volume_pct = pct;
    }

    /// Gain for the final mix (`0.0..=1.0`).
    pub fn peer_user_volume(&self, sub: &str) -> f32 {
        f32::from(self.peer_volume_pct(sub)) / 100.0
    }

    // ---- Safe Mode (x0152 Phase 3) -----------------------------------------------------------

    pub fn safe_mode(&self) -> bool {
        self.safe_mode.load(Ordering::Acquire)
    }

    /// Panic enter: mute self, end Hold, silence every non-friend (overlay; no explicit bits).
    /// Idempotent when already on (still forces mic OFF).
    pub fn enter_safe_mode(&self) {
        if !self.safe_mode.swap(true, Ordering::AcqRel) {
            let epoch = self.clock.fetch_add(1, Ordering::AcqRel) + 1;
            self.safe_mode_epoch.store(epoch, Ordering::Release);
        }
        self.release_ptt();
        self.set_mic_muted(true);
        self.approve_requested.store(false, Ordering::Release);
    }

    /// Leave Safe Mode. Explicit mute / block / volumes stay; Hold ends and the microphone is
    /// forced OFF so exit / a stuck PTT cannot resume send.
    pub fn exit_safe_mode(&self) {
        self.safe_mode.store(false, Ordering::Release);
        self.release_ptt();
        self.set_mic_muted(true);
        self.approve_requested.store(false, Ordering::Release);
    }

    /// Flip Safe Mode; returns whether it is on afterwards.
    pub fn toggle_safe_mode(&self) -> bool {
        if self.safe_mode() {
            self.exit_safe_mode();
            false
        } else {
            self.enter_safe_mode();
            true
        }
    }

    /// Whether Safe Mode currently hides / silences `sub` (non-friend under the overlay).
    pub fn safe_mode_hides(&self, sub: &str, now: Instant) -> bool {
        self.safe_mode() && self.friends.trust(sub, now) != PeerTrust::Friend
    }

    pub fn peer_audibility(&self, sub: &str) -> PeerAudibility {
        let base = match self.peers().get(sub) {
            Some(p) => PeerAudibility {
                silenced: p.bits != 0,
                flush_epoch: p.flush_epoch,
                volume_pct: p.volume_pct,
            },
            None => PeerAudibility::default(),
        };
        if !self.safe_mode() {
            return base;
        }
        // Overlay: unknown / non-friend are silenced. Friends keep their explicit bits only.
        // Lock order: peers (above) released before friends.trust — never hold both.
        if self.friends.trust(sub, Instant::now()) == PeerTrust::Friend {
            return base;
        }
        let safe_epoch = self.safe_mode_epoch.load(Ordering::Acquire);
        PeerAudibility {
            silenced: true,
            flush_epoch: base.flush_epoch.max(safe_epoch),
            volume_pct: base.volume_pct,
        }
    }
}
