//! [`VoiceControl`] core state, shared types, room/account lifecycle, and Relay halt resets.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use alchemy_audio_core::speaking::AudioLevelSnapshot;
use alchemy_voice_clip::VoiceClipRingBuffer;

use crate::friend_cache::FriendCache;

/// Last observed speech timestamp and normalized energy snapshot for one remote peer.
#[derive(Debug, Clone, Copy)]
pub(super) struct PeerSpeechState {
    pub(super) last_spoke: Instant,
    pub(super) level: AudioLevelSnapshot,
}

/// How long a peer stays "speaking" after the last speech-level frame (receiver hangover).
pub const SPEAKING_HOLD: Duration = Duration::from_millis(150);

/// Maximum device rows kept in a [`DeviceSnapshot`] (UI index space).
pub const MAX_DEVICE_ROWS: usize = 8;

/// Highest output / per-peer volume the UI offers, in percent (the mixer itself accepts up to 200 %).
pub const OUTPUT_VOLUME_MAX_PCT: u8 = 100;

/// Policy entries kept without an active reason (epoch bookkeeping) before they are pruned.
pub(super) const MAX_TRACKED_PEERS: usize = 1024;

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
    pub(super) fn bit(self) -> u8 {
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

#[derive(Debug)]
pub(super) struct PeerPolicy {
    pub(super) bits: u8,
    pub(super) flush_epoch: u64,
    pub(super) volume_pct: u8,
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
    pub(super) fn from_u8(v: u8) -> Self {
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

impl SelfMicState {
    pub(super) fn from_u8(v: u8) -> Self {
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
    pub(super) fn from_u8(v: u8) -> Self {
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
    pub(super) mic_muted: AtomicBool,
    pub(super) approve_requested: AtomicBool,
    /// Source of flush epochs.
    pub(super) clock: AtomicU64,
    /// Voice threads run while this equals the value they were started with.
    lifecycle: AtomicU64,
    peers: Mutex<HashMap<String, PeerPolicy>>,
    /// `false` (minor) until a sign-in proves otherwise: fail-closed (x0152).
    pub(super) viewer_adult: AtomicBool,
    /// Adult opt-out of the personal-space shield (ignored for minors).
    pub(super) shield_enabled: AtomicBool,
    /// Final-mix output volume in percent (`0..=OUTPUT_VOLUME_MAX_PCT`).
    pub(super) output_volume_pct: AtomicU8,
    /// Friend relations of the peers in the current room (x0152).
    pub friends: FriendCache,
    /// Toggle vs Hold (x0152 Phase 2).
    pub(super) talk_mode: AtomicU8,
    /// Hold-mode key / button currently pressed.
    pub(super) ptt_held: AtomicBool,
    /// Local VAD speaking flag (voice thread).
    pub(super) local_speaking: AtomicBool,
    /// Published self-mic chrome state (voice thread).
    pub(super) self_mic: AtomicU8,
    /// Relay / put halt reason for the Voice panel (see [`TransmitHaltNotice`]).
    pub(super) transmit_halt: AtomicU8,
    /// Desired mic-test flag (UI → voice thread).
    pub(super) mic_test_want: AtomicBool,
    /// Settings asked for a fresh `list_devices` (not polled every maintenance tick).
    pub(super) devices_refresh: AtomicBool,
    /// Last Settings choice was OS default input (vs a concrete device id).
    pub(super) prefer_default_input: AtomicBool,
    pub(super) prefer_default_output: AtomicBool,
    /// Last peer speech times and normalized level snapshots (`sub` → speech state).
    speaking: Mutex<HashMap<String, PeerSpeechState>>,
    pub(super) pending_input: Mutex<Option<DeviceSelectRequest>>,
    pub(super) pending_output: Mutex<Option<DeviceSelectRequest>>,
    devices: Mutex<DeviceSnapshot>,
    /// Panic overlay (x0152 Phase 3): non-friends silenced without touching explicit bits.
    pub(super) safe_mode: AtomicBool,
    /// Flush epoch stamped when Safe Mode was last entered (queued audio of newly silenced peers).
    pub(super) safe_mode_epoch: AtomicU64,
    /// Chrome input meter packed as `(level_pct << 8) | gate_mark_pct` (`0..=100` each).
    pub(super) input_meter_u16: AtomicU16,
    /// Chrome mic pitch estimate (`0..=100`); speech F0 mapped for the waveform.
    pub(super) input_pitch_pct: AtomicU8,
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
    pub(super) fn peers(&self) -> MutexGuard<'_, HashMap<String, PeerPolicy>> {
        // Plain data: a poisoned lock still holds a consistent map.
        self.peers.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) fn speaking_map(&self) -> MutexGuard<'_, HashMap<String, PeerSpeechState>> {
        self.speaking.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) fn devices_lock(&self) -> MutexGuard<'_, DeviceSnapshot> {
        self.devices.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Back to the safe defaults of a fresh room / account: microphone muted, no pending
    /// transmit approval.
    pub(super) fn reset_transmit(&self) {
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
    pub(super) fn reset_policies(&self) {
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
