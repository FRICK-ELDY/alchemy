//! Linear RGBA color + packed RGBA8 (R in low byte). Same pack rule as `GpuUiPrim`.
//!
//! # Color-space contract (s-986)
//!
//! - [`Color::rgba`] stores **Linear RGBA** in `[0.0, 1.0]` (`a` is always linear coverage).
//! - Design-spec hex / sRGB values must enter via [`Color::from_srgb`] or [`Color::from_srgb_u8`]
//!   (IEC 61966-2-1 EOTF). Never pass raw sRGB channels directly into [`Color::new`].
//! - [`Color::packed`] quantizes Linear RGBA to 8-bit (`round(c * 255)`) matching
//!   `instanced_prim.wgsl::unpack_rgba`.
//! - On sRGB render targets (`Bgra8UnormSrgb` / `Rgba8UnormSrgb`, including the Dash
//!   `surface_cache`), the GPU blends premultiplied Linear RGBA (`src + dst * (1 - src.a)`)
//!   and applies hardware Linear → sRGB encoding on store.

/// Linear RGBA in `0.0..=1.0`. Packed RGBA8 is always derived via [`Color::packed`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub rgba: [f32; 4],
}

impl Color {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { rgba: [r, g, b, a] }
    }

    /// Construct Linear RGBA from sRGB `[0.0, 1.0]` RGB + linear alpha (IEC 61966-2-1).
    #[inline]
    pub fn from_srgb(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self::new(
            srgb_to_linear_channel(r),
            srgb_to_linear_channel(g),
            srgb_to_linear_channel(b),
            a.clamp(0.0, 1.0),
        )
    }

    /// Construct Linear RGBA from 8-bit sRGB RGB + linear alpha byte (e.g. `#4FD1C5`).
    #[inline]
    pub fn from_srgb_u8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self::from_srgb(
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
            f32::from(a) / 255.0,
        )
    }

    /// Convert Linear RGBA to sRGB `[0.0, 1.0]` RGB + linear alpha (IEC 61966-2-1).
    #[inline]
    pub fn to_srgb(self) -> [f32; 4] {
        [
            linear_to_srgb_channel(self.rgba[0]),
            linear_to_srgb_channel(self.rgba[1]),
            linear_to_srgb_channel(self.rgba[2]),
            self.rgba[3].clamp(0.0, 1.0),
        ]
    }

    /// Convert Linear RGBA to 8-bit sRGB RGB + linear alpha (matches sRGB render target store).
    #[inline]
    pub fn to_srgb_u8(self) -> [u8; 4] {
        let s = self.to_srgb();
        [
            (s[0] * 255.0).round().clamp(0.0, 255.0) as u8,
            (s[1] * 255.0).round().clamp(0.0, 255.0) as u8,
            (s[2] * 255.0).round().clamp(0.0, 255.0) as u8,
            (s[3] * 255.0).round().clamp(0.0, 255.0) as u8,
        ]
    }

    /// Same RGB, different alpha (soft washes / select-all · x0134).
    #[inline]
    pub const fn with_alpha(self, a: f32) -> Self {
        Self::new(self.rgba[0], self.rgba[1], self.rgba[2], a)
    }

    /// Scale Linear RGB channels by `factor` (clamped to `0.0..=1.0`), preserving alpha.
    #[inline]
    pub fn scaled_rgb(self, factor: f32) -> Self {
        Self::new(
            (self.rgba[0] * factor).clamp(0.0, 1.0),
            (self.rgba[1] * factor).clamp(0.0, 1.0),
            (self.rgba[2] * factor).clamp(0.0, 1.0),
            self.rgba[3],
        )
    }

    /// RGBA8 pack (R in low byte). Rounding matches CPU Canvas / `GpuUiPrim`.
    #[inline]
    pub fn packed(self) -> u32 {
        pack_rgba8(
            (self.rgba[0] * 255.0).round().clamp(0.0, 255.0) as u8,
            (self.rgba[1] * 255.0).round().clamp(0.0, 255.0) as u8,
            (self.rgba[2] * 255.0).round().clamp(0.0, 255.0) as u8,
            (self.rgba[3] * 255.0).round().clamp(0.0, 255.0) as u8,
        )
    }

    /// Inverse of [`Color::packed`], matching WGSL `unpack_rgba(c: u32) -> vec4<f32>`.
    #[inline]
    pub fn unpack_rgba8(packed: u32) -> Self {
        let r = f32::from((packed & 0xff) as u8) / 255.0;
        let g = f32::from(((packed >> 8) & 0xff) as u8) / 255.0;
        let b = f32::from(((packed >> 16) & 0xff) as u8) / 255.0;
        let a = f32::from(((packed >> 24) & 0xff) as u8) / 255.0;
        Self::new(r, g, b, a)
    }

    /// Porter-Duff `source-over` compositing in Linear space (`self` over `dst`).
    ///
    /// Equivalent to premultiplied blending `src_pm + dst_pm * (1 - src.a)` followed by
    /// un-premultiplying by the output alpha (returns transparent black when `out_a == 0`).
    #[inline]
    pub fn over(self, dst: Color) -> Color {
        let sa = self.rgba[3].clamp(0.0, 1.0);
        let da = dst.rgba[3].clamp(0.0, 1.0);
        let inv_sa = 1.0 - sa;
        let out_a = sa + da * inv_sa;
        if out_a <= 1e-6 {
            return Self::new(0.0, 0.0, 0.0, 0.0);
        }
        let blend = |sc: f32, dc: f32| {
            ((sc.clamp(0.0, 1.0) * sa + dc.clamp(0.0, 1.0) * da * inv_sa) / out_a).clamp(0.0, 1.0)
        };
        Self::new(
            blend(self.rgba[0], dst.rgba[0]),
            blend(self.rgba[1], dst.rgba[1]),
            blend(self.rgba[2], dst.rgba[2]),
            out_a.clamp(0.0, 1.0),
        )
    }

    /// WCAG 2.1 relative luminance `L = 0.2126 R + 0.7152 G + 0.0722 B` (Linear RGB).
    #[inline]
    pub fn relative_luminance(self) -> f32 {
        let r = self.rgba[0].clamp(0.0, 1.0);
        let g = self.rgba[1].clamp(0.0, 1.0);
        let b = self.rgba[2].clamp(0.0, 1.0);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// WCAG 2.1 contrast ratio `(L_hi + 0.05) / (L_lo + 0.05)` for `fg` composited over `bg`.
    ///
    /// Both inputs are first run through 8-bit `packed` → `unpack_rgba8` only if the caller
    /// wants quantized GPU output; this method computes on the exact `Color` values given.
    #[inline]
    pub fn contrast_ratio(fg: Color, bg: Color) -> f32 {
        let resolved_fg = if fg.rgba[3] < 1.0 - 1e-6 {
            fg.over(bg)
        } else {
            fg
        };
        let l1 = resolved_fg.relative_luminance();
        let l2 = bg.relative_luminance();
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Overlay `amount` of white (Material-style state layer for image tiles only).
    #[inline]
    pub fn with_state_layer(self, amount: f32) -> Self {
        let a = amount.clamp(0.0, 1.0);
        Self {
            rgba: [
                self.rgba[0] + (1.0 - self.rgba[0]) * a,
                self.rgba[1] + (1.0 - self.rgba[1]) * a,
                self.rgba[2] + (1.0 - self.rgba[2]) * a,
                self.rgba[3],
            ],
        }
    }
}

/// IEC 61966-2-1 sRGB → Linear channel transfer (`[0.0, 1.0]`).
#[inline]
pub fn srgb_to_linear_channel(c: f32) -> f32 {
    let x = c.clamp(0.0, 1.0);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// IEC 61966-2-1 Linear → sRGB channel transfer (`[0.0, 1.0]`).
#[inline]
pub fn linear_to_srgb_channel(c: f32) -> f32 {
    let x = c.clamp(0.0, 1.0);
    if x <= 0.003_130_8 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// RGBA8 → packed u32 (R in low byte).
#[inline]
pub const fn pack_rgba8(r: u8, g: u8, b: u8, a: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16) | ((a as u32) << 24)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_matches_manual() {
        let c = Color::new(0.06, 0.07, 0.09, 0.92);
        assert_eq!(c.packed(), pack_rgba8(15, 18, 23, 235));
    }

    #[test]
    fn srgb_linear_roundtrip_known_swatches() {
        // Known IEC 61966-2-1 reference points: black, toe boundary, mid-gray, white, CTA teal.
        let samples = [0.0_f32, 0.04045, 0.25, 0.5, 0.75, 1.0];
        for s in samples {
            let lin = srgb_to_linear_channel(s);
            let back = linear_to_srgb_channel(lin);
            assert!(
                (back - s).abs() < 1e-5,
                "sRGB roundtrip mismatch at s={s}: lin={lin}, back={back}"
            );
        }
        // Mid-gray sRGB 0.5 maps to ~0.21404 in Linear (not 0.5).
        assert!((srgb_to_linear_channel(0.5) - 0.214_041_14).abs() < 1e-5);

        // #4FD1C5 (79, 209, 197) → Linear → 8-bit sRGB matches within ±1 LSB.
        let teal = Color::from_srgb_u8(0x4F, 0xD1, 0xC5, 0xFF);
        assert_eq!(teal.to_srgb_u8(), [0x4F, 0xD1, 0xC5, 0xFF]);

        // Quantized 8-bit Linear pack → unpack → sRGB encode stays within ±2/255 for #4FD1C5.
        let gpu_teal = Color::unpack_rgba8(teal.packed()).to_srgb_u8();
        for (i, (&got, &want)) in gpu_teal.iter().zip(&[0x4F, 0xD1, 0xC5, 0xFF]).enumerate() {
            assert!(
                got.abs_diff(want) <= 2,
                "channel {i}: got={got}, want={want}"
            );
        }
    }

    #[test]
    fn raw_srgb_in_linear_slot_is_brighter_than_converted() {
        // Demonstrates the historical mismatch: passing #4FD1C5 raw bytes as Linear
        // encodes to a much brighter sRGB output than intended (~#97EAE3 vs #4FD1C5).
        let raw_as_linear = Color::new(79.0 / 255.0, 209.0 / 255.0, 197.0 / 255.0, 1.0);
        let converted = Color::from_srgb_u8(0x4F, 0xD1, 0xC5, 0xFF);
        assert!(
            raw_as_linear.relative_luminance() > converted.relative_luminance() + 0.15,
            "raw={:.3} converted={:.3}",
            raw_as_linear.relative_luminance(),
            converted.relative_luminance()
        );
        let raw_out = raw_as_linear.to_srgb_u8();
        assert!(raw_out[0] > 0x90 && raw_out[1] > 0xE5);
    }

    #[test]
    fn linear_premul_over_compositing_on_dark_and_light_backdrops() {
        let dark = Color::new(0.0, 0.0, 0.0, 1.0);
        let light = Color::new(1.0, 1.0, 1.0, 1.0);
        let panel = Color::new(0.016, 0.024, 0.055, 0.96);

        let over_dark = panel.over(dark);
        assert!((over_dark.rgba[0] - 0.016 * 0.96).abs() < 1e-5);
        assert!((over_dark.rgba[3] - 1.0).abs() < 1e-5);

        let over_light = panel.over(light);
        assert!((over_light.rgba[0] - (0.016 * 0.96 + 0.04)).abs() < 1e-5);
        assert!((over_light.rgba[3] - 1.0).abs() < 1e-5);
        assert!(over_light.relative_luminance() > over_dark.relative_luminance());
    }

    #[test]
    fn contrast_ratio_extremes_and_symmetry() {
        let black = Color::new(0.0, 0.0, 0.0, 1.0);
        let white = Color::new(1.0, 1.0, 1.0, 1.0);
        assert!((Color::contrast_ratio(white, black) - 21.0).abs() < 1e-4);
        assert!((Color::contrast_ratio(black, white) - 21.0).abs() < 1e-4);
        assert!((Color::contrast_ratio(white, white) - 1.0).abs() < 1e-4);
    }
}
