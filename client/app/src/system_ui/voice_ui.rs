//! Voice / personal-space panel model (x0152): snapshot of [`VoiceControl`] for painting, and the
//! operations the buttons run.
//!
//! Guarantees:
//! - The snapshot is **pulled** from [`VoiceControl`] (the single source of truth); the UI never
//!   keeps its own copy of mute / block / shield / speaking / device state, so Desktop and XR
//!   cannot disagree.
//! - Every operation goes through `VoiceControl` methods that already enforce the policy (minor
//!   lock on the shield, flush epochs on mute / block, a transmit approval on unmute, Hold-mode
//!   release on device change).
//! - The peer list is bounded ([`MAX_PEER_ROWS`]); peers beyond it are counted, not listed.
//!
//! Non-guarantees: display names (Presence carries only `sub`), a stable order across peer
//! joins (sorted by `sub`), mute / devices / TalkMode persistence (block list is written by the
//! caller via `voice::block_prefs`), and CustomUIX / Inspector-authored nameplates (deferred).

use std::time::Instant;

use alchemy_audio_core::shield::PeerTrust;

use crate::voice::control::{
    DeviceSelectRequest, DeviceSnapshot, SelfMicState, SilenceReason, TalkMode, TransmitHaltNotice,
    VoiceControl, OUTPUT_VOLUME_MAX_PCT,
};

/// Peer rows the panel can show and select: what fits above the footer on the fixed 960x540 Dash
/// canvas (see `dash::room::build_voice_view`).
pub const MAX_PEER_ROWS: usize = 6;

/// Output / peer volume step of the `-` / `+` buttons, in percent.
pub const VOLUME_STEP_PCT: i8 = 10;

/// Chrome input meter waveform bins (newest on the left). Fed from pitch pulls.
pub const INPUT_WAVE_BINS: usize = 32;

/// Chrome mic-mode menu entries (Resonite-style range labels).
///
/// Only [`Self::Mute`] and [`Self::Normal`] are backed by [`VoiceControl`] today;
/// Whisper / Shout / Broadcast are painted gray and are not selectable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicVoiceMode {
    Mute,
    Whisper,
    Normal,
    Shout,
    Broadcast,
}

impl MicVoiceMode {
    pub const ALL: [Self; 5] = [
        Self::Mute,
        Self::Whisper,
        Self::Normal,
        Self::Shout,
        Self::Broadcast,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mute => "Mute",
            Self::Whisper => "Whisper",
            Self::Normal => "Normal",
            Self::Shout => "Shout",
            Self::Broadcast => "Broadcast",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Mute => "mic_mute",
            Self::Whisper => "mic_whisper",
            Self::Normal => "mic_normal",
            Self::Shout => "mic_shout",
            Self::Broadcast => "mic_broadcast",
        }
    }

    /// Selectable in the chrome menu (others are stubs).
    pub fn is_selectable(self) -> bool {
        matches!(self, Self::Mute | Self::Normal)
    }

    /// Derive the painted mode from the user's mute latch (stubs never stick).
    ///
    /// Uses `mic_muted` (not [`SelfMicState::is_live`]) so an unmuted-but-gate-closed
    /// approval wait still shows Normal, matching what Mute/Normal menu rows apply.
    pub fn from_mic_muted(mic_muted: bool) -> Self {
        if mic_muted {
            Self::Mute
        } else {
            Self::Normal
        }
    }
}

/// Device rows Settings can show per direction (matches [`crate::voice::control`] snapshot cap).
pub const MAX_SETTINGS_DEVICE_ROWS: usize = 8;

/// One listed peer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoicePeerRow {
    pub sub: String,
    /// Trusted friend right now (fresh, confirmed answer; otherwise `false`).
    pub friend: bool,
    pub muted: bool,
    pub blocked: bool,
    pub speaking: bool,
    pub volume_pct: u8,
}

impl Default for VoicePeerRow {
    fn default() -> Self {
        Self {
            sub: String::new(),
            friend: false,
            muted: false,
            blocked: false,
            speaking: false,
            volume_pct: OUTPUT_VOLUME_MAX_PCT,
        }
    }
}

/// What the panel paints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceView {
    pub mic_muted: bool,
    /// Chrome / self-mic state published by the voice thread.
    pub self_mic: SelfMicState,
    /// Relay halt / restore banner (#526); `None` when idle.
    pub transmit_halt: TransmitHaltNotice,
    pub volume_pct: u8,
    /// Latest chrome mic RMS sample (`0..=100`); drives the left→right fill.
    pub input_level_pct: u8,
    /// Latest chrome mic pitch estimate (`0..=100`); feeds the waveform ring on pull.
    pub input_pitch_pct: u8,
    /// Chrome noise-gate mark (`0..=100`); visual only (not draggable yet).
    pub gate_mark_pct: u8,
    /// The shield applies to the viewer right now.
    pub shield_effective: bool,
    /// The shield cannot be switched off (minor viewer).
    pub shield_locked: bool,
    /// Panic overlay: non-friends silenced / hidden. Enter / exit force mic OFF.
    pub safe_mode: bool,
    pub talk_mode: TalkMode,
    pub mic_test: bool,
    pub devices: DeviceSnapshot,
    pub peers: Vec<VoicePeerRow>,
    /// Peers present but not listed (`> MAX_PEER_ROWS`).
    pub peers_hidden: usize,
}

impl Default for VoiceView {
    /// Mirrors the fail-closed defaults of a fresh [`VoiceControl`].
    fn default() -> Self {
        Self {
            mic_muted: true,
            self_mic: SelfMicState::Muted,
            transmit_halt: TransmitHaltNotice::None,
            volume_pct: OUTPUT_VOLUME_MAX_PCT,
            input_level_pct: 0,
            input_pitch_pct: 0,
            gate_mark_pct: 17,
            shield_effective: true,
            shield_locked: true,
            safe_mode: false,
            talk_mode: TalkMode::Toggle,
            mic_test: false,
            devices: DeviceSnapshot::default(),
            peers: Vec::new(),
            peers_hidden: 0,
        }
    }
}

impl VoiceView {
    /// Policy / list equality ignoring the chrome input meter (RMS / pitch / gate).
    pub fn same_except_meter(&self, other: &Self) -> bool {
        self.mic_muted == other.mic_muted
            && self.self_mic == other.self_mic
            && self.transmit_halt == other.transmit_halt
            && self.volume_pct == other.volume_pct
            && self.shield_effective == other.shield_effective
            && self.shield_locked == other.shield_locked
            && self.safe_mode == other.safe_mode
            && self.talk_mode == other.talk_mode
            && self.mic_test == other.mic_test
            && self.devices == other.devices
            && self.peers == other.peers
            && self.peers_hidden == other.peers_hidden
    }

    /// Snapshot `control` for the peers currently in the room.
    pub fn capture<'a>(
        control: &VoiceControl,
        peer_subs: impl Iterator<Item = &'a str>,
        now: Instant,
    ) -> Self {
        Self::capture_with_devices(control, peer_subs, now, true)
    }

    /// `include_devices`: clone the Settings device list only when that panel is open.
    pub fn capture_with_devices<'a>(
        control: &VoiceControl,
        peer_subs: impl Iterator<Item = &'a str>,
        now: Instant,
        include_devices: bool,
    ) -> Self {
        let mut subs: Vec<&str> = peer_subs.collect();
        subs.sort_unstable();
        subs.dedup();
        let peers_hidden = subs.len().saturating_sub(MAX_PEER_ROWS);
        let peers = subs
            .into_iter()
            .take(MAX_PEER_ROWS)
            .map(|sub| {
                let explicit = control.peer_explicit(sub);
                VoicePeerRow {
                    sub: sub.to_owned(),
                    friend: control.friends.trust(sub, now) == PeerTrust::Friend,
                    muted: explicit.muted,
                    blocked: explicit.blocked,
                    speaking: control.peer_speaking(sub, now),
                    volume_pct: control.peer_volume_pct(sub),
                }
            })
            .collect();
        let devices = if include_devices {
            control.device_snapshot()
        } else {
            DeviceSnapshot::default()
        };
        let (input_level_pct, gate_mark_pct) = control.input_meter_pct();
        let input_pitch_pct = control.input_pitch_pct();
        Self {
            mic_muted: control.mic_muted(),
            self_mic: control.self_mic_state(),
            transmit_halt: control.transmit_halt_notice(),
            volume_pct: control.output_volume_pct(),
            input_level_pct,
            input_pitch_pct,
            gate_mark_pct,
            shield_effective: control.shield_effective(),
            shield_locked: control.shield_locked(),
            safe_mode: control.safe_mode(),
            talk_mode: control.talk_mode(),
            // UI mirrors the user's requested loopback; io.mic_test can lag until maintenance.
            mic_test: control.mic_test_wanted(),
            devices,
            peers,
            peers_hidden,
        }
    }
}

/// A voice button press (copyable so it can ride on `UiAction`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceUiOp {
    /// Flip the microphone; unmuting also asks the voice thread to reopen the transmit gate.
    ToggleMic,
    /// Absolute mute latch (chrome mic-mode menu). Unmuting requests transmit approval.
    SetMicMuted(bool),
    /// Flip the adult opt-out of the personal-space shield (no effect for minors).
    ToggleShield,
    /// Change the output volume by this many percent (clamped).
    VolumeStep(i8),
    /// Change the selected peer's volume by this many percent (clamped).
    PeerVolumeStep(i8),
    /// Flip the local mute of the selected peer.
    ToggleMuteSelected,
    /// Flip the local block of the selected peer.
    ToggleBlockSelected,
    /// Flip Safe Mode (panic overlay). Exit leaves the mic OFF.
    ToggleSafeMode,
    /// Flip Toggle ↔ Hold talk mode.
    ToggleTalkMode,
    /// Flip local mic-test loopback (never reaches the send path).
    ToggleMicTest,
    /// Select input device by index into the current snapshot (`usize::MAX` = OS default).
    SelectInput(usize),
    /// Select output device by index into the current snapshot (`usize::MAX` = OS default).
    SelectOutput(usize),
}

/// Index meaning "use the OS default device" for [`VoiceUiOp::SelectInput`] / `SelectOutput`.
pub const DEVICE_DEFAULT_INDEX: usize = usize::MAX;

/// Run `op`; `selected` is the peer chosen in the list (selection ops without one do nothing).
pub fn apply_op(control: &VoiceControl, op: VoiceUiOp, selected: Option<&str>) {
    match op {
        VoiceUiOp::ToggleMic => {
            if control.mic_muted() {
                control.set_mic_muted(false);
                // Explicit user action: the one place a transmit approval may be requested.
                control.request_transmit_approval();
            } else {
                // Clear a stuck Hold first (no-op when Toggle and not held), then mute.
                control.release_ptt();
                control.set_mic_muted(true);
            }
        }
        VoiceUiOp::SetMicMuted(want_muted) => {
            if control.mic_muted() == want_muted {
                return;
            }
            if want_muted {
                control.release_ptt();
                control.set_mic_muted(true);
            } else {
                control.set_mic_muted(false);
                control.request_transmit_approval();
            }
        }
        VoiceUiOp::ToggleShield => {
            if !control.shield_locked() {
                control.set_shield_enabled(!control.shield_effective());
            }
        }
        VoiceUiOp::VolumeStep(delta) => {
            let next = i16::from(control.output_volume_pct()) + i16::from(delta);
            let clamped = next.clamp(0, i16::from(OUTPUT_VOLUME_MAX_PCT));
            control.set_output_volume_pct(u8::try_from(clamped).unwrap_or(OUTPUT_VOLUME_MAX_PCT));
        }
        VoiceUiOp::PeerVolumeStep(delta) => {
            let Some(sub) = selected else {
                return;
            };
            let next = i16::from(control.peer_volume_pct(sub)) + i16::from(delta);
            let clamped = next.clamp(0, i16::from(OUTPUT_VOLUME_MAX_PCT));
            control
                .set_peer_volume_pct(sub, u8::try_from(clamped).unwrap_or(OUTPUT_VOLUME_MAX_PCT));
        }
        VoiceUiOp::ToggleMuteSelected => {
            if let Some(sub) = selected {
                control.toggle(sub, SilenceReason::Muted);
            }
        }
        VoiceUiOp::ToggleBlockSelected => {
            if let Some(sub) = selected {
                control.toggle(sub, SilenceReason::Blocked);
            }
        }
        VoiceUiOp::ToggleSafeMode => {
            control.toggle_safe_mode();
        }
        VoiceUiOp::ToggleTalkMode => {
            let next = match control.talk_mode() {
                TalkMode::Toggle => TalkMode::Hold,
                TalkMode::Hold => TalkMode::Toggle,
            };
            control.set_talk_mode(next);
        }
        VoiceUiOp::ToggleMicTest => {
            control.set_mic_test_wanted(!control.mic_test_wanted());
        }
        VoiceUiOp::SelectInput(index) => {
            if let Some(req) = device_request(index, &control.device_snapshot().inputs) {
                control.request_select_input(req);
            }
        }
        VoiceUiOp::SelectOutput(index) => {
            if let Some(req) = device_request(index, &control.device_snapshot().outputs) {
                control.request_select_output(req);
            }
        }
    }
}

/// Resolve a Settings row index to a device request. Out-of-range indices are ignored
/// (hot-plug shrink must not silently jump to OS default / close the gate).
fn device_request(
    index: usize,
    rows: &[crate::voice::control::DeviceRow],
) -> Option<DeviceSelectRequest> {
    if index == DEVICE_DEFAULT_INDEX {
        return Some(DeviceSelectRequest::Default);
    }
    rows.get(index)
        .map(|r| DeviceSelectRequest::ById(r.id.clone()))
}

/// Short, stable label for a `sub` (UUID): first 8 chars.
pub fn short_sub(sub: &str) -> &str {
    let end = sub.char_indices().nth(8).map_or(sub.len(), |(i, _)| i);
    &sub[..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::content_rating::AgeTier;
    use std::time::Duration;

    fn befriend(c: &VoiceControl, sub: &str) {
        let tok = c.friends.begin_fetch();
        assert!(c
            .friends
            .commit(tok, &[sub.to_owned()], &[sub.to_owned()], Instant::now()));
    }

    #[test]
    fn default_view_matches_a_fresh_control() {
        let c = VoiceControl::default();
        assert_eq!(
            VoiceView::capture(&c, std::iter::empty(), Instant::now()),
            VoiceView::default()
        );
    }

    #[test]
    fn capture_reads_published_pitch_pct() {
        let c = VoiceControl::default();
        c.publish_input_meter(40, 17, 62);
        let v = VoiceView::capture(&c, std::iter::empty(), Instant::now());
        assert_eq!(v.input_level_pct, 40);
        assert_eq!(v.gate_mark_pct, 17);
        assert_eq!(v.input_pitch_pct, 62);
    }

    #[test]
    fn capture_lists_sorted_deduped_peers_with_their_state() {
        let c = VoiceControl::default();
        befriend(&c, "bbbb");
        c.toggle("aaaa", SilenceReason::Muted);
        c.toggle("cccc", SilenceReason::Blocked);
        c.set_peer_volume_pct("aaaa", 40);
        let now = Instant::now();
        c.note_peer_speaking("bbbb", now);
        let v = VoiceView::capture(&c, ["cccc", "aaaa", "bbbb", "aaaa"].into_iter(), now);
        let got: Vec<_> = v
            .peers
            .iter()
            .map(|p| {
                (
                    p.sub.as_str(),
                    p.friend,
                    p.muted,
                    p.blocked,
                    p.speaking,
                    p.volume_pct,
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                ("aaaa", false, true, false, false, 40),
                ("bbbb", true, false, false, true, OUTPUT_VOLUME_MAX_PCT),
                ("cccc", false, false, true, false, OUTPUT_VOLUME_MAX_PCT),
            ]
        );
        assert_eq!(v.peers_hidden, 0);
    }

    #[test]
    fn capture_bounds_the_list_and_counts_the_rest() {
        let c = VoiceControl::default();
        let subs: Vec<String> = (0..12).map(|i| format!("peer-{i:02}")).collect();
        let v = VoiceView::capture(&c, subs.iter().map(String::as_str), Instant::now());
        assert_eq!(v.peers.len(), MAX_PEER_ROWS);
        assert_eq!(v.peers_hidden, 12 - MAX_PEER_ROWS);
    }

    #[test]
    fn a_stale_friend_answer_is_not_painted_as_friend() {
        let c = VoiceControl::default();
        let tok = c.friends.begin_fetch();
        let old = Instant::now()
            .checked_sub(crate::friend_cache::MAX_AGE + Duration::from_secs(1))
            .expect("clock history");
        assert!(c
            .friends
            .commit(tok, &["bob".to_owned()], &["bob".to_owned()], old));
        let v = VoiceView::capture(&c, ["bob"].into_iter(), Instant::now());
        assert!(!v.peers[0].friend);
    }

    #[test]
    fn unmuting_requests_a_transmit_approval_and_muting_does_not() {
        let c = VoiceControl::default();
        assert!(c.mic_muted(), "fresh control is muted");
        apply_op(&c, VoiceUiOp::ToggleMic, None);
        assert!(!c.mic_muted());
        assert!(c.transmit_approval_pending());

        let live = VoiceControl::default();
        live.set_mic_muted(false);
        apply_op(&live, VoiceUiOp::ToggleMic, None);
        assert!(live.mic_muted());
        assert!(!live.transmit_approval_pending());
    }

    #[test]
    fn volume_steps_are_clamped_to_the_offered_range() {
        let c = VoiceControl::default();
        apply_op(&c, VoiceUiOp::VolumeStep(VOLUME_STEP_PCT), None);
        assert_eq!(c.output_volume_pct(), OUTPUT_VOLUME_MAX_PCT, "no boost");
        for _ in 0..20 {
            apply_op(&c, VoiceUiOp::VolumeStep(-VOLUME_STEP_PCT), None);
        }
        assert_eq!(c.output_volume_pct(), 0);
        apply_op(&c, VoiceUiOp::VolumeStep(VOLUME_STEP_PCT), None);
        assert_eq!(c.output_volume_pct(), 10);
    }

    #[test]
    fn peer_volume_steps_need_a_selection() {
        let c = VoiceControl::default();
        apply_op(&c, VoiceUiOp::PeerVolumeStep(-VOLUME_STEP_PCT), None);
        assert_eq!(c.peer_volume_pct("bob"), OUTPUT_VOLUME_MAX_PCT);
        apply_op(&c, VoiceUiOp::PeerVolumeStep(-VOLUME_STEP_PCT), Some("bob"));
        assert_eq!(c.peer_volume_pct("bob"), 90);
    }

    #[test]
    fn the_shield_toggle_is_a_no_op_for_minors_and_works_for_adults() {
        let c = VoiceControl::default();
        apply_op(&c, VoiceUiOp::ToggleShield, None);
        assert!(c.shield_effective(), "minor: locked on");
        c.set_viewer_tier(AgeTier::Adult.into());
        apply_op(&c, VoiceUiOp::ToggleShield, None);
        assert!(!c.shield_effective(), "adult opted out");
        apply_op(&c, VoiceUiOp::ToggleShield, None);
        assert!(c.shield_effective(), "adult opted back in");
    }

    #[test]
    fn selection_ops_need_a_selection_and_toggle_the_right_reason() {
        let c = VoiceControl::default();
        apply_op(&c, VoiceUiOp::ToggleMuteSelected, None);
        apply_op(&c, VoiceUiOp::ToggleBlockSelected, None);
        assert_eq!(c.peer_explicit("bob"), Default::default());

        apply_op(&c, VoiceUiOp::ToggleMuteSelected, Some("bob"));
        assert!(c.peer_explicit("bob").muted && !c.peer_explicit("bob").blocked);
        apply_op(&c, VoiceUiOp::ToggleBlockSelected, Some("bob"));
        assert!(c.peer_explicit("bob").blocked);
        apply_op(&c, VoiceUiOp::ToggleMuteSelected, Some("bob"));
        assert!(!c.peer_explicit("bob").muted);
        assert!(c.peer_audibility("bob").silenced, "still blocked");
    }

    #[test]
    fn talk_mode_and_mic_test_flip() {
        let c = VoiceControl::default();
        assert_eq!(c.talk_mode(), TalkMode::Toggle);
        apply_op(&c, VoiceUiOp::ToggleTalkMode, None);
        assert_eq!(c.talk_mode(), TalkMode::Hold);
        apply_op(&c, VoiceUiOp::ToggleMicTest, None);
        assert!(c.mic_test_wanted());
    }

    #[test]
    fn safe_mode_op_mutes_and_exit_keeps_mic_off() {
        let c = VoiceControl::default();
        c.set_mic_muted(false);
        apply_op(&c, VoiceUiOp::ToggleSafeMode, None);
        assert!(c.safe_mode());
        assert!(c.mic_muted());
        apply_op(&c, VoiceUiOp::ToggleSafeMode, None);
        assert!(!c.safe_mode());
        assert!(c.mic_muted());
    }

    #[test]
    fn stale_device_index_is_ignored() {
        let c = VoiceControl::default();
        apply_op(&c, VoiceUiOp::SelectInput(3), None);
        assert!(
            c.device_snapshot().prefer_default_input,
            "out-of-range must not change preference / queue a select"
        );
        apply_op(&c, VoiceUiOp::SelectInput(DEVICE_DEFAULT_INDEX), None);
        assert!(c.mic_muted());
    }

    #[test]
    fn short_sub_cuts_on_char_boundaries() {
        assert_eq!(short_sub("0123456789abcdef"), "01234567");
        assert_eq!(short_sub("abc"), "abc");
        assert_eq!(short_sub("あいうえおかきくけこ"), "あいうえおかきく");
        assert_eq!(short_sub(""), "");
    }
}
