//! Linear RGBA color + packed RGBA8 (R in low byte). Same pack rule as GpuUiPrim.

/// Linear RGBA in 0..=1. Packed RGBA8 is always derived via [`Color::packed`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub rgba: [f32; 4],
}

impl Color {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { rgba: [r, g, b, a] }
    }

    /// Same RGB, different alpha (soft washes / select-all · x0134).
    #[inline]
    pub const fn with_alpha(self, a: f32) -> Self {
        Self::new(self.rgba[0], self.rgba[1], self.rgba[2], a)
    }

    /// RGBA8 pack (R in low byte). Rounding matches CPU Canvas / GpuUiPrim.
    #[inline]
    pub fn packed(self) -> u32 {
        pack_rgba8(
            (self.rgba[0] * 255.0).round().clamp(0.0, 255.0) as u8,
            (self.rgba[1] * 255.0).round().clamp(0.0, 255.0) as u8,
            (self.rgba[2] * 255.0).round().clamp(0.0, 255.0) as u8,
            (self.rgba[3] * 255.0).round().clamp(0.0, 255.0) as u8,
        )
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
}
