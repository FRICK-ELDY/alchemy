//! [`CpalBackend`] host management, stream open/close, and hot-plug polling.

use std::str::FromStr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, SampleFormat, StreamConfig};

use crate::backend::{
    AudioBackend, BackendKind, DeviceEvent, DeviceInfo, DeviceSelector, InputStream, OutputHealth,
    OutputStream, StreamInfo,
};
use crate::error::{AudioError, DeviceFault, Direction};
use crate::resample::PullStereoResampler;
use crate::ring::spsc_ring;
use crate::SAMPLE_RATE;

use super::device_config::{
    choose_config, device_id_string, device_name, stream_config, INPUT_BUFFER_MS, OUTPUT_BUFFER_MS,
};
use super::health::{drain_flags, map_err, output_stalled, OutputStall, Presence, StreamFlags};
use super::streams::{build_input, build_output, InputProc, OutputProc};

/// Minimum time between hot-plug enumerations.
pub const HOTPLUG_POLL_INTERVAL: Duration = Duration::from_secs(1);

struct Active {
    // Dropping the stream stops it.
    _stream: cpal::Stream,
    /// Empty when the host could not give the device a stable id (then the hot-plug scan cannot
    /// tell whether it is still present, so it never reports it lost).
    device_id: String,
    flags: Arc<StreamFlags>,
    presence: Presence,
    /// Used for the playback stream only (the capture stream's liveness is its callback errors).
    stall: OutputStall,
}

/// `cpal`-based backend. See the [module docs](super).
pub struct CpalBackend {
    host: cpal::Host,
    input: Option<Active>,
    output: Option<Active>,
    input_latency: Option<Arc<AtomicU32>>,
    output_latency: Option<Arc<AtomicU32>>,
    /// Counters of the playback stream that was closed last, kept for diagnostics: the engine
    /// closes a lost stream at once, and its counters are what says why it was lost.
    pub(super) closed_output_health: OutputHealth,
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

impl CpalBackend {
    /// Connect to the default audio host. Succeeds even with no devices.
    pub fn new() -> Result<Self, AudioError> {
        Ok(Self {
            host: cpal::default_host(),
            input: None,
            output: None,
            input_latency: None,
            output_latency: None,
            closed_output_health: OutputHealth::default(),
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
        let (cfg, mut buffer_frames) = stream_config(&chosen, INPUT_BUFFER_MS);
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
            stall: OutputStall::default(),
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
        let (cfg, mut buffer_frames) = stream_config(&chosen, OUTPUT_BUFFER_MS);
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
                flags: Arc::clone(&flags),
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
            stall: OutputStall::default(),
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
        if self.output.is_some() {
            self.closed_output_health = self.output_health();
        }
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
        // Before the enumeration (which may bail out): a playback stream that reported transient
        // errors and then stopped calling back is dead, whatever the device list says.
        if let Some(a) = &mut self.output {
            if output_stalled(&a.flags, &mut a.stall) {
                out.push(DeviceEvent::OutputLost);
            }
        }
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

    fn output_health(&self) -> OutputHealth {
        self.output
            .as_ref()
            .map_or(self.closed_output_health, |a| OutputHealth {
                xruns: a.flags.xruns.load(Ordering::Relaxed),
                transient_errors: a.flags.transient_errors.load(Ordering::Relaxed),
            })
    }
}
