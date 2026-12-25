//! Microphone mute/approval, talk mode (Toggle/Hold), input meters, speaker flags, and device
//! selection snapshots on [`VoiceControl`].

use std::sync::atomic::Ordering;
use std::time::Instant;

use alchemy_audio_core::speaking::AudioLevelSnapshot;

use super::state::{
    DeviceSelectRequest, DeviceSnapshot, PeerSpeechState, SelfMicState, TalkMode,
    TransmitHaltNotice, VoiceControl, MAX_TRACKED_PEERS, SPEAKING_HOLD,
};

impl VoiceControl {
    pub fn mic_muted(&self) -> bool {
        self.mic_muted.load(Ordering::Acquire)
    }

    pub fn set_mic_muted(&self, muted: bool) {
        self.mic_muted.store(muted, Ordering::Release);
        if muted {
            self.local_speaking.store(false, Ordering::Release);
        } else {
            // Explicit unmute dismisses the Relay halt banner; if the Relay is still gone,
            // maintenance will call `on_relay_lost` again and re-publish the notice.
            self.set_transmit_halt(TransmitHaltNotice::None);
        }
    }

    /// Ask the voice thread to reopen the transmit gate for the current microphone.
    /// Must only be called from an explicit user action.
    pub fn request_transmit_approval(&self) {
        self.approve_requested.store(true, Ordering::Release);
    }

    /// Whether an approval request is waiting for the voice thread (read-only, for host tests).
    #[cfg(any(test, feature = "test-support"))]
    pub fn transmit_approval_pending(&self) -> bool {
        self.approve_requested.load(Ordering::Acquire)
    }

    /// Consume a pending approval request (voice thread).
    pub(crate) fn take_transmit_approval_request(&self) -> bool {
        self.approve_requested.swap(false, Ordering::AcqRel)
    }

    pub fn talk_mode(&self) -> TalkMode {
        TalkMode::from_u8(self.talk_mode.load(Ordering::Acquire))
    }

    pub fn set_talk_mode(&self, mode: TalkMode) {
        self.talk_mode.store(mode as u8, Ordering::Release);
        // Mode changes always end any Hold transmission. Entering Hold also mutes so a
        // prior Toggle unmute / already-held XR context cannot start sending without a
        // fresh press edge.
        self.release_ptt();
        if mode == TalkMode::Hold {
            self.set_mic_muted(true);
            self.approve_requested.store(false, Ordering::Release);
        }
    }

    pub fn ptt_held(&self) -> bool {
        self.ptt_held.load(Ordering::Acquire)
    }

    /// Hold-mode press / release. Toggle mode ignores this (chrome / button still use
    /// [`Self::set_mic_muted`] + approval). Focus loss must call [`Self::release_ptt`].
    pub fn set_ptt_held(&self, held: bool) {
        if self.talk_mode() != TalkMode::Hold {
            return;
        }
        let was = self.ptt_held.swap(held, Ordering::AcqRel);
        if was == held {
            return;
        }
        if held {
            self.set_mic_muted(false);
            self.request_transmit_approval();
        } else {
            self.set_mic_muted(true);
            self.approve_requested.store(false, Ordering::Release);
        }
    }

    /// End a Hold transmission (focus loss, Leave, device change, RelayLost, V key up).
    ///
    /// Only mutes when a Hold was actually active (`ptt_held`). Toggle-mode unmute is left
    /// alone so XR context / Desktop focus flicker cannot kill an intentional Toggle mic.
    pub fn release_ptt(&self) {
        let held = self.ptt_held.swap(false, Ordering::AcqRel);
        if held {
            self.set_mic_muted(true);
            self.approve_requested.store(false, Ordering::Release);
        }
    }

    /// UI asked to refresh the device list (Settings Voice visible). Consumed on maintenance.
    pub fn request_device_refresh(&self) {
        self.devices_refresh.store(true, Ordering::Release);
    }

    pub(crate) fn take_device_refresh(&self) -> bool {
        self.devices_refresh.swap(false, Ordering::AcqRel)
    }

    pub fn local_speaking(&self) -> bool {
        self.local_speaking.load(Ordering::Acquire)
    }

    /// Voice thread: publish the local VAD speaking flag.
    pub fn set_local_speaking(&self, speaking: bool) {
        self.local_speaking.store(speaking, Ordering::Release);
    }

    /// Chrome mic meter `(level_pct, gate_mark_pct)`, both `0..=100`.
    pub fn input_meter_pct(&self) -> (u8, u8) {
        let packed = self.input_meter_u16.load(Ordering::Acquire);
        ((packed >> 8) as u8, (packed & 0xff) as u8)
    }

    /// Chrome mic meter fill / RMS (`0..=100`).
    pub fn input_level_pct(&self) -> u8 {
        self.input_meter_pct().0
    }

    /// Chrome noise-gate mark (`0..=100`).
    pub fn gate_mark_pct(&self) -> u8 {
        self.input_meter_pct().1
    }

    /// Chrome mic pitch estimate (`0..=100`).
    pub fn input_pitch_pct(&self) -> u8 {
        self.input_pitch_pct.load(Ordering::Acquire)
    }

    /// Voice thread: publish the chrome input meter (RMS + VAD mark + pitch).
    ///
    /// Level/gate and pitch use separate atomics: a UI snapshot may observe them
    /// one publish apart (acceptable for chrome cosmetics).
    pub fn publish_input_meter(&self, level_pct: u8, gate_mark_pct: u8, pitch_pct: u8) {
        let packed = (u16::from(level_pct.min(100)) << 8) | u16::from(gate_mark_pct.min(100));
        self.input_meter_u16.store(packed, Ordering::Release);
        self.input_pitch_pct
            .store(pitch_pct.min(100), Ordering::Release);
    }

    /// Whether `sub` is currently marked speaking (receiver hangover).
    pub fn peer_speaking(&self, sub: &str, now: Instant) -> bool {
        self.speaking_map()
            .get(sub)
            .is_some_and(|st| now.saturating_duration_since(st.last_spoke) <= SPEAKING_HOLD)
    }

    /// Voice thread / mix: mark `sub` as speaking at `now` (bounded map; oldest pruned).
    pub fn note_peer_speaking(&self, sub: &str, now: Instant) {
        self.note_peer_level(
            sub,
            AudioLevelSnapshot {
                rms_norm: 0.5,
                low_band_ratio: 0.5,
                speaking: true,
            },
            now,
        );
    }

    /// Voice thread / mix: record `sub`'s normalized speech level snapshot at `now`
    /// (bounded map; stale entries pruned when capacity is reached).
    pub fn note_peer_level(&self, sub: &str, level: AudioLevelSnapshot, now: Instant) {
        let mut map = self.speaking_map();
        let entry = PeerSpeechState {
            last_spoke: now,
            level,
        };
        if let Some(slot) = map.get_mut(sub) {
            *slot = entry;
            return;
        }
        if map.len() >= MAX_TRACKED_PEERS {
            map.retain(|_, st| now.saturating_duration_since(st.last_spoke) <= SPEAKING_HOLD);
        }
        if map.len() < MAX_TRACKED_PEERS {
            map.insert(sub.to_owned(), entry);
        }
    }

    /// Voice thread / mix: zero `sub`'s cached lip-sync energy on a non-speech frame while
    /// preserving `last_spoke` so the speaker indicator's [`SPEAKING_HOLD`] hangover is unchanged.
    pub fn clear_peer_level(&self, sub: &str) {
        let mut map = self.speaking_map();
        if let Some(slot) = map.get_mut(sub) {
            slot.level = AudioLevelSnapshot::default();
        }
    }

    /// Lock-free normalized audio level for the local microphone (s-1152).
    ///
    /// Fail-closed: returns zero when muted, transmit gate is closed, not speaking, or when the
    /// device is unavailable.
    #[must_use]
    pub fn local_audio_level(&self) -> AudioLevelSnapshot {
        if self.mic_muted() || !self.local_speaking() || !self.self_mic_state().is_live() {
            return AudioLevelSnapshot::default();
        }
        let rms_norm = (f32::from(self.input_level_pct()) / 100.0).clamp(0.0, 1.0);
        if rms_norm <= 0.0 {
            return AudioLevelSnapshot::default();
        }
        let low_band_ratio = (1.0 - f32::from(self.input_pitch_pct()) / 100.0).clamp(0.0, 1.0);
        AudioLevelSnapshot {
            rms_norm,
            low_band_ratio,
            speaking: true,
        }
    }

    /// Effective normalized audio level for a remote peer `sub`, honoring local mute, block,
    /// Safe Mode non-friend overlay, per-peer volume, and personal-space shield attenuation
    /// (s-1152).
    ///
    /// Allocation-free and fail-closed: returns zero whenever the peer is silenced, hidden by
    /// Safe Mode at `now`, completely attenuated (`voice_gain <= 0.0`), unknown distance for a
    /// shielded non-friend, or outside [`SPEAKING_HOLD`]. Lock order matches `personal_space`
    /// (`peers` -> `friends` -> `speaking`; never held simultaneously).
    #[must_use]
    pub fn peer_audio_level(
        &self,
        sub: &str,
        distance_m: Option<f32>,
        now: Instant,
    ) -> AudioLevelSnapshot {
        let aud = self.peer_audibility(sub);
        if aud.silenced || aud.volume_pct == 0 || self.safe_mode_hides(sub, now) {
            return AudioLevelSnapshot::default();
        }
        let shield_gain = self.peer_shield(sub, distance_m, now).voice_gain;
        if !shield_gain.is_finite() || shield_gain <= 0.0 {
            return AudioLevelSnapshot::default();
        }
        let user_vol = f32::from(aud.volume_pct) / 100.0;
        let speech = {
            let map = self.speaking_map();
            map.get(sub).copied()
        };
        let Some(st) = speech else {
            return AudioLevelSnapshot::default();
        };
        if !st.level.speaking || now.saturating_duration_since(st.last_spoke) > SPEAKING_HOLD {
            return AudioLevelSnapshot::default();
        }
        let scaled_rms = if st.level.rms_norm.is_finite() {
            (st.level.rms_norm * shield_gain * user_vol).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if scaled_rms <= 0.0 {
            return AudioLevelSnapshot::default();
        }
        let low_band_ratio = if st.level.low_band_ratio.is_finite() {
            st.level.low_band_ratio.clamp(0.0, 1.0)
        } else {
            0.5
        };
        AudioLevelSnapshot {
            rms_norm: scaled_rms,
            low_band_ratio,
            speaking: true,
        }
    }

    pub fn self_mic_state(&self) -> SelfMicState {
        SelfMicState::from_u8(self.self_mic.load(Ordering::Acquire))
    }

    pub fn transmit_halt_notice(&self) -> TransmitHaltNotice {
        TransmitHaltNotice::from_u8(self.transmit_halt.load(Ordering::Acquire))
    }

    pub(super) fn set_transmit_halt(&self, notice: TransmitHaltNotice) {
        self.transmit_halt.store(notice as u8, Ordering::Release);
    }

    /// Voice thread: recompute chrome state from gate / device / speaking.
    ///
    /// `gate_open` and `unavailable` come from `VoiceIo` (Unavailable covers device loss,
    /// permission denial, no input — **not** RelayLost; that is a muted halt with
    /// [`TransmitHaltNotice`]). Chrome "送信中" is unmute ∧ gate open
    /// ([`SelfMicState::Ready`] / [`SelfMicState::Transmitting`]).
    pub fn publish_self_mic(&self, gate_open: bool, unavailable: bool, speaking: bool) {
        let state = if unavailable {
            SelfMicState::Unavailable
        } else if self.mic_muted() {
            SelfMicState::Muted
        } else if !gate_open {
            // Unmuted but gate still closed (approval pending / just switched device).
            SelfMicState::Muted
        } else if speaking {
            SelfMicState::Transmitting
        } else {
            SelfMicState::Ready
        };
        self.self_mic.store(state as u8, Ordering::Release);
        self.local_speaking
            .store(speaking && gate_open && !unavailable, Ordering::Release);
    }

    pub fn mic_test_wanted(&self) -> bool {
        self.mic_test_want.load(Ordering::Acquire)
    }

    pub fn set_mic_test_wanted(&self, on: bool) {
        self.mic_test_want.store(on, Ordering::Release);
    }

    /// Queue an input-device change. Always mutes and clears Hold / approval — the new
    /// device starts with a closed gate until the user explicitly unmutes again.
    pub fn request_select_input(&self, req: DeviceSelectRequest) {
        *self.pending_input.lock().unwrap_or_else(|p| p.into_inner()) = Some(req);
        // Device change must never resume send across the closed gate (Toggle or Hold).
        // `prefer_default_input` is set only after a successful VoiceIo select.
        self.release_ptt();
        self.set_mic_muted(true);
        self.approve_requested.store(false, Ordering::Release);
    }

    pub fn request_select_output(&self, req: DeviceSelectRequest) {
        *self
            .pending_output
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(req);
    }

    /// Voice thread: commit Settings "Default input" highlight after a successful select.
    pub fn set_prefer_default_input(&self, prefer: bool) {
        self.prefer_default_input.store(prefer, Ordering::Release);
    }

    /// Voice thread: commit Settings "Default output" highlight after a successful select.
    pub fn set_prefer_default_output(&self, prefer: bool) {
        self.prefer_default_output.store(prefer, Ordering::Release);
    }

    pub(crate) fn take_pending_input(&self) -> Option<DeviceSelectRequest> {
        self.pending_input
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
    }

    pub(crate) fn take_pending_output(&self) -> Option<DeviceSelectRequest> {
        self.pending_output
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
    }

    pub fn device_snapshot(&self) -> DeviceSnapshot {
        self.devices_lock().clone()
    }

    /// Voice thread maintenance: replace the UI-facing device list.
    pub fn publish_devices(&self, mut snapshot: DeviceSnapshot) {
        snapshot.prefer_default_input = self.prefer_default_input.load(Ordering::Acquire);
        snapshot.prefer_default_output = self.prefer_default_output.load(Ordering::Acquire);
        *self.devices_lock() = snapshot;
    }
}
