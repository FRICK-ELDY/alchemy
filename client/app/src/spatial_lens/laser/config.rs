//! Interaction laser configuration parameters and Settings clamping.
//!
//! Guarantees: finite clamped float settings with deterministic defaults and Settings labels.
//! Non-guarantees: per-frame smoothing or stickiness runtime state (see `state`).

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
