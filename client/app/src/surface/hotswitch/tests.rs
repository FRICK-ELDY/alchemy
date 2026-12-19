use super::*;

#[test]
fn desktop_role_input_ownership() {
    let gate = PresentationGate::default();
    gate.xr_session_live.store(true, Ordering::SeqCst);
    gate.set_vr_active(true);
    // LIVE but not READY → Desktop still owns (no boot dead zone).
    assert!(DesktopRole::Companion.owns_input(&gate));
    gate.mark_xr_started();
    assert!(!DesktopRole::Companion.owns_input(&gate));
    gate.set_vr_active(false);
    assert!(DesktopRole::Companion.owns_input(&gate));
    assert!(DesktopRole::Solo.owns_input(&gate));
    gate.xr_session_live.store(false, Ordering::SeqCst);
    gate.set_vr_active(true);
    assert!(DesktopRole::Companion.owns_input(&gate));
}

#[test]
fn toggle_vr_active_flips() {
    let gate = PresentationGate::default();
    assert!(gate.vr_active());
    assert!(!gate.toggle_vr_active());
    assert!(!gate.vr_active());
    assert!(gate.toggle_vr_active());
    assert!(gate.vr_active());
}

#[test]
fn start_session_and_host_rescue_request_flags() {
    let gate = PresentationGate::default();
    assert!(!gate.start_session_requested());
    assert!(!gate.host_rescue_requested());
    gate.request_start_session();
    gate.request_host_rescue();
    assert!(gate.start_session_requested());
    assert!(gate.host_rescue_requested());
    assert!(gate.take_start_session_requested());
    assert!(!gate.take_start_session_requested());
    assert!(gate.take_host_rescue_requested());
    assert!(!gate.take_host_rescue_requested());
}

#[test]
fn hysteresis_delays_auto_switch() {
    let gate = PresentationGate::default();
    let cfg = HotswitchConfig {
        hysteresis: Duration::from_millis(100),
        ..HotswitchConfig::default()
    };
    let mut ctrl = HotswitchController::new(true, cfg);
    let t0 = Instant::now();
    ctrl.on_presence(false, t0);
    ctrl.tick(&gate, t0);
    assert!(gate.vr_active(), "should still be VR before hysteresis");
    ctrl.tick(&gate, t0 + Duration::from_millis(150));
    assert!(!gate.vr_active());
}

#[test]
fn auto_off_ignores_presence() {
    let gate = PresentationGate::default();
    gate.set_hotswitch_auto(false);
    let mut ctrl = HotswitchController::new(true, HotswitchConfig::default());
    let t0 = Instant::now();
    ctrl.on_presence(false, t0);
    ctrl.tick(&gate, t0 + Duration::from_secs(1));
    assert!(gate.vr_active());
}

#[test]
fn never_present_suppresses_auto() {
    let gate = PresentationGate::default();
    let cfg = HotswitchConfig {
        presence_grace: Duration::from_millis(50),
        ..HotswitchConfig::default()
    };
    let mut ctrl = HotswitchController::new(true, cfg);
    let t0 = Instant::now();
    ctrl.tick(&gate, t0 + Duration::from_millis(60));
    assert!(gate.auto_suppressed.load(Ordering::SeqCst));
    assert!(!gate.hotswitch_auto());
    // Manual still works.
    gate.set_vr_active(false);
    assert!(!gate.vr_active());
}

#[test]
fn rapid_flips_suppress_auto() {
    let gate = PresentationGate::default();
    let cfg = HotswitchConfig {
        hysteresis: Duration::ZERO,
        max_flips_per_window: 3,
        flip_window: Duration::from_secs(10),
        ..HotswitchConfig::default()
    };
    let mut ctrl = HotswitchController::new(true, cfg);
    let t0 = Instant::now();
    for (i, present) in [false, true, false, true].into_iter().enumerate() {
        let t = t0 + Duration::from_millis(i as u64 * 10);
        ctrl.on_presence(present, t);
        ctrl.tick(&gate, t);
    }
    assert!(gate.auto_suppressed.load(Ordering::SeqCst));
}

#[test]
fn manual_note_clears_pending_auto_revert() {
    let gate = PresentationGate::default();
    let cfg = HotswitchConfig {
        hysteresis: Duration::from_millis(50),
        ..HotswitchConfig::default()
    };
    let mut ctrl = HotswitchController::new(true, cfg);
    let t0 = Instant::now();
    ctrl.on_presence(false, t0);
    // User manually stays in VR before debounce fires.
    gate.set_vr_active(true);
    ctrl.note_manual(true);
    ctrl.tick(&gate, t0 + Duration::from_millis(100));
    assert!(gate.vr_active());
}
