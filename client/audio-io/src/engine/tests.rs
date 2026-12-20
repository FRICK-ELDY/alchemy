use alchemy_audio_core::send::SendConfig;
use alchemy_protocol::decode_limits::MAX_AUDIO_PAYLOAD_BYTES;

use crate::backend::{
    AudioBackend, BackendKind, DeviceEvent, DeviceInfo, DeviceSelector, InputStream, OutputStream,
};
use crate::codec::test_signal::voiced_frame;
use crate::codec::EncoderConfig;
use crate::error::{AudioError, DeviceFault, Direction};
use crate::gate::{BlockReason, GateState};
use crate::null::SimulatedBackend;
use crate::send::{SendOutcome, SuppressReason, VoiceSender};
use crate::{FRAME_SAMPLES, STEREO_FRAME_SAMPLES};

use super::*;

/// A "real device" stand-in (reports `Cpal`) that the tests can steer.
fn open_fake(fail: Option<DeviceFault>) -> (VoiceIo, OpenReport, SimulatedBackend) {
    let dev = SimulatedBackend::new(BackendKind::Cpal);
    dev.with(|b| b.fail_opens_with(fail));
    let (io, report) = VoiceIo::open(
        Box::new(dev.clone()),
        DeviceSelector::Default,
        DeviceSelector::Default,
        VoiceIoConfig::default(),
    );
    (io, report, dev)
}

fn sender() -> VoiceSender {
    VoiceSender::new(SendConfig::default(), EncoderConfig::default()).unwrap()
}

fn speech(k: usize) -> Vec<f32> {
    voiced_frame(k).iter().map(|v| v * 1.5).collect()
}

fn step(
    io: &mut VoiceIo,
    dev: &SimulatedBackend,
    s: &mut VoiceSender,
    k: usize,
    muted: bool,
) -> Option<SendOutcome> {
    dev.with(|b| b.feed_capture(&speech(k)));
    let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
    io.process_capture(s, muted, &mut buf).unwrap()
}

fn is_encoded(o: &Option<SendOutcome>) -> bool {
    matches!(o, Some(SendOutcome::Encoded { .. }))
}

#[test]
fn headless_start_falls_back_to_null_when_nothing_opens() {
    let (io, report, _dev) = open_fake(Some(DeviceFault::NotFound));
    assert_eq!(report.fell_back_from, Some(BackendKind::Cpal));
    assert_eq!(report.backend, BackendKind::Null);
    assert!(report.input.is_active() && report.output.is_active());
    assert_eq!(io.backend_kind(), BackendKind::Null);
}

#[test]
fn null_instance_starts_and_refuses_transmit() {
    let (mut io, report) = VoiceIo::open_null(VoiceIoConfig::default());
    assert_eq!(report.fell_back_from, None);
    assert_eq!(io.approve_transmit(), Err(ApproveError::NoInputDevice));
    assert_eq!(
        io.gate_state(),
        GateState::Closed(BlockReason::NoInputDevice)
    );
    let mut frame = vec![0.0; FRAME_SAMPLES];
    assert!(!io.pop_capture_frame(&mut frame));
    assert!(io.play_stereo(&frame, &frame));
    io.service();
}

#[test]
fn open_default_never_fails_even_without_hardware() {
    let (io, report) = VoiceIo::open_default(VoiceIoConfig::default());
    // Either real devices opened, or we are on the headless backend.
    if report.backend == BackendKind::Null {
        assert!(report.input.is_active());
    }
    assert_eq!(io.backend_kind(), report.backend);
}

/// Output works, only the microphone is denied.
struct DenyInput(SimulatedBackend);

impl AudioBackend for DenyInput {
    fn kind(&self) -> BackendKind {
        BackendKind::Cpal
    }
    fn list_devices(&mut self) -> Result<Vec<DeviceInfo>, AudioError> {
        self.0.list_devices()
    }
    fn open_input(&mut self, _: &DeviceSelector, _: usize) -> Result<InputStream, AudioError> {
        Err(AudioError::new(
            Direction::Input,
            DeviceFault::PermissionDenied,
        ))
    }
    fn open_output(&mut self, sel: &DeviceSelector, n: usize) -> Result<OutputStream, AudioError> {
        self.0.open_output(sel, n)
    }
    fn close_input(&mut self) {}
    fn close_output(&mut self) {
        self.0.close_output();
    }
    fn poll_faults(&mut self, out: &mut Vec<DeviceEvent>) {
        self.0.poll_faults(out);
    }
    fn poll_events(&mut self, out: &mut Vec<DeviceEvent>) {
        self.0.poll_events(out);
    }
    fn device_latency_ms(&self) -> (f32, f32) {
        (0.0, 0.0)
    }
}

#[test]
fn permission_denied_is_distinct_and_per_direction() {
    let (mut io, report) = VoiceIo::open(
        Box::new(DenyInput(SimulatedBackend::new(BackendKind::Cpal))),
        DeviceSelector::Default,
        DeviceSelector::Default,
        VoiceIoConfig::default(),
    );
    assert_eq!(report.fell_back_from, None, "speakers still work");
    assert_eq!(
        report.input,
        StreamState::Unavailable(DeviceFault::PermissionDenied)
    );
    assert!(report.output.is_active());
    assert_eq!(
        io.gate_state(),
        GateState::Closed(BlockReason::PermissionDenied)
    );
    assert!(matches!(
        io.approve_transmit(),
        Err(ApproveError::InputUnavailable(_))
    ));
}

#[test]
fn transmit_requires_explicit_approval_and_closed_gate_never_encodes() {
    let (mut io, _r, dev) = open_fake(None);
    let mut s = sender();
    let o = step(&mut io, &dev, &mut s, 0, false);
    assert!(matches!(
        o,
        Some(SendOutcome::Suppressed {
            reason: SuppressReason::GateClosed(BlockReason::NotYetApproved),
            ..
        })
    ));
    assert_eq!(s.encode_timing().count(), 0);
    io.approve_transmit().unwrap();
    assert!(is_encoded(&step(&mut io, &dev, &mut s, 1, false)));
}

#[test]
fn device_switch_loss_denial_and_route_change_stop_sending_until_reapproval() {
    enum How {
        Select,
        Reopen,
        Event(DeviceEvent),
    }
    for how in [
        How::Select,
        How::Reopen,
        How::Event(DeviceEvent::InputLost),
        How::Event(DeviceEvent::InputPermissionDenied),
        How::Event(DeviceEvent::InputRouteChanged),
    ] {
        let (mut io, _r, dev) = open_fake(None);
        let mut s = sender();
        io.approve_transmit().unwrap();
        assert!(is_encoded(&step(&mut io, &dev, &mut s, 0, false)));

        match how {
            How::Select => io
                .select_input(DeviceSelector::ById("null:input".into()))
                .unwrap(),
            How::Reopen => io.reopen_input().unwrap(),
            How::Event(ev) => {
                dev.with(|b| b.inject_event(ev));
                assert_eq!(io.service(), &[ev]);
                // Lost / denied streams are gone; bring the mic back like a user would.
                if ev != DeviceEvent::InputRouteChanged {
                    assert!(!io.input_state().is_active());
                    io.reopen_input().unwrap();
                }
            }
        }
        // The microphone is live again but must NOT transmit by itself, however long.
        for k in 1..20 {
            let o = step(&mut io, &dev, &mut s, k, false);
            assert!(!is_encoded(&o), "frame {k} was sent without re-approval");
        }
        io.approve_transmit().unwrap();
        assert!(is_encoded(&step(&mut io, &dev, &mut s, 21, false)));
    }
}

#[test]
fn failed_reopen_keeps_the_gate_closed_and_approval_is_refused() {
    let (mut io, _r, dev) = open_fake(None);
    io.approve_transmit().unwrap();
    dev.with(|b| b.fail_opens_with(Some(DeviceFault::Busy)));
    assert!(io.select_input(DeviceSelector::Default).is_err());
    assert_eq!(
        *io.input_state(),
        StreamState::Unavailable(DeviceFault::Busy)
    );
    assert_ne!(io.gate_state(), GateState::Open);
    assert!(io.approve_transmit().is_err());
}

#[test]
fn mic_test_loops_back_locally_and_never_reaches_the_encoder() {
    let (mut io, _r, dev) = open_fake(None);
    let mut s = sender();
    io.approve_transmit().unwrap();
    io.set_mic_test(true);
    for k in 0..10 {
        let o = step(&mut io, &dev, &mut s, k, false);
        assert!(matches!(
            o,
            Some(SendOutcome::Suppressed {
                reason: SuppressReason::MicTest,
                ..
            })
        ));
    }
    assert_eq!(
        s.encode_timing().count(),
        0,
        "encoder never saw mic-test audio"
    );
    assert_eq!(
        s.next_seq(),
        0,
        "no seq consumed: nothing for network / report ring"
    );
    assert_eq!(
        io.counters().loopback_frames,
        4,
        "bounded by the playback queue"
    );
    dev.with(|b| b.poll_events(&mut Vec::new()));
    assert!(
        dev.with(|b| b.sunk_samples()) > 0,
        "audio reached the local speakers"
    );

    // Mute silences the loopback too; turning the test off restores sending.
    let before = io.counters().loopback_frames;
    step(&mut io, &dev, &mut s, 11, true);
    assert_eq!(io.counters().loopback_frames, before);
    io.set_mic_test(false);
    // The first unmuted tick crosses the mute boundary: audio queued during the mute is
    // discarded, not sent.
    assert!(!is_encoded(&step(&mut io, &dev, &mut s, 12, false)));
    assert!(is_encoded(&step(&mut io, &dev, &mut s, 13, false)));
}

/// Feed `n` frames of recognisable audio without processing them.
fn queue(dev: &SimulatedBackend, n: usize) {
    for k in 0..n {
        dev.with(|b| b.feed_capture(&speech(k)));
    }
}

fn process(io: &mut VoiceIo, s: &mut VoiceSender, muted: bool) -> Option<SendOutcome> {
    let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
    io.process_capture(s, muted, &mut buf).unwrap()
}

fn feed_silence(dev: &SimulatedBackend) {
    dev.with(|b| b.feed_capture(&vec![0.0; FRAME_SAMPLES]));
}

#[test]
fn talk_spurt_does_not_leak_across_a_mute() {
    let (mut io, _r, dev) = open_fake(None);
    let mut s = sender();
    io.approve_transmit().unwrap();
    for k in 0..5 {
        assert!(is_encoded(&step(&mut io, &dev, &mut s, k, false)));
    }
    // Mute in the middle of speech, then unmute into a silent room: the VAD hangover and the
    // encoder look-ahead of the cut-off speech must not produce packets.
    step(&mut io, &dev, &mut s, 5, true);
    for _ in 0..14 {
        feed_silence(&dev);
        let o = process(&mut io, &mut s, false);
        assert!(!is_encoded(&o), "stale talk spurt was encoded: {o:?}");
    }
    assert_eq!(s.encode_timing().count(), 5);
}

#[test]
fn talk_spurt_does_not_leak_across_a_device_change() {
    let (mut io, _r, dev) = open_fake(None);
    let mut s = sender();
    io.approve_transmit().unwrap();
    for k in 0..5 {
        assert!(is_encoded(&step(&mut io, &dev, &mut s, k, false)));
    }
    // Switch microphone without the app pumping capture while the gate is closed.
    io.select_input(DeviceSelector::ById("null:input".into()))
        .unwrap();
    io.approve_transmit().unwrap();
    for _ in 0..14 {
        feed_silence(&dev);
        let o = process(&mut io, &mut s, false);
        assert!(!is_encoded(&o), "old source's hangover was encoded: {o:?}");
    }
    assert_eq!(s.encode_timing().count(), 5);
}

#[test]
fn event_flood_is_deduplicated_and_cannot_push_out_a_fault() {
    let (mut io, _r, dev) = open_fake(None);
    for _ in 0..100 {
        dev.with(|b| b.inject_event(DeviceEvent::OutputRouteChanged));
    }
    dev.with(|b| b.inject_event(DeviceEvent::InputLost));
    assert_eq!(
        io.service(),
        &[DeviceEvent::OutputRouteChanged, DeviceEvent::InputLost]
    );
}

#[test]
fn popping_a_frame_directly_still_honours_pending_faults() {
    let (mut io, _r, dev) = open_fake(None);
    io.approve_transmit().unwrap();
    dev.with(|b| b.feed_capture(&speech(0)));
    dev.with(|b| b.inject_event(DeviceEvent::InputRouteChanged));
    let mut frame = vec![0.0; FRAME_SAMPLES];
    assert!(
        !io.pop_capture_frame(&mut frame),
        "queued audio is discarded on a route change"
    );
    assert_eq!(
        io.gate_state(),
        GateState::Closed(BlockReason::InputRouteChanged)
    );
}

#[test]
fn absurd_config_values_do_not_panic_or_starve_playback() {
    let dev = SimulatedBackend::new(BackendKind::Cpal);
    let cfg = VoiceIoConfig {
        capture_ring_frames: usize::MAX,
        capture_backlog_frames: usize::MAX,
        playback_ring_frames: usize::MAX,
        playback_queue_frames: 0,
    };
    let (mut io, _r) = VoiceIo::open(
        Box::new(dev.clone()),
        DeviceSelector::Default,
        DeviceSelector::Default,
        cfg,
    );
    let f = vec![0.1; FRAME_SAMPLES];
    assert!(
        io.play_stereo(&f, &f),
        "a queue limit of 0 still passes one frame"
    );
    dev.with(|b| b.feed_capture(&speech(0)));
    let mut frame = vec![0.0; FRAME_SAMPLES];
    assert!(io.pop_capture_frame(&mut frame));
}

#[test]
fn audio_captured_before_approval_is_never_sent() {
    let (mut io, _r, dev) = open_fake(None);
    let mut s = sender();
    queue(&dev, 3);
    io.approve_transmit().unwrap();
    assert!(
        process(&mut io, &mut s, false).is_none(),
        "stale backlog discarded"
    );
    assert_eq!(s.encode_timing().count(), 0);
}

#[test]
fn mic_test_audio_is_not_encoded_after_the_test_ends() {
    let (mut io, _r, dev) = open_fake(None);
    let mut s = sender();
    io.approve_transmit().unwrap();
    io.set_mic_test(true);
    queue(&dev, 3);
    io.set_mic_test(false);
    assert!(process(&mut io, &mut s, false).is_none());
    assert_eq!(s.encode_timing().count(), 0);
}

#[test]
fn audio_captured_while_muted_is_not_sent_after_unmute() {
    let (mut io, _r, dev) = open_fake(None);
    let mut s = sender();
    io.approve_transmit().unwrap();
    assert!(matches!(
        step(&mut io, &dev, &mut s, 0, true),
        Some(SendOutcome::Suppressed { .. })
    ));
    // Mute continues; audio piles up between ticks, then the user unmutes.
    queue(&dev, 2);
    assert!(process(&mut io, &mut s, false).is_none());
    assert_eq!(s.encode_timing().count(), 0);
    assert!(is_encoded(&step(&mut io, &dev, &mut s, 5, false)));
}

#[test]
fn route_change_closes_the_gate_before_the_next_frame_without_waiting_for_service() {
    let (mut io, _r, dev) = open_fake(None);
    let mut s = sender();
    io.approve_transmit().unwrap();
    assert!(is_encoded(&step(&mut io, &dev, &mut s, 0, false)));
    dev.with(|b| b.inject_event(DeviceEvent::InputRouteChanged));
    // No `service()` call: the capture step itself must notice the fault.
    let o = step(&mut io, &dev, &mut s, 1, false);
    assert!(
        !is_encoded(&o),
        "frame after a route change must not be encoded"
    );
    assert_eq!(
        io.gate_state(),
        GateState::Closed(BlockReason::InputRouteChanged)
    );
    // The maintenance tick still reports the event exactly once.
    assert_eq!(io.service(), &[DeviceEvent::InputRouteChanged]);
    assert!(io.service().is_empty());
}

#[test]
fn lost_input_stops_capture_before_service_runs() {
    let (mut io, _r, dev) = open_fake(None);
    let mut s = sender();
    io.approve_transmit().unwrap();
    dev.with(|b| b.inject_event(DeviceEvent::InputLost));
    assert!(step(&mut io, &dev, &mut s, 0, false).is_none());
    assert_eq!(
        io.gate_state(),
        GateState::Closed(BlockReason::InputDeviceLost)
    );
    assert_eq!(
        *io.input_state(),
        StreamState::Unavailable(DeviceFault::Lost)
    );
    assert_eq!(io.service(), &[DeviceEvent::InputLost]);
}

#[test]
fn failed_select_reports_the_fault_not_just_the_operation() {
    let (mut io, _r, dev) = open_fake(None);
    io.approve_transmit().unwrap();
    dev.with(|b| b.fail_opens_with(Some(DeviceFault::PermissionDenied)));
    assert!(io.select_input(DeviceSelector::Default).is_err());
    assert_eq!(
        io.gate_state(),
        GateState::Closed(BlockReason::PermissionDenied)
    );
}

#[test]
fn fallback_keeps_the_preferred_backends_reasons_and_can_retry() {
    let (mut io, report, dev) = open_fake(Some(DeviceFault::PermissionDenied));
    assert_eq!(report.fell_back_from, Some(BackendKind::Cpal));
    assert_eq!(
        report.preferred_input,
        StreamState::Unavailable(DeviceFault::PermissionDenied)
    );
    assert_eq!(
        report.preferred_output,
        StreamState::Unavailable(DeviceFault::PermissionDenied)
    );
    assert!(report.input.is_active(), "headless backend is running");

    // The device becomes available: retry the real backend.
    dev.with(|b| b.fail_opens_with(None));
    let report = io.switch_backend(Box::new(dev.clone()));
    assert_eq!(report.backend, BackendKind::Cpal);
    assert_eq!(report.fell_back_from, None);
    assert_eq!(io.backend_kind(), BackendKind::Cpal);
    // A new source starts closed and must be approved again.
    assert_eq!(
        io.gate_state(),
        GateState::Closed(BlockReason::NotYetApproved)
    );
    io.approve_transmit().unwrap();
}

#[test]
fn capture_backlog_is_trimmed_so_stale_audio_is_never_played() {
    let (mut io, _r, dev) = open_fake(None);
    // The voice thread stalls: 8 frames pile up (ring cap), backlog limit is 3 + 1.
    for k in 0..8 {
        dev.with(|b| b.feed_capture(&vec![k as f32; FRAME_SAMPLES]));
    }
    let mut frame = vec![0.0; FRAME_SAMPLES];
    assert!(io.pop_capture_frame(&mut frame));
    assert_eq!(frame[0], 4.0, "oldest frames were discarded, newest 4 kept");
    assert_eq!(io.counters().capture_frames_trimmed, 4);
}

#[test]
fn playback_queue_is_bounded_and_counts_drops() {
    let (mut io, _r, dev) = open_fake(None);
    let f = vec![0.1; FRAME_SAMPLES];
    let mut accepted = 0;
    for _ in 0..10 {
        if io.play_stereo(&f, &f) {
            accepted += 1;
        }
    }
    assert_eq!(accepted, 4);
    assert_eq!(io.counters().playback_frames_dropped, 6);
    let lat = io.io_latency();
    assert!((lat.output_queue_ms - 80.0).abs() < 0.5, "{lat:?}");
    dev.with(|b| b.poll_events(&mut Vec::new()));
    assert!(
        io.play_stereo(&f, &f),
        "queue drains once the device consumes"
    );
}

#[test]
fn silence_playback_retracts_queued_audio_without_changing_the_queue() {
    let (mut io, _r, _dev) = open_fake(None);
    assert_eq!(io.silence_playback(), 0, "nothing queued yet");
    let f = vec![0.5; FRAME_SAMPLES];
    assert!(io.play_stereo(&f, &f));
    assert!(io.play_stereo(&f, &f));
    assert_eq!(io.silence_playback(), 2 * STEREO_FRAME_SAMPLES);
    let lat = io.io_latency();
    assert!((lat.output_queue_ms - 40.0).abs() < 0.5, "{lat:?}");
}

#[test]
fn output_loss_is_reported_without_closing_the_transmit_gate() {
    let (mut io, _r, dev) = open_fake(None);
    io.approve_transmit().unwrap();
    dev.with(|b| b.inject_event(DeviceEvent::OutputLost));
    io.service();
    assert_eq!(
        *io.output_state(),
        StreamState::Unavailable(DeviceFault::Lost)
    );
    assert_eq!(io.gate_state(), GateState::Open);
    let f = vec![0.0; FRAME_SAMPLES];
    assert!(!io.play_stereo(&f, &f));
}

#[test]
fn lost_output_can_be_reopened_without_touching_the_gate() {
    // #497: after OutputLost the voice thread reopens playback itself.
    let (mut io, _r, dev) = open_fake(None);
    io.approve_transmit().unwrap();
    dev.with(|b| b.inject_event(DeviceEvent::OutputLost));
    io.service();
    assert!(!io.output_state().is_active());

    io.reopen_output().unwrap();
    assert!(io.output_state().is_active());
    assert_eq!(io.gate_state(), GateState::Open, "playback has no gate");
    let f = vec![0.0; FRAME_SAMPLES];
    assert!(io.play_stereo(&f, &f), "playback works again");
}

#[test]
fn wrong_sized_buffers_are_rejected_not_panicked() {
    let (mut io, _r, _d) = open_fake(None);
    assert!(!io.pop_capture_frame(&mut [0.0; 3]));
    assert!(!io.play_stereo(&[0.0; 3], &[0.0; 3]));
}
