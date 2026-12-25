use std::sync::Mutex;
use std::time::{Duration, Instant};

use alchemy_audio_core::shield::ProximityShield;
use alchemy_voice_clip::{VoiceClipConfig, VoiceClipRingBuffer};

use super::*;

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
    let late = now + crate::friend_cache::MAX_AGE + Duration::from_secs(1);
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

#[test]
fn audio_level_snapshots_honor_mute_block_safe_mode_and_shield_fail_closed() {
    let c = VoiceControl::default();
    let now = Instant::now();

    // Local mic: muted by default -> zero even when input meter is high.
    c.publish_input_meter(90, 17, 20);
    c.set_local_speaking(true);
    assert_eq!(c.local_audio_level(), AudioLevelSnapshot::default());

    c.set_mic_muted(false);
    // Gate still closed (`SelfMicState::Muted`) -> fail-closed zero even if `local_speaking` was set.
    c.set_local_speaking(true);
    assert_eq!(c.local_audio_level(), AudioLevelSnapshot::default());

    c.publish_self_mic(true, false, true);
    let local = c.local_audio_level();
    assert!(local.speaking);
    assert!((local.rms_norm - 0.9).abs() < 1e-4);
    assert!((local.low_band_ratio - 0.8).abs() < 1e-4);

    // Remote peer: audible at distance, silenced by mute / block / Safe Mode / shield 0 m.
    c.note_peer_level(
        "bob",
        AudioLevelSnapshot {
            rms_norm: 0.75,
            low_band_ratio: 0.4,
            speaking: true,
        },
        now,
    );
    let audible = c.peer_audio_level("bob", Some(2.0), now);
    assert!(audible.speaking && (audible.rms_norm - 0.75).abs() < 1e-4);

    // Clearing level on a non-speech frame immediately zeroes lip-sync while keeping indicator hangover.
    c.clear_peer_level("bob");
    assert_eq!(
        c.peer_audio_level("bob", Some(2.0), now),
        AudioLevelSnapshot::default()
    );
    assert!(c.peer_speaking("bob", now));

    c.note_peer_level(
        "bob",
        AudioLevelSnapshot {
            rms_norm: 0.75,
            low_band_ratio: 0.4,
            speaking: true,
        },
        now,
    );
    assert_eq!(
        c.peer_audio_level("bob", Some(0.0), now),
        AudioLevelSnapshot::default()
    );
    assert_eq!(
        c.peer_audio_level("bob", None, now),
        AudioLevelSnapshot::default()
    );

    c.silence("bob", SilenceReason::Muted);
    assert_eq!(
        c.peer_audio_level("bob", Some(2.0), now),
        AudioLevelSnapshot::default()
    );
    c.restore("bob", SilenceReason::Muted);

    c.enter_safe_mode();
    assert_eq!(
        c.peer_audio_level("bob", Some(2.0), now),
        AudioLevelSnapshot::default()
    );
    befriend(&c, "bob", now);
    assert!(c.peer_audio_level("bob", Some(2.0), now).speaking);

    // Expired friend cache under Safe Mode at `later` must fail closed consistently.
    let later = now + crate::friend_cache::MAX_AGE + Duration::from_secs(1);
    c.note_peer_level(
        "bob",
        AudioLevelSnapshot {
            rms_norm: 0.75,
            low_band_ratio: 0.4,
            speaking: true,
        },
        later,
    );
    assert_eq!(
        c.peer_audio_level("bob", Some(2.0), later),
        AudioLevelSnapshot::default()
    );
}
