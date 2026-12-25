use std::time::{Duration, Instant};

use alchemy_client_core::avatar_import::MAX_AVATAR_MORPH_TARGETS;
use alchemy_voice_bus::voice_control::{
    AgeTier, SelfMicState, SilenceReason, VoiceControl, SPEAKING_HOLD,
};

use crate::mesh::BlendShapeTarget;
use crate::scene::avatar_rig::MAX_ACTIVE_AVATAR_RIGS;
use crate::voice::control::AudioLevelSnapshot;

use super::*;

fn named_target(name: &str) -> BlendShapeTarget {
    BlendShapeTarget {
        name: Some(name.to_owned()),
        deltas: Vec::new(),
    }
}

fn standard_vrm_targets() -> Vec<BlendShapeTarget> {
    vec![
        named_target("aa"),        // 0
        named_target("ih"),        // 1
        named_target("ou"),        // 2
        named_target("ee"),        // 3
        named_target("oh"),        // 4
        named_target("blink"),     // 5
        named_target("happy"),     // 6
        named_target("angry"),     // 7
        named_target("sad"),       // 8
        named_target("relaxed"),   // 9
        named_target("surprised"), // 10
        named_target("hat_off"),   // 11
    ]
}

fn befriend(c: &VoiceControl, sub: &str, now: Instant) {
    let tok = c.friends.begin_fetch();
    assert!(c
        .friends
        .commit(tok, &[sub.to_owned()], &[sub.to_owned()], now));
}

fn assert_all_visemes_zero(weights: &[f32; MAX_AVATAR_MORPH_TARGETS]) {
    for (i, &w) in weights.iter().enumerate().take(VISEME_COUNT) {
        assert_eq!(w, 0.0, "viseme slot {i} must be 0.0");
    }
}

#[test]
fn silence_mute_block_safe_mode_and_personal_space_force_visemes_to_zero() {
    let targets = standard_vrm_targets();
    let mut pool = AvatarExpressionPool::new();
    assert!(pool.register_avatar(10, &targets));
    assert!(pool.register_avatar(20, &targets));

    let control = VoiceControl::default();
    let now = Instant::now();
    let mut out = [0.0f32; MAX_AVATAR_MORPH_TARGETS];

    // 1. Local mic: starts muted -> visemes stay 0.0 even with meter > 0.
    control.publish_input_meter(85, 17, 30);
    control.set_local_speaking(true);
    let _ = pool.step_and_write(10, control.local_audio_level(), 1.0 / 60.0, &mut out);
    assert_all_visemes_zero(&out);

    // Unmuted + speaking -> visemes open.
    control.set_mic_muted(false);
    control.publish_self_mic(true, false, true);
    let _ = pool.step_and_write(10, control.local_audio_level(), 1.0 / 60.0, &mut out);
    let local_sum: f32 = out[0..VISEME_COUNT].iter().sum();
    assert!(
        local_sum > 0.05,
        "expected active local visemes, got {local_sum}"
    );

    // Mute immediately snaps visemes back to 0.0 on the very next frame.
    control.set_mic_muted(true);
    let _ = pool.step_and_write(10, control.local_audio_level(), 1.0 / 60.0, &mut out);
    assert_all_visemes_zero(&out);

    // Unavailable mic also forces 0.0.
    control.set_mic_muted(false);
    control.publish_self_mic(false, true, true);
    let _ = pool.step_and_write(10, control.local_audio_level(), 1.0 / 60.0, &mut out);
    assert_all_visemes_zero(&out);
    assert_eq!(control.self_mic_state(), SelfMicState::Unavailable);

    // 2. Remote peer speaking at audible distance.
    control.set_viewer_tier(AgeTier::Minor);
    control.note_peer_level(
        "bob",
        AudioLevelSnapshot {
            rms_norm: 0.8,
            low_band_ratio: 0.55,
            speaking: true,
        },
        now,
    );
    let level_far = control.peer_audio_level("bob", Some(2.0), now);
    assert!(level_far.speaking && level_far.rms_norm > 0.5);
    let _ = pool.step_and_write(20, level_far, 1.0 / 60.0, &mut out);
    assert!(out[0..VISEME_COUNT].iter().sum::<f32>() > 0.05);

    // Remote muted -> immediate 0.0.
    control.silence("bob", SilenceReason::Muted);
    let _ = pool.step_and_write(
        20,
        control.peer_audio_level("bob", Some(2.0), now),
        1.0 / 60.0,
        &mut out,
    );
    assert_all_visemes_zero(&out);
    control.restore("bob", SilenceReason::Muted);

    // Remote blocked -> immediate 0.0.
    control.silence("bob", SilenceReason::Blocked);
    let _ = pool.step_and_write(
        20,
        control.peer_audio_level("bob", Some(2.0), now),
        1.0 / 60.0,
        &mut out,
    );
    assert_all_visemes_zero(&out);
    control.restore("bob", SilenceReason::Blocked);

    // Safe Mode hides non-friends -> immediate 0.0.
    control.enter_safe_mode();
    let _ = pool.step_and_write(
        20,
        control.peer_audio_level("bob", Some(2.0), now),
        1.0 / 60.0,
        &mut out,
    );
    assert_all_visemes_zero(&out);

    // Friend remains audible under Safe Mode.
    befriend(&control, "bob", now);
    let _ = pool.step_and_write(
        20,
        control.peer_audio_level("bob", Some(2.0), now),
        1.0 / 60.0,
        &mut out,
    );
    assert!(out[0..VISEME_COUNT].iter().sum::<f32>() > 0.05);
    control.exit_safe_mode();

    // Personal-space full attenuation for non-friend at 0 m (or unknown distance) -> 0.0.
    control.note_peer_level(
        "stranger",
        AudioLevelSnapshot {
            rms_norm: 0.9,
            low_band_ratio: 0.6,
            speaking: true,
        },
        now,
    );
    let _ = pool.step_and_write(
        20,
        control.peer_audio_level("stranger", Some(0.0), now),
        1.0 / 60.0,
        &mut out,
    );
    assert_all_visemes_zero(&out);
    let _ = pool.step_and_write(
        20,
        control.peer_audio_level("stranger", None, now),
        1.0 / 60.0,
        &mut out,
    );
    assert_all_visemes_zero(&out);

    // Expired speaking hangover -> 0.0.
    let expired = now + SPEAKING_HOLD + Duration::from_millis(10);
    let _ = pool.step_and_write(
        20,
        control.peer_audio_level("stranger", Some(3.0), expired),
        1.0 / 60.0,
        &mut out,
    );
    assert_all_visemes_zero(&out);
}

#[test]
fn override_blink_and_override_mouth_prevent_double_addition() {
    let binding = AvatarExpressionBinding::from_blend_shapes(&standard_vrm_targets());
    let mut composer = ExpressionComposer::new(binding);
    let mut out = [0.0f32; MAX_AVATAR_MORPH_TARGETS];
    let speech = [0.8, 0.2, 0.0, 0.0, 0.0];

    // Baseline (no preset): both lip-sync and blink pass through.
    let _ = composer.evaluate_into(speech, 1.0, &mut out);
    assert!((out[0] - 0.8).abs() < 1e-5);
    assert!((out[5] - 1.0).abs() < 1e-5);

    // Happy default policy: overrideBlink = Block, overrideMouth = Blend.
    composer.set_preset_weight(VrmExpressionPreset::Happy, 0.5);
    let _ = composer.evaluate_into(speech, 1.0, &mut out);
    assert_eq!(
        out[5], 0.0,
        "overrideBlink=Block must suppress blink to 0.0"
    );
    assert!(
        (out[0] - 0.4).abs() < 1e-5,
        "overrideMouth=Blend at 0.5 must scale viseme by 0.5, got {}",
        out[0]
    );
    assert!(
        (out[6] - 0.5).abs() < 1e-5,
        "happy preset weight expected 0.5"
    );

    // Surprised default policy: overrideBlink = Block, overrideMouth = Block.
    composer.reset_active_states();
    composer.set_preset_weight(VrmExpressionPreset::Surprised, 0.7);
    let _ = composer.evaluate_into(speech, 0.9, &mut out);
    assert_eq!(out[5], 0.0, "surprised blocks blink");
    assert_all_visemes_zero(&out);
    assert!((out[10] - 0.7).abs() < 1e-5);

    // Overlapping preset + viseme targeting the same slot still clamps to <= 1.0.
    let mut custom = ExpressionPresetDef::new(
        VrmExpressionPreset::Angry,
        ExpressionOverrideMode::None,
        ExpressionOverrideMode::None,
    );
    custom.push_morph(0, 0.9);
    composer.reset_active_states();
    composer.set_preset_def(custom);
    composer.set_preset_weight(VrmExpressionPreset::Angry, 1.0);
    let _ = composer.evaluate_into([0.9, 0.0, 0.0, 0.0, 0.0], 0.0, &mut out);
    assert_eq!(out[0], 1.0, "sum > 1.0 must clamp fail-closed to 1.0");
}

#[test]
fn non_finite_negative_and_above_one_weights_are_clamped_fail_closed() {
    assert_eq!(sanitize_weight(f32::NAN), 0.0);
    assert_eq!(sanitize_weight(f32::INFINITY), 0.0);
    assert_eq!(sanitize_weight(f32::NEG_INFINITY), 0.0);
    assert_eq!(sanitize_weight(-0.5), 0.0);
    assert_eq!(sanitize_weight(1.75), 1.0);
    assert_eq!(sanitize_weight(0.42), 0.42);

    let binding = AvatarExpressionBinding::from_blend_shapes(&standard_vrm_targets());
    let mut composer = ExpressionComposer::new(binding);
    composer.set_preset_weight(VrmExpressionPreset::Happy, f32::NAN);
    assert_eq!(composer.preset_weight(VrmExpressionPreset::Happy), 0.0);
    composer.set_preset_weight(VrmExpressionPreset::Angry, 5.0);
    assert_eq!(composer.preset_weight(VrmExpressionPreset::Angry), 1.0);
    composer.set_preset_weight(VrmExpressionPreset::Sad, -2.0);
    assert_eq!(composer.preset_weight(VrmExpressionPreset::Sad), 0.0);

    let mut out = [0.0f32; MAX_AVATAR_MORPH_TARGETS];
    let _ = composer.evaluate_into(
        [f32::NAN, f32::INFINITY, -1.0, 3.5, f32::NEG_INFINITY],
        f32::NAN,
        &mut out,
    );
    for (idx, &w) in out.iter().enumerate() {
        assert!(
            w.is_finite() && (0.0..=1.0).contains(&w),
            "slot {idx} out of [0, 1]: {w}"
        );
    }

    // LipSyncState with non-finite input snaps to 0.0; non-positive / non-finite dt holds current weights.
    let mut lip = LipSyncState::new();
    let active = AudioLevelSnapshot {
        rms_norm: 0.8,
        low_band_ratio: 0.5,
        speaking: true,
    };
    let stepped = lip.step(active, 1.0 / 60.0);
    assert_eq!(lip.step(active, 0.0), stepped);
    assert_eq!(lip.step(active, -0.1), stepped);
    assert_eq!(lip.step(active, f32::NAN), stepped);
    let w = lip.step(
        AudioLevelSnapshot {
            rms_norm: f32::NAN,
            low_band_ratio: f32::INFINITY,
            speaking: true,
        },
        f32::NAN,
    );
    assert_eq!(w, [0.0; VISEME_COUNT]);
}

#[test]
fn avatar_swap_removal_and_room_leave_reset_expression_state_immediately() {
    let targets = standard_vrm_targets();
    let mut pool = AvatarExpressionPool::new();
    assert!(pool.register_avatar(42, &targets));

    let mut toggle = ModularAvatarToggleDef::new(1, Some(1));
    toggle.push_morph(11, 1.0);
    toggle.push_submesh(2, SubmeshVisibility::Hidden);
    pool.register_ma_toggles(42, &[toggle]);
    assert!(pool.set_ma_toggle_state(42, 1, ToggleState::Active));
    pool.set_preset_weight(42, VrmExpressionPreset::Happy, 0.8);

    let mut out = [0.0f32; MAX_AVATAR_MORPH_TARGETS];
    let speaking = AudioLevelSnapshot {
        rms_norm: 0.9,
        low_band_ratio: 0.5,
        speaking: true,
    };
    let mask = pool.step_and_write(42, speaking, 1.0 / 60.0, &mut out);
    assert_eq!(mask, 1u64 << 2);
    assert!((out[11] - 1.0).abs() < 1e-5);
    assert!((out[6] - 0.8).abs() < 1e-5);

    // Avatar swap (re-register same entity_id) must clear all prior preset / MA / lip-sync state.
    assert!(pool.register_avatar(42, &targets));
    assert_eq!(pool.entry_lip_sync_weights(42), Some([0.0; VISEME_COUNT]));
    assert_eq!(
        pool.entry_preset_weight(42, VrmExpressionPreset::Happy),
        Some(0.0)
    );
    assert_eq!(pool.entry_ma_toggle_state(42, 1), None);
    let mask_after_swap =
        pool.step_and_write(42, AudioLevelSnapshot::default(), 1.0 / 60.0, &mut out);
    assert_eq!(mask_after_swap, 0);
    assert_eq!(out[6], 0.0);
    assert_eq!(out[11], 0.0);

    // Single removal zeroes output fail-closed.
    pool.remove_avatar(42);
    assert!(pool.is_empty());
    out.fill(0.5);
    let mask_removed = pool.step_and_write(42, speaking, 1.0 / 60.0, &mut out);
    assert_eq!(mask_removed, 0);
    assert!(out.iter().all(|&w| w == 0.0));

    // Room Leave (clear) drops all avatars immediately.
    assert!(pool.register_avatar(1, &targets));
    assert!(pool.register_avatar(2, &targets));
    assert_eq!(pool.len(), 2);
    pool.clear();
    assert!(pool.is_empty());
}

#[test]
fn ma_exclusive_group_arbitration_and_submesh_visibility_mask() {
    let binding = AvatarExpressionBinding::from_blend_shapes(&standard_vrm_targets());
    let mut composer = ExpressionComposer::new(binding);

    let mut outfit_a = ModularAvatarToggleDef::new(100, Some(7));
    outfit_a.push_submesh(1, SubmeshVisibility::Hidden);
    outfit_a.push_morph(11, 0.6);

    let mut outfit_b = ModularAvatarToggleDef::new(101, Some(7));
    outfit_b.push_submesh(3, SubmeshVisibility::Hidden);

    let mut reveal_slot3 = ModularAvatarToggleDef::new(102, None);
    reveal_slot3.push_submesh(3, SubmeshVisibility::Visible);

    composer.register_ma_toggles(&[outfit_a, outfit_b, reveal_slot3]);
    assert!(composer.set_ma_toggle_state(100, ToggleState::Active));
    assert_eq!(composer.ma_toggle_state(100), Some(ToggleState::Active));
    assert_eq!(composer.ma_toggle_state(101), Some(ToggleState::Inactive));

    let mut out = [0.0f32; MAX_AVATAR_MORPH_TARGETS];
    let mask_a = composer.evaluate_into([0.0; VISEME_COUNT], 0.0, &mut out);
    assert_eq!(mask_a, 1u64 << 1);
    assert!((out[11] - 0.6).abs() < 1e-5);

    // Activating outfit_b in exclusive group 7 automatically deactivates outfit_a.
    assert!(composer.set_ma_toggle_state(101, ToggleState::Active));
    assert_eq!(composer.ma_toggle_state(100), Some(ToggleState::Inactive));
    assert_eq!(composer.ma_toggle_state(101), Some(ToggleState::Active));
    let mask_b = composer.evaluate_into([0.0; VISEME_COUNT], 0.0, &mut out);
    assert_eq!(mask_b, 1u64 << 3);
    assert_eq!(out[11], 0.0);

    // Independent visibility override clears hidden bit for submesh 3.
    assert!(composer.set_ma_toggle_state(102, ToggleState::Active));
    let mask_c = composer.evaluate_into([0.0; VISEME_COUNT], 0.0, &mut out);
    assert_eq!(mask_c, 0);
}

#[test]
fn auto_blink_is_deterministic_and_bounded() {
    let mut a = AutoBlinkState::seeded(777);
    let mut b = AutoBlinkState::seeded(777);
    let mut saw_peak = false;
    let mut saw_open_after_peak = false;

    // Step 8 seconds at 60 Hz: must trigger at least one complete blink cycle.
    for _ in 0..480 {
        let wa = a.step(1.0 / 60.0);
        let wb = b.step(1.0 / 60.0);
        assert_eq!(wa, wb, "same seed must produce identical blink trajectory");
        assert!(wa.is_finite() && (0.0..=1.0).contains(&wa));
        if wa >= 0.99 {
            saw_peak = true;
        } else if saw_peak && wa == 0.0 {
            saw_open_after_peak = true;
        }
    }
    assert!(saw_peak, "auto-blink must close eyes within 8 seconds");
    assert!(
        saw_open_after_peak,
        "auto-blink must reopen eyes after peak"
    );

    // Non-finite / negative dt never corrupts state.
    let before = a.weight();
    assert_eq!(a.step(f32::NAN), before);
    assert_eq!(a.step(-1.0), before);
}

#[test]
fn pool_enforces_active_avatar_cap_fail_closed() {
    let targets = standard_vrm_targets();
    let mut pool = AvatarExpressionPool::new();
    for id in 0..MAX_ACTIVE_AVATAR_RIGS as u32 {
        assert!(pool.register_avatar(id, &targets));
    }
    assert!(!pool.register_avatar(MAX_ACTIVE_AVATAR_RIGS as u32, &targets));
    assert_eq!(pool.len(), MAX_ACTIVE_AVATAR_RIGS);
}

#[test]
fn vrm0_and_vrc_blendshape_aliases_resolve_correctly() {
    let targets = vec![
        named_target("vrc.v_aa"),
        named_target("Fcl_MTH_I"),
        named_target("U"),
        named_target("vrc.v_e"),
        named_target("O"),
        named_target("Blink_L"),
        named_target("Blink_R"),
        named_target("Joy"),
        named_target("Sorrow"),
    ];
    let binding = AvatarExpressionBinding::from_blend_shapes(&targets);
    assert_eq!(
        binding.viseme_indices,
        [Some(0), Some(1), Some(2), Some(3), Some(4)]
    );
    assert_eq!(binding.blink_index, None);
    assert_eq!(binding.blink_left_index, Some(5));
    assert_eq!(binding.blink_right_index, Some(6));
    assert_eq!(
        binding.presets[VrmExpressionPreset::Happy.index()].morph_binding_len,
        1
    );
    assert_eq!(
        binding.presets[VrmExpressionPreset::Sad.index()].morph_binding_len,
        1
    );

    // Split left/right blink targets both receive auto-blink weight when unified `blink` is absent.
    let composer = ExpressionComposer::new(binding);
    let mut out = [0.0f32; MAX_AVATAR_MORPH_TARGETS];
    let _ = composer.evaluate_into([0.0; VISEME_COUNT], 0.75, &mut out);
    assert!((out[5] - 0.75).abs() < 1e-5);
    assert!((out[6] - 0.75).abs() < 1e-5);
}
