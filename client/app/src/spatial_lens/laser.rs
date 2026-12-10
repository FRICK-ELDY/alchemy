//! Resonite-style interaction laser state (x00bd Stickiness / press-lock; x00ea Primary gate;
//! x00ee Settings ↔ prefs; x00f5 XR smooth wiring; s-554 quadratic Bezier curve;
//! s-556 XR UI Stickiness/Press-Lock, context cursor scaling, Desktop ShowInDesktop beam).
//!
//! Guarantees: angle-modulated smooth + sticky UV lock without heap alloc;
//! Primary visibility gate (`laser_show_primary_min`, default 0.1) separate from Grab≈0.7;
//! Settings-exposed fields + clamp/step for L1 prefs UI;
//! XR session applies `update_smoothed_direction` to world/UI beam aim (x00f5);
//! quadratic Bezier curve helper (`QuadraticBezier3`) from muzzle raw aim → smoothed/locked tip (s-554);
//! context-sensitive tip cursor kind & size multiplier (`LaserCursorKind`; s-556);
//! Default baseline（Alchemy XR/Dash 体感）: Smooth **0**（生向きパススルー）/
//! Start 0° / End 18° / Exp 1.8 / Mul 8 / Stick 0（Reset 先もこの値）。
//! `SmoothSpeed <= 0` → raw パススルー。レゾマガの「全フィールド 0」は Resonite 出荷既定と
//! みなさない（不正確の可能性）。Resonite 実機プリセットは未ピン止め。
//! Non-guarantees: haptics; double-click;
//! Inspector POS scrub UV is **not** driven by this module (Desktop uses panel hit /
//! `last_uv`; press-lock here stays for Hierarchy/click stickiness · x00f2).

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

/// Float knobs exposed in Settings (± buttons · x00ee).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaserFloatParam {
    SmoothSpeed,
    ModulateStartAngle,
    ModulateEndAngle,
    ModulateExponent,
    ModulateSpeedMultiplier,
    Stickiness,
    ShowPrimaryMin,
}

impl LaserFloatParam {
    pub const ALL: [Self; 7] = [
        Self::SmoothSpeed,
        Self::ModulateStartAngle,
        Self::ModulateEndAngle,
        Self::ModulateExponent,
        Self::ModulateSpeedMultiplier,
        Self::Stickiness,
        Self::ShowPrimaryMin,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::SmoothSpeed => "SmoothSpeed",
            Self::ModulateStartAngle => "ModulateStartAngle",
            Self::ModulateEndAngle => "ModulateEndAngle",
            Self::ModulateExponent => "ModulateExponent",
            Self::ModulateSpeedMultiplier => "ModulateSpeedMultiplier",
            Self::Stickiness => "StickThreshold",
            Self::ShowPrimaryMin => "ShowPrimaryMin",
        }
    }

    pub fn step(self) -> f32 {
        match self {
            Self::SmoothSpeed => 1.0,
            Self::ModulateStartAngle => 0.5,
            Self::ModulateEndAngle => 1.0,
            Self::ModulateExponent => 0.1,
            Self::ModulateSpeedMultiplier => 0.5,
            Self::Stickiness => 0.05,
            Self::ShowPrimaryMin => 0.05,
        }
    }

    pub fn range(self) -> (f32, f32) {
        match self {
            Self::SmoothSpeed => (0.0, 60.0),
            Self::ModulateStartAngle => (0.0, 45.0),
            Self::ModulateEndAngle => (1.0, 90.0),
            Self::ModulateExponent => (0.1, 8.0),
            Self::ModulateSpeedMultiplier => (1.0, 32.0),
            Self::Stickiness => (0.0, 1.0),
            Self::ShowPrimaryMin => (0.0, 1.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InteractionLaserConfig {
    pub laser_smooth_speed: f32,
    pub modulate_start_angle_deg: f32,
    pub modulate_end_angle_deg: f32,
    pub modulate_exponent: f32,
    pub modulate_speed_multiplier: f32,
    pub laser_stickiness: f32,
    /// XR beam drawn only when aiming-hand Primary ≥ this (x00ea L0). Not Grab/UI click.
    pub laser_show_primary_min: f32,
    /// Resonite ShowInDesktop (x00ee). Desktop beam overlay is L3; does not gate Lens pick.
    pub show_lasers_in_desktop_mode: bool,
}

impl Default for InteractionLaserConfig {
    fn default() -> Self {
        // Alchemy XR/Dash: SmoothSpeed=0 → raw passthrough (snappy UI hit/beam).
        // Not claimed as Resonite shipped Settings presets (レゾマガの全0は信じない).
        // End/Exp/Mul remain for when the user raises SmoothSpeed (tremor filter + flick).
        Self {
            laser_smooth_speed: 0.0,
            modulate_start_angle_deg: 0.0,
            modulate_end_angle_deg: 18.0,
            modulate_exponent: 1.8,
            modulate_speed_multiplier: 8.0,
            laser_stickiness: 0.0,
            laser_show_primary_min: 0.1,
            show_lasers_in_desktop_mode: false,
        }
    }
}

impl InteractionLaserConfig {
    /// Whether the XR interaction beam should be drawn for this Primary analog.
    #[inline]
    pub fn beam_visible(&self, primary: f32) -> bool {
        primary >= self.laser_show_primary_min
    }

    /// Clamp all floats into Settings ranges (prefs load / ± nudges).
    /// Non-finite values fall back to [`Default`] so chrome `PartialEq` stays stable.
    pub fn clamp(mut self) -> Self {
        let defaults = Self::default();
        for p in LaserFloatParam::ALL {
            let (lo, hi) = p.range();
            let raw = self.get_float(p);
            let v = if raw.is_finite() {
                raw.clamp(lo, hi)
            } else {
                defaults.get_float(p)
            };
            self.set_float(p, v);
        }
        if self.modulate_end_angle_deg < self.modulate_start_angle_deg {
            self.modulate_end_angle_deg = self.modulate_start_angle_deg;
        }
        self
    }

    pub fn get_float(self, param: LaserFloatParam) -> f32 {
        match param {
            LaserFloatParam::SmoothSpeed => self.laser_smooth_speed,
            LaserFloatParam::ModulateStartAngle => self.modulate_start_angle_deg,
            LaserFloatParam::ModulateEndAngle => self.modulate_end_angle_deg,
            LaserFloatParam::ModulateExponent => self.modulate_exponent,
            LaserFloatParam::ModulateSpeedMultiplier => self.modulate_speed_multiplier,
            LaserFloatParam::Stickiness => self.laser_stickiness,
            LaserFloatParam::ShowPrimaryMin => self.laser_show_primary_min,
        }
    }

    pub fn set_float(&mut self, param: LaserFloatParam, value: f32) {
        match param {
            LaserFloatParam::SmoothSpeed => self.laser_smooth_speed = value,
            LaserFloatParam::ModulateStartAngle => self.modulate_start_angle_deg = value,
            LaserFloatParam::ModulateEndAngle => self.modulate_end_angle_deg = value,
            LaserFloatParam::ModulateExponent => self.modulate_exponent = value,
            LaserFloatParam::ModulateSpeedMultiplier => self.modulate_speed_multiplier = value,
            LaserFloatParam::Stickiness => self.laser_stickiness = value,
            LaserFloatParam::ShowPrimaryMin => self.laser_show_primary_min = value,
        }
    }

    /// Nudge a float by ±step and clamp. Returns true if the value changed.
    pub fn nudge_float(&mut self, param: LaserFloatParam, dir: i8) -> bool {
        let before = *self;
        let step = param.step() * (dir as f32).signum();
        let next = self.get_float(param) + step;
        self.set_float(param, next);
        *self = self.clamp();
        *self != before
    }

    /// Restore Alchemy Laser defaults (Settings Reset). Returns true if anything changed.
    pub fn reset_to_defaults(&mut self) -> bool {
        let next = Self::default();
        if *self == next {
            return false;
        }
        *self = next;
        true
    }

    pub fn format_float_label(self, param: LaserFloatParam) -> String {
        let v = self.get_float(param);
        match param {
            LaserFloatParam::SmoothSpeed => format!("{}: {v:.0}", param.label()),
            LaserFloatParam::ModulateStartAngle | LaserFloatParam::ModulateEndAngle => {
                format!("{}: {v:.2}°", param.label())
            }
            LaserFloatParam::ModulateExponent
            | LaserFloatParam::ModulateSpeedMultiplier
            | LaserFloatParam::Stickiness
            | LaserFloatParam::ShowPrimaryMin => {
                format!("{}: {v:.2}", param.label())
            }
        }
    }
}

/// Per-hand laser runtime state (wired fields only).
#[derive(Clone, Debug)]
pub struct HandLaserState {
    pub smoothed_dir: [f32; 3],
    pub sticky_target_binding: u32,
    pub sticky_rect_px: [f32; 4],
    pub locked_uv_px: [f32; 2],
    pub prev_trigger_val: f32,
    pub press_lock_timer: f32,
}

impl Default for HandLaserState {
    fn default() -> Self {
        Self {
            smoothed_dir: [0.0, 0.0, -1.0],
            sticky_target_binding: 0,
            sticky_rect_px: [0.0; 4],
            locked_uv_px: [0.0; 2],
            prev_trigger_val: 0.0,
            press_lock_timer: 0.0,
        }
    }
}

impl HandLaserState {
    /// Instantly align smoothed aim with `dir` (Lens open snap; skip converge lag).
    pub fn snap_direction(&mut self, dir: [f32; 3]) {
        let len_sq = dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2];
        if len_sq < 1e-12 {
            self.smoothed_dir = [0.0, 0.0, -1.0];
            return;
        }
        let inv = 1.0 / len_sq.sqrt();
        self.smoothed_dir = [dir[0] * inv, dir[1] * inv, dir[2] * inv];
        self.press_lock_timer = 0.0;
        self.sticky_target_binding = 0;
    }

    /// Angle-modulated smoothing (architecture §4.4).
    ///
    /// `laser_smooth_speed <= 0` snaps to `raw_dir` (Alchemy: no aim lag / passthrough).
    pub fn update_smoothed_direction(
        &mut self,
        raw_dir: [f32; 3],
        cfg: &InteractionLaserConfig,
        dt: f32,
    ) -> [f32; 3] {
        if cfg.laser_smooth_speed <= 0.0 {
            // Passthrough only — do not clear stickiness / press-lock (unlike `snap_direction`).
            let len_sq =
                raw_dir[0] * raw_dir[0] + raw_dir[1] * raw_dir[1] + raw_dir[2] * raw_dir[2];
            if len_sq < 1e-12 {
                self.smoothed_dir = [0.0, 0.0, -1.0];
            } else {
                let inv = 1.0 / len_sq.sqrt();
                self.smoothed_dir = [raw_dir[0] * inv, raw_dir[1] * inv, raw_dir[2] * inv];
            }
            return self.smoothed_dir;
        }

        let dot = (self.smoothed_dir[0] * raw_dir[0]
            + self.smoothed_dir[1] * raw_dir[1]
            + self.smoothed_dir[2] * raw_dir[2])
            .clamp(-1.0, 1.0);
        let angle_deg = dot.acos().to_degrees();

        let span = (cfg.modulate_end_angle_deg - cfg.modulate_start_angle_deg).max(0.001);
        let t_mod = ((angle_deg - cfg.modulate_start_angle_deg) / span).clamp(0.0, 1.0);
        let boost = 1.0 + (cfg.modulate_speed_multiplier - 1.0) * t_mod.powf(cfg.modulate_exponent);
        let eff_speed = cfg.laser_smooth_speed * boost;

        let alpha = 1.0 - (-eff_speed * dt).exp();
        let nx = self.smoothed_dir[0] + (raw_dir[0] - self.smoothed_dir[0]) * alpha;
        let ny = self.smoothed_dir[1] + (raw_dir[1] - self.smoothed_dir[1]) * alpha;
        let nz = self.smoothed_dir[2] + (raw_dir[2] - self.smoothed_dir[2]) * alpha;
        let len_inv = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt().max(1e-6);

        self.smoothed_dir = [nx * len_inv, ny * len_inv, nz * len_inv];
        self.smoothed_dir
    }

    /// Stickiness + trigger press-lock. Returns `(uv_px, binding_id)`.
    pub fn apply_stickiness_and_press_lock(
        &mut self,
        raw_uv_px: [f32; 2],
        hovered_binding: u32,
        hovered_rect: [f32; 4],
        trigger_analog: f32,
        cfg: &InteractionLaserConfig,
        dt: f32,
    ) -> ([f32; 2], u32) {
        let d_trig = trigger_analog - self.prev_trigger_val;
        self.prev_trigger_val = trigger_analog;

        if self.press_lock_timer > 0.0 {
            self.press_lock_timer = (self.press_lock_timer - dt).max(0.0);
            return (self.locked_uv_px, self.sticky_target_binding);
        }

        // Resolve the current frame's target (direct hover wins over prior margin;
        // expanded margin only holds when drifting into empty space `hovered_binding == 0`).
        let (resolved_uv, resolved_binding) = if hovered_binding != 0 {
            self.sticky_target_binding = hovered_binding;
            self.sticky_rect_px = hovered_rect;
            self.locked_uv_px = raw_uv_px;
            (raw_uv_px, hovered_binding)
        } else if self.sticky_target_binding != 0 && cfg.laser_stickiness > 0.0 {
            let margin = cfg.laser_stickiness * 24.0;
            let [rx, ry, rw, rh] = self.sticky_rect_px;
            let in_expanded = raw_uv_px[0] >= rx - margin
                && raw_uv_px[0] <= rx + rw + margin
                && raw_uv_px[1] >= ry - margin
                && raw_uv_px[1] <= ry + rh + margin;

            if in_expanded {
                let k = cfg.laser_stickiness * 0.65;
                let cx = raw_uv_px[0].clamp(rx, rx + rw);
                let cy = raw_uv_px[1].clamp(ry, ry + rh);
                let uv = [
                    raw_uv_px[0] + (cx - raw_uv_px[0]) * k,
                    raw_uv_px[1] + (cy - raw_uv_px[1]) * k,
                ];
                self.locked_uv_px = uv;
                (uv, self.sticky_target_binding)
            } else {
                self.sticky_target_binding = 0;
                (raw_uv_px, 0)
            }
        } else {
            self.sticky_target_binding = 0;
            (raw_uv_px, 0)
        };

        // Engage 150ms press-lock on trigger rising edge only when a target is actively resolved.
        if trigger_analog > 0.08 && d_trig > 0.01 && resolved_binding != 0 {
            self.press_lock_timer = 0.15;
            self.locked_uv_px = resolved_uv;
        }

        (resolved_uv, resolved_binding)
    }

    /// Clears sticky hover / press-lock target without resetting `smoothed_dir`.
    pub fn clear_stickiness(&mut self) {
        self.sticky_target_binding = 0;
        self.sticky_rect_px = [0.0; 4];
        self.press_lock_timer = 0.0;
    }

    /// Synchronizes `prev_trigger_val` on frames that bypass `apply_stickiness_and_press_lock`
    /// (board miss, slider drag, keyboard/candidates) so rising-edge detection never goes stale (#556).
    pub fn sync_trigger(&mut self, trigger_analog: f32) {
        self.prev_trigger_val = trigger_analog;
    }

    /// Returns true while trigger press-lock is actively holding a sticky target (#556).
    #[must_use]
    pub fn is_press_locked(&self) -> bool {
        self.press_lock_timer > 0.0 && self.sticky_target_binding != 0
    }

    /// Clamps `uv_px` inside the active `sticky_rect_px` so UI hit-tests never miss
    /// while magnetic stickiness or trigger press-lock holds a target (#556).
    ///
    /// Returns `uv_px` unchanged when no sticky target is active or the rect is degenerate.
    #[must_use]
    pub fn clamp_uv_to_sticky_rect(&self, uv_px: [f32; 2]) -> [f32; 2] {
        if self.sticky_target_binding == 0 {
            return uv_px;
        }
        let [rx, ry, rw, rh] = self.sticky_rect_px;
        if !rx.is_finite()
            || !ry.is_finite()
            || !rw.is_finite()
            || !rh.is_finite()
            || rw <= 0.0
            || rh <= 0.0
        {
            return uv_px;
        }
        // Inset slightly because `Rect::contains` uses half-open `< x + w` / `< y + h`.
        let inset_x = (rw * 0.25).min(0.5);
        let inset_y = (rh * 0.25).min(0.5);
        [
            uv_px[0].clamp(rx + inset_x, rx + rw - inset_x),
            uv_px[1].clamp(ry + inset_y, ry + rh - inset_y),
        ]
    }
}

/// Base radius of the 3D laser tip cursor at reference distance (meters · #556).
pub const BASE_LASER_CURSOR_RADIUS: f32 = 0.010;
const CURSOR_REF_DISTANCE_M: f32 = 1.5;

/// Context-sensitive hover category for the laser tip cursor (#556).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LaserCursorKind {
    /// Open-air / non-interactive surface.
    #[default]
    Default,
    /// Hovering or holding a grabbable world object.
    Grab,
    /// Hovering an interactive UI button, tab, row, or radial item.
    Interaction,
    /// Hovering a text input field, virtual keyboard, or IME candidate strip.
    Text,
    /// Hovering or dragging a scrollbar / slider control.
    Slider,
    /// Pointing at an entity or Inspector control currently soft-leased by another peer (S10).
    PeerLocked,
}

impl LaserCursorKind {
    /// Relative size multiplier applied to the tip cursor mesh (#556).
    #[must_use]
    pub const fn size_multiplier(self) -> f32 {
        match self {
            Self::Default => 1.0,
            Self::Interaction => 1.35,
            Self::Grab => 1.75,
            Self::Text => 0.75,
            Self::Slider => 1.5,
            Self::PeerLocked => 1.6,
        }
    }

    /// RGBA color for the tip cursor mesh so hover state is immediately readable.
    #[must_use]
    pub const fn color(self) -> [f32; 4] {
        match self {
            Self::Default => [0.15, 0.95, 1.0, 1.0],
            Self::Grab => [1.0, 0.68, 0.18, 1.0],
            Self::Interaction => [0.75, 1.0, 1.0, 1.0],
            Self::Text => [0.45, 1.0, 0.72, 1.0],
            Self::Slider => [1.0, 0.92, 0.35, 1.0],
            Self::PeerLocked => [1.0, 0.35, 0.12, 1.0],
        }
    }

    /// World-space cursor radius at `distance_m` from muzzle to tip.
    #[must_use]
    pub fn tip_radius(self, distance_m: f32) -> f32 {
        let dist_scale = if distance_m.is_finite() && distance_m > 0.0 {
            (distance_m / CURSOR_REF_DISTANCE_M).clamp(0.6, 4.0)
        } else {
            1.0
        };
        BASE_LASER_CURSOR_RADIUS * dist_scale * self.size_multiplier()
    }
}

/// Fraction of `|target - origin|` placed along `raw_dir` for the quadratic Bezier control point.
///
/// At 0.5, when `raw_dir` aligns with `target - origin`, the curve reduces cleanly to a straight
/// line with uniform parameterization; when they diverge, the beam exits along `raw_dir` and
/// bends smoothly like a fishing rod into `target`.
pub const LASER_BEZIER_CONTROL_RATIO: f32 = 0.5;

/// 3D quadratic Bezier curve representing a flexed interaction laser beam (s-554).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuadraticBezier3 {
    /// Muzzle position (P0).
    pub origin: [f32; 3],
    /// Control point along raw aim direction (P1).
    pub control: [f32; 3],
    /// Smoothed hit point or locked grab anchor (P2).
    pub target: [f32; 3],
}

impl QuadraticBezier3 {
    /// Builds a curve that exits `origin` along `raw_dir` and lands at `target`.
    ///
    /// Falls back to a straight line (midpoint control) when `raw_dir` is near-zero or
    /// non-finite, or when `origin` and `target` coincide. Non-finite inputs are replaced
    /// with zero so downstream geometry never receives NaN/Inf.
    #[must_use]
    pub fn from_raw_aim(origin: [f32; 3], raw_dir: [f32; 3], target: [f32; 3]) -> Self {
        let origin = sanitize_vec3(origin);
        let target = sanitize_vec3(target);
        let midpoint = [
            origin[0] * 0.5 + target[0] * 0.5,
            origin[1] * 0.5 + target[1] * 0.5,
            origin[2] * 0.5 + target[2] * 0.5,
        ];
        let dx = target[0] - origin[0];
        let dy = target[1] - origin[1];
        let dz = target[2] - origin[2];
        let chord_len_sq = dx * dx + dy * dy + dz * dz;
        if !chord_len_sq.is_finite() || chord_len_sq < 1e-12 {
            return Self {
                origin,
                control: midpoint,
                target,
            };
        }
        let chord_len = chord_len_sq.sqrt();
        let dir_finite = raw_dir[0].is_finite() && raw_dir[1].is_finite() && raw_dir[2].is_finite();
        let dir_len_sq =
            raw_dir[0] * raw_dir[0] + raw_dir[1] * raw_dir[1] + raw_dir[2] * raw_dir[2];
        if !dir_finite || !dir_len_sq.is_finite() || dir_len_sq < 1e-12 {
            return Self {
                origin,
                control: midpoint,
                target,
            };
        }
        let scale = (chord_len * LASER_BEZIER_CONTROL_RATIO) / dir_len_sq.sqrt();
        let control = [
            origin[0] + raw_dir[0] * scale,
            origin[1] + raw_dir[1] * scale,
            origin[2] + raw_dir[2] * scale,
        ];
        let control = if control.iter().all(|c| c.is_finite()) {
            control
        } else {
            midpoint
        };
        Self {
            origin,
            control,
            target,
        }
    }

    /// Evaluates the curve at `t` clamped to `[0, 1]`.
    #[must_use]
    pub fn sample(self, t: f32) -> [f32; 3] {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let u = 1.0 - t;
        let w0 = u * u;
        let w1 = 2.0 * u * t;
        let w2 = t * t;
        [
            w0 * self.origin[0] + w1 * self.control[0] + w2 * self.target[0],
            w0 * self.origin[1] + w1 * self.control[1] + w2 * self.target[1],
            w0 * self.origin[2] + w1 * self.control[2] + w2 * self.target[2],
        ]
    }

    /// Evaluates the unnormalized derivative `B'(t)` at `t` clamped to `[0, 1]`.
    ///
    /// Falls back to `target - origin` (or `[0, 0, -1]` if non-finite) when the local
    /// derivative is degenerate or overflows.
    #[must_use]
    pub fn tangent(self, t: f32) -> [f32; 3] {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let u = 1.0 - t;
        let d0x = self.control[0] - self.origin[0];
        let d0y = self.control[1] - self.origin[1];
        let d0z = self.control[2] - self.origin[2];
        let d1x = self.target[0] - self.control[0];
        let d1y = self.target[1] - self.control[1];
        let d1z = self.target[2] - self.control[2];
        let tx = 2.0 * u * d0x + 2.0 * t * d1x;
        let ty = 2.0 * u * d0y + 2.0 * t * d1y;
        let tz = 2.0 * u * d0z + 2.0 * t * d1z;
        let len_sq = tx * tx + ty * ty + tz * tz;
        if tx.is_finite()
            && ty.is_finite()
            && tz.is_finite()
            && len_sq.is_finite()
            && len_sq >= 1e-12
        {
            return [tx, ty, tz];
        }
        let cx = self.target[0] - self.origin[0];
        let cy = self.target[1] - self.origin[1];
        let cz = self.target[2] - self.origin[2];
        let chord_sq = cx * cx + cy * cy + cz * cz;
        if cx.is_finite()
            && cy.is_finite()
            && cz.is_finite()
            && chord_sq.is_finite()
            && chord_sq >= 1e-12
        {
            [cx, cy, cz]
        } else {
            [0.0, 0.0, -1.0]
        }
    }
}

fn sanitize_vec3(v: [f32; 3]) -> [f32; 3] {
    [
        if v[0].is_finite() { v[0] } else { 0.0 },
        if v[1].is_finite() { v[1] } else { 0.0 },
        if v[2].is_finite() { v[2] } else { 0.0 },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_moves_toward_raw() {
        let mut h = HandLaserState::default();
        let cfg = InteractionLaserConfig::default();
        let d = h.update_smoothed_direction([0.0, 1.0, 0.0], &cfg, 1.0 / 60.0);
        assert!(d[1] > 0.0);
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        assert!((len - 1.0).abs() < 1e-4);
    }

    #[test]
    fn modulate_large_angle_boosts_toward_raw() {
        let raw = [0.0, 1.0, 0.0];
        let dt = 1.0 / 90.0;
        let mut slow = HandLaserState::default();
        let mut fast = HandLaserState::default();
        let base = InteractionLaserConfig {
            laser_smooth_speed: 4.0,
            modulate_start_angle_deg: 1.0,
            modulate_end_angle_deg: 10.0,
            modulate_exponent: 1.0,
            modulate_speed_multiplier: 1.0,
            ..InteractionLaserConfig::default()
        };
        let boosted = InteractionLaserConfig {
            modulate_speed_multiplier: 16.0,
            ..base
        };
        let d_slow = slow.update_smoothed_direction(raw, &base, dt);
        let d_fast = fast.update_smoothed_direction(raw, &boosted, dt);
        // Large 90° step → boost should pull closer to raw Y than unboosted.
        assert!(
            d_fast[1] > d_slow[1],
            "boosted y={} slow y={}",
            d_fast[1],
            d_slow[1]
        );
    }

    #[test]
    fn snap_direction_sets_unit() {
        let mut h = HandLaserState::default();
        h.snap_direction([3.0, 0.0, 0.0]);
        assert!((h.smoothed_dir[0] - 1.0).abs() < 1e-5);
        assert!(h.sticky_target_binding == 0);
    }

    #[test]
    fn stickiness_keeps_prior_target_in_margin() {
        let mut h = HandLaserState {
            sticky_target_binding: 42,
            sticky_rect_px: [10.0, 10.0, 40.0, 20.0],
            ..Default::default()
        };
        let cfg = InteractionLaserConfig {
            laser_stickiness: 1.0,
            ..Default::default()
        };
        let (uv, id) =
            h.apply_stickiness_and_press_lock([55.0, 20.0], 0, [0.0; 4], 0.0, &cfg, 1.0 / 60.0);
        assert_eq!(id, 42);
        assert!(uv[0] < 55.0);
        assert!(uv[0] >= 50.0 - 1e-3);

        // Pulling trigger from inside the stickiness margin keeps the pulled UV (no outward jump).
        let (uv_lock, id_lock) =
            h.apply_stickiness_and_press_lock([55.0, 20.0], 0, [0.0; 4], 0.2, &cfg, 1.0 / 60.0);
        assert_eq!(id_lock, 42);
        assert!(uv_lock[0] < 55.0 && uv_lock[0] >= 50.0 - 1e-3);

        // Moving directly onto an adjacent widget switches immediately without being trapped.
        let mut h2 = HandLaserState {
            sticky_target_binding: 42,
            sticky_rect_px: [10.0, 10.0, 40.0, 20.0],
            ..Default::default()
        };
        let (uv_adj, id_adj) = h2.apply_stickiness_and_press_lock(
            [55.0, 20.0],
            99,
            [52.0, 10.0, 40.0, 20.0],
            0.0,
            &cfg,
            1.0 / 60.0,
        );
        assert_eq!(id_adj, 99);
        assert_eq!(uv_adj, [55.0, 20.0]);
    }

    #[test]
    fn press_lock_holds_binding() {
        let mut h = HandLaserState {
            sticky_target_binding: 7,
            sticky_rect_px: [0.0, 0.0, 10.0, 10.0],
            locked_uv_px: [5.0, 5.0],
            prev_trigger_val: 0.0,
            ..Default::default()
        };
        let cfg = InteractionLaserConfig::default();
        let (_uv, id) = h.apply_stickiness_and_press_lock(
            [5.0, 5.0],
            7,
            [0.0, 0.0, 10.0, 10.0],
            0.2,
            &cfg,
            0.0,
        );
        assert_eq!(id, 7);
        assert!(h.press_lock_timer > 0.0);
        let (_uv2, id2) =
            h.apply_stickiness_and_press_lock([100.0, 100.0], 0, [0.0; 4], 0.5, &cfg, 0.01);
        assert_eq!(id2, 7);
        // Continuing to pull the analog trigger while press-lock is active must NOT overwrite locked_uv_px.
        let (uv3, id3) =
            h.apply_stickiness_and_press_lock([120.0, 120.0], 0, [0.0; 4], 0.8, &cfg, 0.01);
        assert_eq!(id3, 7);
        assert_eq!(uv3, [5.0, 5.0]);

        // Pulling trigger on the same frame as moving onto a different widget locks the NEW widget.
        let mut h_adj = HandLaserState {
            sticky_target_binding: 7,
            sticky_rect_px: [0.0, 0.0, 10.0, 10.0],
            ..Default::default()
        };
        let (uv_b, id_b) = h_adj.apply_stickiness_and_press_lock(
            [25.0, 5.0],
            8,
            [20.0, 0.0, 10.0, 10.0],
            0.2,
            &cfg,
            0.01,
        );
        assert_eq!(id_b, 8);
        assert_eq!(uv_b, [25.0, 5.0]);
        assert!(h_adj.press_lock_timer > 0.0);

        // Pulling trigger after leaving to empty space (stickiness=0) does NOT lock the prior widget.
        let mut h_miss = HandLaserState {
            sticky_target_binding: 7,
            sticky_rect_px: [0.0, 0.0, 10.0, 10.0],
            ..Default::default()
        };
        let (uv_m, id_m) =
            h_miss.apply_stickiness_and_press_lock([100.0, 100.0], 0, [0.0; 4], 0.2, &cfg, 0.01);
        assert_eq!(id_m, 0);
        assert_eq!(uv_m, [100.0, 100.0]);
        assert_eq!(h_miss.press_lock_timer, 0.0);
    }

    #[test]
    fn beam_visible_gates_on_primary_min() {
        let cfg = InteractionLaserConfig::default();
        assert!((cfg.laser_show_primary_min - 0.1).abs() < 1e-6);
        assert!(!cfg.beam_visible(0.0));
        assert!(!cfg.beam_visible(0.099));
        assert!(cfg.beam_visible(0.1));
        assert!(cfg.beam_visible(0.7));
        // Grab/UI threshold stays independent: visibility can be true below 0.7.
        assert!(cfg.beam_visible(0.2));
        let tight = InteractionLaserConfig {
            laser_show_primary_min: 0.5,
            ..Default::default()
        };
        assert!(!tight.beam_visible(0.2));
    }

    #[test]
    fn show_in_desktop_defaults_off() {
        assert!(!InteractionLaserConfig::default().show_lasers_in_desktop_mode);
    }

    #[test]
    fn nudge_float_clamps() {
        let mut cfg = InteractionLaserConfig::default();
        for _ in 0..100 {
            cfg.nudge_float(LaserFloatParam::Stickiness, 1);
        }
        assert!((cfg.laser_stickiness - 1.0).abs() < 1e-5);
        for _ in 0..100 {
            cfg.nudge_float(LaserFloatParam::Stickiness, -1);
        }
        assert!((cfg.laser_stickiness - 0.0).abs() < 1e-5);
    }

    #[test]
    fn defaults_match_alchemy_laser_baseline() {
        let d = InteractionLaserConfig::default();
        assert!((d.laser_smooth_speed - 0.0).abs() < 1e-5);
        assert!((d.modulate_start_angle_deg - 0.0).abs() < 1e-5);
        assert!((d.modulate_end_angle_deg - 18.0).abs() < 1e-5);
        assert!((d.modulate_exponent - 1.8).abs() < 1e-5);
        assert!((d.modulate_speed_multiplier - 8.0).abs() < 1e-5);
        assert!((d.laser_stickiness - 0.0).abs() < 1e-5);
        assert!((d.laser_show_primary_min - 0.1).abs() < 1e-5);
        assert!(!d.show_lasers_in_desktop_mode);
    }

    #[test]
    fn smooth_speed_zero_passthrough_raw() {
        let mut h = HandLaserState::default();
        h.smoothed_dir = [1.0, 0.0, 0.0];
        let cfg = InteractionLaserConfig::default();
        assert!(cfg.laser_smooth_speed <= 0.0);
        let d = h.update_smoothed_direction([0.0, 1.0, 0.0], &cfg, 1.0 / 90.0);
        assert!((d[1] - 1.0).abs() < 1e-4);
        assert!(d[0].abs() < 1e-4);
    }

    #[test]
    fn reset_to_defaults_restores_baseline() {
        let mut cfg = InteractionLaserConfig {
            laser_smooth_speed: 40.0,
            modulate_start_angle_deg: 10.0,
            laser_stickiness: 0.9,
            show_lasers_in_desktop_mode: true,
            ..InteractionLaserConfig::default()
        };
        assert!(cfg.reset_to_defaults());
        assert_eq!(cfg, InteractionLaserConfig::default());
        assert!(!cfg.reset_to_defaults());
    }

    #[test]
    fn serde_roundtrip_defaults() {
        let cfg = InteractionLaserConfig::default();
        let raw = serde_json::to_string(&cfg).unwrap();
        let back: InteractionLaserConfig = serde_json::from_str(&raw).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn serde_missing_keys_use_default() {
        let back: InteractionLaserConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(back, InteractionLaserConfig::default());
    }

    #[test]
    fn clamp_replaces_non_finite() {
        let cfg = InteractionLaserConfig {
            laser_smooth_speed: f32::NAN,
            laser_stickiness: f32::INFINITY,
            ..Default::default()
        }
        .clamp();
        let d = InteractionLaserConfig::default();
        assert_eq!(cfg.laser_smooth_speed, d.laser_smooth_speed);
        assert_eq!(cfg.laser_stickiness, d.laser_stickiness);
        assert_eq!(cfg, cfg); // PartialEq stable after clamp
    }

    #[test]
    fn bezier_straight_when_raw_aligns_with_target() {
        let curve =
            QuadraticBezier3::from_raw_aim([0.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 0.0, -4.0]);
        let mid = curve.sample(0.5);
        assert!(mid[0].abs() < 1e-5 && mid[1].abs() < 1e-5);
        assert!((mid[2] - (-2.0)).abs() < 1e-5);
        assert_eq!(curve.sample(0.0), [0.0, 0.0, 0.0]);
        assert_eq!(curve.sample(1.0), [0.0, 0.0, -4.0]);
    }

    #[test]
    fn bezier_bends_toward_raw_aim_and_lands_on_target() {
        // Muzzle already swung toward +X while smoothed/locked tip is still at -Z.
        let curve =
            QuadraticBezier3::from_raw_aim([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -2.0]);
        assert_eq!(curve.sample(0.0), [0.0, 0.0, 0.0]);
        assert_eq!(curve.sample(1.0), [0.0, 0.0, -2.0]);
        let mid = curve.sample(0.5);
        // Midpoint bows toward +X (raw aim) while staying between z=0 and z=-2.
        assert!(mid[0] > 0.4, "mid={mid:?}");
        assert!(mid[2] < -0.4 && mid[2] > -1.0, "mid={mid:?}");
        // Tangent at origin aligns with raw_dir (+X).
        let t0 = curve.tangent(0.0);
        assert!(t0[0] > 0.0 && t0[1].abs() < 1e-5 && t0[2].abs() < 1e-5);
    }

    #[test]
    fn bezier_handles_degenerate_and_non_finite_inputs() {
        let zero_dir =
            QuadraticBezier3::from_raw_aim([1.0, 2.0, 3.0], [0.0, 0.0, 0.0], [1.0, 2.0, 1.0]);
        let mid = zero_dir.sample(0.5);
        assert!((mid[2] - 2.0).abs() < 1e-5);

        let nan_in = QuadraticBezier3::from_raw_aim(
            [f32::NAN, 0.0, 0.0],
            [0.0, f32::INFINITY, 0.0],
            [0.0, 0.0, -1.0],
        );
        let p = nan_in.sample(0.5);
        assert!(p.iter().all(|c| c.is_finite()));
        let t = nan_in.tangent(f32::NAN);
        assert!(t.iter().all(|c| c.is_finite()));

        // Extreme finite coordinates must not overflow midpoint or tangent to Inf.
        let huge = QuadraticBezier3::from_raw_aim(
            [-f32::MAX * 0.75, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [f32::MAX * 0.75, 0.0, 0.0],
        );
        assert!(huge.control.iter().all(|c| c.is_finite()));
        assert!(huge.tangent(0.0).iter().all(|c| c.is_finite()));
        assert!(huge.tangent(0.5).iter().all(|c| c.is_finite()));
        assert!(huge.tangent(1.0).iter().all(|c| c.is_finite()));
    }

    #[test]
    fn cursor_kind_scales_and_handles_non_finite_distance() {
        let d = 1.5;
        let r_text = LaserCursorKind::Text.tip_radius(d);
        let r_def = LaserCursorKind::Default.tip_radius(d);
        let r_int = LaserCursorKind::Interaction.tip_radius(d);
        let r_slider = LaserCursorKind::Slider.tip_radius(d);
        let r_locked = LaserCursorKind::PeerLocked.tip_radius(d);
        let r_grab = LaserCursorKind::Grab.tip_radius(d);
        assert!(r_text < r_def);
        assert!(r_def < r_int);
        assert!(r_int < r_slider);
        assert!(r_slider < r_locked);
        assert!(r_locked < r_grab);
        assert_ne!(
            LaserCursorKind::PeerLocked.color(),
            LaserCursorKind::Grab.color()
        );
        assert!(LaserCursorKind::Grab.tip_radius(f32::NAN).is_finite());
        assert!(LaserCursorKind::Grab.tip_radius(-1.0) > 0.0);
    }

    #[test]
    fn clamp_uv_to_sticky_rect_keeps_margin_hit_inside_half_open_rect() {
        let h = HandLaserState {
            sticky_target_binding: 9,
            sticky_rect_px: [10.0, 20.0, 40.0, 30.0],
            ..Default::default()
        };
        let clamped = h.clamp_uv_to_sticky_rect([58.0, 55.0]);
        assert!(clamped[0] >= 10.0 && clamped[0] < 50.0);
        assert!(clamped[1] >= 20.0 && clamped[1] < 50.0);

        let cleared = HandLaserState::default();
        assert_eq!(cleared.clamp_uv_to_sticky_rect([58.0, 55.0]), [58.0, 55.0]);

        // Non-finite width/height must return uv unchanged instead of panicking in `f32::clamp`.
        let nan_rect = HandLaserState {
            sticky_target_binding: 9,
            sticky_rect_px: [10.0, 20.0, f32::NAN, f32::INFINITY],
            ..Default::default()
        };
        assert_eq!(nan_rect.clamp_uv_to_sticky_rect([58.0, 55.0]), [58.0, 55.0]);
    }
}
