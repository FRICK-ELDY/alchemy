use std::sync::atomic::Ordering;
use std::sync::Arc;

use cpal::{
    BufferSize, ErrorKind, SampleFormat, SupportedBufferSize, SupportedStreamConfig,
    SupportedStreamConfigRange,
};

use crate::backend::{AudioBackend, BackendKind, DeviceEvent, OutputHealth};
use crate::error::{DeviceFault, Direction};
use crate::resample::{LinearResampler, MAX_RATE_HZ};
use crate::SAMPLE_RATE;

use super::device_config::{choose_config, pick_rate, stream_config, INPUT_BUFFER_MS};
use super::health::{
    drain_flags, map_err, on_stream_error, output_stalled, OutputStall, Presence, StreamFlags,
    OUTPUT_STALL_SCANS,
};
use super::CpalBackend;

#[test]
fn error_kinds_map_to_distinct_faults() {
    let e = |k| cpal::Error::new(k);
    let m = |k, rt| map_err(Direction::Input, &e(k), rt).fault;
    assert_eq!(
        m(ErrorKind::PermissionDenied, false),
        DeviceFault::PermissionDenied
    );
    assert_eq!(m(ErrorKind::DeviceBusy, false), DeviceFault::Busy);
    assert_eq!(
        m(ErrorKind::DeviceNotAvailable, false),
        DeviceFault::NotFound
    );
    assert_eq!(m(ErrorKind::DeviceNotAvailable, true), DeviceFault::Lost);
    assert_eq!(
        m(ErrorKind::HostUnavailable, false),
        DeviceFault::HostUnavailable
    );
    assert_eq!(
        m(ErrorKind::UnsupportedConfig, false),
        DeviceFault::UnsupportedConfig
    );
    assert!(matches!(
        m(ErrorKind::BackendError, false),
        DeviceFault::Other(_)
    ));
}

#[test]
fn runtime_errors_become_per_stream_flags() {
    let err = |k| cpal::Error::new(k);
    let mut events = Vec::new();

    let input = StreamFlags::default();
    on_stream_error(&input, Direction::Input, &err(ErrorKind::PermissionDenied));
    assert!(input.denied.load(Ordering::Relaxed));
    assert!(input.dead.load(Ordering::Relaxed), "capture stops at once");
    drain_flags(&input, Direction::Input, &mut events);
    assert_eq!(events, [DeviceEvent::InputPermissionDenied]);
    assert!(
        input.dead.load(Ordering::Relaxed),
        "dead is sticky across drains"
    );
    events.clear();
    drain_flags(&input, Direction::Input, &mut events);
    assert!(events.is_empty(), "each fault is reported once");

    let input = StreamFlags::default();
    on_stream_error(
        &input,
        Direction::Input,
        &err(ErrorKind::DeviceNotAvailable),
    );
    drain_flags(&input, Direction::Input, &mut events);
    assert_eq!(events, [DeviceEvent::InputLost]);

    // A route change is reported but does not kill the stream.
    let input = StreamFlags::default();
    on_stream_error(&input, Direction::Input, &err(ErrorKind::DeviceChanged));
    assert!(!input.dead.load(Ordering::Relaxed));
    events.clear();
    drain_flags(&input, Direction::Input, &mut events);
    assert_eq!(events, [DeviceEvent::InputRouteChanged]);

    let output = StreamFlags::default();
    on_stream_error(&output, Direction::Output, &err(ErrorKind::DeviceChanged));
    on_stream_error(&output, Direction::Output, &err(ErrorKind::Xrun));
    on_stream_error(&output, Direction::Output, &err(ErrorKind::RealtimeDenied));
    assert_eq!(output.xruns.load(Ordering::Relaxed), 1);
    assert!(!output.lost.load(Ordering::Relaxed));
    events.clear();
    drain_flags(&output, Direction::Output, &mut events);
    assert_eq!(events, [DeviceEvent::OutputRouteChanged]);
}

#[test]
fn playback_backend_error_is_counted_not_fatal() {
    // #497: ALSA's pulse plug-in reports a transient EIO while the stream keeps playing.
    let output = StreamFlags::default();
    for _ in 0..3 {
        on_stream_error(
            &output,
            Direction::Output,
            &cpal::Error::new(ErrorKind::BackendError),
        );
    }
    assert_eq!(output.transient_errors.load(Ordering::Relaxed), 3);
    assert!(!output.lost.load(Ordering::Relaxed));
    assert!(!output.dead.load(Ordering::Relaxed));
    let mut events = Vec::new();
    drain_flags(&output, Direction::Output, &mut events);
    assert!(events.is_empty());

    // Other unclassified kinds on playback, and BackendError on capture, stay fatal.
    for (kind, dir) in [
        (ErrorKind::Other, Direction::Output),
        (ErrorKind::StreamInvalidated, Direction::Output),
        (ErrorKind::DeviceNotAvailable, Direction::Output),
        (ErrorKind::BackendError, Direction::Input),
    ] {
        let flags = StreamFlags::default();
        on_stream_error(&flags, dir, &cpal::Error::new(kind));
        assert!(flags.lost.load(Ordering::Relaxed), "{kind:?} / {dir:?}");
    }
}

#[test]
fn output_stall_needs_an_error_after_the_last_callback_and_persistent_silence() {
    // Callbacks progressing: never a stall, even with errors flagged.
    let mut s = OutputStall::default();
    assert!(!(1..20).any(|n| s.observe(n, true)));

    // No callbacks and no error after the last one (e.g. suspended host): no conclusion.
    let mut s = OutputStall::default();
    assert!(!(0..20).any(|_| s.observe(0, false)));
    assert!(!(0..20).any(|_| s.observe(10, false)));

    // Error after the last callback, callbacks stay silent: dead after OUTPUT_STALL_SCANS,
    // reported once. (Also covers an error at open with callbacks that never start.)
    let mut s = OutputStall::default();
    assert!(!s.observe(10, false));
    let verdicts: Vec<bool> = (0..6).map(|_| s.observe(10, true)).collect();
    let at = usize::from(OUTPUT_STALL_SCANS) - 1;
    assert!(verdicts[at], "{verdicts:?}");
    assert_eq!(verdicts.iter().filter(|v| **v).count(), 1);

    // A callback in between resets the count.
    let mut s = OutputStall::default();
    s.observe(10, false);
    s.observe(10, true);
    s.observe(10, true);
    assert!(!s.observe(11, true));
    assert!(!s.observe(11, true));
}

/// What an output callback does for the stall check.
fn beat(flags: &StreamFlags) {
    flags.errors_at_last_callback.store(
        flags.transient_errors.load(Ordering::Relaxed),
        Ordering::Relaxed,
    );
    flags.callbacks.fetch_add(1, Ordering::Relaxed);
}

fn backend_error(flags: &StreamFlags) {
    on_stream_error(
        flags,
        Direction::Output,
        &cpal::Error::new(ErrorKind::BackendError),
    );
}

#[test]
fn an_error_between_two_scans_followed_by_silence_is_caught() {
    // The realistic order (WASAPI reports once and its thread ends): callbacks run, a scan
    // sees them, the error arrives mid-interval, the callbacks stop; the next scan still sees
    // progress from before the error, and only the following silent scans count.
    let flags = StreamFlags::default();
    let mut stall = OutputStall::default();
    (0..3).for_each(|_| beat(&flags));
    assert!(!output_stalled(&flags, &mut stall));
    (0..3).for_each(|_| beat(&flags));
    backend_error(&flags);
    let scans: Vec<bool> = (0..6).map(|_| output_stalled(&flags, &mut stall)).collect();
    // Scan 1 sees the progress made before the error; the next OUTPUT_STALL_SCANS are silent.
    let at = usize::from(OUTPUT_STALL_SCANS);
    assert!(scans[at], "{scans:?}");
    assert_eq!(scans.iter().filter(|v| **v).count(), 1, "{scans:?}");
    assert!(flags.dead.load(Ordering::Relaxed));
    // Once dead the check stays quiet.
    assert!(!output_stalled(&flags, &mut stall));
}

#[test]
fn a_suspended_stream_with_an_old_error_is_not_declared_dead() {
    // ALSA's EIO right after open, callbacks ran afterwards; then the host is suspended.
    let flags = StreamFlags::default();
    let mut stall = OutputStall::default();
    backend_error(&flags);
    beat(&flags);
    assert!(!output_stalled(&flags, &mut stall));
    assert!(!(0..20).any(|_| output_stalled(&flags, &mut stall)));
    assert!(!flags.dead.load(Ordering::Relaxed));
}

#[test]
fn closing_a_missing_output_keeps_the_last_streams_counters() {
    let Ok(mut backend) = CpalBackend::new() else {
        return;
    };
    backend.closed_output_health = OutputHealth {
        xruns: 4,
        transient_errors: 2,
    };
    // The engine closes (again) a stream that is already gone before it reopens.
    backend.close_output();
    assert_eq!(backend.output_health().transient_errors, 2);
    assert_eq!(backend.output_health().xruns, 4);
}

#[test]
fn a_stale_stream_cannot_disturb_its_successor() {
    // Each open gets its own flags: an error callback of the old stream lands on the old one.
    let old = Arc::new(StreamFlags::default());
    let new = Arc::new(StreamFlags::default());
    on_stream_error(
        &old,
        Direction::Input,
        &cpal::Error::new(ErrorKind::DeviceNotAvailable),
    );
    let mut events = Vec::new();
    drain_flags(&new, Direction::Input, &mut events);
    assert!(events.is_empty());
    assert!(!new.dead.load(Ordering::Relaxed));
}

#[test]
fn presence_needs_two_consecutive_misses_and_reports_once() {
    // A device that was never listed cannot be declared lost.
    let mut never = Presence::default();
    assert!(!(0..10).any(|_| never.observe(false)));

    let mut p = Presence::default();
    assert!(!p.observe(true));
    assert!(!p.observe(false), "a single incomplete scan is not a loss");
    assert!(!p.observe(true), "reappearing resets the count");
    assert!(!p.observe(false));
    assert!(
        p.observe(false),
        "second consecutive miss declares the loss"
    );
    assert!(!p.observe(false), "reported exactly once");
    assert!(!p.observe(false));
}

#[test]
fn rate_pick_is_nearest_to_48k_and_bounded() {
    assert_eq!(pick_rate(8_000, 96_000), Some(48_000));
    assert_eq!(pick_rate(96_000, 192_000), Some(96_000));
    assert_eq!(pick_rate(8_000, 16_000), Some(16_000));
    assert_eq!(pick_rate(100_000, MAX_RATE_HZ * 2), Some(100_000));
    assert_eq!(pick_rate(MAX_RATE_HZ + 1, MAX_RATE_HZ + 5), None);
    assert_eq!(pick_rate(0, 48_000), None);
    assert_eq!(
        pick_rate(48_000, 44_100),
        None,
        "inverted range is unusable"
    );
}

#[test]
fn config_choice_never_picks_rates_the_resamplers_reject() {
    let ranges = vec![
        // Only above the supported ceiling.
        SupportedStreamConfigRange::new(
            2,
            MAX_RATE_HZ + 1,
            MAX_RATE_HZ * 2,
            SupportedBufferSize::Unknown,
            SampleFormat::F32,
        ),
        // Wide range that does not contain 48 kHz and tops out far above the ceiling.
        SupportedStreamConfigRange::new(
            2,
            96_000,
            MAX_RATE_HZ * 2,
            SupportedBufferSize::Unknown,
            SampleFormat::F32,
        ),
    ];
    let c = choose_config(ranges.into_iter(), None, 2).unwrap();
    assert_eq!(c.sample_rate(), 96_000);
    assert!(LinearResampler::new(c.sample_rate(), SAMPLE_RATE).is_ok());
}

#[test]
fn inverted_buffer_range_does_not_panic() {
    let c = SupportedStreamConfig::new(
        2,
        48_000,
        SupportedBufferSize::Range { min: 4096, max: 64 },
        SampleFormat::F32,
    );
    let (cfg, frames) = stream_config(&c, INPUT_BUFFER_MS);
    assert!(frames.is_some());
    assert!(matches!(cfg.buffer_size, BufferSize::Fixed(_)));
}

#[test]
fn config_choice_prefers_48k_then_format() {
    let ranges = vec![
        SupportedStreamConfigRange::new(
            2,
            44_100,
            44_100,
            SupportedBufferSize::Unknown,
            SampleFormat::F32,
        ),
        SupportedStreamConfigRange::new(
            2,
            8_000,
            96_000,
            SupportedBufferSize::Unknown,
            SampleFormat::I16,
        ),
        SupportedStreamConfigRange::new(
            2,
            8_000,
            96_000,
            SupportedBufferSize::Unknown,
            SampleFormat::F32,
        ),
    ];
    let c = choose_config(ranges.into_iter(), None, 2).unwrap();
    assert_eq!(c.sample_rate(), 48_000);
    assert_eq!(c.sample_format(), SampleFormat::F32);
}

#[test]
fn config_choice_rejects_unsupported_formats_and_widths() {
    let ranges = vec![
        SupportedStreamConfigRange::new(
            2,
            48_000,
            48_000,
            SupportedBufferSize::Unknown,
            SampleFormat::F64,
        ),
        SupportedStreamConfigRange::new(
            64,
            48_000,
            48_000,
            SupportedBufferSize::Unknown,
            SampleFormat::F32,
        ),
    ];
    assert!(choose_config(ranges.into_iter(), None, 2).is_none());
}

#[test]
fn buffer_request_is_clamped_to_the_supported_range() {
    let c = SupportedStreamConfig::new(
        2,
        48_000,
        SupportedBufferSize::Range {
            min: 512,
            max: 4096,
        },
        SampleFormat::F32,
    );
    let (cfg, frames) = stream_config(&c, INPUT_BUFFER_MS);
    assert_eq!(frames, Some(512));
    assert_eq!(cfg.buffer_size, BufferSize::Fixed(512));
    let c = SupportedStreamConfig::new(2, 48_000, SupportedBufferSize::Unknown, SampleFormat::F32);
    assert_eq!(stream_config(&c, INPUT_BUFFER_MS).1, None);
}

#[test]
fn creating_the_backend_and_listing_devices_never_panics_without_hardware() {
    // CI has no audio hardware: either a (possibly empty) list or a classified error.
    if let Ok(mut b) = CpalBackend::new() {
        let _ = b.list_devices();
        let mut ev = Vec::new();
        b.poll_events(&mut ev);
        assert_eq!(b.kind(), BackendKind::Cpal);
    }
}
