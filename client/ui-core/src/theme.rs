//! Design tokens — SSoT for colors / radii / LOD2 / motion / density (foundation §5).
//!
//! Concrete RGBA values keep G0 glass look (x00ec). Shell radius follows foundation
//! (§5.2): former 14dp → `xl` = 12dp. Role names map to Radix-style 12-step scales.
//!
//! # Glass contract (G0 / foundation §3.1)
//!
//! “Frosted” Dash panels are **dark smoke fill (α≈0.92) + SDF rounded corners + soft
//! edge glow** — not CSS `backdrop-filter` blur. Host shaders must not sample the
//! scene behind the panel for blur; that effect is an intentional non-goal.

use crate::color::Color;
use crate::resp::Density;
use crate::text::FontId;

/// Spacing in dp (Tailwind-like 4dp steps).
#[derive(Clone, Debug, PartialEq)]
pub struct SpacingScale {
    /// `space-1` = 4dp … indexed by n in 1..=16 via [`SpacingScale::get`].
    pub step_dp: f32,
}

impl SpacingScale {
    pub const DEFAULT: Self = Self { step_dp: 4.0 };

    #[inline]
    pub fn get(&self, n: u8) -> f32 {
        self.step_dp * f32::from(n.clamp(1, 16))
    }
}

/// Corner radii in dp.
#[derive(Clone, Debug, PartialEq)]
pub struct RadiusScale {
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
    pub xxl: f32,
    /// Sentinel for pill / 半円 (foundation §5.2 `full`). Resolve with [`RadiusScale::resolve`].
    pub full: f32,
}

impl RadiusScale {
    /// Marker stored in [`RadiusScale::full`]; paint resolves to `0.5 * min(w, h)`.
    pub const FULL_SENTINEL: f32 = -1.0;

    /// foundation §5.2: 2 / 6 / 8 / 12 / 16 / full.
    pub const DEFAULT: Self = Self {
        sm: 2.0,
        md: 6.0,
        lg: 8.0,
        xl: 12.0,
        xxl: 16.0,
        full: Self::FULL_SENTINEL,
    };

    /// Resolve a radius token against a box. Only [`Self::FULL_SENTINEL`] becomes a pill;
    /// any other negative value is clamped to `0.0` (not treated as full).
    #[inline]
    pub fn resolve(radius_dp: f32, w_dp: f32, h_dp: f32) -> f32 {
        if radius_dp == Self::FULL_SENTINEL {
            0.5 * w_dp.min(h_dp)
        } else {
            radius_dp.max(0.0)
        }
    }
}

/// Text sizes in dp.
#[derive(Clone, Debug, PartialEq)]
pub struct TextScale {
    pub xs: f32,
    pub sm: f32,
    pub base: f32,
    pub lg: f32,
    pub xl: f32,
    pub xxl: f32,
}

impl TextScale {
    pub const DEFAULT: Self = Self {
        xs: 12.0,
        sm: 14.0,
        base: 16.0,
        lg: 18.0,
        xl: 20.0,
        xxl: 24.0,
    };
}

/// Motion tokens (foundation §5.4). Durations are milliseconds; host supplies `now_ms`.
#[derive(Clone, Debug, PartialEq)]
pub struct MotionTokens {
    pub duration_fast_ms: u32,
    pub duration_base_ms: u32,
    pub duration_slow_ms: u32,
}

impl MotionTokens {
    pub const DEFAULT: Self = Self {
        duration_fast_ms: 90,
        duration_base_ms: 150,
        duration_slow_ms: 250,
    };
}

/// Color roles mapped from G0 glass + Radix-style steps (foundation §5.1).
///
/// Values are the former `spatial_lens/glass.rs` constants (x00ec), not stock Radix.
/// Translucency is smoke-on-scene only; **no backdrop blur** (see module glass contract).
#[derive(Clone, Debug, PartialEq)]
pub struct ColorRoles {
    /// gray-1 / base-100 — panel outer shell (α≈0.92 dark smoke; not frosted blur).
    pub shell_fill: Color,
    /// Shell edge / glow base.
    pub shell_border: Color,
    /// Top/bottom chrome bars.
    pub chrome_fill: Color,
    /// gray-2 / base-200 — inner cards.
    pub card_fill: Color,
    /// Primary panel surface (Gateway deep navy; opaque enough for 4.5:1 text on dark & light scenes · s-986).
    pub surface: Color,
    /// Subtle non-focused contour for panels / cards / controls (s-986).
    pub outline: Color,
    /// High-visibility keyboard / pointer focus ring (s-986).
    pub focus_ring: Color,
    /// gray-3 — buttons / tabs off.
    pub control_idle: Color,
    /// gray-4 — hover / hot control.
    pub control_hot: Color,
    /// Pressed neutral control fill (distinct from idle and hover · s-986).
    pub control_press: Color,
    /// Close / chrome secondary control.
    pub control_close: Color,
    /// Danger-tinted button face.
    pub control_danger: Color,
    /// Active tab chip.
    pub tab_on: Color,
    /// Hierarchy / list row selection.
    pub row_select: Color,
    /// Text field idle.
    pub field_idle: Color,
    /// Text field focus.
    pub field_focus: Color,
    /// accent-9 / primary.
    pub accent: Color,
    /// Primary CTA hover fill (preserves `on_accent` contrast · s-986).
    pub accent_hot: Color,
    /// Primary CTA pressed fill (distinct from idle/hover, preserves `on_accent` contrast · s-986).
    pub accent_press: Color,
    /// Foreground text / icon on [`Self::accent`] primary controls (dark ink on bright CTA · s-986).
    pub on_accent: Color,
    /// success / positive (badges; distinct from accent teal).
    pub success: Color,
    pub danger: Color,
    /// gray-12 / base-content.
    pub text: Color,
    /// gray-11 / neutral-content.
    pub muted: Color,
    /// Disabled control fill (visually distinct from idle/hover/press · s-986).
    pub disabled_fill: Color,
    /// Disabled control foreground label/icon (s-986).
    pub disabled_text: Color,
    /// LOD2 plate-only (shell RGB, slightly lower α). WGSL must match.
    pub lod2_shell: Color,
}

impl ColorRoles {
    /// Legacy-compatible default roles (keeps Spatial Lens / G0 glass values intact).
    pub const DEFAULT: Self = Self {
        shell_fill: Color::new(0.06, 0.07, 0.09, 0.92),
        shell_border: Color::new(0.45, 0.52, 0.62, 0.55),
        chrome_fill: Color::new(0.10, 0.11, 0.14, 0.96),
        card_fill: Color::new(0.12, 0.13, 0.16, 0.98),
        surface: Color::new(0.016, 0.024, 0.055, 0.96),
        outline: Color::new(0.45, 0.52, 0.62, 0.55),
        focus_ring: Color::new(0.451, 0.851, 0.949, 1.0),
        control_idle: Color::new(0.14, 0.16, 0.20, 1.0),
        control_hot: Color::new(0.22, 0.24, 0.30, 0.95),
        control_press: Color::new(0.08, 0.10, 0.14, 1.0),
        control_close: Color::new(0.18, 0.19, 0.22, 1.0),
        control_danger: Color::new(0.22, 0.12, 0.12, 1.0),
        tab_on: Color::new(0.55, 0.15, 0.18, 0.95),
        row_select: Color::new(0.188, 0.353, 0.549, 1.0),
        field_idle: Color::new(0.10, 0.11, 0.14, 1.0),
        field_focus: Color::new(0.16, 0.22, 0.34, 1.0),
        // Mock CTA teal ≈ #4FD1C5 (x0133); SELECT_RING stays separate for selection edge.
        accent: Color::new(0.31, 0.82, 0.77, 1.0),
        accent_hot: Color::new(0.42, 0.88, 0.84, 1.0),
        accent_press: Color::new(0.18, 0.58, 0.54, 1.0),
        on_accent: Color::new(0.012, 0.020, 0.031, 1.0),
        success: Color::new(0.32, 0.72, 0.42, 1.0),
        danger: Color::new(0.75, 0.20, 0.22, 1.0),
        text: Color::new(0.92, 0.93, 0.95, 1.0),
        muted: Color::new(0.65, 0.68, 0.72, 1.0),
        disabled_fill: Color::new(0.08, 0.09, 0.12, 0.65),
        disabled_text: Color::new(0.40, 0.43, 0.48, 1.0),
        lod2_shell: Color::new(0.06, 0.07, 0.09, 0.85),
    };

    /// Gateway palette (s-986): deep-navy surface (`#212942`), sRGB-calibrated `#4FD1C5` CTA
    /// with dark `on_accent` ink, subtle `outline`, crisp `focus_ring`, and ≥ 4.5:1 text
    /// contrast across both dark (`0,0,0`) and light (`1,1,1`) backdrops.
    pub const GATEWAY: Self = Self {
        shell_fill: Color::new(0.016, 0.024, 0.055, 0.96),
        shell_border: Color::new(0.251, 0.310, 0.420, 0.45),
        chrome_fill: Color::new(0.020, 0.027, 0.059, 0.96),
        card_fill: Color::new(0.027, 0.039, 0.075, 0.98),
        surface: Color::new(0.016, 0.024, 0.055, 0.96),
        outline: Color::new(0.251, 0.310, 0.420, 0.45),
        focus_ring: Color::new(0.451, 0.851, 0.949, 1.0),
        control_idle: Color::new(0.055, 0.071, 0.118, 1.0),
        control_hot: Color::new(0.102, 0.125, 0.188, 1.0),
        control_press: Color::new(0.031, 0.043, 0.078, 1.0),
        control_close: Color::new(0.071, 0.086, 0.133, 1.0),
        control_danger: Color::new(0.141, 0.039, 0.047, 1.0),
        tab_on: Color::new(0.188, 0.353, 0.549, 0.95),
        row_select: Color::new(0.102, 0.220, 0.369, 1.0),
        field_idle: Color::new(0.024, 0.035, 0.071, 1.0),
        field_focus: Color::new(0.051, 0.086, 0.165, 1.0),
        // IEC 61966-2-1 Linear equivalent of sRGB #4FD1C5 (79, 209, 197).
        accent: Color::new(0.078, 0.639, 0.557, 1.0),
        accent_hot: Color::new(0.145, 0.757, 0.678, 1.0),
        accent_press: Color::new(0.043, 0.439, 0.384, 1.0),
        on_accent: Color::new(0.012, 0.020, 0.031, 1.0),
        success: Color::new(0.180, 0.620, 0.340, 1.0),
        danger: Color::new(0.941, 0.369, 0.369, 1.0),
        text: Color::new(0.922, 0.933, 0.953, 1.0),
        muted: Color::new(0.580, 0.620, 0.686, 1.0),
        disabled_fill: Color::new(0.039, 0.047, 0.071, 0.72),
        disabled_text: Color::new(0.369, 0.400, 0.459, 1.0),
        lod2_shell: Color::new(0.016, 0.024, 0.055, 0.85),
    };
}

/// Geometry / glow constants that Spatial Lens payloads still need (dp / px contract).
#[derive(Clone, Debug, PartialEq)]
pub struct ShellGeometry {
    pub radius: f32,
    pub border_t: f32,
    pub glow_idle: f32,
    pub glow_active: f32,
    pub glow_pad_scale: f32,
    pub card_radius: f32,
    pub card_border_t: f32,
    pub control_radius: f32,
    pub control_border_t: f32,
}

impl ShellGeometry {
    /// Radii follow Theme radius scale (control=`md`, card=`lg`, shell=`xl`).
    pub const DEFAULT: Self = Self {
        radius: RadiusScale::DEFAULT.xl,
        border_t: 1.5,
        glow_idle: 0.20,
        glow_active: 0.85,
        glow_pad_scale: 6.0,
        card_radius: RadiusScale::DEFAULT.lg,
        card_border_t: 1.0,
        control_radius: RadiusScale::DEFAULT.md,
        control_border_t: 1.0,
    };
}

/// Full theme bundle. Host may clone and override density / font.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub density: Density,
    pub colors: ColorRoles,
    pub space: SpacingScale,
    pub radius: RadiusScale,
    pub text: TextScale,
    pub motion: MotionTokens,
    pub shell: ShellGeometry,
    /// Opaque default font; `ui-text` resolves the chain.
    pub font_family: FontId,
    pub border_dp: f32,
    pub border_2_dp: f32,
}

impl Theme {
    pub const DEFAULT: Self = Self {
        density: Density::Compact,
        colors: ColorRoles::DEFAULT,
        space: SpacingScale::DEFAULT,
        radius: RadiusScale::DEFAULT,
        text: TextScale::DEFAULT,
        motion: MotionTokens::DEFAULT,
        shell: ShellGeometry::DEFAULT,
        font_family: FontId(0),
        border_dp: 1.0,
        border_2_dp: 2.0,
    };

    /// Gateway theme using [`ColorRoles::GATEWAY`] (deep-navy surface, high-contrast CTA & states).
    pub const GATEWAY: Self = Self {
        colors: ColorRoles::GATEWAY,
        ..Self::DEFAULT
    };

    pub fn with_density(mut self, density: Density) -> Self {
        self.density = density;
        self
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Former `glass.rs` constant names (same values as [`ColorRoles::DEFAULT`]).
/// Re-exported by Spatial Lens so `glass::SHELL_FILL` call sites stay stable.
pub mod legacy {
    use super::Color;
    use super::ColorRoles;
    use super::ShellGeometry;

    pub const SHELL_FILL: Color = ColorRoles::DEFAULT.shell_fill;
    pub const SHELL_BORDER: Color = ColorRoles::DEFAULT.shell_border;
    pub const CHROME_FILL: Color = ColorRoles::DEFAULT.chrome_fill;
    pub const CARD_FILL: Color = ColorRoles::DEFAULT.card_fill;
    pub const CONTROL_IDLE: Color = ColorRoles::DEFAULT.control_idle;
    pub const CONTROL_HOT: Color = ColorRoles::DEFAULT.control_hot;
    pub const CONTROL_CLOSE: Color = ColorRoles::DEFAULT.control_close;
    pub const CONTROL_DANGER: Color = ColorRoles::DEFAULT.control_danger;
    pub const TAB_ON: Color = ColorRoles::DEFAULT.tab_on;
    pub const ROW_SELECT: Color = ColorRoles::DEFAULT.row_select;
    pub const FIELD_IDLE: Color = ColorRoles::DEFAULT.field_idle;
    pub const FIELD_FOCUS: Color = ColorRoles::DEFAULT.field_focus;
    pub const ACCENT: Color = ColorRoles::DEFAULT.accent;
    pub const SUCCESS: Color = ColorRoles::DEFAULT.success;
    /// Soft accent wash for text select-all (not primary CTA fill · x0134).
    pub const FIELD_SELECT: Color = ColorRoles::DEFAULT.accent.with_alpha(0.38);
    pub const DANGER: Color = ColorRoles::DEFAULT.danger;
    pub const TEXT: Color = ColorRoles::DEFAULT.text;
    pub const MUTED: Color = ColorRoles::DEFAULT.muted;
    pub const LOD2_SHELL: Color = ColorRoles::DEFAULT.lod2_shell;

    pub const SHELL_RADIUS: f32 = ShellGeometry::DEFAULT.radius;
    pub const SHELL_BORDER_T: f32 = ShellGeometry::DEFAULT.border_t;
    pub const SHELL_GLOW_IDLE: f32 = ShellGeometry::DEFAULT.glow_idle;
    pub const SHELL_GLOW_ACTIVE: f32 = ShellGeometry::DEFAULT.glow_active;
    pub const SHELL_GLOW_PAD_SCALE: f32 = ShellGeometry::DEFAULT.glow_pad_scale;
    pub const CARD_RADIUS: f32 = ShellGeometry::DEFAULT.card_radius;
    pub const CARD_BORDER_T: f32 = ShellGeometry::DEFAULT.card_border_t;
    pub const CONTROL_RADIUS: f32 = ShellGeometry::DEFAULT.control_radius;
    pub const CONTROL_BORDER_T: f32 = ShellGeometry::DEFAULT.control_border_t;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_radius_is_xl_12() {
        assert!((legacy::SHELL_RADIUS - 12.0).abs() < 1e-5);
        assert!((Theme::DEFAULT.shell.radius - Theme::DEFAULT.radius.xl).abs() < 1e-5);
    }

    #[test]
    fn lod2_matches_shell_rgb() {
        let c = &Theme::DEFAULT.colors;
        assert_eq!(c.lod2_shell.rgba[0], c.shell_fill.rgba[0]);
        assert_eq!(c.lod2_shell.rgba[1], c.shell_fill.rgba[1]);
        assert_eq!(c.lod2_shell.rgba[2], c.shell_fill.rgba[2]);
        assert!(c.lod2_shell.rgba[3] < c.shell_fill.rgba[3]);
    }

    #[test]
    fn resolve_only_full_sentinel_is_pill() {
        assert!((RadiusScale::resolve(RadiusScale::FULL_SENTINEL, 40.0, 20.0) - 10.0).abs() < 1e-5);
        assert!((RadiusScale::resolve(-2.0, 40.0, 20.0) - 0.0).abs() < 1e-5);
        assert!((RadiusScale::resolve(6.0, 40.0, 20.0) - 6.0).abs() < 1e-5);
    }

    #[test]
    fn gateway_roles_meet_wcag_aa_on_dark_and_light_backdrops() {
        let c = &Theme::GATEWAY.colors;
        let q = |color: Color| Color::unpack_rgba8(color.packed());
        let dark = Color::new(0.0, 0.0, 0.0, 1.0);
        let light = Color::new(1.0, 1.0, 1.0, 1.0);

        for (name, backdrop) in [("dark", dark), ("light", light)] {
            let surf = q(c.surface).over(backdrop);
            let card = q(c.card_fill).over(backdrop);

            let pairs: &[(&str, Color, Color, f32)] = &[
                ("text on surface", q(c.text), surf, 4.5),
                ("muted on surface", q(c.muted), surf, 4.5),
                ("danger on surface", q(c.danger), surf, 4.5),
                ("text on card", q(c.text), card, 4.5),
                ("muted on card", q(c.muted), card, 4.5),
                ("on_accent on accent", q(c.on_accent), q(c.accent), 4.5),
                (
                    "on_accent on accent_hot",
                    q(c.on_accent),
                    q(c.accent_hot),
                    4.5,
                ),
                (
                    "on_accent on accent_press",
                    q(c.on_accent),
                    q(c.accent_press),
                    4.5,
                ),
                ("text on control_idle", q(c.text), q(c.control_idle), 4.5),
                ("text on control_hot", q(c.text), q(c.control_hot), 4.5),
                ("text on control_press", q(c.text), q(c.control_press), 4.5),
                (
                    "text on control_danger",
                    q(c.text),
                    q(c.control_danger),
                    4.5,
                ),
                ("focus_ring on surface", q(c.focus_ring), surf, 3.0),
                (
                    "focus_ring on control_idle",
                    q(c.focus_ring),
                    q(c.control_idle),
                    3.0,
                ),
            ];
            for &(label, fg, bg, min_ratio) in pairs {
                let ratio = Color::contrast_ratio(fg, bg);
                assert!(
                    ratio >= min_ratio,
                    "[{name}] {label}: contrast {ratio:.2}:1 < {min_ratio:.1}:1"
                );
            }
        }
    }

    #[test]
    fn default_on_accent_meets_wcag_aa() {
        let c = &Theme::DEFAULT.colors;
        let q = |color: Color| Color::unpack_rgba8(color.packed());
        for (label, bg) in [
            ("accent", c.accent),
            ("accent_hot", c.accent_hot),
            ("accent_press", c.accent_press),
        ] {
            let ratio = Color::contrast_ratio(q(c.on_accent), q(bg));
            assert!(ratio >= 4.5, "default on_accent on {label}: {ratio:.2}:1");
        }
    }
}
