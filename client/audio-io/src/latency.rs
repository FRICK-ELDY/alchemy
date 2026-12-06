//! Local capture → playback latency instrument (x0150 completion criterion 6).
//!
//! Target: [`TARGET_LOCAL_LATENCY_MS`] (`≤ 60 ms`) for the local path, **excluding WAN** and the
//! jitter buffer's pre-roll. The report is the sum of
//! - input device buffer + output device buffer (reported by the backend),
//! - capture / playback ring residency (time samples wait between callback and voice thread),
//! - 20 ms packetization (a frame cannot be encoded before it is complete),
//! - measured Opus encode and decode CPU time.
//!
//! # Guarantees
//! - [`DurationStat`] is allocation-free and monotonic-clock based ([`std::time::Instant`]).
//! - [`LatencyReport::total_avg_ms`] never omits a component listed above, so it is not flattering.
//!
//! # Non-guarantees
//! - Acoustic latency of the transducers / Bluetooth links, OS mixer latency not reported by the
//!   device API, or the codec's algorithmic look-ahead (reported separately by
//!   [`crate::codec::OpusEncoder::lookahead_samples`]).
//! - That a given machine meets the target; the instrument only measures and records it.

use std::time::Duration;

use crate::FRAME_MS;

/// Local path latency target in milliseconds (WAN excluded).
pub const TARGET_LOCAL_LATENCY_MS: f32 = 60.0;

/// Count / sum / max of measured durations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DurationStat {
    count: u64,
    total_ns: u64,
    max_ns: u64,
}

impl DurationStat {
    pub fn record(&mut self, d: Duration) {
        let ns = u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
        self.count = self.count.saturating_add(1);
        self.total_ns = self.total_ns.saturating_add(ns);
        self.max_ns = self.max_ns.max(ns);
    }

    pub fn count(&self) -> u64 {
        self.count
    }

    pub fn avg_ms(&self) -> f32 {
        if self.count == 0 {
            0.0
        } else {
            (self.total_ns as f64 / self.count as f64 / 1.0e6) as f32
        }
    }

    pub fn max_ms(&self) -> f32 {
        (self.max_ns as f64 / 1.0e6) as f32
    }
}

/// Device-side latency components, in milliseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IoLatency {
    /// Input device buffer (capture timestamp → callback).
    pub input_device_ms: f32,
    /// Output device buffer (callback → playback timestamp).
    pub output_device_ms: f32,
    /// Capture ring residency.
    pub input_queue_ms: f32,
    /// Playback ring residency.
    pub output_queue_ms: f32,
}

/// Composed local latency.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LatencyReport {
    pub io: IoLatency,
    pub packetization_ms: f32,
    pub encode_avg_ms: f32,
    pub encode_max_ms: f32,
    pub decode_avg_ms: f32,
    pub decode_max_ms: f32,
    /// Sum of averages.
    pub total_avg_ms: f32,
    /// Sum using the worst observed encode / decode time.
    pub total_worst_ms: f32,
}

impl LatencyReport {
    pub fn compose(io: IoLatency, encode: &DurationStat, decode: &DurationStat) -> Self {
        let fixed = io.input_device_ms
            + io.output_device_ms
            + io.input_queue_ms
            + io.output_queue_ms
            + FRAME_MS;
        Self {
            io,
            packetization_ms: FRAME_MS,
            encode_avg_ms: encode.avg_ms(),
            encode_max_ms: encode.max_ms(),
            decode_avg_ms: decode.avg_ms(),
            decode_max_ms: decode.max_ms(),
            total_avg_ms: fixed + encode.avg_ms() + decode.avg_ms(),
            total_worst_ms: fixed + encode.max_ms() + decode.max_ms(),
        }
    }

    /// Average total is within [`TARGET_LOCAL_LATENCY_MS`].
    pub fn within_target(&self) -> bool {
        self.total_avg_ms <= TARGET_LOCAL_LATENCY_MS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_stat_tracks_avg_and_max() {
        let mut s = DurationStat::default();
        assert_eq!(s.avg_ms(), 0.0);
        s.record(Duration::from_micros(500));
        s.record(Duration::from_micros(1500));
        assert_eq!(s.count(), 2);
        assert!((s.avg_ms() - 1.0).abs() < 1e-4);
        assert!((s.max_ms() - 1.5).abs() < 1e-4);
    }

    #[test]
    fn report_includes_every_component() {
        let mut enc = DurationStat::default();
        enc.record(Duration::from_millis(2));
        let mut dec = DurationStat::default();
        dec.record(Duration::from_millis(1));
        let io = IoLatency {
            input_device_ms: 10.0,
            output_device_ms: 10.0,
            input_queue_ms: 5.0,
            output_queue_ms: 5.0,
        };
        let r = LatencyReport::compose(io, &enc, &dec);
        assert!((r.total_avg_ms - (10.0 + 10.0 + 5.0 + 5.0 + 20.0 + 2.0 + 1.0)).abs() < 1e-3);
        assert!(r.within_target());
        let big = IoLatency {
            input_device_ms: 40.0,
            ..io
        };
        assert!(!LatencyReport::compose(big, &enc, &dec).within_target());
    }
}
