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
//! - A live Relay / put failure calls [`VoiceControl::on_relay_lost`]: mute + clear pending
//!   approval so an automatic Zenoh reconnect never resumes the mic by itself (x0154 Phase 2b).
//!   The chrome / Voice panel show **Muted** (not Unavailable) plus a
//!   [`TransmitHaltNotice`] so the user sees why send stopped and can re-approve after
//!   [`VoiceControl::on_relay_restored`].
//! - [`leave_room`] ends every running voice thread (lifecycle bump) and frees the report ring;
//!   [`sign_out`] does the same and additionally drops the per-account policy and the report draft.
//!
//! - Personal-space shield inputs (x0152): the viewer's age tier defaults to **minor** and the
//!   shield is ON; a minor can never switch it off (the DSP forces it, the UI only mirrors that).
//!   A peer's friend status comes from [`FriendCache`] (fail-closed: unknown / expired = non-friend).
//! - Phase 2 (x0152): per-peer volume, speaker flags, talk mode (toggle / hold), self-mic state
//!   published by the voice thread, and device / mic-test requests consumed on that thread.
//! - Phase 3 (x0152): Safe Mode overlays non-friend silence (voice + avatar hide) without writing
//!   individual mute / block bits; exit keeps those choices and leaves the mic OFF. Local block
//!   persistence is the client's prefs file (this crate only owns the RAM policy).
//!
//! Non-guarantees: persistence of mute / devices / talk mode (RAM only; block persistence lives
//! outside this crate), audio already handed to the OS, unmuting sending audio that was never
//! captured, where peers stand (callers pass the distance), and host-side state beyond policy +
//! ring (the client's report flow is its own).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub use alchemy_audio_core::shield::AgeTier;
use alchemy_audio_core::shield::{
    proximity_shield, PeerTrust, ProximityShield, ProximityShieldConfig,
};
use alchemy_voice_clip::VoiceClipRingBuffer;

use crate::friend_cache::FriendCache;

/// How long a peer stays "speaking" after the last speech-level frame (receiver hangover).
pub const SPEAKING_HOLD: Duration = Duration::from_millis(150);

/// Maximum device rows kept in a [`DeviceSnapshot`] (UI index space).
pub const MAX_DEVICE_ROWS: usize = 8;

/// Why a peer is silenced locally. Several reasons may hold at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerAudibility {
    pub silenced: bool,
    /// Changes whenever the peer is (re-)silenced; see the module docs.
    pub flush_epoch: u64,
    /// Per-peer output volume in percent (`0..=OUTPUT_VOLUME_MAX_PCT`).
    pub volume_pct: u8,
}

impl Default for PeerAudibility {
    fn default() -> Self {
        Self {
            silenced: false,
            flush_epoch: 0,
            volume_pct: OUTPUT_VOLUME_MAX_PCT,
        }
    }
}

/// What the local user explicitly chose for one peer (UI state; independent of range silencing).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PeerExplicit {
    pub muted: bool,
    pub blocked: bool,
}

/// Highest output / per-peer volume the UI offers, in percent (the mixer itself accepts up to 200 %).
pub const OUTPUT_VOLUME_MAX_PCT: u8 = 100;

/// Policy entries kept without an active reason (epoch bookkeeping) before they are pruned.
const MAX_TRACKED_PEERS: usize = 1024;

#[derive(Debug)]
struct PeerPolicy {
    bits: u8,
    flush_epoch: u64,
    volume_pct: u8,
}

impl Default for PeerPolicy {
    fn default() -> Self {
        Self {
            bits: 0,
            flush_epoch: 0,
            volume_pct: OUTPUT_VOLUME_MAX_PCT,
        }
    }
}

/// How the local user opens the microphone (x0152 Phase 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum TalkMode {
    /// Click / button toggles mute (default).
    #[default]
    Toggle = 0,
    /// Hold to talk; release mutes again.
    Hold = 1,
}

impl TalkMode {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Hold,
            _ => Self::Toggle,
        }
    }
}

/// What the chrome / self-mic UI should show (published by the voice thread).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum SelfMicState {
    /// Microphone muted (safe default).
    #[default]
    Muted = 0,
    /// Unmuted, gate open, not currently speaking (DTX / idle).
    Ready = 1,
    /// Unmuted and gate open while speaking — chrome "送信中".
    Transmitting = 2,
    /// Device / permission prevents sending (not Relay loss — that stays [`Self::Muted`]
    /// with a [`TransmitHaltNotice`]).
    Unavailable = 3,
}

/// Why the mic was force-muted / how to resume (UI copy; voice thread + RelayWatch publish).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum TransmitHaltNotice {
    #[default]
    None = 0,
    /// Relay disappeared or a live put failed — mic stopped; do not auto-resume.
    RelayLost = 1,
    /// Router is visible again; user must unmute + approve to send.
    RelayRestored = 2,
}

impl TransmitHaltNotice {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::RelayLost,
            2 => Self::RelayRestored,
            _ => Self::None,
        }
    }

    /// One-line Voice-panel reason (English UI, same register as other Dash strings).
    pub fn message(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::RelayLost => Some("Relay disconnected — mic stopped. Unmute after it returns."),
            Self::RelayRestored => Some("Relay is back — unmute to resume sending."),
        }
    }
}

impl SelfMicState {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Ready,
            2 => Self::Transmitting,
            3 => Self::Unavailable,
            _ => Self::Muted,
        }
    }

    /// Chrome treats Ready and Transmitting as a live mic (送信中 when gate is open).
    pub fn is_live(self) -> bool {
        matches!(self, Self::Ready | Self::Transmitting)
    }
}

/// One enumerated device row for Settings (copied out of the voice thread).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRow {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// Snapshot of input / output devices + mic-test flag (RAM only; refreshed on maintenance).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSnapshot {
    pub inputs: Vec<DeviceRow>,
    pub outputs: Vec<DeviceRow>,
    /// Active stream device id when open (informational).
    pub selected_input_id: Option<String>,
    pub selected_output_id: Option<String>,
    /// User last asked for OS default input (highlight Settings "Default" row).
    pub prefer_default_input: bool,
    /// User last asked for OS default output.
    pub prefer_default_output: bool,
    pub mic_test: bool,
}

impl Default for DeviceSnapshot {
    fn default() -> Self {
        Self {
            inputs: Vec::new(),
            outputs: Vec::new(),
            selected_input_id: None,
            selected_output_id: None,
            prefer_default_input: true,
            prefer_default_output: true,
            mic_test: false,
        }
    }
}

/// Device open request queued for the voice thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceSelectRequest {
    Default,
    ById(String),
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
    /// Toggle vs Hold (x0152 Phase 2).
    talk_mode: AtomicU8,
    /// Hold-mode key / button currently pressed.
    ptt_held: AtomicBool,
    /// Local VAD speaking flag (voice thread).
    local_speaking: AtomicBool,
    /// Published self-mic chrome state (voice thread).
    self_mic: AtomicU8,
    /// Relay / put halt reason for the Voice panel (see [`TransmitHaltNotice`]).
    transmit_halt: AtomicU8,
    /// Desired mic-test flag (UI → voice thread).
    mic_test_want: AtomicBool,
    /// Settings asked for a fresh `list_devices` (not polled every maintenance tick).
    devices_refresh: AtomicBool,
    /// Last Settings choice was OS default input (vs a concrete device id).
    prefer_default_input: AtomicBool,
    prefer_default_output: AtomicBool,
    /// Last peer speech times (`sub` → when speech was last observed).
    speaking: Mutex<HashMap<String, Instant>>,
    pending_input: Mutex<Option<DeviceSelectRequest>>,
    pending_output: Mutex<Option<DeviceSelectRequest>>,
    devices: Mutex<DeviceSnapshot>,
    /// Panic overlay (x0152 Phase 3): non-friends silenced without touching explicit bits.
    safe_mode: AtomicBool,
    /// Flush epoch stamped when Safe Mode was last entered (queued audio of newly silenced peers).
    safe_mode_epoch: AtomicU64,
    /// Chrome input meter packed as `(level_pct << 8) | gate_mark_pct` (`0..=100` each).
    input_meter_u16: AtomicU16,
    /// Chrome mic pitch estimate (`0..=100`); speech F0 mapped for the waveform.
    input_pitch_pct: AtomicU8,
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
            talk_mode: AtomicU8::new(TalkMode::Toggle as u8),
            ptt_held: AtomicBool::new(false),
            local_speaking: AtomicBool::new(false),
            self_mic: AtomicU8::new(SelfMicState::Muted as u8),
            transmit_halt: AtomicU8::new(TransmitHaltNotice::None as u8),
            mic_test_want: AtomicBool::new(false),
            devices_refresh: AtomicBool::new(false),
            prefer_default_input: AtomicBool::new(true),
            prefer_default_output: AtomicBool::new(true),
            speaking: Mutex::new(HashMap::new()),
            pending_input: Mutex::new(None),
            pending_output: Mutex::new(None),
            devices: Mutex::new(DeviceSnapshot::default()),
            safe_mode: AtomicBool::new(false),
            safe_mode_epoch: AtomicU64::new(0),
            // Default gate mark ≈17 for vad_threshold_dbfs = -50 on the -60..=0 scale.
            input_meter_u16: AtomicU16::new(17),
            input_pitch_pct: AtomicU8::new(0),
        }
    }
}

impl VoiceControl {
    fn peers(&self) -> MutexGuard<'_, HashMap<String, PeerPolicy>> {
        // Plain data: a poisoned lock still holds a consistent map.
        self.peers.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn speaking_map(&self) -> MutexGuard<'_, HashMap<String, Instant>> {
        self.speaking.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn devices_lock(&self) -> MutexGuard<'_, DeviceSnapshot> {
        self.devices.lock().unwrap_or_else(|p| p.into_inner())
    }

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
            .is_some_and(|t| now.saturating_duration_since(*t) <= SPEAKING_HOLD)
    }

    /// Voice thread / mix: mark `sub` as speaking at `now` (bounded map; oldest pruned).
    pub fn note_peer_speaking(&self, sub: &str, now: Instant) {
        let mut map = self.speaking_map();
        if let Some(slot) = map.get_mut(sub) {
            *slot = now;
            return;
        }
        if map.len() >= MAX_TRACKED_PEERS {
            map.retain(|_, t| now.saturating_duration_since(*t) <= SPEAKING_HOLD);
        }
        if map.len() < MAX_TRACKED_PEERS {
            map.insert(sub.to_owned(), now);
        }
    }

    pub fn self_mic_state(&self) -> SelfMicState {
        SelfMicState::from_u8(self.self_mic.load(Ordering::Acquire))
    }

    pub fn transmit_halt_notice(&self) -> TransmitHaltNotice {
        TransmitHaltNotice::from_u8(self.transmit_halt.load(Ordering::Acquire))
    }

    fn set_transmit_halt(&self, notice: TransmitHaltNotice) {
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

    /// Back to the safe defaults of a fresh room / account: microphone muted, no pending
    /// transmit approval.
    fn reset_transmit(&self) {
        self.ptt_held.store(false, Ordering::Release);
        self.mic_muted.store(true, Ordering::Release);
        self.approve_requested.store(false, Ordering::Release);
        self.local_speaking.store(false, Ordering::Release);
        self.self_mic
            .store(SelfMicState::Muted as u8, Ordering::Release);
        self.set_transmit_halt(TransmitHaltNotice::None);
        self.mic_test_want.store(false, Ordering::Release);
        self.devices_refresh.store(false, Ordering::Release);
    }

    /// Relay / Zenoh put failed while the mic was live (x0154 Phase 2b / #526).
    ///
    /// Mute and drop any pending transmit approval so an automatic reconnect cannot resume
    /// sending. The voice thread also closes the audio-io transmit gate; only an explicit
    /// unmute + approve may open it again. Publishes [`TransmitHaltNotice::RelayLost`] and
    /// keeps [`SelfMicState::Muted`] (not Unavailable) so the Mic button stays a clear unmute
    /// affordance. Idempotent when already muted with the same notice.
    pub fn on_relay_lost(&self) {
        self.reset_transmit();
        self.set_transmit_halt(TransmitHaltNotice::RelayLost);
    }

    /// `routers_zid` is non-empty again after a loss. Does **not** unmute or reopen the gate;
    /// only updates the UI notice so the user can re-approve from the Voice panel (#526).
    pub fn on_relay_restored(&self) {
        if self.transmit_halt_notice() == TransmitHaltNotice::RelayLost {
            self.set_transmit_halt(TransmitHaltNotice::RelayRestored);
        }
    }

    /// Forget every local policy entry (sign-out: mute / block are per account) and fall back to
    /// the fail-closed viewer defaults: minor tier, shield ON. Clears Safe Mode too (account switch).
    fn reset_policies(&self) {
        self.peers().clear();
        self.speaking_map().clear();
        self.viewer_adult.store(false, Ordering::Release);
        self.shield_enabled.store(true, Ordering::Release);
        self.talk_mode
            .store(TalkMode::Toggle as u8, Ordering::Release);
        self.safe_mode.store(false, Ordering::Release);
        self.safe_mode_epoch.store(0, Ordering::Release);
        *self.devices_lock() = DeviceSnapshot::default();
        *self.pending_input.lock().unwrap_or_else(|p| p.into_inner()) = None;
        *self
            .pending_output
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = None;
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

    pub fn lifecycle(&self) -> u64 {
        self.lifecycle.load(Ordering::Acquire)
    }
}

/// Leave: stop voice threads, free the live report ring, forget per-room range silencing.
/// Explicit local mute / block and Safe Mode survive (panic must not clear itself on Leave).
/// A kept report draft survives too, by design (explicit "keep for report and leave").
pub fn leave_room(control: &VoiceControl, ring: &Mutex<VoiceClipRingBuffer>) {
    control.end_lifecycle();
    // The next room starts muted with a closed gate (matches a fresh VoiceIo).
    control.reset_transmit();
    control.clear_reason(SilenceReason::OutOfRange);
    // Friend answers belong to the peers of the room that just ended; an in-flight fetch of
    // it must not repopulate the cache either (x0152). Safe Mode then treats everyone as a
    // non-friend until the next room's fetch confirms friends again (fail-closed).
    control.friends.clear();
    // Speaking flags are room-local; mute / block / peer volume / Safe Mode survive like before.
    control.speaking_map().clear();
    ring.lock().unwrap_or_else(|p| p.into_inner()).leave_room();
}

/// Sign-out / account switch: everything of [`leave_room`], plus the per-account local policy and
/// any explicit report draft held by the ring.
pub fn sign_out(control: &VoiceControl, ring: &Mutex<VoiceClipRingBuffer>) {
    leave_room(control, ring);
    control.reset_policies();
    ring.lock().unwrap_or_else(|p| p.into_inner()).sign_out();
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_voice_clip::VoiceClipConfig;

    /// Policy + ring composed the way the client's runtime composes them.
    struct Rt {
        control: VoiceControl,
        ring: Mutex<VoiceClipRingBuffer>,
    }

    impl Rt {
        fn new() -> Self {
            Self {
                control: VoiceControl::default(),
                ring: Mutex::new(VoiceClipRingBuffer::new(VoiceClipConfig::default())),
            }
        }
        fn on_room_left(&self) {
            leave_room(&self.control, &self.ring);
        }
        fn on_sign_out(&self) {
            sign_out(&self.control, &self.ring);
        }
    }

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
        let rt = Rt::new();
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
        let rt = Rt::new();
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
        let rt = Rt::new();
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
        let rt = Rt::new();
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
    fn peer_volume_defaults_to_full_and_is_clamped() {
        let c = VoiceControl::default();
        assert_eq!(c.peer_volume_pct("bob"), OUTPUT_VOLUME_MAX_PCT);
        assert_eq!(c.peer_audibility("bob").volume_pct, OUTPUT_VOLUME_MAX_PCT);
        c.set_peer_volume_pct("bob", 40);
        assert!((c.peer_user_volume("bob") - 0.4).abs() < 1e-6);
        c.set_peer_volume_pct("bob", 250);
        assert_eq!(c.peer_volume_pct("bob"), OUTPUT_VOLUME_MAX_PCT);
    }

    #[test]
    fn leave_keeps_peer_volume_sign_out_forgets_it() {
        let rt = Rt::new();
        rt.control.set_peer_volume_pct("bob", 30);
        rt.on_room_left();
        assert_eq!(rt.control.peer_volume_pct("bob"), 30);
        rt.on_sign_out();
        assert_eq!(rt.control.peer_volume_pct("bob"), OUTPUT_VOLUME_MAX_PCT);
    }

    #[test]
    fn hold_mode_press_unmutes_and_release_mutes_again() {
        let c = VoiceControl::default();
        c.set_talk_mode(TalkMode::Hold);
        c.set_ptt_held(true);
        assert!(!c.mic_muted());
        assert!(c.transmit_approval_pending());
        c.set_ptt_held(false);
        assert!(c.mic_muted());
        assert!(!c.transmit_approval_pending());
    }

    #[test]
    fn release_ptt_on_focus_loss_never_resumes_send() {
        let c = VoiceControl::default();
        c.set_talk_mode(TalkMode::Hold);
        c.set_ptt_held(true);
        c.release_ptt();
        assert!(c.mic_muted());
        assert!(!c.ptt_held());
        assert!(!c.transmit_approval_pending());
    }

    #[test]
    fn peer_speaking_holds_then_expires() {
        let c = VoiceControl::default();
        let t0 = Instant::now();
        assert!(!c.peer_speaking("bob", t0));
        c.note_peer_speaking("bob", t0);
        assert!(c.peer_speaking("bob", t0 + Duration::from_millis(50)));
        assert!(!c.peer_speaking("bob", t0 + SPEAKING_HOLD + Duration::from_millis(1)));
    }

    #[test]
    fn publish_self_mic_distinguishes_live_and_unavailable() {
        let c = VoiceControl::default();
        c.publish_self_mic(false, false, false);
        assert_eq!(c.self_mic_state(), SelfMicState::Muted);
        c.set_mic_muted(false);
        c.publish_self_mic(true, false, false);
        assert_eq!(c.self_mic_state(), SelfMicState::Ready);
        assert!(c.self_mic_state().is_live());
        c.publish_self_mic(true, false, true);
        assert_eq!(c.self_mic_state(), SelfMicState::Transmitting);
        c.publish_self_mic(false, true, true);
        assert_eq!(c.self_mic_state(), SelfMicState::Unavailable);
        assert!(!c.self_mic_state().is_live());
    }

    #[test]
    fn relay_lost_mutes_with_notice_not_unavailable() {
        let c = VoiceControl::default();
        c.set_mic_muted(false);
        c.request_transmit_approval();
        c.on_relay_lost();
        assert!(c.mic_muted());
        assert!(!c.transmit_approval_pending());
        assert_eq!(c.self_mic_state(), SelfMicState::Muted);
        assert_eq!(c.transmit_halt_notice(), TransmitHaltNotice::RelayLost);
        assert!(c.transmit_halt_notice().message().is_some());

        c.on_relay_restored();
        assert_eq!(c.transmit_halt_notice(), TransmitHaltNotice::RelayRestored);
        assert!(c.mic_muted(), "restore must not unmute");

        // A second loss before unmute must not leave the "Relay is back" banner (#526 flap).
        c.on_relay_lost();
        assert_eq!(c.transmit_halt_notice(), TransmitHaltNotice::RelayLost);

        c.on_relay_restored();
        c.set_mic_muted(false);
        assert_eq!(c.transmit_halt_notice(), TransmitHaltNotice::None);
    }

    #[test]
    fn selecting_input_mutes_toggle_mode_until_explicit_unmute() {
        let c = VoiceControl::default();
        assert_eq!(c.talk_mode(), TalkMode::Toggle);
        c.set_mic_muted(false);
        c.request_transmit_approval();
        c.request_select_input(DeviceSelectRequest::Default);
        assert!(c.mic_muted(), "device switch must mute Toggle mic");
        assert!(
            !c.transmit_approval_pending(),
            "stale approval must not reopen the next device gate"
        );
    }

    #[test]
    fn entering_hold_mutes_so_prior_toggle_unmute_cannot_keep_sending() {
        let c = VoiceControl::default();
        c.set_mic_muted(false);
        c.request_transmit_approval();
        c.set_talk_mode(TalkMode::Hold);
        assert!(c.mic_muted());
        assert!(!c.transmit_approval_pending());
        assert!(!c.ptt_held());
    }

    fn befriend(c: &VoiceControl, sub: &str, now: Instant) {
        let tok = c.friends.begin_fetch();
        assert!(c
            .friends
            .commit(tok, &[sub.to_owned()], &[sub.to_owned()], now));
    }

    #[test]
    fn safe_mode_silences_non_friends_keeps_friends_and_stamps_a_flush() {
        let c = VoiceControl::default();
        let now = Instant::now();
        befriend(&c, "friend", now);
        c.set_mic_muted(false);
        c.request_transmit_approval();
        let before = c.peer_audibility("stranger").flush_epoch;
        c.enter_safe_mode();
        assert!(c.safe_mode());
        assert!(c.mic_muted());
        assert!(!c.transmit_approval_pending());
        let stranger = c.peer_audibility("stranger");
        assert!(stranger.silenced);
        assert!(stranger.flush_epoch > before);
        assert!(
            !c.peer_audibility("friend").silenced,
            "friends stay audible under Safe Mode"
        );
        assert!(!c.peer_explicit("stranger").blocked);
        assert!(!c.peer_explicit("stranger").muted);
    }

    #[test]
    fn exiting_safe_mode_keeps_blocks_and_leaves_the_mic_off() {
        let c = VoiceControl::default();
        c.silence("rude", SilenceReason::Blocked);
        c.set_mic_muted(false);
        c.enter_safe_mode();
        // A Toggle unmute during Safe Mode must still end muted on exit.
        c.set_mic_muted(false);
        c.exit_safe_mode();
        assert!(!c.safe_mode());
        assert!(c.mic_muted(), "exit forces mic OFF");
        assert!(c.peer_explicit("rude").blocked);
        assert!(c.peer_audibility("rude").silenced);
        assert!(!c.peer_audibility("stranger").silenced);
    }

    #[test]
    fn leave_keeps_safe_mode_sign_out_clears_it() {
        let rt = Rt::new();
        rt.control.enter_safe_mode();
        rt.on_room_left();
        assert!(rt.control.safe_mode(), "Leave must not clear panic");
        assert!(rt.control.peer_audibility("anyone").silenced);
        rt.on_sign_out();
        assert!(!rt.control.safe_mode());
        assert!(!rt.control.peer_audibility("anyone").silenced);
    }
}
