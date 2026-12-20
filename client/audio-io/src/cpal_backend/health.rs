//! Per-stream fault flags, playback stall detection, hot-plug presence tracking, and `cpal` error
//! classification.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use cpal::ErrorKind;

use crate::backend::DeviceEvent;
use crate::error::{AudioError, DeviceFault, Direction};

/// Consecutive scans without a single output callback, after a transient error was reported
/// since the last callback, before the playback stream counts as dead. Scans are 1 s apart at
/// best and 2 s when a tick of the caller's maintenance falls just short of the interval, so
/// detection takes roughly 3 to 8 s from the error.
pub(super) const OUTPUT_STALL_SCANS: u8 = 3;

/// Asynchronous state of **one** stream. A fresh instance is created for every open, so a late
/// error callback of a previous stream can never disturb its successor.
#[derive(Debug, Default)]
pub(super) struct StreamFlags {
    pub(super) lost: AtomicBool,
    pub(super) denied: AtomicBool,
    pub(super) route: AtomicBool,
    /// Sticky: set with `lost` / `denied` and never cleared; an input callback seeing it stops
    /// queueing audio at once instead of waiting for the engine to close the stream.
    pub(super) dead: AtomicBool,
    pub(super) xruns: AtomicU64,
    /// Playback only: runtime `BackendError`s that did not (by themselves) end the stream. Hosts
    /// that sit on a plug-in layer (ALSA → PulseAudio) report a transient EIO right after the
    /// stream opens and after an Xrun while the stream keeps playing (#497).
    pub(super) transient_errors: AtomicU64,
    /// Playback only: number of device callbacks so far (liveness: see [`OutputStall`]).
    pub(super) callbacks: AtomicU64,
    /// Playback only: `transient_errors` as the **last callback** saw it. An error counted beyond
    /// this arrived after the final callback, which is what [`OutputStall`] looks for.
    pub(super) errors_at_last_callback: AtomicU64,
}

/// Detects a playback stream whose callbacks stopped right after it reported a transient error:
/// such a stream is dead even though no error said so. Callbacks stopping **without** a new
/// error since the last callback prove nothing (a suspended host stops them too) and are not
/// treated as a fault. Playback only.
#[derive(Debug, Default)]
pub(super) struct OutputStall {
    last_callbacks: u64,
    stalled_scans: u8,
}

impl OutputStall {
    /// Record one scan; `true` exactly once, when the stream has just been declared dead.
    ///
    /// `errors_after_last_callback`: the stream reported a transient error after its last
    /// callback (the callback itself records the count it saw, so the order within one scan
    /// interval does not matter).
    pub(super) fn observe(&mut self, callbacks: u64, errors_after_last_callback: bool) -> bool {
        if callbacks != self.last_callbacks {
            self.last_callbacks = callbacks;
            self.stalled_scans = 0;
            return false;
        }
        if !errors_after_last_callback {
            return false;
        }
        self.stalled_scans = self.stalled_scans.saturating_add(1);
        self.stalled_scans == OUTPUT_STALL_SCANS
    }
}

/// One 1 Hz stall check of a playback stream; marks it dead when it just stalled.
pub(super) fn output_stalled(flags: &StreamFlags, stall: &mut OutputStall) -> bool {
    if flags.dead.load(Ordering::Relaxed) {
        return false;
    }
    let errors_after_last_callback = flags.transient_errors.load(Ordering::Relaxed)
        > flags.errors_at_last_callback.load(Ordering::Relaxed);
    let stalled = stall.observe(
        flags.callbacks.load(Ordering::Relaxed),
        errors_after_last_callback,
    );
    if stalled {
        flags.dead.store(true, Ordering::Relaxed);
    }
    stalled
}

/// Hot-plug presence tracking for one open device: absence must persist over two consecutive
/// scans before the device counts as lost (hosts may enumerate transiently incomplete lists).
#[derive(Debug, Default)]
pub(super) struct Presence {
    /// The device has appeared in at least one scan. Hosts that never list an openable device
    /// (e.g. a virtual `default` on some ALSA setups) must not be declared lost for it.
    seen: bool,
    missing_scans: u8,
}

impl Presence {
    /// Record one scan; `true` exactly once, when the device has just been declared lost.
    pub(super) fn observe(&mut self, present: bool) -> bool {
        if present {
            self.seen = true;
            self.missing_scans = 0;
            return false;
        }
        if !self.seen {
            return false;
        }
        self.missing_scans = self.missing_scans.saturating_add(1);
        self.missing_scans == 2
    }
}

pub(super) fn map_err(dir: Direction, e: &cpal::Error, runtime: bool) -> AudioError {
    let fault = match e.kind() {
        ErrorKind::PermissionDenied => DeviceFault::PermissionDenied,
        ErrorKind::DeviceBusy => DeviceFault::Busy,
        ErrorKind::DeviceNotAvailable if runtime => DeviceFault::Lost,
        ErrorKind::DeviceNotAvailable => DeviceFault::NotFound,
        ErrorKind::HostUnavailable => DeviceFault::HostUnavailable,
        ErrorKind::UnsupportedConfig | ErrorKind::InvalidInput => DeviceFault::UnsupportedConfig,
        _ => DeviceFault::Other(e.to_string()),
    };
    AudioError::new(dir, fault)
}

pub(super) fn on_stream_error(flags: &StreamFlags, dir: Direction, e: &cpal::Error) {
    match (e.kind(), dir) {
        (ErrorKind::Xrun, _) => {
            flags.xruns.fetch_add(1, Ordering::Relaxed);
        }
        (ErrorKind::RealtimeDenied, _) => {}
        // Playback only: an unclassified backend error is counted, not fatal. ALSA's pulse
        // plug-in reports `snd_pcm_avail_delay` EIO right after open and after an Xrun while the
        // stream keeps playing; closing on it silenced every listener (#497). `BackendError` is
        // by definition the kind no host could classify, so this applies to every host: a loss
        // a host can classify (`DeviceNotAvailable`, `StreamInvalidated`, …) stays fatal at once
        // below, and an unclassified one that really killed the stream is caught a few seconds
        // later by `OutputStall` (or by the hot-plug presence scan).
        (ErrorKind::BackendError, Direction::Output) => {
            flags.transient_errors.fetch_add(1, Ordering::Relaxed);
        }
        (ErrorKind::DeviceChanged, _) => flags.route.store(true, Ordering::Relaxed),
        (ErrorKind::PermissionDenied, Direction::Input) => {
            flags.denied.store(true, Ordering::Relaxed);
            flags.dead.store(true, Ordering::Relaxed);
        }
        // Everything else means the stream is (or may be) dead: treat as lost, the safe side.
        (_, _) => {
            flags.lost.store(true, Ordering::Relaxed);
            flags.dead.store(true, Ordering::Relaxed);
        }
    }
}

/// Drain one stream's flags into `out`. Each fault is reported once; `dead` stays set.
pub(super) fn drain_flags(flags: &StreamFlags, dir: Direction, out: &mut Vec<DeviceEvent>) {
    let (lost, route) = match dir {
        Direction::Input => (DeviceEvent::InputLost, DeviceEvent::InputRouteChanged),
        Direction::Output => (DeviceEvent::OutputLost, DeviceEvent::OutputRouteChanged),
    };
    if flags.lost.swap(false, Ordering::Relaxed) {
        out.push(lost);
    }
    if dir == Direction::Input && flags.denied.swap(false, Ordering::Relaxed) {
        out.push(DeviceEvent::InputPermissionDenied);
    }
    if flags.route.swap(false, Ordering::Relaxed) {
        out.push(route);
    }
}
