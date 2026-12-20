//! Real-time capture and playback callbacks and `cpal::Stream` builders.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use cpal::traits::DeviceTrait;
use cpal::{FromSample, InputCallbackInfo, OutputCallbackInfo, Sample, SizedSample, StreamConfig};

use crate::error::{AudioError, DeviceFault, Direction};
use crate::resample::{downmix_to_mono, write_device_frame, LinearResampler, PullStereoResampler};
use crate::ring::{RingConsumer, RingProducer};
use crate::SAMPLE_RATE;

use super::device_config::MAX_DEVICE_CHANNELS;
use super::health::{on_stream_error, StreamFlags};

/// Frames processed per scratch chunk inside a callback.
const CHUNK_FRAMES: usize = 1024;

pub(super) struct InputProc {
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
    pub(super) fn new(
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

pub(super) fn build_input<T>(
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

pub(super) struct OutputProc {
    pub(super) channels: usize,
    pub(super) resampler: PullStereoResampler,
    pub(super) consumer: RingConsumer,
    pub(super) latency_us: Arc<AtomicU32>,
    pub(super) flags: Arc<StreamFlags>,
}

impl OutputProc {
    fn process<T>(&mut self, data: &mut [T], info: &OutputCallbackInfo)
    where
        T: SizedSample + FromSample<f32>,
    {
        // Liveness beat for the 1 Hz stall check (relaxed atomics only; no lock, no allocation).
        self.flags.errors_at_last_callback.store(
            self.flags.transient_errors.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );
        self.flags.callbacks.fetch_add(1, Ordering::Relaxed);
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

pub(super) fn build_output<T>(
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
