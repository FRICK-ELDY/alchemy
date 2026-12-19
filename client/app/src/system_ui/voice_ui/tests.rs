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
