//! Device identification and stream-config selection (sample rate, format, buffer size).

use cpal::traits::DeviceTrait;
use cpal::{
    BufferSize, SampleFormat, StreamConfig, SupportedBufferSize, SupportedStreamConfig,
    SupportedStreamConfigRange,
};

use crate::resample::MAX_RATE_HZ;
use crate::SAMPLE_RATE;

/// Widest device layout handled (interleaved scratch is a fixed stack array).
pub(super) const MAX_DEVICE_CHANNELS: usize = 32;
/// Requested capture device buffer: 10 ms.
pub(super) const INPUT_BUFFER_MS: u32 = 10;
/// Requested playback device buffer: 20 ms (one voice frame). Headroom for hosts that sit on a
/// plug-in layer (ALSA → PulseAudio) and for a loaded machine, where a 10 ms buffer is easy to
/// miss. It costs about 10 ms of extra playback latency; it mitigates Xruns, it is not what fixes
/// #497 (that is the transient-error handling in `health`).
pub(super) const OUTPUT_BUFFER_MS: u32 = 20;

pub(super) fn device_id_string(d: &cpal::Device) -> Option<String> {
    d.id().ok().map(|i| i.to_string())
}

pub(super) fn device_name(d: &cpal::Device) -> String {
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
pub(super) fn pick_rate(min: u32, max: u32) -> Option<u32> {
    if min == 0 || min > max || min > MAX_RATE_HZ {
        return None;
    }
    // `min <= max.min(MAX_RATE_HZ)` holds by the checks above, so `clamp` cannot panic.
    Some(SAMPLE_RATE.clamp(min, max.min(MAX_RATE_HZ)))
}

/// Prefer the supported range whose usable rate is nearest to 48 kHz (exact: no resampling),
/// then the best sample format, then the channel count closest to `want_channels`.
pub(super) fn choose_config(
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

pub(super) fn stream_config(
    chosen: &SupportedStreamConfig,
    buffer_ms: u32,
) -> (StreamConfig, Option<u32>) {
    let mut cfg = chosen.config();
    let mut frames = None;
    if let SupportedBufferSize::Range { min, max } = chosen.buffer_size() {
        // Not `clamp`: a driver reporting `min > max` must not panic.
        let want = (chosen.sample_rate() / 1000 * buffer_ms)
            .max(*min)
            .min(*max);
        cfg.buffer_size = BufferSize::Fixed(want);
        frames = Some(want);
    }
    (cfg, frames)
}
