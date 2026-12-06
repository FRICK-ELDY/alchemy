//! Streaming linear-interpolation resampling and channel mapping for the device boundary.
//!
//! The device side runs at whatever rate / channel count the OS offers; the rest of the client
//! only sees 48 kHz. Linear interpolation is chosen for being allocation-free, stateful across
//! callbacks and cheap enough for a real-time callback.
//!
//! # Guarantees
//! - No heap allocation after construction; fractional phase is carried across calls, so the
//!   output sample count tracks `input × out_rate / in_rate` to within one sample over any
//!   duration (**no cumulative time drift**; see tests).
//! - Identity ratio (`in_rate == out_rate`) is a bit-exact copy.
//! - Non-finite input samples are replaced by `0.0` before interpolation.
//!
//! # Non-guarantees
//! - Anti-aliasing / imaging suppression: there is no low-pass filter, so strong content near
//!   Nyquist aliases when down-sampling. Acceptable for voice at the rates devices offer.
//! - Phase continuity across a stream restart: callers [`reset`](LinearResampler::reset).

/// Largest accepted rate; keeps the ratio arithmetic and chunk bounds sane.
pub const MAX_RATE_HZ: u32 = 768_000;

#[inline]
fn finite(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

/// Invalid rate pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadRate;

impl std::fmt::Display for BadRate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("sample rate must be in 1..=768000 Hz")
    }
}

impl std::error::Error for BadRate {}

fn check_rates(a: u32, b: u32) -> Result<(), BadRate> {
    if (1..=MAX_RATE_HZ).contains(&a) && (1..=MAX_RATE_HZ).contains(&b) {
        Ok(())
    } else {
        Err(BadRate)
    }
}

/// Output buffer too small for [`LinearResampler::process`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputTooSmall {
    pub needed: usize,
}

impl std::fmt::Display for OutputTooSmall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "output buffer too small, need {} samples", self.needed)
    }
}

impl std::error::Error for OutputTooSmall {}

/// Push-style mono resampler: feed any number of input samples, get the available output.
#[derive(Debug, Clone)]
pub struct LinearResampler {
    /// Input samples advanced per output sample (`in_rate / out_rate`).
    step: f64,
    /// Position of the next output sample in input coordinates; index `-1` is `prev`.
    pos: f64,
    prev: f32,
    identity: bool,
}

impl LinearResampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Result<Self, BadRate> {
        check_rates(in_rate, out_rate)?;
        Ok(Self {
            step: f64::from(in_rate) / f64::from(out_rate),
            pos: 0.0,
            prev: 0.0,
            identity: in_rate == out_rate,
        })
    }

    /// Forget phase and history (stream restart).
    pub fn reset(&mut self) {
        self.pos = 0.0;
        self.prev = 0.0;
    }

    /// Upper bound of output samples for `input_len` input samples (one call).
    pub fn max_output_len(&self, input_len: usize) -> usize {
        if self.identity {
            input_len
        } else {
            // `pos` can start at -1; add slack for the fractional start.
            ((input_len as f64 + 1.0) / self.step).ceil() as usize + 1
        }
    }

    /// Resample `input` into `out`; returns samples written. `out` must hold at least
    /// [`max_output_len`](Self::max_output_len) samples, otherwise nothing is consumed.
    pub fn process(&mut self, input: &[f32], out: &mut [f32]) -> Result<usize, OutputTooSmall> {
        let needed = self.max_output_len(input.len());
        if out.len() < needed {
            return Err(OutputTooSmall { needed });
        }
        if self.identity {
            for (o, i) in out.iter_mut().zip(input) {
                *o = finite(*i);
            }
            return Ok(input.len());
        }
        let n = input.len();
        if n == 0 {
            return Ok(0);
        }
        let last = (n - 1) as f64;
        let mut written = 0;
        while self.pos < last {
            let i = self.pos.floor();
            let frac = (self.pos - i) as f32;
            let (a, b) = if i < 0.0 {
                (self.prev, finite(input[0]))
            } else {
                let idx = i as usize;
                (finite(input[idx]), finite(input[idx + 1]))
            };
            out[written] = a + (b - a) * frac;
            written += 1;
            self.pos += self.step;
        }
        self.pos -= n as f64;
        self.prev = finite(input[n - 1]);
        Ok(written)
    }
}

/// Pull-style stereo resampler: produces exactly as many output frames as asked, pulling input
/// frames from a source on demand (used where the device dictates the callback size).
#[derive(Debug, Clone)]
pub struct PullStereoResampler {
    step: f64,
    frac: f64,
    s0: (f32, f32),
    s1: (f32, f32),
    primed: bool,
    identity: bool,
}

impl PullStereoResampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Result<Self, BadRate> {
        check_rates(in_rate, out_rate)?;
        Ok(Self {
            step: f64::from(in_rate) / f64::from(out_rate),
            frac: 0.0,
            s0: (0.0, 0.0),
            s1: (0.0, 0.0),
            primed: false,
            identity: in_rate == out_rate,
        })
    }

    pub fn reset(&mut self) {
        self.frac = 0.0;
        self.s0 = (0.0, 0.0);
        self.s1 = (0.0, 0.0);
        self.primed = false;
    }

    /// Next output frame; `src` is called for each input frame consumed.
    #[inline]
    pub fn next_frame(&mut self, src: &mut impl FnMut() -> (f32, f32)) -> (f32, f32) {
        if self.identity {
            let (l, r) = src();
            return (finite(l), finite(r));
        }
        if !self.primed {
            self.s0 = clean(src());
            self.s1 = clean(src());
            self.primed = true;
        }
        let f = self.frac as f32;
        let out = (
            self.s0.0 + (self.s1.0 - self.s0.0) * f,
            self.s0.1 + (self.s1.1 - self.s0.1) * f,
        );
        self.frac += self.step;
        while self.frac >= 1.0 {
            self.frac -= 1.0;
            self.s0 = self.s1;
            self.s1 = clean(src());
        }
        out
    }
}

#[inline]
fn clean(p: (f32, f32)) -> (f32, f32) {
    (finite(p.0), finite(p.1))
}

/// Average interleaved `channels`-wide frames of `src` into mono `dst`. Returns frames written
/// (`min(dst.len(), src.len() / channels)`); `channels == 0` writes nothing.
pub fn downmix_to_mono(src: &[f32], channels: usize, dst: &mut [f32]) -> usize {
    if channels == 0 {
        return 0;
    }
    let inv = 1.0 / channels as f32;
    let mut n = 0;
    for (frame, d) in src.chunks_exact(channels).zip(dst.iter_mut()) {
        let mut sum = 0.0;
        for s in frame {
            sum += finite(*s);
        }
        *d = sum * inv;
        n += 1;
    }
    n
}

/// Write one stereo frame `(l, r)` into an interleaved device frame of `channels` channels:
/// mono gets `(l + r) / 2`, stereo gets `l, r`, wider layouts get `l, r` and silence elsewhere.
#[inline]
pub fn write_device_frame(dst: &mut [f32], l: f32, r: f32) {
    match dst.len() {
        0 => {}
        1 => dst[0] = (l + r) * 0.5,
        _ => {
            dst[0] = l;
            dst[1] = r;
            for v in &mut dst[2..] {
                *v = 0.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_chunks(rs: &mut LinearResampler, input: &[f32], chunk: usize) -> Vec<f32> {
        let mut out = Vec::new();
        let mut buf = vec![0.0; rs.max_output_len(chunk)];
        for c in input.chunks(chunk) {
            let n = rs.process(c, &mut buf).unwrap();
            out.extend_from_slice(&buf[..n]);
        }
        out
    }

    #[test]
    fn rejects_bad_rates() {
        assert!(LinearResampler::new(0, 48_000).is_err());
        assert!(LinearResampler::new(48_000, MAX_RATE_HZ + 1).is_err());
        assert!(PullStereoResampler::new(48_000, 0).is_err());
    }

    #[test]
    fn identity_is_bit_exact() {
        let mut rs = LinearResampler::new(48_000, 48_000).unwrap();
        let input: Vec<f32> = (0..100).map(|i| (i as f32).sin()).collect();
        let out = run_chunks(&mut rs, &input, 33);
        assert_eq!(out, input);
    }

    #[test]
    fn output_count_tracks_ratio_without_cumulative_drift() {
        for (in_rate, out_rate) in [
            (44_100u32, 48_000u32),
            (48_000, 44_100),
            (96_000, 48_000),
            (16_000, 48_000),
            (32_000, 48_000),
        ] {
            let mut rs = LinearResampler::new(in_rate, out_rate).unwrap();
            // 60 s of input in callback-sized chunks that do not divide the rates evenly.
            let secs = 60usize;
            let total_in = in_rate as usize * secs;
            let chunk = 441;
            let input = vec![0.25f32; total_in];
            let out = run_chunks(&mut rs, &input, chunk);
            let expected = total_in as f64 * f64::from(out_rate) / f64::from(in_rate);
            assert!(
                (out.len() as f64 - expected).abs() <= 2.0,
                "{in_rate}->{out_rate}: got {} want {expected}",
                out.len()
            );
        }
    }

    #[test]
    fn chunking_does_not_change_output() {
        let input: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let whole = run_chunks(
            &mut LinearResampler::new(44_100, 48_000).unwrap(),
            &input,
            4800,
        );
        for chunk in [1usize, 7, 441, 1000] {
            let parts = run_chunks(
                &mut LinearResampler::new(44_100, 48_000).unwrap(),
                &input,
                chunk,
            );
            assert_eq!(parts.len(), whole.len(), "chunk {chunk}");
            for (a, b) in parts.iter().zip(&whole) {
                assert!((a - b).abs() < 1e-6, "chunk {chunk}");
            }
        }
    }

    #[test]
    fn dc_signal_stays_dc_and_ramp_stays_monotonic() {
        let mut rs = LinearResampler::new(44_100, 48_000).unwrap();
        let out = run_chunks(&mut rs, &vec![0.5; 2000], 100);
        assert!(out.iter().all(|v| (v - 0.5).abs() < 1e-6));
        let mut rs = LinearResampler::new(48_000, 44_100).unwrap();
        let ramp: Vec<f32> = (0..2000).map(|i| i as f32 / 2000.0).collect();
        let out = run_chunks(&mut rs, &ramp, 64);
        assert!(out.windows(2).all(|w| w[1] >= w[0]));
    }

    #[test]
    fn undersized_output_consumes_nothing() {
        let mut rs = LinearResampler::new(44_100, 48_000).unwrap();
        let err = rs.process(&[0.0; 100], &mut [0.0; 3]).unwrap_err();
        assert!(err.needed > 3);
        let mut buf = vec![0.0; rs.max_output_len(100)];
        assert!(rs.process(&[0.0; 100], &mut buf).unwrap() > 0);
    }

    #[test]
    fn non_finite_input_becomes_zero() {
        let mut rs = LinearResampler::new(44_100, 48_000).unwrap();
        let out = run_chunks(&mut rs, &[f32::NAN, f32::INFINITY, 1.0, -f32::INFINITY], 4);
        assert!(out.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn pull_resampler_outputs_requested_frames_and_tracks_ratio() {
        let mut rs = PullStereoResampler::new(48_000, 44_100).unwrap();
        let mut consumed = 0usize;
        let mut src = || {
            consumed += 1;
            (0.3, -0.3)
        };
        let n_out = 44_100 * 10;
        let mut last = (0.0, 0.0);
        for _ in 0..n_out {
            last = rs.next_frame(&mut src);
        }
        assert!((last.0 - 0.3).abs() < 1e-5 && (last.1 + 0.3).abs() < 1e-5);
        let expected = n_out as f64 * 48_000.0 / 44_100.0;
        // Two frames of look-ahead are primed up front.
        assert!(
            (consumed as f64 - expected).abs() <= 3.0,
            "{consumed} vs {expected}"
        );
    }

    #[test]
    fn pull_identity_passes_through() {
        let mut rs = PullStereoResampler::new(48_000, 48_000).unwrap();
        let mut i = 0.0f32;
        let mut src = || {
            i += 1.0;
            (i, -i)
        };
        assert_eq!(rs.next_frame(&mut src), (1.0, -1.0));
        assert_eq!(rs.next_frame(&mut src), (2.0, -2.0));
    }

    #[test]
    fn channel_mapping() {
        let mut mono = [0.0; 2];
        assert_eq!(downmix_to_mono(&[1.0, 0.0, 0.5, 0.5], 2, &mut mono), 2);
        assert_eq!(mono, [0.5, 0.5]);
        assert_eq!(downmix_to_mono(&[1.0], 0, &mut mono), 0);

        let mut f1 = [0.0; 1];
        write_device_frame(&mut f1, 1.0, 0.0);
        assert_eq!(f1, [0.5]);
        let mut f6 = [9.0; 6];
        write_device_frame(&mut f6, 0.2, 0.4);
        assert_eq!(f6, [0.2, 0.4, 0.0, 0.0, 0.0, 0.0]);
    }
}
