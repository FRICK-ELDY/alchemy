//! [`AudioBackend`] over `cpal` (WASAPI on Windows, ALSA / CoreAudio / … elsewhere).
//!
//! # Guarantees
//! - Callbacks only convert, resample and move samples through the preallocated rings of
//!   [`crate::ring`]: no locks, no heap allocation, no blocking, no panics on odd buffer sizes
//!   (work is chunked into fixed scratch buffers sized at stream-build time).
//! - Input: any channel count / rate is averaged to mono and resampled to 48 kHz; output: stereo
//!   48 kHz is resampled and mapped to the device layout. `f32`, `i16` and `u16` device formats are
//!   supported; anything else is [`DeviceFault::UnsupportedConfig`].
//! - Failures are classified (`PermissionDenied`, `Busy`, `NotFound`, `HostUnavailable`, …) and
//!   runtime stream errors become [`DeviceEvent`]s; the capture ring never resumes silently
//!   after an event (that is the gate's job in [`crate::engine`]).
//! - Hot-plug is detected by re-enumerating at most once per [`HOTPLUG_POLL_INTERVAL`].
//!
//! # Non-guarantees
//! - Following OS default-device changes on every platform (`cpal` reports them only on hosts that
//!   support it), Bluetooth profile switching, exclusive-mode or sub-10 ms latency.
//! - Opening succeeds on machines without audio hardware: it does not (callers fall back to
//!   [`crate::null::NullAudioBackend`]).
//! - `Send`: the `cpal` stream handles are kept on the creating thread.

use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, ErrorKind, FromSample, InputCallbackInfo, OutputCallbackInfo, Sample, SampleFormat,
    SizedSample, StreamConfig, SupportedBufferSize, SupportedStreamConfig,
    SupportedStreamConfigRange,
};

use crate::backend::{
    AudioBackend, BackendKind, DeviceEvent, DeviceInfo, DeviceSelector, InputStream, OutputStream,
    StreamInfo,
};
use crate::error::{AudioError, DeviceFault, Direction};
use crate::resample::{
    downmix_to_mono, write_device_frame, LinearResampler, PullStereoResampler, MAX_RATE_HZ,
};
use crate::ring::{spsc_ring, RingConsumer, RingProducer};
use crate::SAMPLE_RATE;

/// Minimum time between hot-plug enumerations.
pub const HOTPLUG_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Frames processed per scratch chunk inside a callback.
const CHUNK_FRAMES: usize = 1024;
/// Widest device layout handled (interleaved scratch is a fixed stack array).
const MAX_DEVICE_CHANNELS: usize = 32;
/// Requested device buffer: 10 ms.
const BUFFER_MS: u32 = 10;

/// Asynchronous state of **one** stream. A fresh instance is created for every open, so a late
/// error callback of a previous stream can never disturb its successor.
#[derive(Debug, Default)]
struct StreamFlags {
    lost: AtomicBool,
    denied: AtomicBool,
    route: AtomicBool,
    /// Sticky: set with `lost` / `denied` and never cleared; an input callback seeing it stops
    /// queueing audio at once instead of waiting for the engine to close the stream.
    dead: AtomicBool,
    xruns: AtomicU64,
}

/// Hot-plug presence tracking for one open device: absence must persist over two consecutive
/// scans before the device counts as lost (hosts may enumerate transiently incomplete lists).
#[derive(Debug, Default)]
struct Presence {
    /// The device has appeared in at least one scan. Hosts that never list an openable device
    /// (e.g. a virtual `default` on some ALSA setups) must not be declared lost for it.
    seen: bool,
    missing_scans: u8,
}

impl Presence {
    /// Record one scan; `true` exactly once, when the device has just been declared lost.
    fn observe(&mut self, present: bool) -> bool {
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
struct Active {
    // Dropping the stream stops it.
    _stream: cpal::Stream,
    /// Empty when the host could not give the device a stable id (then the hot-plug scan cannot
    /// tell whether it is still present, so it never reports it lost).
    device_id: String,
    flags: Arc<StreamFlags>,
    presence: Presence,
}

/// `cpal`-based backend. See the [module docs](self).
pub struct CpalBackend {
    host: cpal::Host,
    input: Option<Active>,
    output: Option<Active>,
    input_latency: Option<Arc<AtomicU32>>,
    output_latency: Option<Arc<AtomicU32>>,
    last_scan: Option<Instant>,
    /// Device ids of the previous scan; `None` until the first scan establishes the baseline.
    known_ids: Option<Vec<String>>,
}

impl std::fmt::Debug for CpalBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CpalBackend")
            .field("input", &self.input.as_ref().map(|a| &a.device_id))
            .field("output", &self.output.as_ref().map(|a| &a.device_id))
            .finish_non_exhaustive()
    }
}

fn map_err(dir: Direction, e: &cpal::Error, runtime: bool) -> AudioError {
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

fn device_id_string(d: &cpal::Device) -> Option<String> {
    d.id().ok().map(|i| i.to_string())
}

fn device_name(d: &cpal::Device) -> String {
    d.description()
        .map(|desc| desc.name().to_owned())
        .unwrap_or_else(|_| "unknown device".to_owned())
}

fn format_rank(f: SampleFormat) -> Option<u8> {
    match f {
        SampleFormat::F32 => Some(0),
        SampleFormat::I16 => Some(1),
        SampleFormat::U16 => Some(2),
        _ => None,
    }
}

/// Rate to use inside `[min, max]`: the one nearest to 48 kHz, capped at [`MAX_RATE_HZ`] (what
/// the resamplers accept). `None` for an unusable (empty, zero or out-of-bounds) range.
fn pick_rate(min: u32, max: u32) -> Option<u32> {
    if min == 0 || min > max || min > MAX_RATE_HZ {
        return None;
    }
    // `min <= max.min(MAX_RATE_HZ)` holds by the checks above, so `clamp` cannot panic.
    Some(SAMPLE_RATE.clamp(min, max.min(MAX_RATE_HZ)))
}

/// Prefer the supported range whose usable rate is nearest to 48 kHz (exact: no resampling),
/// then the best sample format, then the channel count closest to `want_channels`.
fn choose_config(
    ranges: impl Iterator<Item = SupportedStreamConfigRange>,
    default: Option<SupportedStreamConfig>,
    want_channels: u16,
) -> Option<SupportedStreamConfig> {
    let rate_of =
        |r: &SupportedStreamConfigRange| pick_rate(r.min_sample_rate(), r.max_sample_rate());
    let best = ranges
        .filter(|r| {
            format_rank(r.sample_format()).is_some()
                && (1..=MAX_DEVICE_CHANNELS as u16).contains(&r.channels())
                && rate_of(r).is_some()
        })
        .min_by_key(|r| {
            (
                rate_of(r).map_or(u32::MAX, |rate| rate.abs_diff(SAMPLE_RATE)),
                format_rank(r.sample_format()).unwrap_or(u8::MAX),
                r.channels().abs_diff(want_channels),
            )
        })
        .and_then(|r| {
            let rate = rate_of(&r)?;
            r.try_with_sample_rate(rate)
        });
    best.or_else(|| {
        default.filter(|c| {
            format_rank(c.sample_format()).is_some()
                && (1..=MAX_DEVICE_CHANNELS as u16).contains(&c.channels())
                && (1..=MAX_RATE_HZ).contains(&c.sample_rate())
        })
    })
}

fn stream_config(chosen: &SupportedStreamConfig) -> (StreamConfig, Option<u32>) {
    let mut cfg = chosen.config();
    let mut frames = None;
    if let SupportedBufferSize::Range { min, max } = chosen.buffer_size() {
        // Not `clamp`: a driver reporting `min > max` must not panic.
        let want = (chosen.sample_rate() / 1000 * BUFFER_MS)
            .max(*min)
            .min(*max);
        cfg.buffer_size = BufferSize::Fixed(want);
        frames = Some(want);
    }
    (cfg, frames)
}
impl CpalBackend {
    /// Connect to the default audio host. Succeeds even with no devices.
    pub fn new() -> Result<Self, AudioError> {
        Ok(Self {
            host: cpal::default_host(),
            input: None,
            output: None,
            input_latency: None,
            output_latency: None,
            last_scan: None,
            known_ids: None,
        })
    }

    fn find(&self, dir: Direction, sel: &DeviceSelector) -> Result<cpal::Device, AudioError> {
        let not_found = || AudioError::new(dir, DeviceFault::NotFound);
        match sel {
            DeviceSelector::Default => match dir {
                Direction::Input => self.host.default_input_device(),
                Direction::Output => self.host.default_output_device(),
            }
            .ok_or_else(not_found),
            DeviceSelector::ById(s) => {
                let id = cpal::DeviceId::from_str(s).map_err(|_| not_found())?;
                self.host.device_by_id(&id).ok_or_else(not_found)
            }
        }
    }

    fn scan_ids(&self) -> Option<Vec<String>> {
        let devices = self.host.devices().ok()?;
        let mut ids: Vec<String> = devices.filter_map(|d| device_id_string(&d)).collect();
        ids.sort();
        Some(ids)
    }
}

// ---- input ----------------------------------------------------------------------------------

struct InputProc {
    channels: usize,
    resampler: LinearResampler,
    producer: RingProducer,
    conv: Vec<f32>,
    mono: Vec<f32>,
    out: Vec<f32>,
    latency_us: Arc<AtomicU32>,
    flags: Arc<StreamFlags>,
}

impl InputProc {
    fn new(
        channels: usize,
        rate: u32,
        producer: RingProducer,
        latency_us: Arc<AtomicU32>,
        flags: Arc<StreamFlags>,
    ) -> Result<Self, AudioError> {
        let resampler = LinearResampler::new(rate, SAMPLE_RATE)
            .map_err(|e| AudioError::new(Direction::Input, DeviceFault::Other(e.to_string())))?;
        let out_len = resampler.max_output_len(CHUNK_FRAMES);
        Ok(Self {
            channels,
            resampler,
            producer,
            conv: vec![0.0; CHUNK_FRAMES * channels],
            mono: vec![0.0; CHUNK_FRAMES],
            out: vec![0.0; out_len],
            latency_us,
            flags,
        })
    }

    fn process<T>(&mut self, data: &[T], info: &InputCallbackInfo)
    where
        T: SizedSample,
        f32: FromSample<T>,
    {
        // After a fatal error (lost / permission revoked) nothing more may enter the ring, even
        // before the engine got around to closing the stream.
        if self.flags.dead.load(Ordering::Relaxed) {
            return;
        }
        let ts = info.timestamp();
        let us = ts
            .callback
            .saturating_duration_since(ts.capture)
            .as_micros();
        self.latency_us
            .store(u32::try_from(us).unwrap_or(u32::MAX), Ordering::Relaxed);

        for block in data.chunks(CHUNK_FRAMES * self.channels) {
            let frames = block.len() / self.channels;
            if frames == 0 {
                break;
            }
            let conv = &mut self.conv[..frames * self.channels];
            for (d, s) in conv.iter_mut().zip(block) {
                *d = f32::from_sample(*s);
            }
            downmix_to_mono(conv, self.channels, &mut self.mono[..frames]);
            // `out` was sized for CHUNK_FRAMES input frames, so this cannot fail.
            if let Ok(n) = self.resampler.process(&self.mono[..frames], &mut self.out) {
                self.producer.push_slice(&self.out[..n]);
            }
        }
    }
}

fn build_input<T>(
    device: &cpal::Device,
    cfg: StreamConfig,
    mut proc: InputProc,
    flags: Arc<StreamFlags>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    device.build_input_stream(
        cfg,
        move |data: &[T], info: &InputCallbackInfo| proc.process(data, info),
        move |e| on_stream_error(&flags, Direction::Input, &e),
        None,
    )
}

// ---- output ---------------------------------------------------------------------------------

struct OutputProc {
    channels: usize,
    resampler: PullStereoResampler,
    consumer: RingConsumer,
    latency_us: Arc<AtomicU32>,
}

impl OutputProc {
    fn process<T>(&mut self, data: &mut [T], info: &OutputCallbackInfo)
    where
        T: SizedSample + FromSample<f32>,
    {
        let ts = info.timestamp();
        let us = ts
            .playback
            .saturating_duration_since(ts.callback)
            .as_micros();
        self.latency_us
            .store(u32::try_from(us).unwrap_or(u32::MAX), Ordering::Relaxed);

        let consumer = &mut self.consumer;
        let mut pull = || {
            let mut pair = [0.0f32; 2];
            // Underrun (producer late) is padded with silence and counted by the ring.
            consumer.pop_slice_or_silence(&mut pair);
            (pair[0], pair[1])
        };
        let mut tmp = [0.0f32; MAX_DEVICE_CHANNELS];
        for frame in data.chunks_exact_mut(self.channels) {
            let (l, r) = self.resampler.next_frame(&mut pull);
            write_device_frame(&mut tmp[..self.channels], l, r);
            for (d, s) in frame.iter_mut().zip(&tmp[..self.channels]) {
                *d = T::from_sample(*s);
            }
        }
        // A trailing partial frame (never produced by hosts in practice) is silenced.
        let tail = data.len() % self.channels;
        if tail > 0 {
            let n = data.len();
            for d in &mut data[n - tail..] {
                *d = T::from_sample(0.0f32);
            }
        }
    }
}

fn build_output<T>(
    device: &cpal::Device,
    cfg: StreamConfig,
    mut proc: OutputProc,
    flags: Arc<StreamFlags>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    device.build_output_stream(
        cfg,
        move |data: &mut [T], info: &OutputCallbackInfo| proc.process(data, info),
        move |e| on_stream_error(&flags, Direction::Output, &e),
        None,
    )
}

fn on_stream_error(flags: &StreamFlags, dir: Direction, e: &cpal::Error) {
    match (e.kind(), dir) {
        (ErrorKind::Xrun, _) => {
            flags.xruns.fetch_add(1, Ordering::Relaxed);
        }
        (ErrorKind::RealtimeDenied, _) => {}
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
fn drain_flags(flags: &StreamFlags, dir: Direction, out: &mut Vec<DeviceEvent>) {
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

impl AudioBackend for CpalBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Cpal
    }

    fn list_devices(&mut self) -> Result<Vec<DeviceInfo>, AudioError> {
        let default_in = self
            .host
            .default_input_device()
            .and_then(|d| device_id_string(&d));
        let default_out = self
            .host
            .default_output_device()
            .and_then(|d| device_id_string(&d));
        let devices = self
            .host
            .devices()
            .map_err(|e| map_err(Direction::Input, &e, false))
            .map_err(|e| AudioError::host(e.fault))?;
        let mut out = Vec::new();
        for d in devices {
            let Some(id) = device_id_string(&d) else {
                continue;
            };
            let name = device_name(&d);
            for (dir, supported, default) in [
                (Direction::Input, d.supports_input(), &default_in),
                (Direction::Output, d.supports_output(), &default_out),
            ] {
                if supported {
                    out.push(DeviceInfo {
                        id: id.clone(),
                        name: name.clone(),
                        direction: dir,
                        is_default: default.as_deref() == Some(id.as_str()),
                    });
                }
            }
        }
        Ok(out)
    }

    fn open_input(
        &mut self,
        sel: &DeviceSelector,
        ring_samples: usize,
    ) -> Result<InputStream, AudioError> {
        let dir = Direction::Input;
        // Stop the previous stream first: its callbacks must be silent (and its flags unread)
        // before the new stream starts, and a failed open must not leave the old one running.
        self.close_input();
        let device = self.find(dir, sel)?;
        let device_id = device_id_string(&device).unwrap_or_default();
        let chosen = choose_config(
            device
                .supported_input_configs()
                .map_err(|e| map_err(dir, &e, false))?,
            device.default_input_config().ok(),
            1,
        )
        .ok_or_else(|| AudioError::new(dir, DeviceFault::UnsupportedConfig))?;
        let (cfg, mut buffer_frames) = stream_config(&chosen);
        let channels = usize::from(cfg.channels);
        let rate = cfg.sample_rate;

        let latency = Arc::new(AtomicU32::new(0));
        // Per-stream flags: nothing a previous stream reports can reach this one.
        let flags = Arc::new(StreamFlags::default());
        let fmt = chosen.sample_format();
        let build = |cfg: StreamConfig| {
            // The ring producer moves into the callback; every attempt needs a fresh pair.
            let (producer, consumer) = spsc_ring(ring_samples);
            let proc = InputProc::new(
                channels,
                rate,
                producer,
                Arc::clone(&latency),
                Arc::clone(&flags),
            )?;
            let stream = match fmt {
                SampleFormat::F32 => build_input::<f32>(&device, cfg, proc, Arc::clone(&flags)),
                SampleFormat::I16 => build_input::<i16>(&device, cfg, proc, Arc::clone(&flags)),
                _ => build_input::<u16>(&device, cfg, proc, Arc::clone(&flags)),
            }
            .map_err(|e| map_err(dir, &e, false))?;
            Ok::<_, AudioError>((stream, consumer))
        };
        let (stream, consumer) = match build(cfg) {
            Ok(v) => v,
            Err(first) if buffer_frames.is_some() => {
                // Some drivers reject the requested buffer size: retry with the host default.
                let mut cfg = cfg;
                cfg.buffer_size = BufferSize::Default;
                let v = build(cfg).map_err(|_| first)?;
                buffer_frames = None;
                v
            }
            Err(e) => return Err(e),
        };
        stream.play().map_err(|e| map_err(dir, &e, false))?;
        self.input = Some(Active {
            _stream: stream,
            device_id: device_id.clone(),
            flags,
            presence: Presence::default(),
        });
        self.input_latency = Some(latency);
        Ok(InputStream {
            frames: consumer,
            info: StreamInfo {
                device_id,
                device_name: device_name(&device),
                device_sample_rate: rate,
                device_channels: cfg.channels,
                device_buffer_frames: buffer_frames,
            },
        })
    }

    fn open_output(
        &mut self,
        sel: &DeviceSelector,
        ring_samples: usize,
    ) -> Result<OutputStream, AudioError> {
        let dir = Direction::Output;
        self.close_output();
        let device = self.find(dir, sel)?;
        let device_id = device_id_string(&device).unwrap_or_default();
        let chosen = choose_config(
            device
                .supported_output_configs()
                .map_err(|e| map_err(dir, &e, false))?,
            device.default_output_config().ok(),
            2,
        )
        .ok_or_else(|| AudioError::new(dir, DeviceFault::UnsupportedConfig))?;
        let (cfg, mut buffer_frames) = stream_config(&chosen);
        let channels = usize::from(cfg.channels);
        let rate = cfg.sample_rate;
        let resampler = PullStereoResampler::new(SAMPLE_RATE, rate)
            .map_err(|e| AudioError::new(dir, DeviceFault::Other(e.to_string())))?;

        let latency = Arc::new(AtomicU32::new(0));
        let flags = Arc::new(StreamFlags::default());
        let fmt = chosen.sample_format();
        let build = |cfg: StreamConfig| {
            let (producer, consumer) = spsc_ring(ring_samples);
            let proc = OutputProc {
                channels,
                resampler: resampler.clone(),
                consumer,
                latency_us: Arc::clone(&latency),
            };
            let stream = match fmt {
                SampleFormat::F32 => build_output::<f32>(&device, cfg, proc, Arc::clone(&flags)),
                SampleFormat::I16 => build_output::<i16>(&device, cfg, proc, Arc::clone(&flags)),
                _ => build_output::<u16>(&device, cfg, proc, Arc::clone(&flags)),
            }
            .map_err(|e| map_err(dir, &e, false))?;
            Ok::<_, AudioError>((stream, producer))
        };
        let (stream, producer) = match build(cfg) {
            Ok(v) => v,
            Err(first) if buffer_frames.is_some() => {
                let mut cfg = cfg;
                cfg.buffer_size = BufferSize::Default;
                let v = build(cfg).map_err(|_| first)?;
                buffer_frames = None;
                v
            }
            Err(e) => return Err(e),
        };
        stream.play().map_err(|e| map_err(dir, &e, false))?;
        self.output = Some(Active {
            _stream: stream,
            device_id: device_id.clone(),
            flags,
            presence: Presence::default(),
        });
        self.output_latency = Some(latency);
        Ok(OutputStream {
            frames: producer,
            info: StreamInfo {
                device_id,
                device_name: device_name(&device),
                device_sample_rate: rate,
                device_channels: cfg.channels,
                device_buffer_frames: buffer_frames,
            },
        })
    }

    fn close_input(&mut self) {
        self.input = None;
        self.input_latency = None;
    }

    fn close_output(&mut self) {
        self.output = None;
        self.output_latency = None;
    }

    fn poll_faults(&mut self, out: &mut Vec<DeviceEvent>) {
        if let Some(a) = &self.input {
            drain_flags(&a.flags, Direction::Input, out);
        }
        if let Some(a) = &self.output {
            drain_flags(&a.flags, Direction::Output, out);
        }
    }

    fn poll_events(&mut self, out: &mut Vec<DeviceEvent>) {
        self.poll_faults(out);

        let due = self
            .last_scan
            .is_none_or(|t| t.elapsed() >= HOTPLUG_POLL_INTERVAL);
        if !due {
            return;
        }
        self.last_scan = Some(Instant::now());
        let Some(ids) = self.scan_ids() else {
            return;
        };
        // The first scan only establishes the baseline; after that *any* difference (including
        // the first device appearing on an empty list) is a change.
        if self.known_ids.as_ref().is_some_and(|prev| *prev != ids) {
            out.push(DeviceEvent::DeviceListChanged);
        }
        // Presence of the open devices is checked on every scan (not only when the list
        // changed): a device that vanished before the baseline was taken, or in between two
        // scans, is still caught. Absence must persist over two scans before it counts as lost
        // (hosts may enumerate transiently incomplete lists), and a stream that already reported
        // a fault through its callback (`dead`) is never reported twice.
        for (slot, lost) in [
            (&mut self.input, DeviceEvent::InputLost),
            (&mut self.output, DeviceEvent::OutputLost),
        ] {
            let Some(a) = slot else { continue };
            // A device whose id the host could not give us (empty) cannot be matched: never
            // report it lost from here (its stream callback still reports real failures).
            if a.device_id.is_empty() || a.flags.dead.load(Ordering::Relaxed) {
                continue;
            }
            if a.presence.observe(ids.contains(&a.device_id)) {
                a.flags.dead.store(true, Ordering::Relaxed);
                out.push(lost);
            }
        }
        self.known_ids = Some(ids);
    }
    fn device_latency_ms(&self) -> (f32, f32) {
        let ms = |c: &Option<Arc<AtomicU32>>| {
            c.as_ref()
                .map_or(0.0, |a| a.load(Ordering::Relaxed) as f32 / 1000.0)
        };
        (ms(&self.input_latency), ms(&self.output_latency))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let (cfg, frames) = stream_config(&c);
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
        let (cfg, frames) = stream_config(&c);
        assert_eq!(frames, Some(512));
        assert_eq!(cfg.buffer_size, BufferSize::Fixed(512));
        let c =
            SupportedStreamConfig::new(2, 48_000, SupportedBufferSize::Unknown, SampleFormat::F32);
        assert_eq!(stream_config(&c).1, None);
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
}
